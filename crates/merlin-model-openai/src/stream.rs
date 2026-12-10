//! Acumula los chunks del stream en una `ModelResponse` y emite deltas.
//!
//! Las tool calls llegan en pedazos: el primero trae `index`, `id` y
//! `name`; los siguientes, solo trozos de `arguments` con el mismo `index`.
//! Varias tools pueden intercalarse. Se acumulan por `index` y se cierran al
//! final, en el orden en que empezaron.

use crate::error::from_stream;
use crate::wire::{ApiError, Chunk, ToolCallDelta, WireUsage};
use merlin_domain::Usage;
use merlin_ports::{Content, ModelEvent, ModelResponse, ModelSink, PortError, StopReason};
use std::collections::HashMap;

#[derive(Debug, Default)]
struct Call {
    index: u32,
    id: String,
    name: String,
    args: String,
    started: bool,
}

#[derive(Debug)]
pub(crate) struct Accumulator<'n> {
    provider: &'static str,
    /// Nombre en la API → nombre en merlin.
    names: &'n HashMap<String, String>,
    reasoning: String,
    text: String,
    calls: Vec<Call>,
    finish: Option<String>,
    usage: Option<WireUsage>,
}

impl<'n> Accumulator<'n> {
    pub(crate) fn new(provider: &'static str, names: &'n HashMap<String, String>) -> Self {
        Self {
            provider,
            names,
            reasoning: String::new(),
            text: String::new(),
            calls: Vec::new(),
            finish: None,
            usage: None,
        }
    }

    pub(crate) fn push<S: ModelSink>(
        &mut self,
        chunk: Chunk,
        sink: &mut S,
    ) -> Result<(), PortError> {
        if let Some(err) = &chunk.error {
            return Err(from_stream(self.provider, &ApiError::from_value(err)));
        }
        if chunk.usage.is_some() {
            self.usage = chunk.usage;
        }
        let Some(choice) = chunk.choices.into_iter().next() else {
            return Ok(());
        };
        let delta = choice.delta;
        for r in [delta.reasoning, delta.reasoning_content]
            .into_iter()
            .flatten()
        {
            if !r.is_empty() {
                sink.on_event(ModelEvent::ThinkingDelta(&r));
                self.reasoning.push_str(&r);
            }
        }
        if let Some(t) = delta.content
            && !t.is_empty()
        {
            sink.on_event(ModelEvent::TextDelta(&t));
            self.text.push_str(&t);
        }
        for tc in delta.tool_calls {
            self.tool_delta(tc, sink);
        }
        if let Some(reason) = choice.finish_reason {
            if reason == "error" {
                return Err(PortError::Other(format!(
                    "{} cortó la respuesta con finish_reason \"error\"",
                    self.provider
                )));
            }
            self.finish = Some(reason);
        }
        Ok(())
    }

    fn tool_delta<S: ModelSink>(&mut self, tc: ToolCallDelta, sink: &mut S) {
        let id = tc.id.filter(|s| !s.is_empty());
        // Sin `index` (servidores que lo omiten): un id nuevo abre otra
        // llamada; si no, el trozo es de la última.
        let index = tc.index.unwrap_or_else(|| match (&id, self.calls.last()) {
            (Some(id), Some(last)) if last.id != *id && !last.id.is_empty() => last.index + 1,
            (_, Some(last)) => last.index,
            (_, None) => 0,
        });
        let pos = match self.calls.iter().position(|c| c.index == index) {
            Some(p) => p,
            None => {
                self.calls.push(Call {
                    index,
                    ..Call::default()
                });
                self.calls.len() - 1
            }
        };
        let names = self.names;
        let call = &mut self.calls[pos];
        if let Some(id) = id
            && call.id.is_empty()
        {
            call.id = id;
        }
        if let Some(f) = tc.function {
            if let Some(name) = f.name.filter(|n| !n.is_empty())
                && call.name.is_empty()
            {
                call.name = names.get(&name).cloned().unwrap_or(name);
            }
            if let Some(a) = f.arguments {
                call.args.push_str(&a);
            }
        }
        if !call.started && !call.id.is_empty() && !call.name.is_empty() {
            call.started = true;
            sink.on_event(ModelEvent::ToolUseStarted {
                id: &call.id,
                name: &call.name,
            });
        }
    }

