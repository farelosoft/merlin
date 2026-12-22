//! Núcleo de `merlind` (ADR-0003): sesiones vivas, fan-out de eventos y
//! conexiones. El binario (`main.rs`) solo arma el lock, el socket y el
//! [`Backend`] real; los tests montan el mismo servidor con un modelo falso.
//!
//! ## Fan-out
//!
//! Cada sesión tiene un canal `broadcast` acotado ([`hub::Hub`]). El agente
//! publica sin esperar a nadie: un cliente lento solo se atrasa a sí mismo y
//! recibe `Lagged { last }`. Suscribirse es (1) engancharse al canal, (2)
//! reproducir desde el store y (3) seguir en vivo descartando por offset lo
//! que ya llegó en el replay: sin huecos ni duplicados.

mod backend;
mod brief;
mod ci;
mod conn;
mod hub;
mod monitor;
mod project;
mod review;
mod session;
mod slots;
mod task;

pub use backend::{Backend, DEFAULT_MODEL, IssueSource, NativeBackend, Parts, Review};
pub use merlin_models::{AnyModel, PROVIDERS, bare, provider_of};

/// Nombre anterior de [`NativeBackend`] (solo hablaba con Gemini).
pub type GeminiBackend = NativeBackend;

use merlin_domain::Settings;
use merlin_ports::ConfigStore;
use merlin_store::SqliteStore;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

/// Límites del daemon. Los tests los achican para forzar atrasos.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Mensajes en vivo que una suscripción puede tener sin leer antes de
    /// recibir `Lagged`.
    pub live_queue: usize,
    /// Mensajes pendientes de escribir por conexión.
    pub out_queue: usize,
    /// Unidad de espera entre consultas del CI (15 s): se espera 1, 2 y 4
    /// unidades, y se deja a las 180 (45 min).
    pub ci_poll: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            live_queue: 1024,
            out_queue: 256,
            ci_poll: Duration::from_secs(15),
        }
    }
}

/// Estado compartido por todas las conexiones.
#[derive(Debug)]
pub(crate) struct State<B> {
    pub store: Arc<SqliteStore>,
    pub backend: B,
    pub hub: hub::Hub,
    pub sessions: session::Sessions,
    pub limits: Limits,
    /// Lugares para agentes trabajando (`max-agents`).
    pub slots: slots::Slots,
    /// Cambia (cuenta) cada vez que cambia el estado de alguna sesión; lo
    /// miran las conexiones con `WatchSessions`.
    pub changes: tokio::sync::watch::Sender<u64>,
    /// Huellas (`workspace\0diff_hash`) ya revisadas o sugeridas: Melba no
    /// se lanza ni se sugiere sola dos veces por el mismo cambio.
    pub reviewed: std::sync::Mutex<std::collections::HashSet<String>>,
    /// Precios, gasto del día y umbrales de aviso (ADR-0019).
    pub monitor: monitor::Shared,
}

impl<B> State<B> {
    /// Avisa a quien mire la lista de sesiones que algo cambió.
    pub fn touch(&self) {
        touch(&self.changes);
    }
}

pub(crate) fn touch(changes: &tokio::sync::watch::Sender<u64>) {
    changes.send_modify(|n| *n = n.wrapping_add(1));
}

/// Atiende el socket hasta que `shutdown` se resuelve.
pub async fn serve<B: Backend>(
    listener: std::os::unix::net::UnixListener,
    store: SqliteStore,
    backend: B,
    limits: Limits,
    shutdown: impl Future<Output = ()>,
) -> std::io::Result<()> {
    let listener = tokio::net::UnixListener::from_std(listener)?;
    // La configuración guardada; si no se puede leer, la de por defecto.
    let settings = match store.config().await {
        Ok(pairs) => Settings::from_pairs(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str()))),
        Err(e) => {
            log(&format!("leyendo la configuración: {e}"));
            Settings::default()
        }
    };
    let state = Arc::new(State {
        slots: slots::Slots::new(settings.max_agents as usize),
        changes: tokio::sync::watch::Sender::new(0),
        store: Arc::new(store),
        backend,
        hub: hub::Hub::new(limits.live_queue),
        sessions: session::Sessions::default(),
        reviewed: std::sync::Mutex::default(),
        monitor: monitor::Shared::default(),
        limits,
    });
    monitor::refresh(&state.store, &state.monitor).await;
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            res = listener.accept() => match res {
                Ok((stream, _)) => {
                    tokio::spawn(conn::connection(stream, Arc::clone(&state)));
                }
                // Error de una conexión (p. ej. sin descriptores): se sigue
                // atendiendo; no tumba el daemon.
                Err(e) => {
                    log(&format!("accept: {e}"));
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            },
            () = &mut shutdown => return Ok(()),
        }
    }
}

pub(crate) fn log(msg: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "merlind: {msg}");
}
