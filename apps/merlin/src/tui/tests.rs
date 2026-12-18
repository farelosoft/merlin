#![allow(clippy::expect_used, clippy::panic)]

//! De punta a punta contra un daemon real en proceso, con un modelo
//! guionizado: lo que escribe el usuario llega al agente, el turno se ve y
//! otra TUI que abre la misma sesión ve exactamente lo mismo.

use super::app::tests::{screen, text_of};
use super::app::{Action, App};
use super::transcript::Block;
use super::{attach, create, existing};
use merlin_client::{Client, ClientRx, ClientTx, connect};
use merlin_domain::{
    Decision, PermissionClass, PermissionPolicy, SessionId, ToolCallId, TurnId, TurnState, Usage,
};
use merlin_ports::EventStore;
use merlin_ports::{
    Capabilities, Content, ModelEvent, ModelPort, ModelRequest, ModelResponse, ModelSink, Offset,
    PortError, StopReason, ToolContext, ToolOutput, ToolPort, ToolSpec, UnixMillis,
};
use merlin_protocol::Event;
use merlin_protocol::wire::{ClientMsg, SOCKET_FILE, ServerMsg};
use merlin_store::SqliteStore;
use merlind::{Backend, Limits, Parts};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, oneshot};

/// Mensaje que hace que el modelo pida la tool de escritura.
const USA_LA_TOOL: &str = "usa la tool";
/// Mensaje que deja al modelo "pensando" hasta que se cancele.
const ESPERA: &str = "espera";
/// Mensaje que hace que el modelo pida la tool con 90k de contexto: pasa el
/// 85 % de la ventana (la del modelo falso, 100k) y el turno se pausa.
const LLENA: &str = "llena";

/// Modelo falso: con [`USA_LA_TOOL`] pide `escribir` y, con su resultado,
/// cuenta lo que vio; con [`ESPERA`] escribe un poco y no termina nunca;
/// con cualquier otra cosa piensa y responde "listo".
/// Mensaje que hace que el modelo escriba un poco y espere la compuerta.
const COMPUERTA: &str = "compuerta";
/// Mensaje que hace que el modelo mande muchos deltas grandes (para que un
/// cliente que no lee se atrase) y espere la compuerta.
const MUCHOS: &str = "muchos";

