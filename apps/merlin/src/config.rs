//! Rutas de merlin.

use anyhow::{Context, Result};
use std::path::PathBuf;

pub fn home_dir() -> Option<PathBuf> {
    std::env::home_dir()
}

/// `$MERLIN_HOME` o `~/.merlin`, creado con permisos 0700.
pub fn merlin_dir() -> Result<PathBuf> {
    let dir = merlin_protocol::wire::merlin_home().context("no se encontró el directorio home")?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creando {}", dir.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("ajustando permisos de {}", dir.display()))?;
    Ok(dir)
}
