//! `ModelRequest` → cuerpo de `streamGenerateContent`.

use crate::wire::{
    FunctionCall, FunctionDeclaration, FunctionResponse, GenerateRequest, GenerationConfig, Part,
    ThinkingConfig, WireContent, WireTool,
};
use merlin_ports::{Content, ModelRequest, PortError, Role};
use serde_json::{Value, json};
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

pub(crate) fn build(req: &ModelRequest, thinking: bool) -> Result<GenerateRequest, PortError> {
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
        let parts = msg
            .content
            .iter()
            .map(|c| part(c, &names))
            .collect::<Result<Vec<_>, _>>()?;
        if !parts.is_empty() {
            contents.push(WireContent {
                role: Some(role.into()),
                parts,
            });
        }
    }

    let system_instruction = (!req.system.is_empty()).then(|| WireContent {
        role: None,
        parts: req
            .system
            .iter()
            .map(|b| Part {
                text: Some(b.text.clone()),
                ..Part::default()
            })
            .collect(),
    });

    let declarations = req
        .tools
        .iter()
        .map(|t| {
            let schema: Value = serde_json::from_str(&t.input_schema_json).map_err(|e| {
                PortError::Invalid(format!("esquema inválido de la tool {}: {e}", t.name))
            })?;
            Ok(FunctionDeclaration {
                name: t.name.clone(),
                description: t.description.clone(),
                parameters_json_schema: schema,
            })
        })
        .collect::<Result<Vec<_>, PortError>>()?;
    let tools = if declarations.is_empty() {
        Vec::new()
    } else {
        vec![WireTool {
            function_declarations: declarations,
        }]
    };

    Ok(GenerateRequest {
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

fn real_id(id: &str) -> Option<String> {
    (!id.starts_with(SYNTHETIC_ID_PREFIX)).then(|| id.to_owned())
}

fn part(c: &Content, names: &HashMap<&str, &str>) -> Result<Part, PortError> {
    Ok(match c {
        Content::Text { text, signature } => Part {
            text: Some(text.clone()),
            thought_signature: signature.clone(),
            ..Part::default()
        },
        Content::Thinking { text, signature } => Part {
            text: Some(text.clone()),
            thought: true,
            thought_signature: signature.clone(),
            ..Part::default()
        },
        Content::ToolUse {
            id,
            name,
            input_json,
            signature,
        } => {
            let args: Value = serde_json::from_str(input_json).map_err(|e| {
                PortError::Invalid(format!("argumentos inválidos en el tool_use {id}: {e}"))
            })?;
            Part {
                function_call: Some(FunctionCall {
                    id: real_id(id),
                    name: name.clone(),
                    args,
                }),
                thought_signature: signature.clone(),
                ..Part::default()
            }
        }
        Content::ToolResult {
            id,
            content,
            is_error,
        } => {
            let name = names.get(id.as_str()).ok_or_else(|| {
                PortError::Invalid(format!("tool_result {id} sin tool_use previo"))
            })?;
            let response = if *is_error {
                json!({ "error": content })
            } else {
                json!({ "output": content })
            };
            Part {
                function_response: Some(FunctionResponse {
                    id: real_id(id),
                    name: (*name).to_owned(),
                    response,
                }),
                ..Part::default()
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_domain::PermissionClass;
    use merlin_ports::{Block, Message, ToolSpec};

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
                            signature: Some("SIG".into()),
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
