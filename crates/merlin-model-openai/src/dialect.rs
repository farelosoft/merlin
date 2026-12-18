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
    /// Valores de `reasoning_effort` de menor a mayor; vacío = no se manda.
    pub effort: &'static [&'static str],
    /// Manda `reasoning_format: "parsed"` (el razonamiento aparte, nunca
    /// `raw`, que con tools da 400 en Groq).
    pub parsed: bool,
}

impl Family {
    /// `thinking_tokens` → uno de `effort`, con los mismos cortes que Gemini.
    pub fn effort_for(&self, budget: Option<u32>) -> Option<&'static str> {
        let (first, last) = (self.effort.first()?, self.effort.last()?);
        let budget = budget?;
        let want = match budget {
            0..=8_192 => "low",
            8_193..=24_576 => "medium",
            _ => "high",
        };
        Some(
            self.effort
                .iter()
                .copied()
                .find(|e| *e == want)
                .unwrap_or(if budget <= 8_192 { first } else { last }),
        )
    }
}

/// Cabeceras de la cuota: si `remaining` llega en `0` con un 429, la cuota
/// (no la tasa) se acabó y vuelve tras `reset`.
#[derive(Debug, Clone, Copy)]
pub struct QuotaHeaders {
    pub remaining: &'static str,
    pub reset: &'static str,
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
    pub quota: Option<QuotaHeaders>,
    /// Cabecera de un 200 con las peticiones que quedan en el minuto. En `0`
    /// la siguiente daría 429: el adaptador espera sin mandarla (#201).
    pub minute_remaining: Option<&'static str>,
    /// La cuota diaria vuelve a la medianoche UTC (OpenRouter `:free`).
    pub quota_resets_at_utc_midnight: bool,
    /// Manda `provider.data_collection: "deny"`: ningún proveedor que guarde
    /// o entrene con los prompts (OpenRouter, ADR-0020 §5).
    pub deny_data_collection: bool,
    /// Solo los ids del catálogo con este final (`:free`); `None`, todos.
    pub catalog_suffix: Option<&'static str>,
    /// Ruta del catálogo bajo `base_url`.
    pub catalog_path: &'static str,
    /// Capacidades por familia de modelo.
    pub families: &'static [Family],
}

/// Ids del catálogo que no sirven para chatear (voz, filtros, embeddings).
const NOT_CHAT: &[&str] = &[
    "whisper",
    "orpheus",
    "tts",
    "guard",
    "embed",
    "moderation",
    "dall-e",
    "image",
];

/// Ventana mínima para que un modelo aparezca en el selector.
pub const MIN_CTX: u32 = 16_384;

/// Si un modelo del catálogo sirve para merlin.
pub fn is_chat(id: &str, ctx_window: Option<u32>) -> bool {
    let id = id.to_ascii_lowercase();
    !NOT_CHAT.iter().any(|w| id.contains(w)) && ctx_window.is_none_or(|c| c >= MIN_CTX)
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
    // Con la URL de OpenAI hace falta key; un servidor local sin key llega
    // cuando la URL se configure (#149).
    key_required: true,
    stream_usage: true,
    retry_headers: &[
        "retry-after",
        "x-ratelimit-reset-requests",
        "x-ratelimit-reset-tokens",
    ],
    quota: None,
    minute_remaining: None,
    quota_resets_at_utc_midnight: false,
    deny_data_collection: false,
    catalog_suffix: None,
    catalog_path: "/models",
    families: &[],
};

const GPT_OSS: Capabilities = Capabilities {
    prompt_cache: true,
    // ADR-0020: el loop no espera tools en paralelo de gpt-oss en Groq.
    parallel_tools: false,
    thinking: true,
    structured_output: true,
    ctx_window: 131_072,
    max_output: 65_536,
};

const OPEN_131K: Capabilities = Capabilities {
    prompt_cache: false,
    parallel_tools: true,
    thinking: true,
    structured_output: false,
    ctx_window: 131_072,
    max_output: 32_768,
};

/// Groq: modelos abiertos en sus chips LPU; desarrollo diario (#145).
pub const GROQ: Dialect = Dialect {
    id: "groq",
    base_url: "https://api.groq.com/openai/v1",
    keychain_service: "merlin-groq",
    env_var: "GROQ_API_KEY",
    key_required: true,
    stream_usage: true,
    retry_headers: &[
        "retry-after",
        "x-ratelimit-reset-requests",
        "x-ratelimit-reset-tokens",
    ],
    quota: Some(QuotaHeaders {
        remaining: "x-ratelimit-remaining-requests",
        reset: "x-ratelimit-reset-requests",
    }),
    minute_remaining: None,
    quota_resets_at_utc_midnight: false,
    deny_data_collection: false,
    catalog_suffix: None,
    catalog_path: "/models",
    families: &[
        // gpt-oss razona siempre y manda `reasoning` sin pedirlo; no admite
        // `reasoning_format`.
        Family {
            prefix: "openai/gpt-oss",
            caps: GPT_OSS,
            effort: &["low", "medium", "high"],
            parsed: false,
        },
        Family {
            prefix: "qwen/",
            caps: OPEN_131K,
            effort: &["none", "default"],
            parsed: true,
        },
        Family {
            prefix: "meta-llama/",
            caps: Capabilities {
                thinking: false,
                ..OPEN_131K
            },
            effort: &[],
            parsed: false,
        },
    ],
};

