//! Registro de adaptadores de modelo (ADR-0020, enmienda 1): el modelo de
//! una sesión según su nombre `proveedor/modelo`. Gemini con su adaptador
//! nativo y el resto con Chat Completions y su dialecto. Un id sin prefijo
//! es de Gemini. También el catálogo para elegir modelo.

mod catalog;

pub use catalog::{CATALOG_TTL_MS, Listing, ProviderListing, listing, refresh};

/// Modelo si ni quien abre la sesión, ni `model.default`, ni
/// `$MERLIN_MODEL` dicen otro.
pub const DEFAULT_MODEL: &str = "gemini/gemini-4-hydrogen";

use merlin_model_gemini::{ApiKey, GeminiModel};
use merlin_model_openai::{Dialect, OpenAiModel};
use merlin_ports::{
    Capabilities, ModelInfo, ModelPort, ModelRequest, ModelResponse, ModelSink, PortError,
};

/// Proveedores con adaptador, en el orden en que se muestran.
pub const PROVIDERS: &[&str] = &[
    "gemini",
    "groq",
    "cerebras",
    "openrouter",
    "openai",
    #[cfg(feature = "claude-cli")]
    merlin_model_claude_cli::PROVIDER,
];

/// Un adaptador cualquiera de los que tiene merlin.
#[derive(Debug)]
pub enum AnyModel {
    Gemini(GeminiModel),
    OpenAi(OpenAiModel),
    #[cfg(feature = "claude-cli")]
    ClaudeCli(merlin_model_claude_cli::ClaudeCli),
}

/// El proveedor de `spec`: el prefijo antes del primer `/`, o `gemini` si
/// no lo tiene o el prefijo no es un proveedor (ids viejos de Gemini).
pub fn provider_of(spec: &str) -> &str {
    match spec.split_once('/') {
        Some((p, _)) if PROVIDERS.contains(&p) => p,
        Some((p, _)) if merlin_domain::melba::KNOWN_PROVIDERS.contains(&p) => p,
        _ => "gemini",
    }
}

/// El id en el proveedor, sin `proveedor/`: lo que queda en la sesión (el
/// proveedor va aparte en `SessionStarted`, y así lo esperan los precios).
pub fn bare(spec: &str) -> &str {
    let provider = provider_of(spec);
    spec.strip_prefix(provider)
        .and_then(|r| r.strip_prefix('/'))
        .unwrap_or(spec)
}

impl AnyModel {
    /// El adaptador para `spec`, con la key del entorno o del llavero. Sin
    /// key, o con un proveedor sin adaptador, el error dice qué hacer y no
    /// se toca la red.
    pub fn for_spec(spec: &str) -> Result<Self, String> {
        Self::for_provider(provider_of(spec))
    }

    pub fn for_provider(provider: &str) -> Result<Self, String> {
        if provider == "gemini" {
            let key = ApiKey::from_env_or_keychain().map_err(|e| e.to_string())?;
            return Ok(Self::Gemini(GeminiModel::new(key)));
        }
        #[cfg(feature = "claude-cli")]
        if provider == merlin_model_claude_cli::PROVIDER {
            return merlin_model_claude_cli::ClaudeCli::from_env()
                .map(Self::ClaudeCli)
                .map_err(|e| e.to_string());
        }
        #[cfg(not(feature = "claude-cli"))]
        if provider == "claude-cli" {
            return Err(
                "este merlin no trae claude-cli; compílalo con `--features claude-cli`".into(),
            );
        }
        let dialect = Dialect::by_id(provider).ok_or_else(|| {
            format!(
                "todavía no hay adaptador para {provider}; los que hay: {}",
                PROVIDERS.join(", ")
            )
        })?;
        OpenAiModel::from_env(dialect)
            .map(Self::OpenAi)
            .map_err(|e| e.to_string())
    }
}

impl ModelPort for AnyModel {
    fn provider(&self) -> &str {
        match self {
            Self::Gemini(m) => m.provider(),
            Self::OpenAi(m) => m.provider(),
            #[cfg(feature = "claude-cli")]
            Self::ClaudeCli(m) => m.provider(),
        }
    }

    fn capabilities(&self, model: &str) -> Capabilities {
        match self {
            Self::Gemini(m) => m.capabilities(model),
            Self::OpenAi(m) => m.capabilities(model),
            #[cfg(feature = "claude-cli")]
            Self::ClaudeCli(m) => m.capabilities(model),
        }
    }

    async fn complete<S: ModelSink>(
        &self,
        req: &ModelRequest,
        sink: &mut S,
    ) -> Result<ModelResponse, PortError> {
        match self {
            Self::Gemini(m) => m.complete(req, sink).await,
            Self::OpenAi(m) => m.complete(req, sink).await,
            #[cfg(feature = "claude-cli")]
            Self::ClaudeCli(m) => m.complete(req, sink).await,
        }
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, PortError> {
        match self {
            Self::Gemini(m) => m.list_models().await,
            Self::OpenAi(m) => m.list_models().await,
            #[cfg(feature = "claude-cli")]
            Self::ClaudeCli(m) => m.list_models().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proveedor_por_prefijo() {
        assert_eq!(provider_of("gemini-4-hydrogen"), "gemini");
        assert_eq!(provider_of("gemini/gemini-4-neon"), "gemini");
        assert_eq!(provider_of("groq/openai/gpt-oss-120b"), "groq");
        assert_eq!(provider_of("openai/gpt-5"), "openai");
        assert_eq!(provider_of("anthropic/claude"), "anthropic");
        assert_eq!(provider_of("raro/x"), "gemini");
        assert_eq!(provider_of("claude-cli/sonnet"), "claude-cli");
        assert_eq!(bare("claude-cli/sonnet"), "sonnet");
        assert_eq!(bare("groq/openai/gpt-oss-120b"), "openai/gpt-oss-120b");
        assert_eq!(bare("gemini/gemini-4-neon"), "gemini-4-neon");
        assert_eq!(bare("gemini-4-neon"), "gemini-4-neon");
    }

    #[test]
    fn sin_adaptador_lo_dice() {
        let err = AnyModel::for_spec("anthropic/claude").expect_err("sin adaptador");
        assert!(err.contains("anthropic") && err.contains("groq"), "{err}");
    }

    #[cfg(not(feature = "claude-cli"))]
    #[test]
    fn claude_cli_apagado_por_defecto() {
        assert!(!PROVIDERS.contains(&"claude-cli"));
        let err = AnyModel::for_spec("claude-cli/sonnet").expect_err("apagado");
        assert!(err.contains("--features claude-cli"), "{err}");
    }

    #[cfg(feature = "claude-cli")]
    #[test]
    fn claude_cli_con_la_feature() {
        assert!(PROVIDERS.contains(&"claude-cli"));
    }
}
