//! Configuración global como pares clave/valor. Qué claves existen y qué
//! es válido lo decide `merlin_domain::settings`, no el store.

use crate::PortError;
use std::future::Future;

pub trait ConfigStore: Send + Sync {
    /// Guarda `value` en `key` (reemplaza lo que hubiera).
    fn set_config(
        &self,
        key: &str,
        value: &str,
    ) -> impl Future<Output = Result<(), PortError>> + Send;

    /// Todo lo guardado, por clave.
    fn config(&self) -> impl Future<Output = Result<Vec<(String, String)>, PortError>> + Send;
}
