//! Puerto de sandbox: landlock + bubblewrap (Linux), Seatbelt (macOS).
//!
//! El dominio decide **si** algo se ejecuta; el sandbox garantiza **dónde** puede
//! escribir y a qué red llega, aunque el modelo o la tool se equivoquen.

use crate::PortError;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Read,
    Write,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkAccess {
    None,
    /// Solo estos hosts (p. ej. `crates.io`, `api.github.com`).
    Hosts(Vec<String>),
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
    /// Relativo al workspace.
    pub cwd: String,
    /// Variables extra; el resto del entorno se limpia (sin secretos heredados).
    pub env: Vec<(String, String)>,
    pub network: NetworkAccess,
    pub timeout_ms: u64,
    /// Bytes máximos capturados por stream; lo demás se descarta y se marca.
    pub max_output_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecOutput {
    /// `None` si terminó por señal o por timeout.
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub truncated: bool,
    pub timed_out: bool,
}

pub trait Sandbox: Send + Sync {
    /// Resuelve una ruta relativa al workspace y comprueba que el acceso está
    /// permitido. Rutas que escapan (`..`, symlinks hacia fuera) → `PortError::Denied`.
    fn resolve(&self, rel: &str, access: Access) -> Result<PathBuf, PortError>;

    /// Ejecuta un proceso confinado: workspace escribible, resto solo lectura.
    fn exec(&self, cmd: &Command) -> impl Future<Output = Result<ExecOutput, PortError>> + Send;
}
