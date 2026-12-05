#![allow(clippy::expect_used, clippy::panic)]

//! De punta a punta contra un daemon real en proceso, con un modelo
//! guionizado: lo que escribe el usuario llega al agente, el turno se ve y
//! otra TUI que abre la misma sesión ve exactamente lo mismo.

use super::app::tests::{screen, text_of};
use super::app::{Action, App};
use super::transcript::Block;
use super::{create, existing};
use merlin_client::{ClientRx, ClientTx, connect};
use merlin_domain::{PermissionClass, PermissionPolicy, SessionId, Usage};
use merlin_ports::{
    Capabilities, Content, ModelEvent, ModelPort, ModelRequest, ModelResponse, ModelSink, Offset,
    PortError, StopReason, ToolContext, ToolOutput, ToolPort, ToolSpec,
};
use merlin_protocol::wire::{ClientMsg, SOCKET_FILE, ServerMsg};
use merlin_store::SqliteStore;
use merlind::{Backend, Limits, Parts};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::oneshot;

/// Mensaje que hace que el modelo pida la tool de escritura.
const USA_LA_TOOL: &str = "usa la tool";
/// Mensaje que deja al modelo "pensando" hasta que se cancele.
const ESPERA: &str = "espera";

/// Modelo falso: con [`USA_LA_TOOL`] pide `escribir` y, con su resultado,
/// cuenta lo que vio; con [`ESPERA`] escribe un poco y no termina nunca;
/// con cualquier otra cosa piensa y responde "listo".
struct Fake;

impl ModelPort for Fake {
    fn provider(&self) -> &str {
        "falso"
    }

    fn capabilities(&self, _: &str) -> Capabilities {
        Capabilities {
            prompt_cache: true,
            parallel_tools: false,
            thinking: true,
            structured_output: false,
            ctx_window: 100_000,
            max_output: 8_192,
        }
    }

    async fn complete<S: ModelSink>(
        &self,
        req: &ModelRequest,
        sink: &mut S,
    ) -> Result<ModelResponse, PortError> {
        let usage = Usage {
            input: 100,
            output: 10,
            cache_read: 50,
            cache_write: 0,
        };
        let last = req
            .messages
            .last()
            .map(|m| m.content.as_slice())
            .unwrap_or_default();
        let said = |t: &str| {
            last.iter()
                .any(|c| matches!(c, Content::Text { text, .. } if text == t))
        };
        let seen = last.iter().find_map(|c| match c {
            Content::ToolResult { content, .. } => Some(content.clone()),
            _ => None,
        });
        let (content, stop) = if let Some(seen) = seen {
            (vec![text(&format!("vi: {seen}"))], StopReason::EndTurn)
        } else if said(USA_LA_TOOL) {
            (
                vec![Content::ToolUse {
                    id: "u1".into(),
                    name: "escribir".into(),
                    input_json: r#"{"path":"src/a.rs"}"#.into(),
                    signature: None,
                }],
                StopReason::ToolUse,
            )
        } else if said(ESPERA) {
            sink.on_event(ModelEvent::TextDelta("déjame pensar"));
            std::future::pending::<()>().await;
            unreachable!()
        } else {
            sink.on_event(ModelEvent::ThinkingDelta("miro el repo"));
            sink.on_event(ModelEvent::TextDelta("lis"));
            sink.on_event(ModelEvent::TextDelta("to"));
            (
                vec![
                    Content::Thinking {
                        text: "miro el repo".into(),
                        signature: None,
                    },
                    text("listo"),
                ],
                StopReason::EndTurn,
            )
        };
        Ok(ModelResponse {
            content,
            stop,
            usage,
        })
    }
}

fn text(t: &str) -> Content {
    Content::Text {
        text: t.into(),
        signature: None,
    }
}

/// Tool de escritura de mentira (clase `write`: la política por defecto
/// pregunta).
struct Escribir(ToolSpec);

impl Default for Escribir {
    fn default() -> Self {
        Self(ToolSpec {
            name: "escribir".into(),
            description: "escribe (de mentira)".into(),
            input_schema_json: r#"{"type":"object"}"#.into(),
            class: PermissionClass::Write,
        })
    }
}

impl ToolPort for Escribir {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }

    fn paths(&self, _: &str) -> Result<Vec<String>, PortError> {
        Ok(vec!["src/a.rs".into()])
    }

    async fn run(&self, _: ToolContext<'_>, _: &str) -> Result<ToolOutput, PortError> {
        Ok(ToolOutput {
            head: "escrito".into(),
            artifact: None,
            total_bytes: 7,
            is_error: false,
        })
    }
}

struct FakeBackend;

