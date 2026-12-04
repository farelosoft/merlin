//! Reloj e ids reales.

use futures_channel::oneshot;
use merlin_domain::SessionId;
use merlin_ports::{Clock, IdGen, UnixMillis};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> UnixMillis {
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        UnixMillis(u64::try_from(ms).unwrap_or(u64::MAX))
    }

    /// Duerme en un hilo aparte: el futuro no bloquea a su ejecutor.
    async fn sleep(&self, ms: u64) {
        let (tx, rx) = oneshot::channel::<()>();
        let spawned = std::thread::Builder::new()
            .name("merlin-sleep".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(ms));
                let _ = tx.send(());
            });
        if spawned.is_ok() {
            let _ = rx.await;
        }
    }
}

/// Ids de sesión ULID: ordenables por tiempo.
#[derive(Debug, Default, Clone, Copy)]
pub struct UlidGen;

impl IdGen for UlidGen {
    fn session_id(&self) -> SessionId {
        SessionId::from_ulid(ulid::Ulid::new())
    }
}
