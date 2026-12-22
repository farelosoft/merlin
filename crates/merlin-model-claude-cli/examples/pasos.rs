//! Pasos seguidos con el binario real (#267): cada uno debe pedir una tool
//! válida. Gasta cuota de Claude; no corre en el CI.
//!
//! `cargo run --release -p merlin-model-claude-cli --example pasos -- [modelo] [n]`
#![allow(clippy::print_stdout, clippy::expect_used)]

use merlin_domain::PermissionClass;
use merlin_model_claude_cli::ClaudeCli;
use merlin_ports::{
    Content, Message, ModelPort, ModelRequest, ModelResponse, PortError, Role, StopReason, ToolSpec,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

/// Procesos a la vez.
const WORKERS: usize = 5;

/// (nombre, campos obligatorios).
const TOOLS: &[(&str, &[&str])] = &[
    ("fs.read", &["path"]),
    ("fs.write", &["path", "content"]),
    ("fs.edit", &["path", "old_string", "new_string"]),
    ("grep", &["pattern"]),
    ("glob", &["pattern"]),
    ("shell", &["command"]),
];

/// (lo que pide la persona, archivo ya leído).
const CASES: &[(&str, Option<&str>)] = &[
    ("¿Qué hace src/main.rs?", None),
    ("Busca dónde se usa `unwrap` en el proyecto.", None),
    ("Corre los tests.", None),
    (
        "Crea notas.md con un título y dos líneas con \"comillas\" y ñ.",
        None,
    ),
    (
        "En src/lib.rs cambia el saludo de «hola» a «buenos días».",
        Some("pub fn saludo() -> &'static str {\n    \"hola\"\n}\n"),
    ),
];

fn text(role: Role, t: &str) -> Message {
    Message {
        role,
        content: vec![Content::Text {
            text: t.into(),
            signature: None,
        }],
    }
}

fn request(model: &str, (ask, read): (&str, Option<&str>)) -> ModelRequest {
    let tools = TOOLS
        .iter()
        .map(|(name, fields)| ToolSpec {
            name: (*name).into(),
            description: format!("Tool {name} sobre el proyecto."),
            input_schema_json: serde_json::json!({
                "type": "object",
                "properties": fields.iter()
                    .map(|f| ((*f).to_owned(), serde_json::json!({"type": "string"})))
                    .collect::<serde_json::Map<_, _>>(),
                "required": fields,
            })
            .to_string(),
            class: PermissionClass::Read,
        })
        .collect();
    let mut messages = vec![text(Role::User, ask)];
    if let Some(content) = read {
        messages.push(Message {
            role: Role::Assistant,
            content: vec![Content::ToolUse {
                id: "a1".into(),
                name: "fs.read".into(),
                input_json: r#"{"path":"src/lib.rs"}"#.into(),
                signature: None,
            }],
        });
        messages.push(Message {
            role: Role::User,
            content: vec![Content::ToolResult {
                id: "a1".into(),
                content: content.into(),
                is_error: false,
            }],
        });
    }
    ModelRequest {
        model: model.into(),
        system: vec![],
        tools,
        messages,
        max_tokens: 4096,
        thinking_tokens: None,
    }
}

fn check(r: Result<ModelResponse, PortError>) -> Result<String, String> {
    let r = r.map_err(|e| e.to_string())?;
    if r.stop != StopReason::ToolUse {
        return Err(format!("no pidió tools: {:?}", r.content));
    }
    let mut asked = Vec::new();
    for c in &r.content {
        let Content::ToolUse {
            name, input_json, ..
        } = c
        else {
            continue;
        };
        let fields = TOOLS
            .iter()
            .find(|(n, _)| n == name)
            .ok_or_else(|| format!("tool inventada: {name}"))?
            .1;
        let input: serde_json::Value =
            serde_json::from_str(input_json).map_err(|e| e.to_string())?;
        if let Some(f) = fields.iter().find(|f| !input[**f].is_string()) {
            return Err(format!("{name} sin `{f}`: {input_json}"));
        }
        asked.push(name.as_str());
    }
    Ok(asked.join(", "))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let model = args.first().map_or("sonnet", String::as_str);
    let total: usize = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(20);
    let cli = ClaudeCli::from_env().expect("claude");
    let (next, ok) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|s| {
        for _ in 0..WORKERS.min(total) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= total {
                        break;
                    }
                    let case = CASES[i % CASES.len()];
                    let t = Instant::now();
                    let r = pollster::block_on(
                        cli.complete(&request(model, case), &mut Vec::<String>::new()),
                    );
                    let ms = t.elapsed().as_millis();
                    match check(r) {
                        Ok(asked) => {
                            ok.fetch_add(1, Ordering::Relaxed);
                            println!("{i:>2} ✓ {ms:>5} ms  {asked}");
                        }
                        Err(e) => println!("{i:>2} ✗ {ms:>5} ms  {e}"),
                    }
                }
            });
        }
    });
    println!("{}/{total}", ok.load(Ordering::Relaxed));
}
