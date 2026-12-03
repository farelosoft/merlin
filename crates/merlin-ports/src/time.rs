use merlin_domain::SessionId;
use serde::{Deserialize, Serialize};

/// Milisegundos desde la época Unix (UTC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UnixMillis(pub u64);

/// Reloj de pared. El dominio nunca lo lee directamente.
pub trait Clock: Send + Sync {
    fn now(&self) -> UnixMillis;
}

/// Generador de ids. En producción, ULID con el reloj real; en tests, secuencial.
pub trait IdGen: Send + Sync {
    fn session_id(&self) -> SessionId;
}
