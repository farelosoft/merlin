//! Artifacts: salidas grandes que no caben en el contexto del modelo.
//!
//! Una tool guarda la salida completa y al modelo le llega solo el principio
//! con el handle; después puede pedir el resto por tramos.

use crate::{ArtifactId, PortError};
use serde::{Deserialize, Serialize};
use std::future::Future;

/// Un tramo de un artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactChunk {
    pub bytes: Vec<u8>,
    /// Tamaño completo del artifact, para saber cuánto falta.
    pub total_bytes: u64,
}

pub trait ArtifactStore: Send + Sync {
    /// Guarda `bytes` y devuelve su handle. `kind` dice de dónde salió
    /// (p. ej. `shell.stdout`); el store no lo interpreta. Recibe el buffer
    /// propio para que una salida grande no se copie en el camino.
    fn put(
        &self,
        kind: &str,
        bytes: Vec<u8>,
    ) -> impl Future<Output = Result<ArtifactId, PortError>> + Send;

    /// Hasta `len` bytes desde `offset`. Más allá del final → tramo vacío.
    /// Handle desconocido → `PortError::NotFound`.
    fn get(
        &self,
        id: &ArtifactId,
        offset: u64,
        len: usize,
    ) -> impl Future<Output = Result<ArtifactChunk, PortError>> + Send;
}