    pub(crate) fn finish<S: ModelSink>(self, sink: &mut S) -> Result<ModelResponse, PortError> {
        let mut content = Vec::with_capacity(2 + self.calls.len());
        if !self.reasoning.is_empty() {
            content.push(Content::Thinking {
                text: self.reasoning,
                signature: None,
            });
        }
        if !self.text.is_empty() {
            content.push(Content::Text {
                text: self.text,
                signature: None,
            });
        }
        let has_tools = !self.calls.is_empty();
        for mut call in self.calls {
            if call.name.is_empty() {
                return Err(PortError::Other(format!(
                    "{} pidió una tool sin nombre",
                    self.provider
                )));
            }
            if call.id.is_empty() {
                call.id = format!("call_{}", call.index);
            }
            if !call.started {
                sink.on_event(ModelEvent::ToolUseStarted {
                    id: &call.id,
                    name: &call.name,
                });
            }
            content.push(Content::ToolUse {
                id: call.id,
                name: call.name,
                input_json: if call.args.trim().is_empty() {
                    "{}".to_owned()
                } else {
                    call.args
                },
                signature: None,
            });
        }
        let stop = match self.finish.as_deref() {
            Some("length") => StopReason::MaxTokens,
            Some("content_filter") => StopReason::Refusal,
            Some(_) if has_tools => StopReason::ToolUse,
            Some(_) => StopReason::EndTurn,
            None => {
                return Err(PortError::Unavailable(format!(
                    "el stream de {} se cortó sin finish_reason",
                    self.provider
                )));
            }
        };
        Ok(ModelResponse {
            content,
            stop,
            usage: self.usage.map(to_usage).unwrap_or_default(),
        })
    }
}

/// `input` excluye lo servido desde caché y lo escrito en ella;
/// `completion_tokens` ya incluye el razonamiento.
fn to_usage(u: WireUsage) -> Usage {
    let d = u.prompt_tokens_details.unwrap_or_default();
    Usage {
        input: u
            .prompt_tokens
            .saturating_sub(d.cached_tokens)
            .saturating_sub(d.cache_write_tokens),
        output: u.completion_tokens,
        cache_read: d.cached_tokens,
        cache_write: d.cache_write_tokens,
    }
}

/// El JSON de una línea `data: …` del SSE; `None` para comentarios
/// (`: OPENROUTER PROCESSING`), vacías y `[DONE]`.
pub(crate) fn sse_data(line: &str) -> Option<&str> {
    let data = line.strip_prefix("data:")?.trim();
    (!data.is_empty() && data != "[DONE]").then_some(data)
}

