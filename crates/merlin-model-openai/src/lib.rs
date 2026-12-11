//! Adaptador Chat Completions (`POST {base}/chat/completions`, SSE) para
//! `ModelPort`, con **dialectos**: lo que cada proveedor hace distinto del
//! estándar es una fila de datos, no otro adaptador (ADR-0020).
//!
//! - **Tool calls:** se acumulan por `index` aunque los argumentos lleguen
//!   partidos o intercalados; `ToolUseStarted` sale al conocer `id` y `name`.
//! - **Nombres de tools:** la API exige `^[a-zA-Z0-9_-]{1,64}$`; `fs.read`
//!   viaja como `fs_read` y vuelve a su nombre al leer la respuesta.
//! - **Errores:** un chunk con `error` o `finish_reason: "error"` es un
//!   `PortError`, nunca una respuesta (OpenRouter los manda con HTTP 200).
//! - **Límites:** 429 → `RateLimited` con la espera de las cabeceras;
//!   cuota agotada → `QuotaExhausted`, que no se reintenta en el mismo
//!   proveedor. Si un 200 dice que no quedan peticiones en el minuto
//!   (Cerebras), la siguiente no se manda: `RateLimited` con la espera.
//! - **Secretos:** la key va en `Authorization: Bearer`, nunca en la URL, y
//!   no aparece en `Debug` ni en mensajes de error.
//! - **Cancelación:** soltar el futuro corta la conexión.

mod dialect;
mod error;
mod key;
mod out;
mod pace;
mod request;
mod stream;
mod transport;
mod wire;

pub use dialect::{
    CEREBRAS, DIALECTS, Dialect, GENERIC, GROQ, MIN_CTX, OPENROUTER, is_chat, split_model,
};
pub use key::ApiKey;
pub use transport::OpenAiModel;

/// El cuerpo JSON exacto que el adaptador manda a `/chat/completions`. Para
/// el grabador de fixtures (`--example record`), que necesita el SSE crudo.
#[doc(hidden)]
pub fn request_body(
    dialect: &Dialect,
    req: &merlin_ports::ModelRequest,
) -> Result<Vec<u8>, merlin_ports::PortError> {
    request::encode(req, dialect.strip(&req.model), dialect)
}
