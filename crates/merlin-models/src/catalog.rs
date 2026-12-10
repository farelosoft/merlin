//! El catálogo de modelos para elegir: lo guardado en `merlin.db` y, cuando
//! está viejo o se pide, lo que dice cada proveedor (ADR-0020, enmienda 1).

use crate::{AnyModel, PROVIDERS};
use merlin_ports::{ModelCatalog, ModelInfo, ModelPort};

/// Cada cuánto se vuelve a preguntar a un proveedor: una vez al día.
pub const CATALOG_TTL_MS: u64 = 24 * 60 * 60 * 1000;

/// Los modelos de un proveedor, o por qué no hay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderListing {
    pub provider: String,
    pub models: Vec<ModelInfo>,
    /// Cuándo se pidió (ms Unix); `None` si nunca.
    pub fetched_at: Option<u64>,
    /// Sin key, o el proveedor falló al refrescar (lo guardado se mantiene).
    pub problem: Option<String>,
}

/// Todos los proveedores con adaptador, en el orden de [`PROVIDERS`].
pub type Listing = Vec<ProviderListing>;

/// Lo guardado, sin tocar la red: abre el selector al instante.
pub async fn listing<C: ModelCatalog>(store: &C) -> Listing {
    let saved = store.catalog().await.unwrap_or_default();
    PROVIDERS
        .iter()
        .map(|p| {
            let found = saved.iter().find(|c| c.provider == *p);
            ProviderListing {
                provider: (*p).to_owned(),
                models: found.map(|c| c.models.clone()).unwrap_or_default(),
                fetched_at: found.map(|c| c.fetched_at),
                problem: AnyModel::for_provider(p).err(),
            }
        })
        .collect()
}

/// Pregunta a cada proveedor con key cuyo catálogo tiene más de un día (o a
/// todos con `force`), guarda lo nuevo y devuelve el listado. Un proveedor
/// que falla conserva lo guardado y lo dice en `problem`.
pub async fn refresh<C: ModelCatalog>(store: &C, now_ms: u64, force: bool) -> Listing {
    let mut out = listing(store).await;
    for entry in &mut out {
        let fresh = entry
            .fetched_at
            .is_some_and(|t| now_ms.saturating_sub(t) < CATALOG_TTL_MS);
        if entry.problem.is_some() || (fresh && !force) {
            continue;
        }
        let Ok(model) = AnyModel::for_provider(&entry.provider) else {
            continue;
        };
        match model.list_models().await {
            Ok(models) => {
                if let Err(e) = store.save_catalog(&entry.provider, now_ms, &models).await {
                    entry.problem = Some(format!("no se pudo guardar: {e}"));
                }
                entry.models = models;
                entry.fetched_at = Some(now_ms);
            }
            Err(e) => entry.problem = Some(e.to_string()),
        }
    }
    out
}
