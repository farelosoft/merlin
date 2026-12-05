#![allow(clippy::expect_used, clippy::panic)]

//! De punta a punta contra un daemon real en proceso, con un modelo
//! guionizado: lo que escribe el usuario llega al agente, el turno se ve y
//! otra TUI que abre la misma sesión ve exactamente lo mismo.

use super::app::tests::{screen, text_of};
use super::app::{Action, App};
use super::{create, existing};
use merlin_client::{ClientRx, ClientTx, connect};
use merlin_domain::{PermissionPolicy, SessionId};
use merlin_ports::fakes::ScriptedModel;
use merlin_ports::{Content, ModelResponse, Offset, StopReason};
use merlin_protocol::wire::{ClientMsg, SOCKET_FILE, ServerMsg};
use merlin_sandbox::NativeSandbox;
use merlin_store::SqliteStore;
use merlin_tools::BuiltinTool;
use merlind::{Backend, Limits, Parts};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::oneshot;

/// Cada sesión piensa y responde "listo" a cada mensaje.
struct Guion;

impl Backend for Guion {
    type Model = ScriptedModel;
    type Tool = BuiltinTool<NativeSandbox, SqliteStore>;

    fn default_model(&self) -> String {
        "guion".into()
    }

    fn build(
        &self,
        _: &Path,
        _: &Arc<SqliteStore>,
    ) -> Result<Parts<Self::Model, Self::Tool>, String> {
        let resp = || {
            Ok(ModelResponse {
                content: vec![
                    Content::Thinking {
                        text: "miro el repo".into(),
                        signature: None,
                    },
                    Content::Text {
                        text: "listo".into(),
                        signature: None,
                    },
                ],
                stop: StopReason::EndTurn,
                usage: Default::default(),
            })
        };
        Ok(Parts {
            model: ScriptedModel::new((0..4).map(|_| resp())),
            tools: Vec::new(),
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
                Guion,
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

/// Aplica lo que llega hasta que haya `turns` turnos terminados.
fn until_turns(app: &mut App, inbox: &mpsc::Receiver<ServerMsg>, turns: usize) {
    let done = |app: &App| {
        app.transcript
            .blocks()
            .iter()
            .filter(|b| matches!(b, super::transcript::Block::TurnEnd { .. }))
            .count()
    };
    while done(app) < turns {
        let m = inbox
            .recv_timeout(Duration::from_secs(10))
            .expect("el turno no terminó a tiempo");
        assert!(app.on_server(m).is_none());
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
