//! Configuración del repo: `merlin.toml` en la raíz del workspace. La leen
//! igual la CLI y el daemon.

use merlin_domain::PermissionPolicy;
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const REPO_CONFIG: &str = "merlin.toml";

#[derive(Debug, thiserror::Error)]
pub enum RepoConfigError {
    #[error("leyendo {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path} inválido: {message}")]
    Invalid { path: PathBuf, message: String },
}

#[derive(Debug, Default, Deserialize)]
struct RepoConfig {
    #[serde(default)]
    permissions: PermissionPolicy,
    #[serde(default)]
    context: ContextConfig,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextConfig {
    /// Ventana de trabajo del proyecto (ADR-0008); manda sobre la global.
    work_window: Option<u32>,
}

fn read(workspace: &Path) -> Result<RepoConfig, RepoConfigError> {
    let path = workspace.join(REPO_CONFIG);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(RepoConfig::default()),
        Err(source) => return Err(RepoConfigError::Read { path, source }),
    };
    toml::from_str(&text).map_err(|e| RepoConfigError::Invalid {
        path,
        message: e.to_string(),
    })
}

/// Ventana de trabajo que fija el repo, si la fija.
///
/// ```toml
/// [context]
/// work_window = 128000
/// ```
pub fn repo_work_window(workspace: &Path) -> Result<Option<u32>, RepoConfigError> {
    let Some(n) = read(workspace)?.context.work_window else {
        return Ok(None);
    };
    merlin_domain::settings::validate(merlin_domain::settings::WORK_WINDOW, &n.to_string())
        .map(|_| Some(n))
        .map_err(|message| RepoConfigError::Invalid {
            path: workspace.join(REPO_CONFIG),
            message: format!("[context] work_window: {message}"),
        })
}

/// Política del repo desde `merlin.toml` (sin archivo: la política por defecto).
///
/// ```toml
/// [[permissions.rules]]
/// tool = "shell"
/// decision = "allow"
/// ```
pub fn repo_policy(workspace: &Path) -> Result<PermissionPolicy, RepoConfigError> {
    Ok(read(workspace)?.permissions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn politica_desde_merlin_toml() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(
            repo_policy(dir.path()).expect("sin archivo"),
            PermissionPolicy::default()
        );
        std::fs::write(
            dir.path().join(REPO_CONFIG),
            "[[permissions.rules]]\ntool = \"shell\"\ndecision = \"allow\"\n",
        )
        .expect("toml");
        assert_eq!(repo_policy(dir.path()).expect("política").rules.len(), 1);
        std::fs::write(
            dir.path().join(REPO_CONFIG),
            "[[permissions.rules]]\ndecision = 3\n",
        )
        .expect("toml");
        assert!(repo_policy(dir.path()).is_err());
    }

    #[test]
    fn ventana_de_trabajo_desde_merlin_toml() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(repo_work_window(dir.path()).expect("sin archivo"), None);
        std::fs::write(
            dir.path().join(REPO_CONFIG),
            "[context]\nwork_window = 64000\n",
        )
        .expect("toml");
        assert_eq!(repo_work_window(dir.path()).expect("toml"), Some(64_000));
        std::fs::write(
            dir.path().join(REPO_CONFIG),
            "[context]\nwork_window = 10\n",
        )
        .expect("toml");
        let e = repo_work_window(dir.path()).expect_err("fuera de rango");
        assert!(e.to_string().contains("work_window"), "{e}");
    }
}
