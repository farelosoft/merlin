//! `ModelRequest` → cuerpo de `chat/completions`, prestado (ver `out.rs`).

use crate::dialect::Dialect;
use crate::out::{
    CallOut, DeclOut, FunctionOut, MessageOut, ProviderPrefs, Request, StreamOptions, Text, ToolOut,
};
use merlin_ports::{Content, ModelRequest, PortError, Role};
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::collections::HashMap;

/// Largo máximo de un nombre de función en la API.
const MAX_NAME: usize = 64;

/// Nombre que acepta la API (`^[a-zA-Z0-9_-]{1,64}$`): lo demás pasa a `_`.
pub(crate) fn wire_name(name: &str) -> Cow<'_, str> {
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if name.len() <= MAX_NAME && !name.is_empty() && name.chars().all(ok) {
        return Cow::Borrowed(name);
    }
    let mut out: String = name
        .chars()
        .map(|c| if ok(c) { c } else { '_' })
        .take(MAX_NAME)
        .collect();
    if out.is_empty() {
        out.push('_');
    }
    Cow::Owned(out)
}

/// Nombre en la API → nombre en merlin, para leer la respuesta. Falla si
/// dos tools distintas quedan con el mismo nombre en la API.
pub(crate) fn tool_names(req: &ModelRequest) -> Result<HashMap<String, String>, PortError> {
    let mut map: HashMap<String, String> = HashMap::with_capacity(req.tools.len());
    for t in &req.tools {
        let wire = wire_name(&t.name).into_owned();
        if let Some(prev) = map.get(&wire)
            && *prev != t.name
        {
            return Err(PortError::Invalid(format!(
                "las tools {prev} y {} quedan con el mismo nombre en la API ({wire})",
                t.name
            )));
        }
        map.insert(wire, t.name.clone());
    }
    Ok(map)
}

/// Tamaño aproximado del cuerpo, para reservar el buffer de una vez.
fn size_hint(req: &ModelRequest) -> usize {
    let text: usize = req
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .map(|c| match c {
            Content::Text { text, .. } | Content::Thinking { text, .. } => text.len() + 16,
            Content::ToolUse { input_json, .. } => input_json.len() + 96,
            Content::ToolResult { content, .. } => content.len() + 96,
        })
        .sum();
    let fixed: usize = req.system.iter().map(|b| b.text.len()).sum::<usize>()
        + req
            .tools
            .iter()
            .map(|t| t.description.len() + t.input_schema_json.len() + 64)
            .sum::<usize>();
    (text + fixed) / 8 * 9 + 1024
}

/// Serializa el cuerpo completo en un solo buffer reservado.
pub(crate) fn encode(req: &ModelRequest, model: &str, d: &Dialect) -> Result<Vec<u8>, PortError> {
    let body = build(req, model, d)?;
    let mut out = Vec::with_capacity(size_hint(req));
    serde_json::to_writer(&mut out, &body)
        .map_err(|e| PortError::Other(format!("no se pudo serializar la petición: {e}")))?;
    Ok(out)
}

pub(crate) fn build<'a>(
    req: &'a ModelRequest,
    model: &'a str,
    d: &Dialect,
) -> Result<Request<'a>, PortError> {
    let mut messages = Vec::with_capacity(req.messages.len() + 1);
    if !req.system.is_empty() {
        let mut parts = Vec::with_capacity(req.system.len() * 2);
        for (i, b) in req.system.iter().enumerate() {
            if i > 0 {
                parts.push("\n\n");
            }
            parts.push(b.text.as_str());
        }
        messages.push(plain("system", text(parts)));
    }
    for msg in &req.messages {
        match msg.role {
            Role::User => user(&msg.content, &mut messages),
            Role::Assistant => assistant(&msg.content, &mut messages),
        }
    }

    let tools =
        req.tools
            .iter()
            .map(|t| {
                Ok(ToolOut {
                    kind: "function",
                    function: DeclOut {
                        name: wire_name(&t.name),
                        description: &t.description,
                        parameters: serde_json::from_str::<&RawValue>(&t.input_schema_json)
                            .map_err(|e| {
                                PortError::Invalid(format!(
                                    "esquema inválido de la tool {}: {e}",
                                    t.name
                                ))
                            })?,
                    },
                })
            })
            .collect::<Result<Vec<_>, PortError>>()?;

    let family = d.family(model);
    Ok(Request {
        model,
        messages,
        tools,
        max_tokens: req.max_tokens,
        reasoning_effort: family.and_then(|f| f.effort_for(req.thinking_tokens)),
        reasoning_format: family.filter(|f| f.parsed).map(|_| "parsed"),
        provider: d.deny_data_collection.then_some(ProviderPrefs {
            data_collection: "deny",
        }),
        stream: true,
        stream_options: d.stream_usage.then_some(StreamOptions {
            include_usage: true,
        }),
    })
}

