//! Catálogo de modelos por proveedor, guardado para que el selector abra sin
//! red (ADR-0020, enmienda 1).

use crate::{ModelInfo, PortError};
use std::future::Future;

/// Los modelos de un proveedor y cuándo se pidieron.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderCatalog {
    pub provider: String,
    /// ms desde la época Unix.
    pub fetched_at: u64,
    pub models: Vec<ModelInfo>,
}

pub trait ModelCatalog: Send + Sync {
    /// Reemplaza los modelos de `provider` por `models`.
    fn save_catalog(
        &self,
        provider: &str,
        fetched_at: u64,
        models: &[ModelInfo],
    ) -> impl Future<Output = Result<(), PortError>> + Send;

    /// Todo lo guardado, por proveedor y por id.
    fn catalog(&self) -> impl Future<Output = Result<Vec<ProviderCatalog>, PortError>> + Send;
}
