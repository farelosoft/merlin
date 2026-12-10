//! Formato JSON de las respuestas (snake_case). Solo los campos que usa el
//! adaptador; lo desconocido se ignora para tolerar campos nuevos.

use serde::Deserialize;
use serde_json::Value;

/// Un chunk del stream (`chat.completion.chunk`).
#[derive(Debug, Default, Deserialize)]
pub(crate) struct Chunk {
    #[serde(default)]
    pub choices: Vec<Choice>,
    #[serde(default)]
    pub usage: Option<WireUsage>,
    /// Error a mitad del stream (OpenRouter lo manda con HTTP 200).
    #[serde(default)]
    pub error: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct Choice {
    #[serde(default)]
    pub delta: Delta,
    #[serde(default)]
    pub finish_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct Delta {
    #[serde(default)]
    pub content: Option<String>,
    /// Groq, Cerebras y OpenRouter.
    #[serde(default)]
    pub reasoning: Option<String>,
    /// DeepSeek, vLLM y otros compatibles.
    #[serde(default)]
    pub reasoning_content: Option<String>,
    #[serde(default)]
    pub tool_calls: Vec<ToolCallDelta>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ToolCallDelta {
    /// Algunos servidores lo omiten cuando hay una sola tool.
    #[serde(default)]
    pub index: Option<u32>,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub function: Option<FunctionDelta>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct FunctionDelta {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub arguments: Option<String>,
}

#[derive(Debug, Default, Clone, Copy, Deserialize)]
pub(crate) struct WireUsage {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub prompt_tokens_details: Option<PromptDetails>,
}

#[derive(Debug, Default, Clone, Copy, Deserialize)]
pub(crate) struct PromptDetails {
    #[serde(default)]
    pub cached_tokens: u64,
    /// OpenRouter: tokens escritos en caché (Claude, Qwen).
    #[serde(default)]
    pub cache_write_tokens: u64,
}

/// Lo que se sabe de un error de la API, venga como objeto
/// (`{"message","type","code"}`) o como texto (`{"error":"…"}` de Ollama).
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ApiError {
    pub message: String,
    /// `type` o `code` textual (`insufficient_quota`, `rate_limit_exceeded`…).
    pub kind: String,
    /// `code` numérico, si vino.
    pub code: Option<u16>,
}

impl ApiError {
    pub(crate) fn from_value(v: &Value) -> Self {
        match v {
            Value::String(s) => Self {
                message: s.clone(),
                ..Self::default()
            },
            Value::Object(o) => {
                let text = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or_default();
                let code = o.get("code");
                let kind = code
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| text("type"));
                Self {
                    message: text("message").to_owned(),
                    kind: kind.to_owned(),
                    code: code
                        .and_then(Value::as_u64)
                        .and_then(|c| u16::try_from(c).ok()),
                }
            }
            _ => Self::default(),
        }
    }

    /// El cuerpo de una respuesta no 200: `{"error": …}`, o texto suelto.
    pub(crate) fn from_body(body: &str) -> Self {
        match serde_json::from_str::<Value>(body) {
            Ok(v) => v
                .get("error")
                .map(Self::from_value)
                .unwrap_or_else(|| Self {
                    message: v
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    ..Self::default()
                }),
            Err(_) => Self {
                message: body.trim().chars().take(300).collect(),
                ..Self::default()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errores_en_sus_tres_formas() {
        let e = ApiError::from_body(
            r#"{"error":{"message":"You exceeded your current quota","type":"insufficient_quota","code":"insufficient_quota"}}"#,
        );
        assert_eq!(e.kind, "insufficient_quota");
        assert_eq!(e.code, None);
        let e = ApiError::from_body(r#"{"error":{"message":"m","code":429}}"#);
        assert_eq!((e.code, e.kind.as_str()), (Some(429), ""));
        let e = ApiError::from_body(r#"{"error":"model 'x' not found"}"#);
        assert_eq!(e.message, "model 'x' not found");
        let e = ApiError::from_body("Bad Gateway\n");
        assert_eq!(e.message, "Bad Gateway");
    }
}