impl Backend for FakeBackend {
    type Model = Fake;
    type Tool = Escribir;

    fn default_model(&self) -> String {
        "falso".into()
    }

    fn build(
        &self,
        _: &Path,
        _: &Arc<SqliteStore>,
    ) -> Result<Parts<Self::Model, Self::Tool>, String> {
        Ok(Parts {
            model: Fake,
            tools: vec![Escribir::default()],
            policy: PermissionPolicy::default(),
        })
    }
}

struct Daemon {
    home: tempfile::TempDir,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Daemon {
    fn start() -> Self {
        let home = tempfile::tempdir().expect("tempdir");
        let listener =
            std::os::unix::net::UnixListener::bind(home.path().join(SOCKET_FILE)).expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let store = SqliteStore::open(&home.path().join("merlin.db")).expect("store");
        let (stop, stopped) = oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            rt.block_on(merlind::serve(
                listener,
                store,
                FakeBackend,
                Limits::default(),
                async {
                    let _ = stopped.await;
                },
            ))
            .expect("serve");
        });
        Self {
            home,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    /// Una TUI sin terminal: conectada, suscrita desde 0 y con la lectura
    /// en un hilo, como la de verdad.
    fn open(&self, session: Option<SessionId>) -> (App, ClientTx, mpsc::Receiver<ServerMsg>) {
        let mut c = connect(self.home.path(), "tui")
            .expect("connect")
            .expect("daemon vivo");
        let session = match session {
            Some(s) => existing(&mut c, s).expect("existe"),
            None => create(&mut c, self.home.path(), None).expect("sesión"),
        };
        c.send(&ClientMsg::Subscribe {
            session,
            from: Offset(0),
        })
        .expect("subscribe");
        let (tx, rx) = c.split().expect("split");
        (App::new(session), tx, pump(rx))
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn pump(mut rx: ClientRx) -> mpsc::Receiver<ServerMsg> {
    let (tx, out) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(m) = rx.recv() {
            if tx.send(m).is_err() {
                return;
            }
        }
    });
    out
}

/// Aplica lo que llega hasta que se cumpla `done`.
fn until(app: &mut App, inbox: &mpsc::Receiver<ServerMsg>, done: impl Fn(&App) -> bool) {
    while !done(app) {
        let m = inbox
            .recv_timeout(Duration::from_secs(10))
            .expect("no llegó lo esperado a tiempo");
        assert!(app.on_server(m).is_none());
    }
}

fn turns_done(app: &App) -> usize {
    app.transcript
        .blocks()
        .iter()
        .filter(|b| matches!(b, Block::TurnEnd { .. }))
        .count()
}

/// Aplica lo que llega hasta que haya `turns` turnos terminados.
fn until_turns(app: &mut App, inbox: &mpsc::Receiver<ServerMsg>, turns: usize) {
    until(app, inbox, |a| turns_done(a) >= turns);
}

fn press(app: &mut App, tx: &mut ClientTx, code: KeyCode) {
    match app.on_key(KeyEvent::new(code, KeyModifiers::NONE)) {
        Some(Action::Send(msg)) => tx.send(&msg).expect("send"),
        other => panic!("{code:?} debía enviar: {other:?}"),
    }
}

fn type_and_send(app: &mut App, tx: &mut ClientTx, text: &str) {
    for c in text.chars() {
        app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    match app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)) {
        Some(Action::Send(msg)) => tx.send(&msg).expect("send"),
        other => panic!("Enter debía enviar: {other:?}"),
    }
}

#[test]
fn enter_envia_y_el_turno_aparece_y_otra_tui_ve_lo_mismo() {
    let d = Daemon::start();
    let (mut app, mut tx, inbox) = d.open(None);

    type_and_send(&mut app, &mut tx, "arregla el test");
    until_turns(&mut app, &inbox, 1);
    type_and_send(&mut app, &mut tx, "y ahora el otro");
    until_turns(&mut app, &inbox, 2);
    assert!(!app.transcript.running);

    let mine = screen(&mut app, 70, 20);
    let s = text_of(&mine);
    assert!(s.contains("› arregla el test"), "{s}");
    assert!(s.contains("› y ahora el otro"), "{s}");
    assert!(s.contains("listo"), "{s}");
    assert!(s.contains("▸ pensamiento"), "{s}");
    assert!(s.contains("— terminado"), "{s}");

    // Otra TUI sobre la misma sesión, solo con el replay.
    let (mut other, _tx, inbox2) = d.open(Some(app.session));
    until_turns(&mut other, &inbox2, 2);
    assert_eq!(screen(&mut other, 70, 20), mine);
}

