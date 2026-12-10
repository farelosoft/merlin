//! Prueba rápida contra un proveedor real: texto y una tool.
//!
//! `cargo run --release -p merlin-model-openai --example smoke -- <dialecto/modelo>`
//! p. ej. `-- groq/openai/gpt-oss-120b`. Lista el catálogo y prueba texto y
//! un turno de dos pasos con tools. La key sale del entorno o del llavero y
//! nunca se imprime.
#![allow(clippy::print_stdout, clippy::expect_used)]

use merlin_domain::PermissionClass;
use merlin_model_openai::{ApiKey, OpenAiModel, split_model};
use merlin_ports::{Content, Message, ModelPort, ModelRequest, Role, ToolSpec};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [model] = args.as_slice() else {
        println!("uso: smoke <dialecto/modelo>");
        return;
    };
    let (dialect, _) = split_model(model).expect("dialecto/modelo");
    let key = ApiKey::for_dialect(dialect).expect("key");
    let m = OpenAiModel::new(dialect, key);
    let t = Instant::now();
    match pollster::block_on(m.list_models()) {
        Ok(list) => {
            println!("== catálogo ({} ms)", t.elapsed().as_millis());
            for i in list {
                println!("  {} · {:?} · {:?}", i.id, i.owner, i.ctx_window);
            }
        }
        Err(e) => println!("catálogo: {e}"),
    }
    let tool = ToolSpec {
        name: "fs.read".into(),
        description: "Lee un archivo del proyecto.".into(),
        input_schema_json:
            r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}"#
                .into(),
        class: PermissionClass::Read,
    };
    for (label, prompt, tools) in [
        ("texto", "Di en una frase qué es un armadillo.", vec![]),
        (
            "tool",
            "Lee los archivos a.txt y b.txt con la tool.",
            vec![tool],
        ),
    ] {
        let req = ModelRequest {
            model: model.clone(),
            system: vec![],
            tools,
            messages: vec![Message {
                role: Role::User,
                content: vec![Content::Text {
                    text: prompt.into(),
                    signature: None,
                }],
            }],
            max_tokens: 1024,
            thinking_tokens: None,
        };
        let t = Instant::now();
        let mut sink: Vec<String> = Vec::new();
        let r = pollster::block_on(m.complete(&req, &mut sink));
        println!(
            "== {label} ({} ms, {} deltas)",
            t.elapsed().as_millis(),
            sink.len()
        );
        match r {
            Ok(r) => {
                println!("stop {:?} · usage {:?}", r.stop, r.usage);
                for c in &r.content {
                    println!("  {c:?}");
                }
                // Segundo paso: devolver los resultados de las tools.
                let results: Vec<Content> = r
                    .content
                    .iter()
                    .filter_map(|c| match c {
                        Content::ToolUse { id, .. } => Some(Content::ToolResult {
                            id: id.clone(),
                            content: "contenido: armadillo de nueve bandas".into(),
                            is_error: false,
                        }),
                        _ => None,
                    })
                    .collect();
                if results.is_empty() {
                    continue;
                }
                let mut next = req.clone();
                next.messages.push(Message {
                    role: Role::Assistant,
                    content: r.content,
                });
                next.messages.push(Message {
                    role: Role::User,
                    content: results,
                });
                let t = Instant::now();
                match pollster::block_on(m.complete(&next, &mut sink)) {
                    Ok(r) => {
                        println!(
                            "== paso 2 ({} ms) stop {:?}",
                            t.elapsed().as_millis(),
                            r.stop
                        );
                        for c in r.content {
                            println!("  {c:?}");
                        }
                    }
                    Err(e) => println!("paso 2 error: {e}"),
                }
            }
            Err(e) => println!("error: {e}"),
        }
    }
}
