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
}

/// Política del repo desde `merlin.toml` (sin archivo: la política por defecto).
///
/// ```toml
/// [[permissions.rules]]
/// tool = "shell"
/// decision = "allow"
/// ```
pub fn repo_policy(workspace: &Path) -> Result<PermissionPolicy, RepoConfigError> {
    let path = workspace.join(REPO_CONFIG);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PermissionPolicy::default());
        }
        Err(source) => return Err(RepoConfigError::Read { path, source }),
    };
    let cfg: RepoConfig = toml::from_str(&text).map_err(|e| RepoConfigError::Invalid {
        path,
        message: e.to_string(),
    })?;
    Ok(cfg.permissions)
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
}