fn text(mut parts: Vec<&str>) -> Option<Text<'_>> {
    match parts.len() {
        0 => None,
        1 => parts.pop().map(Text::One),
        _ => Some(Text::Many(parts)),
    }
}

fn plain<'a>(role: &'static str, content: Option<Text<'a>>) -> MessageOut<'a> {
    MessageOut {
        role,
        content,
        tool_calls: Vec::new(),
        tool_call_id: None,
    }
}

/// Los resultados de tools van primero, como mensajes `tool` (la API los
/// quiere justo después del asistente que los pidió); el texto, después.
fn user<'a>(content: &'a [Content], out: &mut Vec<MessageOut<'a>>) {
    let mut parts = Vec::new();
    for c in content {
        match c {
            Content::ToolResult {
                id,
                content,
                is_error,
            } => out.push(MessageOut {
                role: "tool",
                content: Some(if *is_error {
                    Text::Many(vec!["ERROR: ", content])
                } else {
                    Text::One(content)
                }),
                tool_calls: Vec::new(),
                tool_call_id: Some(id),
            }),
            Content::Text { text, .. } if !text.is_empty() => parts.push(text.as_str()),
            _ => {}
        }
    }
    if !parts.is_empty() {
        out.push(plain("user", text(parts)));
    }
}

