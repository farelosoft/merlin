//! Adaptador de `ModelPort` sobre el binario `claude -p` instalado
//! (ADR-0020, enmienda 5): solo para probar merlin en local, apagado por
//! defecto (feature `claude-cli`).
//!
//! `claude -p` es un agente, no un modelo. Aquí corre sin tools, sin MCP y
//! sin la configuración del usuario, y responde con un JSON de esquema fijo:
//! `text` y las `actions` que quiere hacer. merlin las ejecuta con sus
//! permisos y su sandbox, como las de cualquier proveedor.
//!
//! - **Historial:** cada entrada viaja como un objeto JSON en su propio
//!   bloque; el contenido de un archivo no puede hacerse pasar por otra.
//! - **Cuota:** `rate_limit_event` rechazado → `QuotaExhausted` con la hora
//!   en que vuelve.
//! - **Cancelación:** soltar el futuro mata el proceso.

mod process;
mod request;
mod stream;

pub use process::ClaudeCli;

/// Id del proveedor: `claude-cli/sonnet`.
pub const PROVIDER: &str = "claude-cli";

/// Los alias que resuelve el binario, el sugerido primero.
pub const MODELS: &[&str] = &["sonnet", "haiku", "opus"];
