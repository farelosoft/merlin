//! Dialectos: lo que un proveedor Chat Completions hace distinto del
//! estándar. Son datos estáticos (ADR-0020 §1): equivocarse en uno rompe las
//! tools, así que no los edita la persona; sí puede cambiar la URL base.

use merlin_ports::{Capabilities, PortError};

/// Capacidades de una familia de modelos: aplica a los ids que empiezan con
/// `prefix` (la primera coincidencia gana).
#[derive(Debug, Clone, Copy)]
pub struct Family {
    pub prefix: &'static str,
    pub caps: Capabilities,
}

/// Un proveedor compatible con Chat Completions.
#[derive(Debug)]
pub struct Dialect {
    /// Lo que devuelve `provider()`: separa el costo y las sesiones por
    /// proveedor (ADR-0019).
    pub id: &'static str,
    /// Raíz de la API, sin `/chat/completions`.
    pub base_url: &'static str,
    /// Servicio del llavero de macOS con la key.
    pub keychain_service: &'static str,
    /// Variable de entorno con la key (gana sobre el llavero).
    pub env_var: &'static str,
    /// Si la key es obligatoria. Un servidor local (Ollama, LM Studio) no
    /// pide ninguna.
    pub key_required: bool,
    /// Pide `usage` al final del stream (`stream_options.include_usage`).
    pub stream_usage: bool,
    /// Cabeceras con la espera de un 429, en orden de preferencia. Los
    /// valores en segundos (`retry-after: 7`) o con unidad (`7.5s`, `250ms`).
    pub retry_headers: &'static [&'static str],
    /// Capacidades por familia de modelo.
    pub families: &'static [Family],
}

/// Valores para un modelo que no está en la tabla: ventana chica y sin
/// tools en paralelo, para no pedirle de más.
pub const CONSERVATIVE: Capabilities = Capabilities {
    prompt_cache: false,
    parallel_tools: false,
    thinking: false,
    structured_output: false,
    ctx_window: 32_768,
    max_output: 8_192,
};

/// Cualquier servidor compatible (OpenAI, Ollama, LM Studio, vLLM…). Solo
/// los campos del estándar; la URL base se configura.
pub const GENERIC: Dialect = Dialect {
    id: "openai",
    base_url: "https://api.openai.com/v1",
    keychain_service: "merlin-openai",
    env_var: "OPENAI_API_KEY",
    key_required: false,
    stream_usage: true,
    retry_headers: &[
        "retry-after",
        "x-ratelimit-reset-requests",
        "x-ratelimit-reset-tokens",
    ],
    families: &[],
};

/// Todos los dialectos conocidos.
pub const DIALECTS: &[&Dialect] = &[&GENERIC];

impl Dialect {
    /// Capacidades del modelo y si estaba en la tabla. Si no estaba, valores
    /// conservadores: quien llama decide si avisar.
    pub fn capabilities(&self, model: &str) -> (Capabilities, bool) {
        self.families
            .iter()
            .find(|f| model.starts_with(f.prefix))
            .map_or((CONSERVATIVE, false), |f| (f.caps, true))
    }

    pub fn by_id(id: &str) -> Option<&'static Dialect> {
        DIALECTS.iter().copied().find(|d| d.id == id)
    }
}

/// `dialecto/modelo` → (dialecto, id del modelo en el proveedor). El primer
/// `/` separa; el resto puede tener más barras
/// (`openrouter/meta-llama/llama-3.3-70b-instruct:free`).
pub fn split_model(spec: &str) -> Result<(&'static Dialect, &str), PortError> {
    let invalid = || {
        let ids: Vec<&str> = DIALECTS.iter().map(|d| d.id).collect();
        PortError::Invalid(format!(
            "modelo {spec:?}: se espera dialecto/modelo con dialecto en {}",
            ids.join(", ")
        ))
    };
    let (dialect, model) = spec.split_once('/').ok_or_else(invalid)?;
    if model.is_empty() {
        return Err(invalid());
    }
    Ok((Dialect::by_id(dialect).ok_or_else(invalid)?, model))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separa_dialecto_y_modelo() {
        let (d, m) = split_model("openai/meta-llama/llama-3.3:free").expect("válido");
        assert_eq!(d.id, "openai");
        assert_eq!(m, "meta-llama/llama-3.3:free");
        for bad in ["", "openai", "openai/", "nadie/x"] {
            assert!(
                matches!(split_model(bad), Err(PortError::Invalid(m)) if m.contains("openai")),
                "{bad}"
            );
        }
    }

    #[test]
    fn modelo_desconocido_es_conservador() {
        let (caps, known) = GENERIC.capabilities("cualquiera");
        assert!(!known);
        assert_eq!(caps, CONSERVATIVE);
        assert!(!caps.parallel_tools);
    }
}
