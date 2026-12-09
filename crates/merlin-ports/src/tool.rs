//! Puerto de tools (`fs.read`, `fs.edit`, `grep`, `shell`…).

use crate::{PortError, ToolSpec};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::path::Path;

/// Puntero a una salida grande guardada en `artifacts`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ArtifactId(pub String);

/// Resultado de una tool. Si la salida es grande, al modelo solo le llega `head`
/// y el resto queda en un artifact que puede pedir por handle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOutput {
    pub head: String,
    pub artifact: Option<ArtifactId>,
    /// Bytes totales de la salida original.
    pub total_bytes: u64,
    pub is_error: bool,
}

/// Lo que una tool recibe del harness para ejecutarse.
#[derive(Debug, Clone, Copy)]
pub struct ToolContext<'a> {
    /// Raíz del workspace; toda ruta relativa se resuelve aquí.
    pub workspace: &'a Path,
    /// Bytes máximos de `head` antes de pasar el resto a un artifact.
    pub head_bytes: usize,
    pub timeout_ms: u64,
}

pub trait ToolPort: Send + Sync {
    /// Nombre, descripción, esquema y clase de permiso.
    fn spec(&self) -> &ToolSpec;

    /// Rutas relativas que tocaría esta llamada, para evaluar la política
    /// **antes** de ejecutar. Argumentos inválidos → `PortError::Invalid`.
    fn paths(&self, args_json: &str) -> Result<Vec<String>, PortError>;

    fn run(
        &self,
        ctx: ToolContext<'_>,
        args_json: &str,
    ) -> impl Future<Output = Result<ToolOutput, PortError>> + Send;

    /// La persona ya aceptó esta llamada en la sesión (ADR-0021 §5: los
    /// `pr.open` después del primero). La política decide igual.
    fn granted(&self, _args_json: &str) -> bool {
        false
    }
}
