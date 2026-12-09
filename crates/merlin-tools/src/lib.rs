//! Tools nativas de merlin, implementadas sobre los puertos `Sandbox` y
//! `ArtifactStore`.
//!
//! | Tool | Clase | Qué hace |
//! |---|---|---|
//! | `fs.read` | read | Lee un archivo con números de línea, por tramos |
//! | `fs.write` | write | Crea o reemplaza un archivo |
//! | `fs.edit` | write | Reemplaza un fragmento exacto (único salvo `replace_all`) |
//! | `grep` | read | Busca una regex respetando `.gitignore` |
//! | `glob` | read | Lista archivos por patrón respetando `.gitignore` |
//! | `shell` | write | `/bin/sh -c` en el sandbox, sin red |
//! | `shell.net` | destructive | Igual, con red completa: siempre pide aprobación |
//! | `artifact.read` | read | Lee por tramos una salida grande guardada |
//! | `code.outline` | read | Esqueleto de un archivo de código (tree-sitter, `merlin-code`) |
//!
//! Toda ruta pasa por `Sandbox::resolve`. Las salidas que superan
//! `ToolContext::head_bytes` se guardan enteras como artifact y al modelo le
//! llega el principio con el handle.
//!
//! Errores: argumentos inválidos y rutas denegadas son `PortError` (los
//! detecta el harness); lo que el modelo puede corregir (archivo inexistente,
//! fragmento no encontrado, comando con salida distinta de 0) vuelve como
//! `ToolOutput { is_error: true }`.

mod args;
mod code;
mod fs;
mod output;
mod search;
mod shell;
mod spec;
mod tool;

pub use spec::Builtin;
pub use tool::{BuiltinTool, builtin_tools};
