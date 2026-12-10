#![allow(clippy::expect_used, clippy::print_stderr)] // tests de integración en vivo: muestran la respuesta
//! Contra la API real. Ignorados en CI; para correrlos:
//!
//! ```sh
//! GEMINI_API_KEY="$(security find-generic-password -s merlin-gemini -w)" \
//!   cargo test -p merlin-model-gemini --test live -- --ignored --nocapture
//! ```
//!
//! `GEMINI_MODEL` cambia el modelo (por defecto `gemini-4-hydrogen`).

use merlin_domain::PermissionClass;
use merlin_model_gemini::{ApiKey, GeminiModel};
use merlin_ports::{
    Content, Message, ModelPort, ModelRequest, ModelResponse, Role, StopReason, ToolSpec,
};
use pollster::block_on;

fn setup() -> (GeminiModel, String) {
    let key = std::env::var("GEMINI_API_KEY").expect("GEMINI_API_KEY");
    let model = std::env::var("GEMINI_MODEL").unwrap_or_else(|_| "gemini-4-hydrogen".into());
    (GeminiModel::new(ApiKey::new(key).expect("key")), model)
}

fn ask(m: &GeminiModel, req: &ModelRequest) -> ModelResponse {
    let mut sink: Vec<String> = Vec::new();
    let resp = block_on(m.complete(req, &mut sink)).expect("respuesta de gemini");
    eprintln!("eventos: {sink:?}\nrespuesta: {resp:#?}");
    resp
}

#[test]
#[ignore = "llama a la API real"]
fn texto_simple() {
    let (m, model) = setup();
    let resp = ask(
        &m,
        &ModelRequest {
            model,
            system: vec![],
            tools: vec![],
            messages: vec![Message {
                role: Role::User,
                content: vec![Content::Text {
                    text: "Responde solo con la palabra: armadillo".into(),
                    signature: None,
                }],
            }],
            max_tokens: 2048,
            thinking_tokens: Some(1024),
        },
    );
    assert_eq!(resp.stop, StopReason::EndTurn);
    assert!(resp.usage.input > 0 && resp.usage.output > 0);
}

#[test]
#[ignore = "llama a la API real"]
fn ida_y_vuelta_con_tools_paralelas_y_firmas() {
    let (m, model) = setup();
    let tool = ToolSpec {
        name: "fs.read".into(),
        description: "Lee un archivo del workspace".into(),
        input_schema_json: r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}"#.into(),
        class: PermissionClass::Read,
    };
    let mut req = ModelRequest {
        model,
        system: vec![merlin_ports::Block {
            text: "Usa las tools para responder. Si necesitas varios archivos, pídelos todos a la vez.".into(),
            cache: true,
        }],
        tools: vec![tool],
        messages: vec![Message {
            role: Role::User,
            content: vec![Content::Text {
                text: "¿Qué dicen a.txt y b.txt? Léelos.".into(),
                signature: None,
            }],
        }],
        max_tokens: 4096,
        thinking_tokens: Some(1024),
    };
    let first = ask(&m, &req);
    assert_eq!(first.stop, StopReason::ToolUse);
    let results: Vec<Content> = first
        .content
        .iter()
        .filter_map(|c| match c {
            Content::ToolUse { id, input_json, .. } => Some(Content::ToolResult {
                id: id.clone(),
                content: if input_json.contains("a.txt") {
                    "manzana"
                } else {
                    "banano"
                }
                .into(),
                is_error: false,
            }),
            _ => None,
        })
        .collect();
    assert!(!results.is_empty());
    req.messages.push(Message {
        role: Role::Assistant,
        content: first.content,
    });
    req.messages.push(Message {
        role: Role::User,
        content: results,
    });
    // Si las firmas no volvieran intactas, Gemini 4 respondería 400 aquí.
    let second = ask(&m, &req);
    assert!(matches!(
        second.stop,
        StopReason::EndTurn | StopReason::ToolUse
    ));
}

#[test]
#[ignore = "contra la API real"]
fn catalogo_real() {
    let (m, _) = setup();
    let list = block_on(m.list_models()).expect("catálogo");
    for i in &list {
        eprintln!("{} · {:?}", i.id, i.ctx_window);
    }
    assert!(list.iter().any(|i| i.id.starts_with("gemini-")));
}
