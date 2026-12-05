//! Qué modelo y qué tools usa una sesión nueva. En producción, Gemini y las
//! tools nativas en el sandbox; en tests, un modelo guionizado.

use merlin_domain::PermissionPolicy;
use merlin_model_gemini::{ApiKey, GeminiModel};
use merlin_ports::{ModelPort, ToolPort};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use merlin_store::SqliteStore;
use merlin_tools::{BuiltinTool, builtin_tools};
use std::path::Path;
use std::sync::Arc;

/// Modelo por defecto si ni el cliente ni `$MERLIN_MODEL` dicen otro.
pub const DEFAULT_MODEL: &str = "gemini-4-hydrogen";

/// Lo que necesita una sesión para arrancar.
#[derive(Debug)]
pub struct Parts<M, T> {
    pub model: M,
    pub tools: Vec<T>,
    pub policy: PermissionPolicy,
}

pub trait Backend: Send + Sync + 'static {
    type Model: ModelPort + 'static;
    type Tool: ToolPort + 'static;

    /// Modelo cuando `NewSession` no trae uno.
    fn default_model(&self) -> String;

    /// Arma modelo, tools y política para `workspace` (ya canonicalizado).
    fn build(
        &self,
        workspace: &Path,
        store: &Arc<SqliteStore>,
    ) -> Result<Parts<Self::Model, Self::Tool>, String>;
}

/// Gemini + tools nativas en el sandbox del SO.
#[derive(Debug, Default)]
pub struct GeminiBackend;

impl Backend for GeminiBackend {
    type Model = GeminiModel;
    type Tool = BuiltinTool<NativeSandbox, SqliteStore>;

    fn default_model(&self) -> String {
        std::env::var("MERLIN_MODEL")
            .ok()
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| DEFAULT_MODEL.to_owned())
    }

    fn build(
        &self,
        workspace: &Path,
        store: &Arc<SqliteStore>,
    ) -> Result<Parts<Self::Model, Self::Tool>, String> {
        // La key se lee en cada sesión: si el usuario la cambia, no hace
        // falta reiniciar el daemon.
        let key = ApiKey::from_env_or_keychain().map_err(|e| e.to_string())?;
        let home = std::env::home_dir();
        let sandbox = NativeSandbox::new(SandboxConfig::new(workspace, home.as_deref()), home)
            .map_err(|e| format!("sandbox: {e}"))?;
        let policy = merlin_core::repo_policy(workspace).map_err(|e| e.to_string())?;
        Ok(Parts {
            model: GeminiModel::new(key),
            tools: builtin_tools(Arc::new(sandbox), Arc::clone(store)),
            policy,
        })
    }
}
