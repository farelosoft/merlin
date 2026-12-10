//! HTTP con streaming: un hilo lee el SSE con ureq (bloqueante) y pasa los
//! fragmentos al futuro por un canal. Soltar el futuro cierra el canal; el
//! hilo lo nota en el siguiente fragmento y corta la conexión.

use crate::error::from_api;
use crate::request;
use crate::stream::{Accumulator, sse_data};
use crate::wire::{ErrorEnvelope, GenerateResponse};
use futures_channel::mpsc::{UnboundedSender, unbounded};
use futures_core::Stream;
use merlin_ports::{
    Capabilities, ModelInfo, ModelPort, ModelRequest, ModelResponse, ModelSink, PortError,
};
use std::fmt;
use std::io::{BufRead, BufReader, Read};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

const DEFAULT_BASE_URL: &str = "https://generativelanguage.googleapis.com";
/// Cuerpo de error leído como mucho (los errores reales son de pocos KB).
const MAX_ERROR_BODY: u64 = 64 * 1024;

/// API key de Gemini. No se muestra en `Debug` ni se escribe en ningún log.
#[derive(Clone)]
pub struct ApiKey(String);

impl ApiKey {
    pub fn new(key: impl Into<String>) -> Result<Self, PortError> {
        let key = key.into().trim().to_owned();
        if key.is_empty() {
            return Err(PortError::Unauthorized("API key de Gemini vacía".into()));
        }
        Ok(Self(key))
    }
}

/// Servicio del llavero de macOS donde vive la key de Gemini.
pub const KEYCHAIN_SERVICE: &str = "merlin-gemini";

impl ApiKey {
    /// `GEMINI_API_KEY` o, en macOS, el llavero (servicio
    /// [`KEYCHAIN_SERVICE`]). La key nunca se imprime ni se guarda.
    pub fn from_env_or_keychain() -> Result<Self, PortError> {
        if let Some(k) = std::env::var_os("GEMINI_API_KEY").and_then(|k| k.into_string().ok())
            && !k.trim().is_empty()
        {
            return Self::new(k);
        }
        if cfg!(target_os = "macos")
            && let Ok(out) = std::process::Command::new("/usr/bin/security")
                .args(["find-generic-password", "-s", KEYCHAIN_SERVICE, "-w"])
                .output()
            && out.status.success()
            && let Ok(key) = String::from_utf8(out.stdout)
            && !key.trim().is_empty()
        {
            return Self::new(key);
        }
        Err(PortError::Unauthorized(format!(
            "no hay API key de Gemini: define GEMINI_API_KEY o guárdala con\n  security add-generic-password -s {KEYCHAIN_SERVICE} -a \"$USER\" -w"
        )))
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(***)")
    }
}

/// Adaptador de Gemini. Barato de clonar por dentro (agent con pool).
#[derive(Debug)]
pub struct GeminiModel {
    key: Arc<ApiKey>,
    base_url: String,
    agent: ureq::Agent,
}

impl GeminiModel {
    pub fn new(key: ApiKey) -> Self {
        Self::with_base_url(key, DEFAULT_BASE_URL)
    }

    /// Para tests o proxies: otra raíz en lugar de la API pública.
    pub fn with_base_url(key: ApiKey, base_url: impl Into<String>) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(30)))
            // Con pensamiento alto el primer byte puede tardar; el servidor
            // corta los streams a los 20 minutos.
            .timeout_recv_response(Some(Duration::from_secs(600)))
            .build();
        Self {
            key: Arc::new(key),
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            agent: config.into(),
        }
    }
}

/// Familias con pensamiento siempre activo (no admiten `thinkingConfig` las
/// que no piensan).
fn thinks(model: &str) -> bool {
    ["gemini-4", "gemini-3", "gemini-2.5"]
        .iter()
        .any(|p| model.starts_with(p))
}

impl ModelPort for GeminiModel {
    fn provider(&self) -> &str {
        crate::PROVIDER
    }

