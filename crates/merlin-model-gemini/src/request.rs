//! `ModelRequest` → cuerpo de `streamGenerateContent`, prestado (ver `out.rs`).

use crate::out::{
    CallOut, ContentOut, DeclOut, GenerationConfig, PartOut, Payload, Request, ResponseOut,
    ThinkingConfig, ToolOut,
};
use merlin_ports::{Content, ModelRequest, PortError, Role};
use serde_json::value::RawValue;
use std::collections::HashMap;

/// Ids que inventa el adaptador cuando el modelo no envía uno (Gemini 2.5).
/// No se reenvían: la API no los conoce.
pub(crate) const SYNTHETIC_ID_PREFIX: &str = "merlin-fc-";

/// Traduce el presupuesto de razonamiento a `thinkingLevel`. Gemini 4 no
/// admite `minimal` ni apagar el pensamiento: el mínimo es `low`.
pub(crate) fn thinking_level(budget: Option<u32>) -> Option<&'static str> {
    budget.map(|b| match b {
        0..=8_192 => "low",
        8_193..=24_576 => "medium",
        _ => "high",
    })
}

/// Tamaño aproximado del cuerpo, para reservar el buffer de una vez: los
/// textos más un margen por escapes y estructura.
pub(crate) fn size_hint(req: &ModelRequest) -> usize {
    let text: usize = req
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .map(|c| match c {
            Content::Text { text, signature } | Content::Thinking { text, signature } => {
                text.len() + signature.as_ref().map_or(0, String::len)
            }
            Content::ToolUse {
                input_json,
                signature,
                ..
            } => input_json.len() + signature.as_ref().map_or(0, String::len) + 64,
            Content::ToolResult { content, .. } => content.len() + 64,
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
pub(crate) fn encode(req: &ModelRequest, thinking: bool) -> Result<Vec<u8>, PortError> {
    let body = build(req, thinking)?;
    let mut out = Vec::with_capacity(size_hint(req));
    serde_json::to_writer(&mut out, &body)
        .map_err(|e| PortError::Other(format!("no se pudo serializar la petición: {e}")))?;
    Ok(out)
}

/// JSON ya escrito, validado pero no parseado a árbol.
fn raw(json: &str, what: impl FnOnce() -> String) -> Result<&RawValue, PortError> {
    serde_json::from_str(json).map_err(|e| PortError::Invalid(format!("{}: {e}", what())))
}

pub(crate) fn build(req: &ModelRequest, thinking: bool) -> Result<Request<'_>, PortError> {
    // functionResponse exige el nombre de la función: sale del tool_use previo.
    let names: HashMap<&str, &str> = req
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .filter_map(|c| match c {
            Content::ToolUse { id, name, .. } => Some((id.as_str(), name.as_str())),
            _ => None,
        })
        .collect();

    let mut contents = Vec::with_capacity(req.messages.len());
    for msg in &req.messages {
        let role = match msg.role {
            Role::User => "user",
            Role::Assistant => "model",
        };
        let mut parts = msg
            .content
            .iter()
            .map(|c| part(c, &names))
            .collect::<Result<Vec<_>, _>>()?;
        foreign_calls(&mut parts);
        if !parts.is_empty() {
            contents.push(ContentOut {
                role: Some(role),
                parts,
            });
        }
    }

    let system_instruction = (!req.system.is_empty()).then(|| ContentOut {
        role: None,
        parts: req
            .system
            .iter()
            .map(|b| PartOut {
                text: Some(&b.text),
                ..PartOut::default()
            })
            .collect(),
    });

    let declarations = req
        .tools
        .iter()
        .map(|t| {
            Ok(DeclOut {
                name: &t.name,
                description: &t.description,
                parameters_json_schema: raw(&t.input_schema_json, || {
                    format!("esquema inválido de la tool {}", t.name)
                })?,
            })
        })
        .collect::<Result<Vec<_>, PortError>>()?;
    let tools = if declarations.is_empty() {
        Vec::new()
    } else {
        vec![ToolOut {
            function_declarations: declarations,
        }]
    };

    Ok(Request {
        contents,
        system_instruction,
        tools,
        generation_config: GenerationConfig {
            max_output_tokens: req.max_tokens,
            thinking_config: thinking.then(|| ThinkingConfig {
                include_thoughts: true,
                thinking_level: thinking_level(req.thinking_tokens),
            }),
        },
    })
}

/// Firma que Gemini acepta en llamadas que no generó él (su documentación
/// de thought signatures): sin ella, una llamada sin firma da 400.
const FOREIGN_SIGNATURE: &str = "skip_thought_signature_validator";

/// Llamadas que hizo otro proveedor (respaldo, #150): Gemini exige firma en
/// la primera `functionCall` de cada paso. Las suyas siempre la traen.
fn foreign_calls(parts: &mut [PartOut<'_>]) {
    let calls = || parts.iter().filter(|p| p.function_call.is_some());
    if calls().next().is_none() || calls().any(|p| p.thought_signature.is_some()) {
        return;
    }
    if let Some(first) = parts.iter_mut().find(|p| p.function_call.is_some()) {
        first.thought_signature = Some(FOREIGN_SIGNATURE);
    }
}

/// La firma si es de Gemini, sin su sello; las de otro proveedor no se
/// reenvían (#148).
fn own(signature: Option<&str>) -> Option<&str> {
    signature.and_then(|s| merlin_ports::unseal(crate::PROVIDER, s))
}

fn real_id(id: &str) -> Option<&str> {
    (!id.starts_with(SYNTHETIC_ID_PREFIX)).then_some(id)
}

fn part<'a>(c: &'a Content, names: &HashMap<&str, &'a str>) -> Result<PartOut<'a>, PortError> {
    Ok(match c {
        Content::Text { text, signature } => PartOut {
            text: Some(text),
            thought_signature: own(signature.as_deref()),
            ..PartOut::default()
        },
        Content::Thinking { text, signature } => PartOut {
            text: Some(text),
            thought: true,
            thought_signature: own(signature.as_deref()),
            ..PartOut::default()
        },
        Content::ToolUse {
            id,
            name,
            input_json,
            signature,
        } => PartOut {
            function_call: Some(CallOut {
                id: real_id(id),
                name,
                args: raw(input_json, || {
                    format!("argumentos inválidos en el tool_use {id}")
                })?,
            }),
            thought_signature: own(signature.as_deref()),
            ..PartOut::default()
        },
        Content::ToolResult {
            id,
            content,
            is_error,
        } => {
            let name = names.get(id.as_str()).ok_or_else(|| {
                PortError::Invalid(format!("tool_result {id} sin tool_use previo"))
            })?;
            PartOut {
                function_response: Some(ResponseOut {
                    id: real_id(id),
                    name,
                    response: if *is_error {
                        Payload {
                            output: None,
                            error: Some(content),
                        }
                    } else {
                        Payload {
                            output: Some(content),
                            error: None,
                        }
                    },
                }),
                ..PartOut::default()
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_domain::PermissionClass;
    use merlin_ports::{Block, Message, ToolSpec};
    use serde_json::json;

    fn request() -> ModelRequest {
        ModelRequest {
            model: "gemini-4-hydrogen".into(),
            system: vec![Block {
                text: "eres merlin".into(),
                cache: true,
            }],
            tools: vec![ToolSpec {
                name: "fs.read".into(),
                description: "lee".into(),
                input_schema_json: r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}"#.into(),
                class: PermissionClass::Read,
            }],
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
                        Content::ToolUse {
                            id: "c1".into(),
                            name: "fs.read".into(),
                            input_json: r#"{"path":"a.txt"}"#.into(),
                            signature: Some("gemini:SIG".into()),
                        },
                        Content::ToolUse {
                            id: format!("{SYNTHETIC_ID_PREFIX}1"),
                            name: "fs.read".into(),
                            input_json: r#"{"path":"b.txt"}"#.into(),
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
                            id: format!("{SYNTHETIC_ID_PREFIX}1"),
                            content: "no existe".into(),
                            is_error: true,
                        },
                    ],
                },
            ],
            max_tokens: 4096,
            thinking_tokens: Some(30_000),
        }
    }

    #[test]
    fn cuerpo_completo() {
        let body = serde_json::to_value(build(&request(), true).expect("build")).expect("json");
        assert_eq!(
            body,
            json!({
                "contents": [
                    {"role": "user", "parts": [{"text": "lee a.txt y b.txt"}]},
                    {"role": "model", "parts": [
                        {"text": "dos lecturas", "thought": true},
                        {"functionCall": {"id": "c1", "name": "fs.read", "args": {"path": "a.txt"}}, "thoughtSignature": "SIG"},
                        {"functionCall": {"name": "fs.read", "args": {"path": "b.txt"}}}
                    ]},
                    {"role": "user", "parts": [
                        {"functionResponse": {"id": "c1", "name": "fs.read", "response": {"output": "A"}}},
                        {"functionResponse": {"name": "fs.read", "response": {"error": "no existe"}}}
                    ]}
                ],
                "systemInstruction": {"parts": [{"text": "eres merlin"}]},
                "tools": [{"functionDeclarations": [{
                    "name": "fs.read",
                    "description": "lee",
                    "parametersJsonSchema": {"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}
                }]}],
                "generationConfig": {
                    "maxOutputTokens": 4096,
                    "thinkingConfig": {"includeThoughts": true, "thinkingLevel": "high"}
                }
            })
        );
    }

    #[test]
    fn sin_thinking_ni_tools_omite_esos_campos() {
        let mut req = request();
        req.tools.clear();
        req.messages.truncate(1);
        let body = serde_json::to_value(build(&req, false).expect("build")).expect("json");
        assert!(body.get("tools").is_none());
        assert!(body["generationConfig"].get("thinkingConfig").is_none());
    }

    #[test]
    fn niveles_de_pensamiento() {
        assert_eq!(thinking_level(None), None);
        assert_eq!(thinking_level(Some(1)), Some("low"));
        assert_eq!(thinking_level(Some(16_000)), Some("medium"));
        assert_eq!(thinking_level(Some(100_000)), Some("high"));
    }

    #[test]
    fn tool_result_huerfano_o_args_invalidos() {
        let mut req = request();
        req.messages.remove(1);
        assert!(matches!(build(&req, true), Err(PortError::Invalid(_))));
        let mut req = request();
        if let Content::ToolUse { input_json, .. } = &mut req.messages[1].content[1] {
            *input_json = "no json".into();
        }
        assert!(matches!(build(&req, true), Err(PortError::Invalid(_))));
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use merlin_ports::Message;

    /// `cargo test --release -p merlin-model-gemini bench_ -- --ignored --nocapture`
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
            let body = encode(&req, true).expect("encode");
            best = best.min(t.elapsed().as_secs_f64() * 1000.0);
            size = body.len();
        }
        eprintln!(
            "cuerpo de {:.1} MB: {best:.2} ms por paso",
            size as f64 / 1e6
        );
    }

    #[test]
    fn llamadas_de_otro_proveedor_llevan_la_firma_de_paso() {
        let call = |id: &str, sig: Option<&str>| Content::ToolUse {
            id: id.into(),
            name: "fs.read".into(),
            input_json: "{}".into(),
            signature: sig.map(Into::into),
        };
        let req = ModelRequest {
            messages: vec![
                Message {
                    role: Role::Assistant,
                    content: vec![call("a", Some("openrouter:AJENA")), call("b", None)],
                },
                Message {
                    role: Role::Assistant,
                    content: vec![call("c", Some("PROPIA")), call("d", None)],
                },
                Message {
                    role: Role::Assistant,
                    content: vec![call("e", Some("gemini:SELLADA"))],
                },
            ],
            model: "m".into(),
            system: vec![],
            tools: vec![],
            max_tokens: 1,
            thinking_tokens: None,
        };
        let body = build(&req, false).expect("build");
        let sigs: Vec<Vec<Option<&str>>> = body
            .contents
            .iter()
            .map(|c| c.parts.iter().map(|p| p.thought_signature).collect())
            .collect();
        assert_eq!(
            sigs,
            [
                // La ajena no se reenvía: va la de paso.
                vec![Some(FOREIGN_SIGNATURE), None],
                // Sin sello: de una sesión vieja de Gemini.
                vec![Some("PROPIA"), None],
                vec![Some("SELLADA")],
            ]
        );
    }
}
