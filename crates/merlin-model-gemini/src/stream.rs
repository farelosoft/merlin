//! Acumula los fragmentos del stream en una `ModelResponse` y emite deltas.
//!
//! Regla de las firmas: una parte con `thoughtSignature` queda como bloque
//! propio, con su firma, aunque sea texto vacío. Las partes sin firma del mismo
//! tipo y consecutivas se fusionan (son trozos del mismo texto).

use crate::request::SYNTHETIC_ID_PREFIX;
use crate::wire::{GenerateResponse, Part, UsageMetadata};
use merlin_domain::Usage;
use merlin_ports::{Content, ModelEvent, ModelResponse, ModelSink, PortError, StopReason};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Thinking,
}

#[derive(Debug, Default)]
pub(crate) struct Accumulator {
    content: Vec<Content>,
    open: Option<(Kind, String)>,
    finish: Option<String>,
    finish_message: Option<String>,
    blocked: Option<String>,
    usage: Option<UsageMetadata>,
    synthetic_ids: u32,
}

impl Accumulator {
    pub(crate) fn push<S: ModelSink>(
        &mut self,
        chunk: GenerateResponse,
        sink: &mut S,
    ) -> Result<(), PortError> {
        if let Some(err) = chunk.error {
            return Err(crate::error::from_api(err.code, &err));
        }
        // usageMetadata es acumulativo: vale el último.
        if chunk.usage_metadata.is_some() {
            self.usage = chunk.usage_metadata;
        }
        if let Some(reason) = chunk.prompt_feedback.and_then(|f| f.block_reason) {
            self.blocked = Some(reason);
        }
        let Some(cand) = chunk.candidates.into_iter().next() else {
            return Ok(());
        };
        for part in cand.content.map(|c| c.parts).unwrap_or_default() {
            self.part(part, sink);
        }
        if cand.finish_reason.is_some() {
            self.finish = cand.finish_reason;
            self.finish_message = cand.finish_message;
        }
        Ok(())
    }

    fn part<S: ModelSink>(&mut self, mut part: Part, sink: &mut S) {
        // Sellada como de Gemini (#148).
        part.thought_signature = part
            .thought_signature
            .take()
            .map(|s| merlin_ports::seal(crate::PROVIDER, &s));
        if let Some(fc) = part.function_call {
            self.close();
            let id = fc.id.unwrap_or_else(|| {
                self.synthetic_ids += 1;
                format!("{SYNTHETIC_ID_PREFIX}{}", self.synthetic_ids)
            });
            sink.on_event(ModelEvent::ToolUseStarted {
                id: &id,
                name: &fc.name,
            });
            let input_json = if fc.args.is_null() {
                "{}".to_owned()
            } else {
                fc.args.to_string()
            };
            self.content.push(Content::ToolUse {
                id,
                name: fc.name,
                input_json,
                signature: part.thought_signature,
            });
            return;
        }
        let kind = if part.thought {
            Kind::Thinking
        } else {
            Kind::Text
        };
        let text = part.text.unwrap_or_default();
        if !text.is_empty() {
            sink.on_event(match kind {
                Kind::Text => ModelEvent::TextDelta(&text),
                Kind::Thinking => ModelEvent::ThinkingDelta(&text),
            });
        }
        if part.thought_signature.is_some() {
            self.close();
            self.content.push(block(kind, text, part.thought_signature));
            return;
        }
        if text.is_empty() {
            return;
        }
        match &mut self.open {
            Some((k, buf)) if *k == kind => buf.push_str(&text),
            _ => {
                self.close();
                self.open = Some((kind, text));
            }
        }
    }

    fn close(&mut self) {
        if let Some((kind, text)) = self.open.take() {
            self.content.push(block(kind, text, None));
        }
    }

    pub(crate) fn finish(mut self) -> Result<ModelResponse, PortError> {
        self.close();
        let usage = self.usage.map(to_usage).unwrap_or_default();
        let has_tools = self
            .content
            .iter()
            .any(|c| matches!(c, Content::ToolUse { .. }));
        let stop = if self.blocked.is_some() {
            StopReason::Refusal
        } else {
            match self.finish.as_deref() {
                Some("STOP") if has_tools => StopReason::ToolUse,
                Some("STOP") => StopReason::EndTurn,
                Some("MAX_TOKENS" | "CONTINUATION") => StopReason::MaxTokens,
                Some(
                    "SAFETY" | "RECITATION" | "LANGUAGE" | "BLOCKLIST" | "PROHIBITED_CONTENT"
                    | "SPII",
                ) => StopReason::Refusal,
                Some(other) => {
                    let detail = self
                        .finish_message
                        .map(|m| format!(": {m}"))
                        .unwrap_or_default();
                    return Err(PortError::Other(format!(
                        "gemini terminó con {other}{detail}"
                    )));
                }
                None => {
                    return Err(PortError::Unavailable(
                        "el stream de gemini se cortó sin finishReason".into(),
                    ));
                }
            }
        };
        Ok(ModelResponse {
            content: self.content,
            stop,
            usage,
        })
    }
}