/// Recorre un cuerpo SSE completo (tests, fixtures y bench).
#[cfg(test)]
pub(crate) fn parse_sse<S: ModelSink>(
    provider: &'static str,
    names: &HashMap<String, String>,
    body: &str,
    sink: &mut S,
) -> Result<ModelResponse, PortError> {
    let mut acc = Accumulator::new(provider, names);
    for line in body.lines() {
        if let Some(data) = sse_data(line) {
            let chunk = serde_json::from_str(data)
                .map_err(|e| PortError::Other(format!("chunk inválido: {e}")))?;
            acc.push(chunk, sink)?;
        }
    }
    acc.finish(sink)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sse(chunks: &[&str]) -> String {
        chunks
            .iter()
            .map(|c| format!("data: {c}\n\n"))
            .collect::<String>()
            + "data: [DONE]\n\n"
    }

    fn names() -> HashMap<String, String> {
        HashMap::from([("fs_read".to_owned(), "fs.read".to_owned())])
    }

    fn parse(body: &str) -> (Result<ModelResponse, PortError>, Vec<String>) {
        let mut sink = Vec::new();
        let r = parse_sse("openai", &names(), body, &mut sink);
        (r, sink)
    }

    #[test]
    fn texto_y_razonamiento() {
        let (r, sink) = parse(&sse(&[
            r#"{"choices":[{"index":0,"delta":{"role":"assistant","reasoning":"pienso "}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"reasoning_content":"más"}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"content":"Ho"}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"content":"la"},"finish_reason":"stop"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":12,"prompt_tokens_details":{"cached_tokens":60}}}"#,
        ]));
        let r = r.expect("respuesta");
        assert_eq!(
            sink,
            ["thinking:pienso ", "thinking:más", "text:Ho", "text:la"]
        );
        assert_eq!(
            r.content,
            [
                Content::Thinking {
                    text: "pienso más".into(),
                    signature: None
                },
                Content::Text {
                    text: "Hola".into(),
                    signature: None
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
    fn tools_partidas_e_intercaladas() {
        let (r, sink) = parse(&sse(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","type":"function","function":{"name":"fs_read","arguments":""}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"id":"b","type":"function","function":{"name":"grep","arguments":"{\"pat"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"path\":"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"function":{"arguments":"tern\":\"y\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"x\"}"}}]},"finish_reason":"tool_calls"}]}"#,
        ]));
        let r = r.expect("respuesta");
        assert_eq!(sink, ["tool:a:fs.read", "tool:b:grep"]);
        assert_eq!(r.stop, StopReason::ToolUse);
        assert_eq!(
            r.content,
            [
                Content::ToolUse {
                    id: "a".into(),
                    name: "fs.read".into(),
                    input_json: r#"{"path":"x"}"#.into(),
                    signature: None
                },
                Content::ToolUse {
                    id: "b".into(),
                    name: "grep".into(),
                    input_json: r#"{"pattern":"y"}"#.into(),
                    signature: None
                },
            ]
        );
        assert_eq!(r.usage, Usage::default(), "sin usage: ceros");
    }

    #[test]
    fn tool_sin_index_ni_id_y_con_stop() {
        let (r, sink) = parse(&sse(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"function":{"name":"grep","arguments":"{}"}}]},"finish_reason":"stop"}]}"#,
        ]));
        let r = r.expect("respuesta");
        assert_eq!(sink, ["tool:call_0:grep"]);
        assert_eq!(
            r.stop,
            StopReason::ToolUse,
            "stop con tools pedidas = ToolUse"
        );
    }

    #[test]
    fn finales() {
        let fin = |reason: &str| {
            parse(&sse(&[&format!(
                r#"{{"choices":[{{"delta":{{"content":"x"}},"finish_reason":"{reason}"}}]}}"#
            )]))
            .0
        };
        assert_eq!(fin("length").expect("ok").stop, StopReason::MaxTokens);
        assert_eq!(fin("content_filter").expect("ok").stop, StopReason::Refusal);
        assert_eq!(fin("algo_nuevo").expect("ok").stop, StopReason::EndTurn);
        assert!(matches!(fin("error"), Err(PortError::Other(_))));
        let (cut, _) = parse("data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n");
        assert!(matches!(cut, Err(PortError::Unavailable(_))));
    }

    #[test]
    fn error_a_mitad_del_stream_y_comentarios() {
        let body = format!(
            ": OPENROUTER PROCESSING\n\n{}",
            sse(&[
                r#"{"choices":[{"delta":{"content":"parcial"}}]}"#,
                r#"{"error":{"code":"provider_overloaded","message":"sobrecargado"},"choices":[{"delta":{"content":""},"finish_reason":"error"}]}"#,
            ])
        );
        let (r, _) = parse(&body);
        assert!(matches!(r, Err(PortError::Unavailable(m)) if m.contains("sobrecargado")));
    }

    #[test]
    fn lineas_sse() {
        assert_eq!(sse_data("data: {}"), Some("{}"));
        assert_eq!(sse_data("data:{}"), Some("{}"));
        assert_eq!(sse_data(": OPENROUTER PROCESSING"), None);
        assert_eq!(sse_data("data: [DONE]"), None);
        assert_eq!(sse_data("event: x"), None);
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    /// Una respuesta larga en chunks de pocos tokens, como llega de verdad:
    /// 4.000 deltas de texto más una tool con 2.000 trozos de argumentos.
    /// `cargo test --release -p merlin-model-openai bench_ -- --ignored --nocapture`
    #[test]
    #[ignore = "medición, no prueba"]
    #[allow(clippy::print_stderr)]
    fn bench_parsear_respuesta_larga() {
        let mut body = String::new();
        for _ in 0..4_000 {
            body.push_str(r#"data: {"id":"c","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":" palabra"},"finish_reason":null}]}"#);
            body.push_str("\n\n");
        }
        body.push_str(r#"data: {"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"a","type":"function","function":{"name":"fs_write","arguments":""}}]}}]}"#);
        body.push_str("\n\n");
        for _ in 0..2_000 {
            body.push_str(r#"data: {"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"abcdefgh"}}]}}]}"#);
            body.push_str("\n\n");
        }
        body.push_str("data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n");
        let names = HashMap::new();
        let mut best = f64::MAX;
        for _ in 0..5 {
            let mut sink = Counter(0);
            let t = std::time::Instant::now();
            let r = parse_sse("openai", &names, &body, &mut sink).expect("parse");
            best = best.min(t.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(r.stop, StopReason::ToolUse);
        }
        eprintln!(
            "{:.1} MB de SSE en 6.000 chunks: {best:.2} ms ({:.2} µs por chunk)",
            body.len() as f64 / 1e6,
            best * 1000.0 / 6_000.0
        );
    }

    struct Counter(usize);
    impl ModelSink for Counter {
        fn on_event(&mut self, _: ModelEvent<'_>) {
            self.0 += 1;
        }
    }
}
