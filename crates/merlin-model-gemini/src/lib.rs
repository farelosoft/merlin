//! Adaptador nativo de Gemini para `ModelPort`, sobre
//! `models/{model}:streamGenerateContent?alt=sse` con historial manejado por
//! el cliente (no la Interactions API: el harness es dueño del estado).
//!
//! - **Firmas de pensamiento:** obligatorias en Gemini 3 y 4 al usar tools.
//!   Cada firma se guarda en el mismo bloque de `Content` donde llegó y se
//!   reenvía ahí. Una parte firmada nunca se fusiona con otras.
//! - **Thinking:** Gemini 4 no se puede apagar; `thinking_tokens` se traduce
//!   a `thinkingLevel` (low / medium / high). Se piden resúmenes
//!   (`includeThoughts`) que llegan como `Content::Thinking`.
//! - **Caché:** implícita en Gemini 2.5+; se informa como `cache_read`.
//! - **Secretos:** la API key va en la cabecera `x-goog-api-key`, nunca en la
//!   URL, y no aparece en `Debug` ni en mensajes de error.
//! - **Cancelación:** soltar el futuro corta la conexión.

/// Id del proveedor: `provider()` y el sello de sus firmas (#148).
pub(crate) const PROVIDER: &str = "gemini";

mod error;
mod out;
mod request;
mod stream;
mod transport;
mod wire;

pub use transport::{ApiKey, GeminiModel, KEYCHAIN_SERVICE};