fn block(kind: Kind, text: String, signature: Option<String>) -> Content {
    match kind {
        Kind::Text => Content::Text { text, signature },
        Kind::Thinking => Content::Thinking { text, signature },
    }
}

/// `input` excluye lo servido desde caché; `output` incluye el pensamiento
/// (se factura como salida).
fn to_usage(u: UsageMetadata) -> Usage {
    Usage {
        input: u
            .prompt_token_count
            .saturating_sub(u.cached_content_token_count)
            .saturating_add(u.tool_use_prompt_token_count),
        output: u
            .candidates_token_count
            .saturating_add(u.thoughts_token_count),
        cache_read: u.cached_content_token_count,
        cache_write: 0,
    }
}

/// Recorre un cuerpo SSE completo (para tests y fixtures).
#[cfg(test)]
pub(crate) fn parse_sse<S: ModelSink>(
    body: &str,
    sink: &mut S,
) -> Result<ModelResponse, PortError> {
    let mut acc = Accumulator::default();
    for line in body.lines() {
        if let Some(data) = sse_data(line) {
            let chunk = serde_json::from_str(data)
                .map_err(|e| PortError::Other(format!("fragmento inválido: {e}")))?;
            acc.push(chunk, sink)?;
        }
    }
    acc.finish()
}

