//! Estructura del código con tree-sitter (ADR-0017): el esqueleto de un
//! archivo (`outline`), sus definiciones por nombre (`find`) y los errores de
//! sintaxis (`syntax_errors`).
//!
//! No conoce el sandbox, el store ni el modelo: recibe texto o rutas ya
//! resueltas y devuelve tipos simples. `merlin-tools` lo expone como
//! `code.outline` y `code.symbol`.
//!
//! Cada lenguaje es una feature de Cargo (`lang-rust`, `lang-ts`,
//! `lang-python`, `lang-go`). Agregar uno es agregar su gramática y su tabla
//! de nodos en `lang.rs`, sin tocar el resto.

mod cache;
mod lang;
mod outline;
mod syntax;

pub use cache::{MAX_FILE_BYTES, OutlineCache, read_text};
pub use lang::Lang;
pub use outline::{Item, ItemKind, Outline, outline, render};
pub use syntax::{SyntaxError, new_errors, syntax_errors};

/// Lo que puede salir mal al analizar un archivo.
#[derive(Debug, thiserror::Error)]
pub enum CodeError {
    #[error("no hay gramática para {0}; usa fs.read")]
    Unsupported(String),
    #[error("{0} parece binario o no es UTF-8; usa fs.read")]
    NotText(String),
    #[error("{0}: {1}")]
    Io(String, std::io::Error),
    #[error("tree-sitter no pudo analizar {0}")]
    Parse(String),
}