struct Fake {
    gate: Arc<Semaphore>,
}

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
        if said(LLENA) {
            return Ok(ModelResponse {
                content: vec![Content::ToolUse {
                    id: "u1".into(),
                    name: "escribir".into(),
                    input_json: "{}".into(),
                    signature: None,
                }],
                stop: StopReason::ToolUse,
                usage: Usage {
                    input: 90_000,
                    ..Usage::default()
                },
            });
        }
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
        } else if said(COMPUERTA) || said(MUCHOS) {
            let (n, chunk) = if said(MUCHOS) {
                (6_000, "x".repeat(200))
            } else {
                (1, "a medias".to_owned())
            };
            for _ in 0..n {
                sink.on_event(ModelEvent::TextDelta(&chunk));
                tokio::task::yield_now().await;
            }
            self.gate
                .acquire()
                .await
                .map_err(|_| PortError::Other("compuerta cerrada".into()))?
                .forget();
            (vec![text("listo")], StopReason::EndTurn)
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

struct FakeBackend {
    gate: Arc<Semaphore>,
}

impl Backend for FakeBackend {
    type Model = Fake;
    type Tool = Escribir;
    type Sandbox = merlin_sandbox::NativeSandbox;
    type Issues = merlin_ports::fakes::FakeIssues;
    type Tree = merlin_ports::fakes::FakeTree;
    type Host = merlin_ports::fakes::FakeCodeHost;

    fn remote(&self) -> Result<merlin_flow::Remote<Self::Host>, String> {
        Err("sin GitHub en los tests".into())
    }

    fn default_model(&self) -> String {
        "falso".into()
    }

    fn tree(&self, _: &Path) -> Result<Self::Tree, String> {
        Ok(merlin_ports::fakes::FakeTree::default())
    }

    async fn issue_source(
        &self,
        _: &Path,
    ) -> Result<merlind::IssueSource<Self::Issues, Self::Tree>, String> {
        Err("sin issues en este test".into())
    }

    fn model(&self, _: &str) -> Result<Fake, String> {
        Ok(Fake {
            gate: Arc::clone(&self.gate),
        })
    }

    fn build(
        &self,
        _: &Path,
        _: &Arc<SqliteStore>,
        _: &str,
    ) -> Result<Parts<Self::Model, Self::Tool>, String> {
        Ok(Parts {
            model: Fake {
                gate: Arc::clone(&self.gate),
            },
            tools: vec![Escribir::default()],
            policy: PermissionPolicy::default(),
        })
    }

    fn available(&self, _: &str) -> Result<(), String> {
        Err("la TUI de prueba no revisa".into())
    }

    fn build_review(
        &self,
        _: &Path,
        _: &Arc<SqliteStore>,
        _: &str,
    ) -> Result<merlind::Review<Self>, String> {
        Err("la TUI de prueba no revisa".into())
    }
}

/// Daemon en proceso sobre un directorio propio; se puede "matar" y
/// volver a levantar sobre el mismo store.
struct Daemon {
    home: tempfile::TempDir,
    gate: Arc<Semaphore>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Daemon {
    fn start() -> Self {
        Self::start_with(Limits::default())
    }

    fn start_with(limits: Limits) -> Self {
        Self::start_on(tempfile::tempdir().expect("tempdir"), limits)
    }

    fn start_on(home: tempfile::TempDir, limits: Limits) -> Self {
        let mut d = Self {
            home,
            gate: Arc::new(Semaphore::new(0)),
            stop: None,
            thread: None,
        };
        d.serve(limits);
        d
    }

    /// Un daemon cuyo store ya tiene una sesión de `n` eventos (de un
    /// daemon anterior): turnos con texto, una tool y su resultado.
    fn seeded(n: usize) -> (Self, SessionId) {
        let home = tempfile::tempdir().expect("tempdir");
        let session = SessionId::from_u128(7);
        let store = SqliteStore::open(&home.path().join("merlin.db")).expect("store");
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let mut evs = vec![Event::SessionStarted {
            protocol: 1,
            workspace: "/ws".into(),
            provider: "falso".into(),
            model: "falso".into(),
            project: None,
            task: None,
            work_window: Some(200_000),
            window_clamped_from: None,
            role: None,
            parent: None,
        }];
        let mut turn = 0;
        while evs.len() < n {
            turn += 1;
            evs.extend(seeded_turn(turn));
        }
        evs.truncate(n);
        let encoded: Vec<(&str, Vec<u8>)> = evs
            .iter()
            .map(|e| (e.kind(), e.encode().expect("encode")))
            .collect();
        rt.block_on(async {
            for chunk in encoded.chunks(500) {
                let batch: Vec<(&str, &[u8])> =
                    chunk.iter().map(|(k, b)| (*k, b.as_slice())).collect();
                store
                    .append(session, UnixMillis(1), &batch)
                    .await
                    .expect("append");
            }
        });
        drop(store);
        (Self::start_on(home, Limits::default()), session)
    }

    fn serve(&mut self, limits: Limits) {
        let sock = self.home.path().join(SOCKET_FILE);
        let _ = std::fs::remove_file(&sock);
        let listener = std::os::unix::net::UnixListener::bind(&sock).expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let store = SqliteStore::open(&self.home.path().join("merlin.db")).expect("store");
        let (stop, stopped) = oneshot::channel::<()>();
        let backend = FakeBackend {
            gate: Arc::clone(&self.gate),
        };
        self.stop = Some(stop);
        self.thread = Some(std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            rt.block_on(merlind::serve(listener, store, backend, limits, async {
                let _ = stopped.await;
            }))
            .expect("serve");
            // Al soltar el runtime se cierran las conexiones y los agentes
            // mueren con él, como en una caída.
        }));
    }

    fn shutdown(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    /// Deja terminar `n` pasos que esperan la compuerta.
    fn open_gate(&self, n: usize) {
        self.gate.add_permits(n);
    }

    fn client(&self) -> Client {
        connect(self.home.path(), "tui")
            .expect("connect")
            .expect("daemon vivo")
    }

    fn session(&self) -> SessionId {
        create(&mut self.client(), self.home.path(), None).expect("sesión")
    }

    /// Una TUI sin terminal: conectada, suscrita desde 0 y con la lectura
    /// en un hilo, como la de verdad.
    fn open(&self, session: Option<SessionId>) -> (App, ClientTx, mpsc::Receiver<ServerMsg>) {
        let (app, tx, rx) = self.open_raw(session);
        (app, tx, pump(rx))
    }

    /// Como [`Daemon::open`], pero sin leer todavía.
    fn open_raw(&self, session: Option<SessionId>) -> (App, ClientTx, ClientRx) {
        let session = session.unwrap_or_else(|| self.session());
        let a = attach(self.client(), session, Offset(0)).expect("attach");
        let mut app = App::new(session);
        app.on_attached(a.live);
        (app, a.tx, a.rx)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.gate.close();
        self.shutdown();
    }
}

/// Un turno como los de una sesión real: prompt, texto, una lectura con su
/// resultado, la respuesta final y el cierre.
fn seeded_turn(n: u32) -> Vec<Event> {
    let turn = TurnId::new(n);
    let call = ToolCallId::new(n);
    let respuesta = |text: String| Event::ModelResponded {
        turn,
        step: 1,
        content: vec![self::text(&text)],
        stop: StopReason::EndTurn,
        usage: Usage {
            input: 12_000,
            output: 300,
            cache_read: 8_000,
            cache_write: 0,
        },
        parts: None,
        latency_ms: None,
        ttft_ms: None,
        provider: None,
        model: None,
    };
    vec![
        Event::TurnStarted {
            turn,
            prompt: format!("arregla el test de pagos número {n}"),
        },
        respuesta("Voy a leer el test primero. ".repeat(20)),
        Event::ToolCallProposed {
            turn,
            call,
            tool_use_id: format!("u{n}"),
            tool: "fs.read".into(),
            class: PermissionClass::Read,
            args_json: r#"{"path":"tests/pagos.rs"}"#.into(),
            paths: vec!["tests/pagos.rs".into()],
            decision: Decision::Allow,
        },
        Event::ToolCallFinished {
            call,
            tool_use_id: format!("u{n}"),
            head: "fn cobra() { assert_eq!(monto, 100); }\n".repeat(20),
            artifact: None,
            total_bytes: 800,
            is_error: false,
        },
        respuesta("Listo: el monto venía en centavos. ".repeat(10)),
        Event::TurnFinished {
            turn,
            state: TurnState::Finished,
            usage: Usage::default(),
        },
    ]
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

    let mine = screen(&mut app, 70, 40);
    let s = text_of(&mine);
    assert!(s.contains("Tú  arregla el test"), "{s}");
    assert!(s.contains("Tú  y ahora el otro"), "{s}");
    assert!(s.contains("listo"), "{s}");
    assert!(s.contains("▸ pensamiento"), "{s}");
    assert!(s.contains("✓ Listo en"), "{s}");

    // Otra TUI sobre la misma sesión, solo con el replay.
    let (mut other, _tx, inbox2) = d.open(Some(app.session));
    until_turns(&mut other, &inbox2, 2);
    assert_eq!(screen(&mut other, 70, 40), mine);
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
    assert!(s.contains("│ Quiere usar escribir"), "{s}");
    assert!(s.contains("Merlin te pide permiso"), "{s}");
    assert!(s.contains("s  Sí, esta vez"), "{s}");

    // Responde B; A ve la pregunta cerrarse sin hacer nada.
    press(&mut b, &mut tx_b, KeyCode::Char('y'));
    until_turns(&mut a, &inbox_a, 1);
    let s = text_of(&screen(&mut a, 80, 50));
    assert!(s.contains("✓ escribir"), "en simple: {s}");
    // En detallado, la clase y la decisión.
    a.detail = merlin_domain::settings::Detail::Detailed;
    let s = text_of(&screen(&mut a, 80, 50));
    assert!(s.contains("[✎ write · aprobado]"), "{s}");
    assert!(!s.contains("¿Permitir?"), "{s}");
    assert!(s.contains("vi: escrito"), "{s}");

    // Responder una pregunta ya cerrada: el daemon avisa y la TUI sigue.
    let call = a
        .transcript
        .blocks()
        .iter()
        .find_map(|b| match b {
            Block::Tool(c) => Some(c.call),
            _ => None,
        })
        .expect("tarjeta de la tool");
    tx_a.send(&ClientMsg::Approve {
        session: a.session,
        call,
    })
    .expect("send");
    // Entre medio pueden llegar listas de sesiones (`WatchSessions`).
    let m = loop {
        let m = inbox_a
            .recv_timeout(Duration::from_secs(10))
            .expect("error");
        if !matches!(m, ServerMsg::Sessions { .. } | ServerMsg::Projects { .. }) {
            break m;
        }
    };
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
    let s = text_of(&screen(&mut a, 80, 50));
    assert!(
        s.contains("⊘ No le diste permiso para usar escribir"),
        "{s}"
    );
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
    assert!(s.contains("⊘ Cancelado a los"), "{s}");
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
    let s = text_of(&screen(&mut b, 80, 40));
    assert!(s.contains("vi: escrito"), "{s}");
}

/// Offsets aplicados sin huecos ni repetidos: el último es el total que
/// guardó el store.
fn assert_complete(app: &App, d: &Daemon) {
    let mut c = d.client();
    let ServerMsg::Sessions { sessions, .. } = c.request(&ClientMsg::ListSessions).expect("list")
    else {
        panic!("esperaba Sessions")
    };
    let info = sessions
        .iter()
        .find(|s| s.session == app.session)
        .expect("sesión");
    assert_eq!(app.transcript.last_offset(), info.last_offset.0);
}

#[test]
fn cerrar_a_mitad_de_turno_y_volver_sin_perder_nada() {
    let d = Daemon::start();
    let (mut a, mut tx_a, inbox_a) = d.open(None);
    type_and_send(&mut a, &mut tx_a, COMPUERTA);
    until(&mut a, &inbox_a, |a| {
        a.transcript
            .blocks()
            .iter()
            .any(|b| matches!(b, Block::Text { live: true, .. }))
    });
    // Se cierra la TUI con el turno en curso y otro mensaje en cola.
    type_and_send(&mut a, &mut tx_a, COMPUERTA);
    tx_a.close();
    drop(inbox_a);

    // Mientras tanto, el primer turno termina y empieza el segundo.
    d.open_gate(1);
    let (mut b, _tx_b, inbox_b) = d.open(Some(a.session));
    until(&mut b, &inbox_b, |b| {
        turns_done(b) == 1 && b.transcript.running
    });
    // Y el segundo sigue en vivo.
    d.open_gate(1);
    until_turns(&mut b, &inbox_b, 2);
    assert_complete(&b, &d);
    let s = text_of(&screen(&mut b, 80, 40));
    assert_eq!(s.matches("Tú  compuerta").count(), 2, "{s}");
    assert_eq!(s.matches("✓ Listo en").count(), 2, "{s}");
    assert!(!s.contains("a medias"), "lo provisional no queda: {s}");

    let (mut c, _tx_c, inbox_c) = d.open(Some(a.session));
    until_turns(&mut c, &inbox_c, 2);
    assert_eq!(screen(&mut c, 80, 20), screen(&mut b, 80, 20));
}

/// Aplica lo que llega hasta el fin del primer turno, resuscribiéndose tras
/// cada `Lagged`, como el bucle de la TUI. Dice si hubo alguno.
fn catch_up(app: &mut App, tx: &mut ClientTx, inbox: &mpsc::Receiver<ServerMsg>) -> bool {
    let mut lagged = false;
    while turns_done(app) < 1 {
        let m = inbox
            .recv_timeout(Duration::from_secs(10))
            .expect("no se puso al día");
        lagged |= matches!(m, ServerMsg::Lagged { .. });
        if let Some(cmd) = app.on_server(m) {
            tx.send(&cmd).expect("resuscribir");
        }
    }
    lagged
}

#[test]
fn tras_lagged_se_pone_al_dia_sola_y_sin_huecos() {
    let d = Daemon::start_with(Limits {
        live_queue: 256,
        out_queue: 8,
        ..Limits::default()
    });
    let (mut lento, mut tx_lento, rx_lento) = d.open_raw(None);
    let (mut rapido, mut tx_r, inbox_r) = d.open(Some(lento.session));
    type_and_send(&mut rapido, &mut tx_r, MUCHOS);
    d.open_gate(1);
    // En una máquina lenta también el que lee enseguida puede atrasarse:
    // se pone al día igual.
    catch_up(&mut rapido, &mut tx_r, &inbox_r);

    // El lento empieza a leer recién ahora: se atrasó y se pone al día solo.
    let inbox = pump(rx_lento);
    let lagged = catch_up(&mut lento, &mut tx_lento, &inbox);
    assert!(lagged, "el lento debía atrasarse");
    assert_complete(&lento, &d);
    assert_eq!(screen(&mut lento, 80, 20), screen(&mut rapido, 80, 20));
}

#[test]
fn si_el_daemon_se_cae_reconecta_y_el_turno_abierto_queda_interrumpido() {
    let mut d = Daemon::start();
    let (mut a, mut tx, inbox) = d.open(None);
    type_and_send(&mut a, &mut tx, USA_LA_TOOL);
    until(&mut a, &inbox, |a| {
        a.transcript.pending_approval().is_some()
    });

    // Se cae: la lectura termina y la TUI se ve desconectada.
    d.shutdown();
    // Lo que ya venía en camino (una lista de sesiones) puede llegar antes
    // del corte; después, nada.
    let mut extra = 0;
    while let Ok(m) = inbox.recv_timeout(Duration::from_secs(10)) {
        assert!(
            matches!(m, ServerMsg::Sessions { .. } | ServerMsg::Projects { .. }),
            "{m:?}"
        );
        extra += 1;
        assert!(extra < 10, "la conexión debía cortarse");
    }
    a.on_disconnected("el daemon cerró la conexión");
    {
        let s = text_of(&screen(&mut a, 300, 8));
        assert!(s.contains("desconectado, reconectando…"), "{s}");
    }

    // Reintenta solo hasta que hay daemon otra vez.
    let home = d.home.path().to_owned();
    let connector: super::Connector =
        Arc::new(move || connect(&home, "tui")?.ok_or_else(|| anyhow::anyhow!("no hay daemon")));
    let (input, events) = mpsc::channel();
    let from = Offset(a.transcript.last_offset() + 1);
    super::spawn_reconnect(connector, a.session, from, input);
    match events.recv_timeout(Duration::from_secs(10)) {
        Ok(super::Input::Retrying(e)) => assert!(e.contains("no hay daemon"), "{e}"),
        _ => panic!("esperaba un reintento"),
    }
    d.serve(Limits::default());
    let attached = loop {
        match events.recv_timeout(Duration::from_secs(10)) {
            Ok(super::Input::Reconnected(at)) => break at,
            Ok(super::Input::Retrying(_)) => {}
            _ => panic!("esperaba reconectar"),
        }
    };
    assert!(!attached.live, "el agente murió con el daemon");
    a.on_attached(false);
    let status = text_of(&screen(&mut a, 300, 8));
    let status = status.lines().last().unwrap_or_default().to_owned();
    assert!(status.starts_with("◇ ⚠ interrumpido"), "{status}");
    assert!(status.contains("conectado"), "{status}");

    // La pregunta ya no se puede responder ni el turno cancelar.
    assert!(a.transcript.pending_approval().is_none());
    assert_eq!(
        a.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        None
    );

    // Igual que quien abre la sesión de cero en el daemon nuevo.
    let (mut fresh, _tx, inbox_f) = d.open(Some(a.session));
    let last = a.transcript.last_offset();
    until(&mut fresh, &inbox_f, |f| f.transcript.last_offset() == last);
    assert_eq!(screen(&mut fresh, 80, 20), screen(&mut a, 80, 20));
}

#[test]
fn tras_el_turno_se_recorre_la_tarjeta_y_el_historial_sale_de_la_sesion() {
    let d = Daemon::start();
    let (mut a, mut tx, inbox) = d.open(None);
    type_and_send(&mut a, &mut tx, USA_LA_TOOL);
    until(&mut a, &inbox, |a| {
        a.transcript.pending_approval().is_some()
    });
    press(&mut a, &mut tx, KeyCode::Char('y'));
    until_turns(&mut a, &inbox, 1);

    a.on_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(
        a.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        None
    );
    let s = text_of(&screen(&mut a, 80, 20));
    assert!(
        s.contains(&format!("◂ {} pliega", crate::tui::keys::ENTER)),
        "{s}"
    );
    assert!(s.contains(r#"· {"path":"src/a.rs"}"#), "{s}");

    // Otra TUI sobre la misma sesión tiene el mismo historial.
    let (mut b, _tx, inbox_b) = d.open(Some(a.session));
    until_turns(&mut b, &inbox_b, 1);
    b.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    let s = text_of(&screen(&mut b, 80, 40));
    assert!(s.contains(&format!("│{USA_LA_TOOL}")), "{s}");
}

/// Presupuesto de M2 (#21): abrir una sesión de 10k eventos, como
/// `merlin --session <id>` (conectar, pedir el replay, aplicarlo todo y
/// dibujar el primer cuadro), cuesta menos de 200 ms. En release:
/// `cargo test --release -p merlin presupuesto_ -- --ignored --nocapture`
#[test]
#[ignore = "presupuesto: medir en release"]
#[allow(clippy::print_stderr)]
fn presupuesto_abrir_una_sesion_de_10k_eventos() {
    const N: usize = 10_000;
    const MAX_MS: f64 = 200.0;
    let (d, session) = Daemon::seeded(N);
    let mut worst = 0f64;
    for _ in 0..5 {
        let t = Instant::now();
        let mut c = d.client();
        assert!(
            !existing(&mut c, session).expect("existe"),
            "sin agente vivo"
        );
        let a = attach(c, session, Offset(0)).expect("attach");
        let mut rx = a.rx;
        let mut app = App::new(session);
        app.on_attached(a.live);
        while app.transcript.last_offset() < N as u64 {
            let m = rx.recv().expect("recv");
            assert!(app.on_server(m).is_none());
        }
        let s = text_of(&screen(&mut app, 200, 60));
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        assert!(s.contains("✓ Listo en"), "{s}");
        // 6 eventos por turno, 5 bloques: se aplicó todo, no solo el final.
        assert!(app.transcript.blocks().len() >= N * 5 / 6 - 5);
        assert_eq!(app.transcript.totals.turns as usize, N / 6);
        worst = worst.max(ms);
    }
    eprintln!(
        "abrir una sesión de {N} eventos: peor de 5, {worst:.1} ms (presupuesto {MAX_MS} ms)"
    );
    assert!(worst < MAX_MS, "{worst:.1} ms");
}

#[test]
fn el_selector_muestra_las_sesiones_por_proyecto_y_cambia_de_una_a_otra() {
    let d = Daemon::start();
    let open_in = |project: &str| {
        let msg = ClientMsg::NewSession {
            workspace: d.home.path().display().to_string(),
            model: None,
            project: Some(project.into()),
            task: None,
            issue: None,
            refine: None,
        };
        match d.client().request(&msg).expect("new") {
            ServerMsg::SessionCreated { session } => session,
            other => panic!("{other:?}"),
        }
    };
    let a = open_in("api");
    let b = open_in("pagos");
    let (mut app, mut tx, inbox) = d.open(Some(a));
    // B pide permiso desde otra TUI.
    let (mut other, mut tx_b, inbox_b) = d.open(Some(b));
    type_and_send(&mut other, &mut tx_b, USA_LA_TOOL);
    until(&mut other, &inbox_b, |o| {
        o.transcript.pending_approval().is_some()
    });

    let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
    assert_eq!(
        app.on_key(ctrl_s),
        Some(Action::Send(ClientMsg::ListProjects))
    );
    tx.send(&ClientMsg::ListProjects).expect("send");
    // La lista llega sola (WatchSessions) con B esperando aprobación.
    let mut s = String::new();
    for _ in 0..50 {
        s = text_of(&screen(&mut app, 120, 20));
        if s.contains("◆ pagos · usa la tool") {
            break;
        }
        if let Ok(m) = inbox.recv_timeout(Duration::from_millis(200)) {
            app.on_server(m);
        }
    }
    assert!(s.contains("api"), "{s}");
    assert!(s.contains("pagos"), "{s}");
    assert!(s.contains("◆ pagos · usa la tool — pide permiso"), "{s}");
    assert!(s.contains(" te espera  pide permiso"), "{s}");
    assert!(s.contains("› sesión"), "la actual, marcada: {s}");
    // La cabecera avisa que otra sesión te espera.
    assert!(s.contains("4 Sesiones  1 te espera"), "{s}");

    // ↓ va a B y Enter cambia.
    app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    let Some(Action::Switch(to)) = app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
    else {
        panic!("Enter debía cambiar de sesión");
    };
    assert_eq!(to, b);
    app.switch_to(to);
    tx.send(&ClientMsg::Unsubscribe { session: a })
        .expect("unsub");
    tx.send(&ClientMsg::Subscribe {
        session: b,
        from: Offset(0),
    })
    .expect("sub");
    until(&mut app, &inbox, |a| {
        a.transcript.pending_approval().is_some()
    });
    let s = text_of(&screen(&mut app, 120, 20));
    assert!(s.contains("Tú  usa la tool"), "{s}");
    assert!(s.contains("Merlin te pide permiso"), "{s}");
    // Desde aquí se puede aprobar la de B.
    press(&mut app, &mut tx, KeyCode::Char('y'));
    until_turns(&mut app, &inbox, 1);
}

#[test]
fn la_pausa_llega_a_la_tui_y_t_termina_el_turno() {
    let d = Daemon::start();
    let (mut a, mut tx, inbox) = d.open(None);
    type_and_send(&mut a, &mut tx, LLENA);
    until(&mut a, &inbox, |a| a.transcript.pending_pause().is_some());
    let s = text_of(&screen(&mut a, 120, 30));
    // La ventana del modelo falso es 100k: no hay a dónde ampliar.
    assert!(s.contains("⏸ Pausa: decide cómo seguir"), "{s}");
    assert!(s.contains("ya es la ventana del modelo"), "{s}");
    // El desglose llega del núcleo y se ve con su leyenda.
    assert!(s.contains("■ instrucciones"), "{s}");
    press(&mut a, &mut tx, KeyCode::Char('t'));
    until_turns(&mut a, &inbox, 1);
    let s = text_of(&screen(&mut a, 120, 20));
    assert!(
        s.contains("└ terminado: para seguir, abre una sesión nueva"),
        "{s}"
    );
    assert!(s.contains("✓ Listo en"), "{s}");
}
