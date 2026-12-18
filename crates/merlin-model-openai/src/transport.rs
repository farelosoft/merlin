//! HTTP con streaming: un hilo lee el SSE con ureq (bloqueante) y pasa los
//! chunks al futuro por un canal. Soltar el futuro cierra el canal; el hilo
//! lo nota en el siguiente chunk y corta la conexión.

use crate::dialect::{Dialect, is_chat};
use crate::error::{duration_ms, from_http};
use crate::key::ApiKey;
use crate::pace::Pace;
use crate::request::{self, tool_names};
use crate::stream::{Accumulator, sse_data};
use crate::wire::{ApiError, Chunk};
use futures_channel::mpsc::{UnboundedSender, unbounded};
use futures_channel::oneshot;
use futures_core::Stream;
use merlin_ports::{
    Capabilities, ModelInfo, ModelPort, ModelRequest, ModelResponse, ModelSink, PortError,
};
use serde::Deserialize;
use std::io::{BufRead, BufReader, Read};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Cuerpo de error leído como mucho (los errores reales son de pocos KB).
const MAX_ERROR_BODY: u64 = 64 * 1024;

/// Adaptador Chat Completions para un dialecto. Barato de clonar por dentro.
#[derive(Debug)]
pub struct OpenAiModel {
    dialect: &'static Dialect,
    key: Option<Arc<ApiKey>>,
    base: String,
    url: String,
    agent: ureq::Agent,
    /// Ritmo por minuto del dialecto que lo informa (#201).
    pace: Arc<Pace>,
}

impl OpenAiModel {
    /// Con la URL base del dialecto.
    pub fn new(dialect: &'static Dialect, key: Option<ApiKey>) -> Self {
        Self::with_base_url(dialect, key, dialect.base_url)
    }

    /// Con la key del entorno o del llavero (ver [`ApiKey::for_dialect`]).
    pub fn from_env(dialect: &'static Dialect) -> Result<Self, PortError> {
        Ok(Self::new(dialect, ApiKey::for_dialect(dialect)?))
    }

    /// Otra raíz: un servidor local (`http://localhost:11434/v1`), un proxy o
    /// un test. Sin `/chat/completions`.
    pub fn with_base_url(
        dialect: &'static Dialect,
        key: Option<ApiKey>,
        base_url: impl AsRef<str>,
    ) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(30)))
            // Con razonamiento largo el primer byte puede tardar.
            .timeout_recv_response(Some(Duration::from_secs(600)))
            .build();
        let base = base_url.as_ref().trim_end_matches('/').to_owned();
        Self {
            dialect,
            key: key.map(Arc::new),
            url: format!("{base}/chat/completions"),
            base,
            agent: config.into(),
            pace: Arc::default(),
        }
    }
}

impl ModelPort for OpenAiModel {
    fn provider(&self) -> &str {
        self.dialect.id
    }

