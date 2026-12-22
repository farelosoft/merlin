//! Lee el NDJSON de `--output-format stream-json`: deltas en vivo, la cuota
//! y el resultado final.

use merlin_domain::Usage;
use merlin_ports::{Content, ModelEvent, ModelResponse, ModelSink, PortError, StopReason};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Line {
    StreamEvent {
        event: Event,
    },
    RateLimitEvent {
        rate_limit_info: RateLimit,
    },
    Result(Box<Outcome>),
    /// `system`, `assistant`, `user` y lo que agregue una versión nueva.
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Event {
    MessageStart {
        message: MessageId,
    },
    ContentBlockStart,
    ContentBlockDelta {
        delta: Delta,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MessageId {
    id: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Delta {
    #[serde(rename = "input_json_delta")]
    InputJson { partial_json: String },
    #[serde(rename = "thinking_delta")]
    Thinking { thinking: String },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RateLimit {
    status: String,
    /// Segundos Unix.
    #[serde(default)]
    resets_at: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Outcome {
    #[serde(default)]
    is_error: bool,
    #[serde(default)]
    subtype: String,
    #[serde(default)]
    result: Option<String>,
    #[serde(default)]
    api_error_status: Option<u16>,
    #[serde(default)]
    structured_output: Option<Answer>,
    #[serde(default)]
    usage: WireUsage,
}

#[derive(Debug, Deserialize)]
struct Answer {
    text: String,
    #[serde(default)]
    actions: Vec<Action>,
}

#[derive(Debug, Deserialize)]
struct Action {
    name: String,
    input: Value,
}

#[derive(Debug, Default, Deserialize)]
struct WireUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
}

#[derive(Debug, Default)]
pub(crate) struct Accumulator {
    message: String,
    /// El JSON parcial de la respuesta, para mostrar `text` en vivo.
    json: String,
    shown: usize,
    /// Cuota rechazada, con la hora en que vuelve (ms Unix).
    rejected: Option<Option<u64>>,
}

impl Accumulator {
    /// `Some` cuando llegó el resultado final.
    pub fn push<S: ModelSink>(
        &mut self,
        line: Line,
        sink: &mut S,
    ) -> Result<Option<ModelResponse>, PortError> {
        match line {
            Line::StreamEvent { event } => self.event(event, sink),
            Line::RateLimitEvent { rate_limit_info: r } => {
                self.rejected =
                    (r.status == "rejected").then(|| r.resets_at.map(|s| s.saturating_mul(1000)));
            }
            Line::Result(r) => return self.finish(*r, sink).map(Some),
            Line::Other => {}
        }
        Ok(None)
    }

    fn event<S: ModelSink>(&mut self, event: Event, sink: &mut S) {
        match event {
            Event::MessageStart { message } => self.message = message.id,
            Event::ContentBlockStart => {
                self.json.clear();
                self.shown = 0;
            }
            Event::ContentBlockDelta {
                delta: Delta::InputJson { partial_json },
            } => {
                self.json.push_str(&partial_json);
                let text = partial_text(&self.json);
                if let Some(new) = text.get(self.shown..).filter(|n| !n.is_empty()) {
                    sink.on_event(ModelEvent::TextDelta(new));
                    self.shown = text.len();
                }
            }
            Event::ContentBlockDelta {
                delta: Delta::Thinking { thinking },
            } => sink.on_event(ModelEvent::ThinkingDelta(&thinking)),
            Event::ContentBlockDelta { .. } | Event::Other => {}
        }
    }

    fn finish<S: ModelSink>(&self, r: Outcome, sink: &mut S) -> Result<ModelResponse, PortError> {
        if r.is_error || r.subtype != "success" {
            return Err(self.error(&r));
        }
        let Some(answer) = r.structured_output else {
            return Err(PortError::Unavailable(
                "claude-cli: la respuesta llegó sin el JSON acordado".into(),
            ));
        };
        let mut content = Vec::with_capacity(1 + answer.actions.len());
        if !answer.text.is_empty() {
            content.push(Content::Text {
                text: answer.text,
                signature: None,
            });
        }
        let stop = if answer.actions.is_empty() {
            StopReason::EndTurn
        } else {
            StopReason::ToolUse
        };
        for (i, a) in answer.actions.into_iter().enumerate() {
            // El id del mensaje es único: no choca con el de otro paso.
            let id = format!("{}-{i}", self.message);
            sink.on_event(ModelEvent::ToolUseStarted {
                id: &id,
                name: &a.name,
            });
            content.push(Content::ToolUse {
                id,
                name: a.name,
                input_json: a.input.to_string(),
                signature: None,
            });
        }
        Ok(ModelResponse {
            content,
            stop,
            usage: Usage {
                input: r.usage.input_tokens,
                output: r.usage.output_tokens,
                cache_read: r.usage.cache_read_input_tokens,
                cache_write: r.usage.cache_creation_input_tokens,
            },
        })
    }

    fn error(&self, r: &Outcome) -> PortError {
        if let Some(until_ms) = self.rejected {
            return PortError::QuotaExhausted { until_ms };
        }
        let text = r.result.as_deref().unwrap_or(&r.subtype);
        let msg = format!("claude-cli: {}", merlin_domain::redact(text));
        let low = text.to_ascii_lowercase();
        match r.api_error_status {
            Some(401 | 403) => return login(),
            Some(404) => return PortError::NotFound(msg),
            Some(413) => return PortError::TooLarge(msg),
            Some(429) => return PortError::QuotaExhausted { until_ms: None },
            Some(500..) => return PortError::Unavailable(msg),
            _ => {}
        }
        if low.contains("/login") || low.contains("not logged in") {
            login()
        } else if low.contains("prompt is too long") {
            PortError::TooLarge(msg)
        } else if low.contains("limit reached") || low.contains("hit your") {
            PortError::QuotaExhausted { until_ms: None }
        } else {
            PortError::Other(msg)
        }
    }
}

fn login() -> PortError {
    PortError::Unauthorized(
        "claude-cli: el binario `claude` no tiene una sesión válida; ábrelo y usa /login".into(),
    )
}

/// Lo que ya se puede mostrar de `{"text": "…` a medio llegar. Vacío si el
/// primer campo no es `text`.
fn partial_text(json: &str) -> String {
    let Some(rest) = json
        .trim_start()
        .strip_prefix('{')
        .and_then(|r| r.trim_start().strip_prefix("\"text\""))
        .and_then(|r| r.trim_start().strip_prefix(':'))
        .and_then(|r| r.trim_start().strip_prefix('"'))
    else {
        return String::new();
    };
    // Hasta la comilla de cierre o el último escape completo.
    let bytes = rest.as_bytes();
    let mut end = 0;
    while end < bytes.len() && bytes[end] != b'"' {
        let step = match (bytes[end], bytes.get(end + 1)) {
            (b'\\', Some(b'u')) => 6,
            (b'\\', _) => 2,
            _ => 1,
        };
        if end + step > bytes.len() {
            break;
        }
        end += step;
    }
    let decode = |to: usize| {
        rest.get(..to)
            .and_then(|s| serde_json::from_str::<String>(&format!("\"{s}\"")).ok())
    };
    // Medio par sustituto (`\ud83d` sin su pareja): se espera al resto.
    decode(end)
        .or_else(|| end.checked_sub(6).and_then(decode))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(lines: &str) -> (Result<Option<ModelResponse>, PortError>, Vec<String>) {
        let mut acc = Accumulator::default();
        let mut sink = Vec::new();
        for l in lines.lines() {
            match acc.push(serde_json::from_str(l).expect("línea"), &mut sink) {
                Ok(None) => {}
                done => return (done, sink),
            }
        }
        (Ok(None), sink)
    }

    #[test]
    fn respuesta_real_con_una_accion() {
        let (r, sink) = run(include_str!("../tests/fixtures/accion.ndjson"));
        let r = r.expect("ok").expect("resultado");
        assert_eq!(r.stop, StopReason::ToolUse);
        assert_eq!(r.usage.output, 107);
        assert!(matches!(&r.content[1],
            Content::ToolUse { name, input_json, .. }
                if name == "fs.read" && input_json == r#"{"path":"src/main.rs"}"#));
        assert_eq!(sink[0], "text:Le");
        assert!(sink.last().is_some_and(|s| s.ends_with(":fs.read")));
    }

    #[test]
    fn cuota_con_la_hora_en_que_vuelve() {
        let (r, _) = run(concat!(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1797964800}}"#,
            "\n",
            r#"{"type":"result","subtype":"success","is_error":true,"result":"You've hit your limit"}"#
        ));
        assert!(matches!(
            r,
            Err(PortError::QuotaExhausted {
                until_ms: Some(1_797_964_800_000)
            })
        ));
    }

    #[test]
    fn errores_con_su_causa() {
        let err = |extra: &str| {
            run(&format!(
                r#"{{"type":"result","subtype":"success","is_error":true,{extra}}}"#
            ))
            .0
            .expect_err("error")
        };
        assert!(matches!(
            err(r#""result":"Not logged in · Please run /login""#),
            PortError::Unauthorized(_)
        ));
        assert!(matches!(
            err(r#""result":"x","api_error_status":529"#),
            PortError::Unavailable(_)
        ));
        assert!(matches!(
            err(r#""result":"Prompt is too long""#),
            PortError::TooLarge(_)
        ));
        let (r, _) = run(r#"{"type":"result","subtype":"success","result":"hola"}"#);
        assert!(r.expect_err("sin JSON").is_retryable());
    }

    #[test]
    fn texto_parcial_por_cada_corte() {
        let full = r#"{"text": "ñ \"a\"\n\ud83d\ude00 fin", "actions": []}"#;
        let want = "ñ \"a\"\n😀 fin";
        for (i, _) in full.char_indices() {
            let got = partial_text(&full[..i]);
            assert!(want.starts_with(&got), "corte {i}: {got:?}");
        }
        assert_eq!(partial_text(full), want);
        assert_eq!(partial_text(r#"{"actions": ["#), "");
    }
}
