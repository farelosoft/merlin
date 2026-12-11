//! API key del proveedor: entorno o llavero, nunca un archivo.

use crate::dialect::Dialect;
use merlin_ports::PortError;
use std::fmt;

/// La key. No se muestra en `Debug` ni se escribe en ningún log.
#[derive(Clone)]
pub struct ApiKey(pub(crate) String);

impl ApiKey {
    pub fn new(key: impl Into<String>) -> Result<Self, PortError> {
        let key = key.into().trim().to_owned();
        if key.is_empty() {
            return Err(PortError::Unauthorized("API key vacía".into()));
        }
        Ok(Self(key))
    }

    /// El texto de la key. Solo para el grabador de fixtures, que la manda
    /// en la cabecera y comprueba que no quedó en ninguna respuesta.
    #[doc(hidden)]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// La variable de entorno del dialecto o, en macOS, su servicio del
    /// llavero. `Ok(None)` si el dialecto no exige key y no hay ninguna.
    pub fn for_dialect(d: &Dialect) -> Result<Option<Self>, PortError> {
        if let Some(k) = std::env::var_os(d.env_var).and_then(|k| k.into_string().ok())
            && !k.trim().is_empty()
        {
            return Self::new(k).map(Some);
        }
        if cfg!(target_os = "macos")
            && let Ok(out) = std::process::Command::new("/usr/bin/security")
                .args(["find-generic-password", "-s", d.keychain_service, "-w"])
                .output()
            && out.status.success()
            && let Ok(key) = String::from_utf8(out.stdout)
            && !key.trim().is_empty()
        {
            return Self::new(key).map(Some);
        }
        if !d.key_required {
            return Ok(None);
        }
        Err(PortError::Unauthorized(format!(
            "no hay API key de {}: define {} o guárdala con\n  security add-generic-password -s {} -a \"$USER\" -w",
            d.id, d.env_var, d.keychain_service
        )))
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(***)")
    }
}
