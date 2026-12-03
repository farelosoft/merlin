//! Event store: fuente de verdad del daemon y base del replay de los frontends.
//!
//! El store guarda bytes opacos: qué es un evento lo define `merlin-protocol`, y
//! así el store no depende del formato ni de su versión.

use crate::{PortError, UnixMillis};
use merlin_domain::SessionId;
use serde::{Deserialize, Serialize};
use std::future::Future;

/// Posición de un evento en su sesión: empieza en 1 y crece sin huecos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Offset(pub u64);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredEvent {
    pub offset: Offset,
    pub ts: UnixMillis,
    /// Nombre del evento (`TurnStarted`…), para filtrar sin deserializar.
    pub kind: String,
    pub payload: Vec<u8>,
}

pub trait EventStore: Send + Sync {
    /// Añade eventos en orden, de forma atómica (todos o ninguno).
    /// Devuelve el offset del último; con `events` vacío, el último existente.
    fn append(
        &self,
        session: SessionId,
        ts: UnixMillis,
        events: &[(&str, &[u8])],
    ) -> impl Future<Output = Result<Offset, PortError>> + Send;

    /// Eventos con offset `>= from`, como mucho `limit`, en orden.
    /// Sesión desconocida → vacío (no es error: un frontend puede llegar antes).
    fn read(
        &self,
        session: SessionId,
        from: Offset,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<StoredEvent>, PortError>> + Send;

    /// Último offset de la sesión; `Offset(0)` si no tiene eventos.
    fn last_offset(
        &self,
        session: SessionId,
    ) -> impl Future<Output = Result<Offset, PortError>> + Send;

    /// Sesiones con al menos un evento, de la más reciente a la más antigua.
    fn sessions(&self) -> impl Future<Output = Result<Vec<SessionId>, PortError>> + Send;
}