#[test]
fn abrir_una_sesion_que_no_existe_es_un_error_claro() {
    let d = Daemon::start();
    let mut c = connect(d.home.path(), "tui")
        .expect("connect")
        .expect("daemon vivo");
    let err = existing(&mut c, SessionId::from_u128(99)).expect_err("no existe");
    assert!(err.to_string().contains("no existe la sesión"), "{err}");
}

#[test]
fn la_pregunta_se_responde_desde_la_tui_y_las_demas_la_ven_cerrarse() {
    let d = Daemon::start();
    let (mut a, mut tx_a, inbox_a) = d.open(None);
    let (mut b, mut tx_b, inbox_b) = d.open(Some(a.session));

    type_and_send(&mut a, &mut tx_a, USA_LA_TOOL);
    until(&mut a, &inbox_a, |a| {
        a.transcript.pending_approval().is_some()
    });
    until(&mut b, &inbox_b, |b| {
        b.transcript.pending_approval().is_some()
    });
    let s = text_of(&screen(&mut a, 80, 20));
    assert!(
        s.contains("▸ escribir src/a.rs  [write · espera aprobación]"),
        "{s}"
    );
    assert!(s.contains("¿Permitir? y aprueba · n niega"), "{s}");

    // Responde B; A ve la pregunta cerrarse sin hacer nada.
    press(&mut b, &mut tx_b, KeyCode::Char('y'));
    until_turns(&mut a, &inbox_a, 1);
    let s = text_of(&screen(&mut a, 80, 20));
    assert!(s.contains("[write · aprobado]"), "{s}");
    assert!(!s.contains("¿Permitir?"), "{s}");
    assert!(s.contains("vi: escrito"), "{s}");

    // Responder una pregunta ya cerrada: el daemon avisa y la TUI sigue.
    let call = match &a.transcript.blocks()[1] {
        Block::Tool(c) => c.call,
        other => panic!("{other:?}"),
    };
    tx_a.send(&ClientMsg::Approve {
        session: a.session,
        call,
    })
    .expect("send");
    let m = inbox_a
        .recv_timeout(Duration::from_secs(10))
        .expect("error");
    assert!(matches!(m, ServerMsg::Error { .. }), "{m:?}");
    a.on_server(m);
    let s = text_of(&screen(&mut a, 120, 20));
    assert!(s.contains("no tiene una aprobación pendiente"), "{s}");
    type_and_send(&mut a, &mut tx_a, "sigue");
    until_turns(&mut a, &inbox_a, 2);
}

#[test]
fn negar_desde_la_tui() {
    let d = Daemon::start();
    let (mut a, mut tx, inbox) = d.open(None);
    type_and_send(&mut a, &mut tx, USA_LA_TOOL);
    until(&mut a, &inbox, |a| {
        a.transcript.pending_approval().is_some()
    });
    press(&mut a, &mut tx, KeyCode::Char('n'));
    until_turns(&mut a, &inbox, 1);
    let s = text_of(&screen(&mut a, 80, 20));
    assert!(s.contains("[write · negado]"), "{s}");
}

#[test]
fn esc_cancela_el_turno_en_curso() {
    let d = Daemon::start();
    let (mut a, mut tx, inbox) = d.open(None);
    assert_eq!(
        a.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        None,
        "sin turno, Esc no manda nada"
    );
    type_and_send(&mut a, &mut tx, ESPERA);
    until(&mut a, &inbox, |a| {
        a.transcript
            .blocks()
            .iter()
            .any(|b| matches!(b, Block::Text { live: true, .. }))
    });
    press(&mut a, &mut tx, KeyCode::Esc);
    until_turns(&mut a, &inbox, 1);
    assert!(!a.transcript.running);
    let s = text_of(&screen(&mut a, 80, 20));
    assert!(s.contains("— cancelado"), "{s}");
}

#[test]
fn cerrar_la_tui_no_cancela_y_la_pregunta_espera_a_la_siguiente() {
    let d = Daemon::start();
    let (mut a, mut tx, inbox) = d.open(None);
    type_and_send(&mut a, &mut tx, USA_LA_TOOL);
    until(&mut a, &inbox, |a| {
        a.transcript.pending_approval().is_some()
    });
    tx.close();
    drop(inbox);

    let (mut b, mut tx_b, inbox_b) = d.open(Some(a.session));
    until(&mut b, &inbox_b, |b| {
        b.transcript.pending_approval().is_some()
    });
    assert!(b.transcript.running, "el turno sigue en el daemon");
    press(&mut b, &mut tx_b, KeyCode::Char('y'));
    until_turns(&mut b, &inbox_b, 1);
    let s = text_of(&screen(&mut b, 80, 20));
    assert!(s.contains("vi: escrito"), "{s}");
}
