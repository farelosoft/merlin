//! Rutas de merlin, `merlin.toml` del repo y la API key.

use anyhow::{Context, Result, bail};
use merlin_domain::PermissionPolicy;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Servicio del llavero de macOS donde vive la key de Gemini.
pub const KEYCHAIN_SERVICE: &str = "merlin-gemini";
pub const REPO_CONFIG: &str = "merlin.toml";

pub fn home_dir() -> Option<PathBuf> {
    std::env::home_dir()
}

/// `$MERLIN_HOME` o `~/.merlin`, creado con permisos 0700.
pub fn merlin_dir() -> Result<PathBuf> {
    let dir = match std::env::var_os("MERLIN_HOME") {
        Some(d) => PathBuf::from(d),
        None => home_dir()
            .context("no se encontró el directorio home")?
            .join(".merlin"),
    };
    std::fs::create_dir_all(&dir).with_context(|| format!("creando {}", dir.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("ajustando permisos de {}", dir.display()))?;
    Ok(dir)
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
pub fn policy(workspace: &Path) -> Result<PermissionPolicy> {
    let path = workspace.join(REPO_CONFIG);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PermissionPolicy::default());
        }
        Err(e) => return Err(e).with_context(|| format!("leyendo {}", path.display())),
    };
    let cfg: RepoConfig =
        toml::from_str(&text).with_context(|| format!("{} inválido", path.display()))?;
    Ok(cfg.permissions)
}

/// `GEMINI_API_KEY` o, en macOS, el llavero (servicio `merlin-gemini`).
/// La key nunca se imprime ni se guarda.
pub fn gemini_key() -> Result<String> {
    if let Some(k) = std::env::var_os("GEMINI_API_KEY").and_then(|k| k.into_string().ok())
        && !k.trim().is_empty()
    {
        return Ok(k.trim().to_owned());
    }
    if cfg!(target_os = "macos") {
        let out = std::process::Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", KEYCHAIN_SERVICE, "-w"])
            .output()
            .context("no se pudo consultar el llavero")?;
        if out.status.success() {
            let key = String::from_utf8(out.stdout).context("key no UTF-8 en el llavero")?;
            if !key.trim().is_empty() {
                return Ok(key.trim().to_owned());
            }
        }
    }
    bail!(
        "no hay API key de Gemini: define GEMINI_API_KEY o guárdala con\n  security add-generic-password -s {KEYCHAIN_SERVICE} -a \"$USER\" -w"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn politica_desde_merlin_toml() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(
            policy(dir.path()).expect("sin archivo"),
            PermissionPolicy::default()
        );
        std::fs::write(
            dir.path().join(REPO_CONFIG),
            "[[permissions.rules]]\ntool = \"shell\"\ndecision = \"allow\"\n",
        )
        .expect("toml");
        assert_eq!(policy(dir.path()).expect("política").rules.len(), 1);
        std::fs::write(
            dir.path().join(REPO_CONFIG),
            "[[permissions.rules]]\ndecision = 3\n",
        )
        .expect("toml");
        assert!(policy(dir.path()).is_err());
    }
}