/// El JSON de una línea `data: …` del SSE; `None` para comentarios y vacías.
pub(crate) fn sse_data(line: &str) -> Option<&str> {
    let data = line.strip_prefix("data:")?.trim();
    (!data.is_empty() && data != "[DONE]").then_some(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(json: &str) -> String {
        format!("data: {json}\r\n\r\n")
    }

    #[test]
    fn texto_y_pensamiento_se_fusionan_y_la_firma_queda_aparte() {
        let body = [
            chunk(r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"pienso ","thought":true}]}}],"usageMetadata":{"promptTokenCount":10}}"#),
            chunk(r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"más","thought":true}]}}]}"#),
            chunk(r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"Hola "}]}}]}"#),
            chunk(r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"mundo"}]}}]}"#),
            chunk(r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"","thoughtSignature":"S1"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":100,"cachedContentTokenCount":60,"candidatesTokenCount":5,"thoughtsTokenCount":7}}"#),
        ]
        .concat();
        let mut sink: Vec<String> = Vec::new();
        let r = parse_sse(&body, &mut sink).expect("respuesta");
        assert_eq!(
            sink,
            [
                "thinking:pienso ",
                "thinking:más",
                "text:Hola ",
                "text:mundo"
            ]
        );
        assert_eq!(
            r.content,
            [
                Content::Thinking {
                    text: "pienso más".into(),
                    signature: None
                },
                Content::Text {
                    text: "Hola mundo".into(),
                    signature: None
                },
                Content::Text {
                    text: String::new(),
                    signature: Some("gemini:S1".into())
                },
            ]
        );
        assert_eq!(r.stop, StopReason::EndTurn);
        assert_eq!(
            r.usage,
            Usage {
                input: 40,
                output: 12,
                cache_read: 60,
                cache_write: 0
            }
        );
    }

    #[test]
    fn llamadas_paralelas_conservan_la_firma_solo_en_la_primera() {
        let body = chunk(
            r#"{"candidates":[{"content":{"role":"model","parts":[
                {"functionCall":{"id":"a","name":"fs.read","args":{"path":"x"}},"thoughtSignature":"S"},
                {"functionCall":{"name":"grep","args":{"pattern":"y"}}}
            ]},"finishReason":"STOP"}]}"#
                .replace('\n', " ")
                .as_str(),
        );
        let mut sink: Vec<String> = Vec::new();
        let r = parse_sse(&body, &mut sink).expect("respuesta");
        assert_eq!(r.stop, StopReason::ToolUse);
        assert_eq!(sink, ["tool:a:fs.read", "tool:merlin-fc-1:grep"]);
        assert_eq!(
            r.content,
            [
                Content::ToolUse {
                    id: "a".into(),
                    name: "fs.read".into(),
                    input_json: r#"{"path":"x"}"#.into(),
                    signature: Some("gemini:S".into())
                },
                Content::ToolUse {
                    id: "merlin-fc-1".into(),
                    name: "grep".into(),
                    input_json: r#"{"pattern":"y"}"#.into(),
                    signature: None
                },
            ]
        );
    }

    #[test]
    fn finales_y_errores() {
        let mut sink: Vec<String> = Vec::new();
        let r = |reason: &str, sink: &mut Vec<String>| {
            parse_sse(
                &chunk(&format!(
                    r#"{{"candidates":[{{"content":{{"parts":[{{"text":"x"}}]}},"finishReason":"{reason}"}}]}}"#
                )),
                sink,
            )
        };
        assert_eq!(
            r("MAX_TOKENS", &mut sink).expect("ok").stop,
            StopReason::MaxTokens
        );
        assert_eq!(
            r("SAFETY", &mut sink).expect("ok").stop,
            StopReason::Refusal
        );
        assert!(
            matches!(r("MISSING_THOUGHT_SIGNATURE", &mut sink), Err(PortError::Other(m)) if m.contains("MISSING_THOUGHT_SIGNATURE"))
        );
        let cut = parse_sse(
            &chunk(r#"{"candidates":[{"content":{"parts":[{"text":"x"}]}}]}"#),
            &mut sink,
        );
        assert!(matches!(cut, Err(PortError::Unavailable(_))));
        let blocked = parse_sse(
            &chunk(r#"{"promptFeedback":{"blockReason":"SAFETY"}}"#),
            &mut sink,
        );
        assert!(matches!(
            blocked,
            Ok(ModelResponse {
                stop: StopReason::Refusal,
                ..
            })
        ));
        let err = parse_sse(
            &chunk(r#"{"error":{"code":503,"message":"sobrecargado","status":"UNAVAILABLE"}}"#),
            &mut sink,
        );
        assert!(matches!(err, Err(PortError::Unavailable(_))));
    }

    // Respuestas reales grabadas con scripts/gemini-record.sh (gemini-4-hydrogen).

    #[test]
    fn fixture_real_texto_con_pensamiento() {
        let mut sink: Vec<String> = Vec::new();
        let r = parse_sse(include_str!("../tests/fixtures/texto.sse"), &mut sink).expect("fixture");
        assert_eq!(r.stop, StopReason::EndTurn);
        assert!(sink.first().is_some_and(|e| e.starts_with("thinking:")));
        assert!(
            matches!(&r.content[0], Content::Thinking { text, signature: None } if !text.is_empty())
        );
        assert!(
            matches!(&r.content[1], Content::Text { text, signature: None } if text.contains("armadillo"))
        );
        // La firma llega sola, en una parte de texto vacía al final.
        assert!(
            matches!(&r.content[2], Content::Text { text, signature: Some(_) } if text.is_empty())
        );
        assert_eq!(r.content.len(), 3);
        assert_eq!(
            r.usage,
            Usage {
                input: 45,
                output: 65 + 332,
                cache_read: 0,
                cache_write: 0
            }
        );
    }

    #[test]
    fn fixture_real_tools_en_paralelo() {
        let mut sink: Vec<String> = Vec::new();
        let r = parse_sse(include_str!("../tests/fixtures/tools.sse"), &mut sink).expect("fixture");
        assert_eq!(r.stop, StopReason::ToolUse);
        assert_eq!(
            r.content.len(),
            2,
            "la parte vacía final sin firma se descarta"
        );
        let calls: Vec<(&str, bool)> = r
            .content
            .iter()
            .filter_map(|c| match c {
                Content::ToolUse {
                    input_json,
                    signature,
                    ..
                } => Some((input_json.as_str(), signature.is_some())),
                _ => None,
            })
            .collect();
        assert_eq!(
            calls,
            [
                (r#"{"path":"a.txt"}"#, true),
                (r#"{"path":"b.txt"}"#, false)
            ]
        );
        assert_eq!(r.usage.output, 33 + 64);
    }

    #[test]
    fn lineas_sse() {
        assert_eq!(sse_data("data: {}"), Some("{}"));
        assert_eq!(sse_data("data:{\"a\":1}"), Some("{\"a\":1}"));
        assert_eq!(sse_data(": keep-alive"), None);
        assert_eq!(sse_data("data: [DONE]"), None);
        assert_eq!(sse_data(""), None);
    }
}
