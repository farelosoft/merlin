#![allow(clippy::expect_used, clippy::panic)] // tests de integración

//! HU #47: varios clientes ven el mismo turno en vivo sin frenarse.
//!
//! El daemon corre en este mismo proceso (en su hilo, con su runtime) con un
//! modelo falso: emite deltas y espera una compuerta antes de responder, así
//! el test decide cuándo hay un turno "en curso".

use merlin_client::{Client, connect};
use merlin_domain::{SessionId, Usage};
use merlin_ports::{
    Capabilities, Content, ModelEvent, ModelPort, ModelRequest, ModelResponse, ModelSink, Offset,
    PortError, StopReason,
};
use merlin_protocol::wire::{ClientMsg, SOCKET_FILE, ServerMsg};
use merlin_sandbox::NativeSandbox;
use merlin_store::SqliteStore;
use merlin_tools::BuiltinTool;
use merlind::{Backend, Limits, Parts};
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, oneshot};

/// Modelo falso: `deltas` trozos de texto y luego espera un permiso de la
/// compuerta para cerrar el paso con "listo".
struct Gated {
    deltas: usize,
    gate: Arc<Semaphore>,
}

impl ModelPort for Gated {
    fn provider(&self) -> &str {
        "gated"
    }

    fn capabilities(&self, _: &str) -> Capabilities {
        Capabilities {
            prompt_cache: false,
            parallel_tools: false,
            thinking: false,
            structured_output: false,
            ctx_window: 1_000_000,
            max_output: 8_192,
        }
    }

    async fn complete<S: ModelSink>(
        &self,
        _: &ModelRequest,
        sink: &mut S,
    ) -> Result<ModelResponse, PortError> {
        let chunk = "x".repeat(200);
        for _ in 0..self.deltas {
            sink.on_event(ModelEvent::TextDelta(&chunk));
            // Como la red: los deltas llegan repartidos en el tiempo.
            tokio::task::yield_now().await;
        }
        self.gate
            .acquire()
            .await
            .map_err(|_| PortError::Other("compuerta cerrada".into()))?
            .forget();
        Ok(ModelResponse {
            content: vec![Content::Text {
                text: "listo".into(),
                signature: None,
            }],
            stop: StopReason::EndTurn,
            usage: Usage::default(),
        })
    }
}

struct GatedBackend {
    deltas: usize,
    gate: Arc<Semaphore>,
}

impl Backend for GatedBackend {
    type Model = Gated;
    type Tool = BuiltinTool<NativeSandbox, SqliteStore>;

    fn default_model(&self) -> String {
        "falso".into()
    }

    fn build(
        &self,
        _: &Path,
        _: &Arc<SqliteStore>,
    ) -> Result<Parts<Self::Model, Self::Tool>, String> {
        Ok(Parts {
            model: Gated {
                deltas: self.deltas,
                gate: Arc::clone(&self.gate),
            },
            tools: Vec::new(),
            policy: Default::default(),
        })
    }
}