    fn capabilities(&self, model: &str) -> Capabilities {
        let model = strip(model);
        Capabilities {
            prompt_cache: true,
            parallel_tools: true,
            thinking: thinks(model),
            structured_output: true,
            ctx_window: 1_048_576,
            max_output: 65_536,
        }
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, PortError> {
        let (tx, rx) = futures_channel::oneshot::channel();
        let agent = self.agent.clone();
        let key = Arc::clone(&self.key);
        let url = format!("{}/v1beta/models?pageSize=1000", self.base_url);
        std::thread::Builder::new()
            .name("merlin-gemini-models".into())
            .spawn(move || {
                let _ = tx.send(list_models(&agent, &url, &key));
            })
            .map_err(|e| PortError::Other(format!("no se pudo lanzar el hilo HTTP: {e}")))?;
        rx.await
            .map_err(|_| PortError::Other("se perdió el hilo del catálogo".into()))?
    }

    async fn complete<S: ModelSink>(
        &self,
        req: &ModelRequest,
        sink: &mut S,
    ) -> Result<ModelResponse, PortError> {
        // `gemini/…` (ADR-0020, enmienda 1) o el id solo, por compatibilidad.
        let model = strip(&req.model);
        // El modelo va en la ruta: nada que pueda cambiarla.
        if model.is_empty()
            || !model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
        {
            return Err(PortError::Invalid(format!(
                "id de modelo inválido: {:?}",
                req.model
            )));
        }
        let body = request::encode(req, thinks(model))?;
        let url = format!(
            "{}/v1beta/models/{model}:streamGenerateContent?alt=sse",
            self.base_url
        );

        let (tx, mut rx) = unbounded();
        let agent = self.agent.clone();
        let key = Arc::clone(&self.key);
        std::thread::Builder::new()
            .name("merlin-gemini".into())
            .spawn(move || stream_http(&agent, &url, &key, &body, &tx))
            .map_err(|e| PortError::Other(format!("no se pudo lanzar el hilo HTTP: {e}")))?;

        let mut acc = Accumulator::default();
        while let Some(item) = std::future::poll_fn(|cx| Pin::new(&mut rx).poll_next(cx)).await {
            acc.push(item?, sink)?;
        }
        acc.finish()
    }
}

/// El id sin `gemini/`.
fn strip(model: &str) -> &str {
    model.strip_prefix("gemini/").unwrap_or(model)
}

/// `models.list`, solo los que generan contenido y sirven para chatear.
fn list_models(agent: &ureq::Agent, url: &str, key: &ApiKey) -> Result<Vec<ModelInfo>, PortError> {
    let resp = agent
        .get(url)
        .header("x-goog-api-key", &key.0)
        .call()
        .map_err(|e| transport_error(&e))?;
    let status = resp.status().as_u16();
    let reader = resp.into_body().into_reader();
    if status != 200 {
        let mut text = String::new();
        let _ = reader.take(MAX_ERROR_BODY).read_to_string(&mut text);
        let env: ErrorEnvelope = serde_json::from_str(&text).unwrap_or_default();
        return Err(from_api(status, &env.error));
    }
    let list: ModelList = serde_json::from_reader(reader)
        .map_err(|e| PortError::Other(format!("catálogo de gemini inválido: {e}")))?;
    let mut out: Vec<ModelInfo> = list
        .models
        .into_iter()
        .filter_map(|m| {
            let id = m.name.strip_prefix("models/").unwrap_or(&m.name).to_owned();
            let chat = m
                .supported_generation_methods
                .iter()
                .any(|g| g == "generateContent")
                && !NOT_CHAT.iter().any(|w| id.contains(w))
                && m.input_token_limit.is_none_or(|c| c >= MIN_CTX);
            chat.then(|| ModelInfo {
                id,
                owner: Some("Google".into()),
                ctx_window: m.input_token_limit,
            })
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/// Lo que no sirve para chatear con tools aunque genere contenido.
const NOT_CHAT: &[&str] = &[
    "embedding",
    "imagen",
    "image",
    "tts",
    "aqa",
    "audio",
    "veo",
    "live",
    "lyria",
    "deep-research",
    "computer-use",
    "transcribe",
    "nano-banana",
    "robotics",
];
const MIN_CTX: u32 = 16_384;

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelList {
    #[serde(default)]
    models: Vec<WireModel>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireModel {
    name: String,
    #[serde(default)]
    input_token_limit: Option<u32>,
    #[serde(default)]
    supported_generation_methods: Vec<String>,
}

type Chunks = UnboundedSender<Result<GenerateResponse, PortError>>;

fn stream_http(agent: &ureq::Agent, url: &str, key: &ApiKey, body: &[u8], tx: &Chunks) {
    let resp = match agent
        .post(url)
        .header("x-goog-api-key", &key.0)
        .header("content-type", "application/json")
        .send(body)
    {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.unbounded_send(Err(transport_error(&e)));
            return;
        }
    };
    let status = resp.status().as_u16();
    let reader = resp.into_body().into_reader();
    if status != 200 {
        let mut text = String::new();
        let _ = reader.take(MAX_ERROR_BODY).read_to_string(&mut text);
        let env: ErrorEnvelope = serde_json::from_str(&text).unwrap_or_default();
        let _ = tx.unbounded_send(Err(from_api(status, &env.error)));
        return;
    }
    for line in BufReader::new(reader).lines() {
        let item = match line {
            Ok(line) => match sse_data(&line) {
                Some(data) => serde_json::from_str(data)
                    .map_err(|e| PortError::Other(format!("fragmento de gemini inválido: {e}"))),
                None => continue,
            },
            Err(e) => Err(PortError::Unavailable(format!(
                "se cortó el stream de gemini: {e}"
            ))),
        };
        let stop = item.is_err();
        // Si el futuro se soltó, el canal está cerrado: se corta la conexión.
        if tx.unbounded_send(item).is_err() || stop {
            return;
        }
    }
}

fn transport_error(e: &ureq::Error) -> PortError {
    match e {
        ureq::Error::Timeout(_) => PortError::Timeout(0),
        other => PortError::Unavailable(format!("gemini: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_key_no_se_muestra() {
        let key = ApiKey::new("AIza-secreta").expect("key");
        assert_eq!(format!("{key:?}"), "ApiKey(***)");
        let model = GeminiModel::new(key);
        assert!(!format!("{model:?}").contains("secreta"));
        assert!(ApiKey::new("  ").is_err());
    }

    #[test]
    fn capacidades_por_familia() {
        let m = GeminiModel::new(ApiKey::new("k").expect("key"));
        assert!(m.capabilities("gemini-4-hydrogen").thinking);
        assert!(!m.capabilities("gemma-3").thinking);
        assert!(m.capabilities("gemini/gemini-4-hydrogen").thinking);
        assert_eq!(strip("gemini/gemini-4-neon"), "gemini-4-neon");
        assert_eq!(m.provider(), "gemini");
    }
}