/// El razonamiento no se reenvía en el dialecto genérico: el estándar no
/// tiene dónde ponerlo (los dialectos que lo piden, en #147 y #148).
fn assistant<'a>(content: &'a [Content], out: &mut Vec<MessageOut<'a>>) {
    let mut parts = Vec::new();
    let mut calls = Vec::new();
    for c in content {
        match c {
            Content::Text { text, .. } if !text.is_empty() => parts.push(text.as_str()),
            Content::ToolUse {
                id,
                name,
                input_json,
                ..
            } => calls.push(CallOut {
                id,
                kind: "function",
                function: FunctionOut {
                    name: wire_name(name),
                    arguments: if input_json.trim().is_empty() {
                        "{}"
                    } else {
                        input_json
                    },
                },
            }),
            _ => {}
        }
    }
    if parts.is_empty() && calls.is_empty() {
        return;
    }
    out.push(MessageOut {
        role: "assistant",
        content: text(parts),
        tool_calls: calls,
        tool_call_id: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialect::GENERIC;
    use merlin_domain::PermissionClass;
    use merlin_ports::{Block, Message, ToolSpec};
    use serde_json::json;

    fn tool(name: &str) -> ToolSpec {
        ToolSpec {
            name: name.into(),
            description: "lee".into(),
            input_schema_json: r#"{"type":"object","properties":{"path":{"type":"string"}}}"#
                .into(),
            class: PermissionClass::Read,
        }
    }

    fn request() -> ModelRequest {
        ModelRequest {
            model: "ignorado".into(),
            system: vec![
                Block {
                    text: "eres merlin".into(),
                    cache: true,
                },
                Block {
                    text: "sé breve".into(),
                    cache: false,
                },
            ],
            tools: vec![tool("fs.read")],
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![Content::Text {
                        text: "lee a.txt y b.txt".into(),
                        signature: None,
                    }],
                },
                Message {
                    role: Role::Assistant,
                    content: vec![
                        Content::Thinking {
                            text: "dos lecturas".into(),
                            signature: None,
                        },
                        Content::Text {
                            text: "Voy.".into(),
                            signature: None,
                        },
                        Content::ToolUse {
                            id: "c1".into(),
                            name: "fs.read".into(),
                            input_json: r#"{"path":"a.txt"}"#.into(),
                            // Firma de otro proveedor (#148): no se reenvía.
                            signature: Some("gemini:SIG".into()),
                        },
                        Content::ToolUse {
                            id: "c2".into(),
                            name: "fs.read".into(),
                            input_json: String::new(),
                            signature: None,
                        },
                    ],
                },
                Message {
                    role: Role::User,
                    content: vec![
                        Content::ToolResult {
                            id: "c1".into(),
                            content: "A".into(),
                            is_error: false,
                        },
                        Content::ToolResult {
                            id: "c2".into(),
                            content: "no existe".into(),
                            is_error: true,
                        },
                        Content::Text {
                            text: "sigue".into(),
                            signature: None,
                        },
                    ],
                },
            ],
            max_tokens: 4096,
            thinking_tokens: Some(8_000),
        }
    }

    #[test]
    fn cuerpo_completo() {
        let req = request();
        let body =
            serde_json::to_value(build(&req, "llama-3.3", &GENERIC).expect("build")).expect("json");
        assert_eq!(
            body,
            json!({
                "model": "llama-3.3",
                "messages": [
                    {"role": "system", "content": "eres merlin\n\nsé breve"},
                    {"role": "user", "content": "lee a.txt y b.txt"},
                    {"role": "assistant", "content": "Voy.", "tool_calls": [
                        {"id": "c1", "type": "function", "function": {"name": "fs_read", "arguments": "{\"path\":\"a.txt\"}"}},
                        {"id": "c2", "type": "function", "function": {"name": "fs_read", "arguments": "{}"}}
                    ]},
                    {"role": "tool", "content": "A", "tool_call_id": "c1"},
                    {"role": "tool", "content": "ERROR: no existe", "tool_call_id": "c2"},
                    {"role": "user", "content": "sigue"}
                ],
                "tools": [{"type": "function", "function": {
                    "name": "fs_read",
                    "description": "lee",
                    "parameters": {"type":"object","properties":{"path":{"type":"string"}}}
                }}],
                "max_tokens": 4096,
                "stream": true,
                "stream_options": {"include_usage": true}
            })
        );
    }

    #[test]
    fn asistente_solo_con_tools_manda_content_null_y_sin_nada_se_omite() {
        let mut req = request();
        req.messages[1].content.remove(1);
        req.messages.push(Message {
            role: Role::Assistant,
            content: vec![Content::Thinking {
                text: "nada".into(),
                signature: None,
            }],
        });
        let body = serde_json::to_value(build(&req, "m", &GENERIC).expect("build")).expect("json");
        assert_eq!(body["messages"][2]["content"], serde_json::Value::Null);
        assert_eq!(body["messages"].as_array().map(Vec::len), Some(6));
    }

    #[test]
    fn nombres_de_tools() {
        assert_eq!(wire_name("fs.read"), "fs_read");
        assert_eq!(wire_name("grep"), "grep");
        assert!(matches!(wire_name("ok-name_1"), Cow::Borrowed(_)));
        assert_eq!(wire_name(&"x".repeat(70)).len(), MAX_NAME);
        let mut req = request();
        req.tools.push(tool("grep"));
        let names = tool_names(&req).expect("sin choque");
        assert_eq!(names.get("fs_read").map(String::as_str), Some("fs.read"));
        assert_eq!(names.get("grep").map(String::as_str), Some("grep"));
        req.tools.push(tool("fs_read"));
        assert!(matches!(tool_names(&req), Err(PortError::Invalid(_))));
        req.tools.swap(0, 2);
        assert!(
            matches!(tool_names(&req), Err(PortError::Invalid(_))),
            "en cualquier orden"
        );
    }

    #[test]
    fn groq_pide_razonamiento_por_familia() {
        use crate::dialect::GROQ;
        let req = request();
        let body = serde_json::to_value(build(&req, "openai/gpt-oss-120b", &GROQ).expect("build"))
            .expect("json");
        assert_eq!(body["reasoning_effort"], "low");
        assert!(
            body.get("reasoning_format").is_none(),
            "gpt-oss no lo admite"
        );
        let body = serde_json::to_value(build(&req, "qwen/qwen3.8-27b", &GROQ).expect("build"))
            .expect("json");
        assert_eq!(body["reasoning_format"], "parsed");
        let body =
            serde_json::to_value(build(&req, "llama", &GENERIC).expect("build")).expect("json");
        assert!(body.get("reasoning_effort").is_none());
    }

    #[test]
    fn esquema_invalido() {
        let mut req = request();
        req.tools[0].input_schema_json = "no json".into();
        assert!(matches!(
            build(&req, "m", &GENERIC),
            Err(PortError::Invalid(_))
        ));
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use crate::dialect::GENERIC;
    use merlin_ports::Message;

    /// Mismo historial que `bench_serializar_conversacion_grande` de
    /// merlin-model-gemini, para comparar.
    /// `cargo test --release -p merlin-model-openai bench_ -- --ignored --nocapture`
    #[test]
    #[ignore = "medición, no prueba"]
    #[allow(clippy::print_stderr)]
    fn bench_serializar_conversacion_grande() {
        let mut req = ModelRequest {
            model: "m".into(),
            system: vec![],
            tools: vec![],
            messages: vec![],
            max_tokens: 1,
            thinking_tokens: None,
        };
        for i in 0..300 {
            req.messages.push(Message {
                role: Role::Assistant,
                content: vec![Content::ToolUse {
                    id: format!("u{i}"),
                    name: "fs.read".into(),
                    input_json: r#"{"path":"src/main.rs"}"#.into(),
                    signature: Some("s".repeat(400)),
                }],
            });
            req.messages.push(Message {
                role: Role::User,
                content: vec![Content::ToolResult {
                    id: format!("u{i}"),
                    content: "    let valor = calcular(\"entrada\");\n".repeat(400),
                    is_error: false,
                }],
            });
        }
        let mut best = f64::MAX;
        let mut size = 0;
        for _ in 0..5 {
            let t = std::time::Instant::now();
            let body = encode(&req, "m", &GENERIC).expect("encode");
            best = best.min(t.elapsed().as_secs_f64() * 1000.0);
            size = body.len();
        }
        eprintln!(
            "cuerpo de {:.1} MB: {best:.2} ms por paso",
            size as f64 / 1e6
        );
    }
}