/// Cerebras: los mismos modelos abiertos en sus chips, con más cuota diaria
/// (#146). Ids sin dueño (`gpt-oss-120b`, `qwen-3.8-27b`).
pub const CEREBRAS: Dialect = Dialect {
    id: "cerebras",
    base_url: "https://api.cerebras.ai/v1",
    keychain_service: "merlin-cerebras",
    env_var: "CEREBRAS_API_KEY",
    key_required: true,
    stream_usage: true,
    retry_headers: &[
        "retry-after",
        "x-ratelimit-reset-tokens-minute",
        "x-ratelimit-reset-requests-minute",
    ],
    quota: Some(QuotaHeaders {
        remaining: "x-ratelimit-remaining-requests-day",
        reset: "x-ratelimit-reset-requests-day",
    }),
    // Plan gratis: 5 por minuto (#143). El 429 no trae `x-ratelimit-*`, los
    // 200 sí.
    minute_remaining: Some("x-ratelimit-remaining-requests-minute"),
    quota_resets_at_utc_midnight: false,
    deny_data_collection: false,
    catalog_suffix: None,
    catalog_path: "/models",
    families: &[
        Family {
            prefix: "gpt-oss",
            caps: Capabilities {
                ctx_window: 131_000,
                max_output: 40_000,
                ..GPT_OSS
            },
            effort: &["low", "medium", "high"],
            parsed: false,
        },
        Family {
            prefix: "qwen-3",
            caps: Capabilities {
                prompt_cache: true,
                max_output: 40_960,
                ..OPEN_131K
            },
            effort: &[],
            parsed: true,
        },
    ],
};

/// OpenRouter: muchos modelos con una key; el catálogo muestra solo los
/// `:free` (#147). Nunca a proveedores que guarden los prompts.
pub const OPENROUTER: Dialect = Dialect {
    id: "openrouter",
    base_url: "https://openrouter.ai/api/v1",
    keychain_service: "merlin-openrouter",
    env_var: "OPENROUTER_API_KEY",
    key_required: true,
    stream_usage: true,
    // `X-RateLimit-Reset` es una hora (ms Unix), no una espera.
    retry_headers: &["retry-after"],
    quota: None,
    minute_remaining: None,
    quota_resets_at_utc_midnight: true,
    deny_data_collection: true,
    catalog_suffix: Some(":free"),
    // Filtrado por la privacidad de la cuenta (#200): sin los modelos cuyo
    // único proveedor entrena con los prompts, que responden 404 «data
    // policy». El general (`/models`) los lista igual.
    catalog_path: "/models/user?limit=1000",
    families: &[
        Family {
            prefix: "google/gemma-4",
            caps: Capabilities {
                ctx_window: 262_144,
                ..OPEN_131K
            },
            effort: &[],
            parsed: false,
        },
        Family {
            prefix: "nvidia/nemotron-3",
            caps: Capabilities {
                ctx_window: 1_000_000,
                ..OPEN_131K
            },
            effort: &[],
            parsed: false,
        },
    ],
};

/// Todos los dialectos conocidos.
pub const DIALECTS: &[&Dialect] = &[&GENERIC, &GROQ, &CEREBRAS, &OPENROUTER];

impl Dialect {
    /// Capacidades del modelo y si estaba en la tabla. Si no estaba, valores
    /// conservadores: quien llama decide si avisar.
    pub fn capabilities(&self, model: &str) -> (Capabilities, bool) {
        self.family(model)
            .map_or((CONSERVATIVE, false), |f| (f.caps, true))
    }

    pub fn family(&self, model: &str) -> Option<&'static Family> {
        self.families.iter().find(|f| model.starts_with(f.prefix))
    }

    /// El id sin el prefijo de este dialecto (`groq/openai/gpt-oss-120b` →
    /// `openai/gpt-oss-120b`); sin prefijo, igual.
    pub fn strip<'m>(&self, model: &'m str) -> &'m str {
        model
            .strip_prefix(self.id)
            .and_then(|r| r.strip_prefix('/'))
            .unwrap_or(model)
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
    fn groq_por_familia() {
        let (caps, known) = GROQ.capabilities("openai/gpt-oss-120b");
        assert!(known && !caps.parallel_tools && caps.thinking);
        let oss = GROQ.family("openai/gpt-oss-20b").expect("familia");
        assert_eq!(oss.effort_for(None), None);
        assert_eq!(oss.effort_for(Some(1_000)), Some("low"));
        assert_eq!(oss.effort_for(Some(30_000)), Some("high"));
        let qwen = GROQ.family("qwen/qwen3.8-27b").expect("familia");
        assert_eq!(qwen.effort_for(Some(1_000)), Some("none"));
        assert_eq!(qwen.effort_for(Some(30_000)), Some("default"));
        assert_eq!(
            GROQ.strip("groq/openai/gpt-oss-120b"),
            "openai/gpt-oss-120b"
        );
        assert_eq!(GROQ.strip("openai/gpt-oss-120b"), "openai/gpt-oss-120b");
        assert_eq!(GROQ.strip("groqx/m"), "groqx/m");
    }

    #[test]
    fn catalogo_solo_de_chat() {
        assert!(is_chat("openai/gpt-oss-120b", Some(131_072)));
        assert!(is_chat("gpt-5", None));
        assert!(!is_chat("whisper-large-v3", Some(448)));
        assert!(!is_chat("meta-llama/llama-prompt-guard-2-86m", Some(512)));
        assert!(!is_chat("openai/gpt-oss-safeguard-20b", Some(131_072)));
        assert!(!is_chat("allam-2-7b", Some(4_096)));
    }

    #[test]
    fn modelo_desconocido_es_conservador() {
        let (caps, known) = GENERIC.capabilities("cualquiera");
        assert!(!known);
        assert_eq!(caps, CONSERVATIVE);
        assert!(!caps.parallel_tools);
    }
}