/// Daemon en proceso; al soltarlo se apaga.
struct Daemon {
    home: tempfile::TempDir,
    gate: Arc<Semaphore>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Daemon {
    fn start(deltas: usize, limits: Limits) -> Self {
        let home = tempfile::tempdir().expect("tempdir");
        let listener =
            std::os::unix::net::UnixListener::bind(home.path().join(SOCKET_FILE)).expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let store = SqliteStore::open(&home.path().join("merlin.db")).expect("store");
        let gate = Arc::new(Semaphore::new(0));
        let backend = GatedBackend {
            deltas,
            gate: Arc::clone(&gate),
        };
        let (stop, stopped) = oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            rt.block_on(merlind::serve(listener, store, backend, limits, async {
                let _ = stopped.await;
            }))
            .expect("serve");
        });
        Self {
            home,
            gate,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    fn client(&self) -> Client {
        connect(self.home.path(), "test")
            .expect("connect")
            .expect("daemon vivo")
    }

    fn new_session(&self, c: &mut Client, project: Option<&str>, task: Option<&str>) -> SessionId {
        let msg = ClientMsg::NewSession {
            workspace: self.home.path().display().to_string(),
            model: None,
            project: project.map(Into::into),
            task: task.map(Into::into),
        };
        match c.request(&msg).expect("new session") {
            ServerMsg::SessionCreated { session } => session,
            other => panic!("esperaba SessionCreated: {other:?}"),
        }
    }

    /// Deja terminar `n` pasos del modelo.
    fn open_gate(&self, n: usize) {
        self.gate.add_permits(n);
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.gate.close();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Lo que vio un cliente de una sesión.
#[derive(Debug, Default)]
struct Seen {
    events: Vec<(u64, String)>,
    deltas: usize,
    lagged: Option<Offset>,
}

impl Seen {
    fn finished(&self) -> bool {
        self.events.last().is_some_and(|(_, k)| k == "TurnFinished")
    }
}

/// Lee hasta `TurnFinished` o `Lagged`.
fn read_turn(c: &mut Client, seen: &mut Seen) {
    loop {
        match c.recv().expect("recv") {
            ServerMsg::Event(f) => {
                seen.events.push((f.offset.0, f.kind.clone()));
                if seen.finished() {
                    return;
                }
            }
            ServerMsg::Delta { .. } => seen.deltas += 1,
            ServerMsg::Lagged { last, .. } => {
                seen.lagged = Some(last);
                return;
            }
            other => panic!("mensaje inesperado: {other:?}"),
        }
    }
}

fn subscribe(c: &mut Client, session: SessionId, from: u64) {
    c.send(&ClientMsg::Subscribe {
        session,
        from: Offset(from),
    })
    .expect("subscribe");
}

fn assert_contiguous(events: &[(u64, String)]) {
    let offsets: Vec<u64> = events.iter().map(|(o, _)| *o).collect();
    let expected: Vec<u64> = (1..=events.len() as u64).collect();
    assert_eq!(offsets, expected, "huecos o duplicados");
}

#[test]
fn dos_clientes_ven_los_mismos_eventos_en_el_mismo_orden() {
    let d = Daemon::start(20, Limits::default());
    let mut a = d.client();
    let session = d.new_session(&mut a, None, None);
    subscribe(&mut a, session, 0);
    a.send(&ClientMsg::SendMessage {
        session,
        text: "hola".into(),
    })
    .expect("send");

    // Turno en curso: A ya ve deltas y el modelo espera la compuerta.
    let mut seen_a = Seen::default();
    while seen_a.deltas == 0 {
        match a.recv().expect("recv") {
            ServerMsg::Event(f) => seen_a.events.push((f.offset.0, f.kind)),
            ServerMsg::Delta { .. } => seen_a.deltas += 1,
            other => panic!("{other:?}"),
        }
    }

    // B llega a mitad del turno, desde el principio de la sesión.
    let mut b = d.client();
    subscribe(&mut b, session, 0);
    d.open_gate(1);

    let mut seen_b = Seen::default();
    read_turn(&mut a, &mut seen_a);
    read_turn(&mut b, &mut seen_b);
    assert!(seen_a.finished() && seen_b.finished());
    assert_eq!(seen_a.events, seen_b.events);
    assert_contiguous(&seen_a.events);
    let kinds: Vec<&str> = seen_a.events.iter().map(|(_, k)| k.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "SessionStarted",
            "TurnStarted",
            "ModelResponded",
            "TurnFinished"
        ]
    );
    assert_eq!(seen_a.deltas, 20, "A ve todos los deltas en vivo");
    assert!(seen_b.deltas <= 20, "B no recibe deltas repetidos");
}

#[test]
fn un_cliente_que_no_lee_recibe_lagged_y_no_frena_a_nadie() {
    // Deltas de sobra para desbordar el socket y las colas del lento.
    let limits = Limits {
        live_queue: 256,
        out_queue: 8,
    };
    let d = Daemon::start(6_000, limits);
    let mut rapido = d.client();
    let session = d.new_session(&mut rapido, None, None);
    let mut lento = d.client();
    subscribe(&mut lento, session, 0);
    subscribe(&mut rapido, session, 0);
    d.open_gate(1);
    rapido
        .send(&ClientMsg::SendMessage {
            session,
            text: "hola".into(),
        })
        .expect("send");

    // El turno termina y el rápido lo ve completo, sin que el lento lea nada.
    let t = Instant::now();
    let mut seen = Seen::default();
    read_turn(&mut rapido, &mut seen);
    assert!(seen.finished(), "el rápido no debe atrasarse: {seen:?}");
    assert_eq!(seen.lagged, None);
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());

    // El lento descubre que se atrasó…
    let mut slow = Seen::default();
    read_turn(&mut lento, &mut slow);
    let last = slow.lagged.expect("el lento debía recibir Lagged");
    assert_eq!(slow.events.last().map_or(0, |(o, _)| *o), last.0);

    // …y se pone al día desde el store, sin huecos ni duplicados.
    subscribe(&mut lento, session, last.0 + 1);
    read_turn(&mut lento, &mut slow);
    assert!(slow.finished(), "{slow:?}");
    assert_contiguous(&slow.events);
    assert_eq!(slow.events, seen.events);
}

#[test]
fn una_sesion_terminada_se_reproduce_entera_desde_cualquier_offset() {
    let d = Daemon::start(3, Limits::default());
    let mut a = d.client();
    let session = d.new_session(&mut a, None, None);
    subscribe(&mut a, session, 0);
    d.open_gate(1);
    a.send(&ClientMsg::SendMessage {
        session,
        text: "hola".into(),
    })
    .expect("send");
    let mut all = Seen::default();
    read_turn(&mut a, &mut all);

    let mut b = d.client();
    subscribe(&mut b, session, 3);
    let mut tail = Seen::default();
    read_turn(&mut b, &mut tail);
    assert_eq!(tail.events, all.events[2..]);
    assert_eq!(
        tail.deltas, 0,
        "los deltas no se guardan: no hay replay de deltas"
    );
}

#[test]
fn list_sessions_devuelve_proyecto_y_tarea() {
    let d = Daemon::start(1, Limits::default());
    let mut c = d.client();
    let con = d.new_session(&mut c, Some("pagos"), Some("HU-12"));
    let suelta = d.new_session(&mut c, None, None);
    let ServerMsg::Sessions { sessions } = c.request(&ClientMsg::ListSessions).expect("list")
    else {
        panic!("esperaba Sessions");
    };
    let find = |s| {
        sessions
            .iter()
            .find(|i| i.session == s)
            .expect("sesión listada")
    };
    assert_eq!(find(con).project.as_deref(), Some("pagos"));
    assert_eq!(find(con).task.as_deref(), Some("HU-12"));
    assert_eq!(find(con).last_offset, Offset(1));
    assert_eq!(find(suelta).project, None);
    assert_eq!(find(suelta).task, None);
}

#[test]
fn mensaje_a_una_sesion_sin_agente_es_error() {
    let d = Daemon::start(1, Limits::default());
    let mut c = d.client();
    let reply = c
        .request(&ClientMsg::SendMessage {
            session: SessionId::from_u128(42),
            text: "hola".into(),
        })
        .expect("request");
    assert!(matches!(reply, ServerMsg::Error { .. }), "{reply:?}");
}

/// `cargo test --release -p merlind --test fan_out bench_ -- --ignored --nocapture`
#[test]
#[ignore = "medición, no prueba"]
#[allow(clippy::print_stderr)]
fn bench_costo_por_suscriptor() {
    const DELTAS: usize = 5_000;
    for extra in [0usize, 1, 4, 16] {
        let d = Daemon::start(DELTAS, Limits::default());
        let mut a = d.client();
        let session = d.new_session(&mut a, None, None);
        let lectores: Vec<_> = (0..extra)
            .map(|_| {
                let mut c = d.client();
                subscribe(&mut c, session, 0);
                std::thread::spawn(move || {
                    let mut s = Seen::default();
                    read_turn(&mut c, &mut s);
                    s.finished()
                })
            })
            .collect();
        subscribe(&mut a, session, 0);
        d.open_gate(1);
        // Que todas las suscripciones terminen su replay antes de medir.
        std::thread::sleep(Duration::from_millis(50));
        let t = Instant::now();
        a.send(&ClientMsg::SendMessage {
            session,
            text: "hola".into(),
        })
        .expect("send");
        let mut s = Seen::default();
        read_turn(&mut a, &mut s);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        for l in lectores {
            assert!(l.join().expect("lector"));
        }
        assert!(s.finished());
        eprintln!(
            "{DELTAS} deltas, {} clientes: {ms:.1} ms ({:.2} µs por delta)",
            extra + 1,
            ms * 1000.0 / DELTAS as f64
        );
    }
}