    fn capabilities(&self, model: &str) -> Capabilities {
        self.dialect.capabilities(self.dialect.strip(model)).0
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, PortError> {
        let (tx, rx) = oneshot::channel();
        let job = self.job(format!("{}{}", self.base, self.dialect.catalog_path));
        std::thread::Builder::new()
            .name(format!("merlin-{}-models", self.dialect.id))
            .spawn(move || {
                let _ = tx.send(job.models());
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
        let model = self.dialect.strip(&req.model);
        if model.trim().is_empty() || model.chars().any(char::is_control) {
            return Err(PortError::Invalid(format!(
                "id de modelo inválido: {:?}",
                req.model
            )));
        }
        let names = tool_names(req)?;
        let body = request::encode(req, model, self.dialect)?;
        if self.dialect.minute_remaining.is_some()
            && let Some(wait) = self.pace.admit(Instant::now())
        {
            // Mandarla daría 429 y gastaría un intento.
            return Err(PortError::RateLimited {
                retry_after_ms: u64::try_from(wait.as_millis()).unwrap_or(u64::MAX).max(1),
            });
        }

        let (tx, mut rx) = unbounded();
        let job = self.job(self.url.clone());
        std::thread::Builder::new()
            .name(format!("merlin-{}", self.dialect.id))
            .spawn(move || job.run(&body, &tx))
            .map_err(|e| PortError::Other(format!("no se pudo lanzar el hilo HTTP: {e}")))?;

        let mut acc = Accumulator::new(self.dialect.id, &names);
        while let Some(item) = std::future::poll_fn(|cx| Pin::new(&mut rx).poll_next(cx)).await {
            acc.push(item?, sink)?;
        }
        acc.finish(sink)
    }
}

impl OpenAiModel {
    fn job(&self, url: String) -> Job {
        Job {
            agent: self.agent.clone(),
            url,
            key: self.key.clone(),
            dialect: self.dialect,
            pace: Arc::clone(&self.pace),
        }
    }
}

type Chunks = UnboundedSender<Result<Chunk, PortError>>;

struct Job {
    agent: ureq::Agent,
    url: String,
    key: Option<Arc<ApiKey>>,
    dialect: &'static Dialect,
    pace: Arc<Pace>,
}

impl Job {
    /// Error de una respuesta no 200, con la espera o la cuota de las
    /// cabeceras.
    fn status_error(&self, resp: ureq::http::Response<ureq::Body>) -> PortError {
        let id = self.dialect.id;
        let status = resp.status().as_u16();
        let header = |h: &str| resp.headers().get(h).and_then(|v| v.to_str().ok());
        let retry = self
            .dialect
            .retry_headers
            .iter()
            .find_map(|h| header(h).and_then(duration_ms));
        let quota_until = match self.dialect.quota {
            Some(q) if status == 429 && header(q.remaining).is_some_and(|v| v.trim() == "0") => {
                Some(
                    header(q.reset)
                        .and_then(duration_ms)
                        .map(|ms| now_ms().saturating_add(ms)),
                )
            }
            _ => None,
        };
        let mut text = String::new();
        let _ = resp
            .into_body()
            .into_reader()
            .take(MAX_ERROR_BODY)
            .read_to_string(&mut text);
        let err = ApiError::from_body(&text);
        // «per day» / «per-day»: la cuota del día, no la del minuto.
        let daily = status == 429 && {
            let m = err.message.to_ascii_lowercase();
            m.contains("per day") || m.contains("per-day")
        };
        match quota_until {
            Some(until_ms) => PortError::QuotaExhausted { until_ms },
            None if daily => PortError::QuotaExhausted {
                until_ms: self
                    .dialect
                    .quota_resets_at_utc_midnight
                    .then(|| next_utc_midnight(now_ms())),
            },
            None => from_http(id, status, &err, retry),
        }
    }

    fn authed(
        &self,
        req: ureq::RequestBuilder<ureq::typestate::WithoutBody>,
    ) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        match &self.key {
            Some(key) => req.header("authorization", &format!("Bearer {}", key.0)),
            None => req,
        }
    }

    fn models(&self) -> Result<Vec<ModelInfo>, PortError> {
        let id = self.dialect.id;
        let resp = self
            .authed(self.agent.get(&self.url))
            .call()
            .map_err(|e| transport_error(id, &e))?;
        if resp.status().as_u16() != 200 {
            return Err(self.status_error(resp));
        }
        // El catálogo de OpenRouter pasa de 1 MB: se lee del stream.
        let list: ModelList = serde_json::from_reader(resp.into_body().into_reader())
            .map_err(|e| PortError::Other(format!("catálogo de {id} inválido: {e}")))?;
        let mut out: Vec<ModelInfo> = list
            .data
            .into_iter()
            .filter_map(|m| {
                let known = self.dialect.capabilities(&m.id);
                let ctx = m
                    .context_window
                    .or(m.context_length)
                    .or(known.1.then_some(known.0.ctx_window));
                let tools = m
                    .supported_parameters
                    .as_ref()
                    .is_none_or(|p| p.iter().any(|x| x == "tools"));
                let wanted = self
                    .dialect
                    .catalog_suffix
                    .is_none_or(|s| m.id.ends_with(s));
                (m.active.unwrap_or(true) && tools && wanted && is_chat(&m.id, ctx)).then(|| {
                    ModelInfo {
                        id: m.id,
                        owner: m.owned_by.filter(|o| !o.is_empty()),
                        ctx_window: ctx,
                    }
                })
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }

    fn run(&self, body: &[u8], tx: &Chunks) {
        let id = self.dialect.id;
        let mut post = self
            .agent
            .post(&self.url)
            .header("content-type", "application/json")
            .header("accept", "text/event-stream");
        if let Some(key) = &self.key {
            post = post.header("authorization", &format!("Bearer {}", key.0));
        }
        let resp = match post.send(body) {
            Ok(r) => r,
            Err(e) => {
                let _ = tx.unbounded_send(Err(transport_error(id, &e)));
                return;
            }
        };
        if resp.status().as_u16() != 200 {
            let _ = tx.unbounded_send(Err(self.status_error(resp)));
            return;
        }
        if let Some(left) = self
            .dialect
            .minute_remaining
            .and_then(|h| resp.headers().get(h))
            .and_then(|v| v.to_str().ok())
        {
            self.pace.remaining(left, Instant::now());
        }
        let reader = resp.into_body().into_reader();
        for line in BufReader::new(reader).lines() {
            let item = match line {
                Ok(line) => match sse_data(&line) {
                    Some(data) => serde_json::from_str(data)
                        .map_err(|e| PortError::Other(format!("chunk de {id} inválido: {e}"))),
                    None => continue,
                },
                Err(e) => Err(PortError::Unavailable(format!(
                    "se cortó el stream de {id}: {e}"
                ))),
            };
            let stop = item.is_err();
            // Si el futuro se soltó, el canal está cerrado: se corta la conexión.
            if tx.unbounded_send(item).is_err() || stop {
                return;
            }
        }
    }
}

/// `GET /models`: `{"data":[{"id","owned_by","context_window","active"}]}`.
#[derive(Debug, Deserialize)]
struct ModelList {
    #[serde(default)]
    data: Vec<WireModel>,
}

#[derive(Debug, Deserialize)]
struct WireModel {
    id: String,
    #[serde(default)]
    owned_by: Option<String>,
    /// Groq.
    #[serde(default)]
    context_window: Option<u32>,
    /// OpenRouter (Groq manda los dos).
    #[serde(default)]
    context_length: Option<u32>,
    #[serde(default)]
    active: Option<bool>,
    /// OpenRouter: sin `tools` no sirve para el agente.
    #[serde(default)]
    supported_parameters: Option<Vec<String>>,
}

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

fn next_utc_midnight(now_ms: u64) -> u64 {
    (now_ms / DAY_MS + 1) * DAY_MS
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn transport_error(id: &str, e: &ureq::Error) -> PortError {
    match e {
        ureq::Error::Timeout(_) => PortError::Timeout(0),
        other => PortError::Unavailable(format!("{id}: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialect::GENERIC;

    #[test]
    fn la_key_no_se_muestra() {
        let key = ApiKey::new("sk-secreta").expect("key");
        assert_eq!(format!("{key:?}"), "ApiKey(***)");
        let model = OpenAiModel::new(&GENERIC, Some(key));
        assert!(!format!("{model:?}").contains("secreta"));
        assert!(ApiKey::new("  ").is_err());
        assert_eq!(model.provider(), "openai");
        assert_eq!(model.url, "https://api.openai.com/v1/chat/completions");
    }
}
