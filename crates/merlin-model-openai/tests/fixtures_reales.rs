#![allow(clippy::expect_used, clippy::panic)] // tests de integración
//! Cada respuesta real grabada con `--example record` (#143) pasa por el
//! adaptador: los 200 dan una respuesta coherente con su caso y los errores
//! dan el `PortError` que el loop sabe manejar.

use merlin_domain::PermissionClass;
use merlin_model_openai::{ApiKey, OpenAiModel, split_model};
use merlin_ports::{
    Content, Message, ModelPort, ModelRequest, PortError, Role, StopReason, ToolSpec,
};
use pollster::block_on;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::thread;

/// Responde una vez con el estado, las cabeceras y el cuerpo grabados.
fn serve(status: u16, headers: &[(String, String)], body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}/v1", listener.local_addr().expect("addr"));
    let mut head = format!("HTTP/1.1 {status} X\r\n");
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str(&format!(
        "content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    ));
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        // Lee la petición entera antes de responder.
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let mut len = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("línea");
            let l = line.trim_end().to_ascii_lowercase();
            if l.is_empty() {
                break;
            }
            if let Some(v) = l.strip_prefix("content-length:") {
                len = v.trim().parse().expect("len");
            }
        }
        let mut body_in = vec![0; len];
        reader.read_exact(&mut body_in).expect("cuerpo");
        stream.write_all(head.as_bytes()).expect("head");
        stream.write_all(body.as_bytes()).expect("body");
    });
    base
}

fn request(model: &str, case: &str) -> ModelRequest {
    let tool = |name: &str| ToolSpec {
        name: name.into(),
        description: "x".into(),
        input_schema_json: r#"{"type":"object","properties":{"path":{"type":"string"}}}"#.into(),
        class: PermissionClass::Read,
    };
    let tools = match case {
        "tool" => vec![tool("fs.read")],
        "paralelo" => vec![tool("fs.read"), tool("fs.list")],
        _ => vec![],
    };
    ModelRequest {
        model: model.into(),
        system: vec![],
        tools,
        messages: vec![Message {
            role: Role::User,
            content: vec![Content::Text {
                text: "x".into(),
                signature: None,
            }],
        }],
        max_tokens: 1024,
        thinking_tokens: None,
    }
}

struct Fixture {
    dialect: String,
    case: String,
    status: u16,
    model: String,
    headers: Vec<(String, String)>,
    body: String,
}

fn fixtures() -> Vec<Fixture> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut out = Vec::new();
    for dir in ["groq", "cerebras", "openrouter"] {
        let dir_path = root.join(dir);
        let Ok(entries) = std::fs::read_dir(&dir_path) else {
            continue;
        };
        let mut metas: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        metas.sort();
        for meta in metas {
            out.push(load(dir, &meta));
        }
    }
    out
}

fn load(dialect: &str, meta: &Path) -> Fixture {
    let v: Value =
        serde_json::from_str(&std::fs::read_to_string(meta).expect("json")).expect("json válido");
    let case = meta
        .file_stem()
        .and_then(|s| s.to_str())
        .expect("nombre")
        .to_owned();
    let headers = v["headers"]
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_owned()))
                .collect()
        })
        .unwrap_or_default();
    Fixture {
        dialect: dialect.into(),
        status: u16::try_from(v["status"].as_u64().expect("status")).expect("u16"),
        model: v["model"].as_str().expect("model").to_owned(),
        body: std::fs::read_to_string(meta.with_extension("sse")).expect("sse"),
        headers,
        case,
    }
}

#[test]
fn hay_fixtures_reales_de_cada_proveedor() {
    let all = fixtures();
    for d in ["groq", "cerebras", "openrouter"] {
        assert!(all.iter().any(|f| f.dialect == d), "faltan las de {d}");
    }
    // Groq y Cerebras con la batería completa en 200.
    for d in ["groq", "cerebras"] {
        for case in [
            "texto",
            "texto-sin-usage",
            "tool",
            "paralelo",
            "razonamiento",
            "largo",
        ] {
            assert!(
                all.iter()
                    .any(|f| f.dialect == d && f.case == case && f.status == 200),
                "{d}/{case}"
            );
        }
    }
}

#[test]
fn cada_fixture_real_pasa_por_el_adaptador() {
    if dentro_del_sandbox() {
        return;
    }
    let all = fixtures();
    assert!(!all.is_empty());
    for f in all {
        let who = format!("{}/{}", f.dialect, f.case);
        let (dialect, _) = split_model(&f.model).expect("dialecto/modelo");
        let base = serve(f.status, &f.headers, f.body.clone());
        let m = OpenAiModel::with_base_url(dialect, Some(ApiKey::new("sk-x").expect("key")), &base);
        let mut sink: Vec<String> = Vec::new();
        let r = block_on(m.complete(&request(&f.model, &f.case), &mut sink));
        match f.status {
            200 => {
                let r = r.unwrap_or_else(|e| panic!("{who}: {e}"));
                assert!(
                    r.usage.input > 0 && r.usage.output > 0,
                    "{who}: usage {:?}",
                    r.usage
                );
                // gpt-oss razona siempre: el razonamiento llega como Thinking.
                assert!(
                    r.content
                        .iter()
                        .any(|c| matches!(c, Content::Thinking { .. })),
                    "{who}: sin razonamiento"
                );
                let tools: Vec<&str> = r
                    .content
                    .iter()
                    .filter_map(|c| match c {
                        Content::ToolUse {
                            name, input_json, ..
                        } => {
                            serde_json::from_str::<Value>(input_json)
                                .unwrap_or_else(|e| panic!("{who}: argumentos {e}"));
                            Some(name.as_str())
                        }
                        _ => None,
                    })
                    .collect();
                if f.case == "tool" || f.case == "paralelo" {
                    assert_eq!(r.stop, StopReason::ToolUse, "{who}");
                    // El nombre vuelve de `fs_read` a `fs.read`.
                    assert!(tools.contains(&"fs.read"), "{who}: {tools:?}");
                } else {
                    assert_eq!(r.stop, StopReason::EndTurn, "{who}");
                    assert!(tools.is_empty(), "{who}");
                    assert!(
                        r.content
                            .iter()
                            .any(|c| matches!(c, Content::Text { text, .. } if !text.is_empty())),
                        "{who}: sin texto"
                    );
                }
                if f.case == "largo" {
                    let text: String = r
                        .content
                        .iter()
                        .filter_map(|c| match c {
                            Content::Text { text, .. } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect();
                    assert!(text.contains("314"), "{who}: no encontró la aguja: {text}");
                }
            }
            429 => assert!(
                matches!(
                    r,
                    Err(PortError::RateLimited { .. } | PortError::QuotaExhausted { .. })
                ),
                "{who}: {r:?}"
            ),
            // #208: «Request too large … TPM» pasa al siguiente de la cadena.
            413 => assert!(
                matches!(&r, Err(PortError::TooLarge(m)) if m.contains("límite de tokens por minuto") && m.contains("⌃O m")),
                "{who}: {r:?}"
            ),
            404 => assert!(matches!(r, Err(PortError::NotFound(_))), "{who}: {r:?}"),
            s => panic!("{who}: estado {s} sin expectativa"),
        }
    }
}

#[test]
fn el_429_de_cerebras_respeta_retry_after() {
    if dentro_del_sandbox() {
        return;
    }
    let f = fixtures()
        .into_iter()
        .find(|f| f.dialect == "cerebras" && f.case == "429")
        .expect("429 de cerebras");
    let (dialect, _) = split_model(&f.model).expect("modelo");
    let base = serve(f.status, &f.headers, f.body);
    let m = OpenAiModel::with_base_url(dialect, Some(ApiKey::new("sk-x").expect("key")), &base);
    let mut sink: Vec<String> = Vec::new();
    let r = block_on(m.complete(&request(&f.model, "texto"), &mut sink));
    let wait: u64 = f
        .headers
        .iter()
        .find(|(k, _)| k == "retry-after")
        .and_then(|(_, v)| v.parse().ok())
        .expect("retry-after");
    assert!(
        matches!(r, Err(PortError::RateLimited { retry_after_ms }) if retry_after_ms == wait * 1000),
        "{r:?}"
    );
}

/// #201: el 200 grabado con `remaining-requests-minute: 0` frena la
/// siguiente petición sin mandarla (el servidor de prueba ya no escucha:
/// si saliera, sería `Unavailable`).
#[test]
fn sin_peticiones_en_el_minuto_cerebras_espera_sin_mandar() {
    if dentro_del_sandbox() {
        return;
    }
    let f = fixtures()
        .into_iter()
        .find(|f| {
            f.dialect == "cerebras"
                && f.status == 200
                && f.headers
                    .iter()
                    .any(|(k, v)| k == "x-ratelimit-remaining-requests-minute" && v == "0")
        })
        .expect("un 200 de cerebras sin peticiones en el minuto");
    let (dialect, _) = split_model(&f.model).expect("modelo");
    let base = serve(f.status, &f.headers, f.body);
    let m = OpenAiModel::with_base_url(dialect, Some(ApiKey::new("sk-x").expect("key")), &base);
    let mut sink: Vec<String> = Vec::new();
    let req = request(&f.model, &f.case);
    assert!(block_on(m.complete(&req, &mut sink)).is_ok());
    let r = block_on(m.complete(&req, &mut sink));
    assert!(
        matches!(r, Err(PortError::RateLimited { retry_after_ms }) if (55_000..=60_000).contains(&retry_after_ms)),
        "{r:?}"
    );
}

#[test]
fn ninguna_fixture_tiene_ids_de_cuenta() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for d in ["groq", "cerebras", "openrouter"] {
        for e in std::fs::read_dir(root.join(d))
            .into_iter()
            .flatten()
            .flatten()
        {
            let text = std::fs::read_to_string(e.path()).expect("texto");
            for prefix in ["org_", "req_", "user_", "gen-", "chatcmpl-"] {
                for (i, _) in text.match_indices(prefix) {
                    // `user_id` es una clave, no un id: los ids tienen 6+.
                    let rest = &text[i + prefix.len()..];
                    let run = rest
                        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                        .unwrap_or(rest.len());
                    assert!(
                        rest.starts_with("redactado") || run < 6,
                        "{}: {prefix} sin redactar",
                        e.path().display()
                    );
                }
            }
        }
    }
}

/// Dentro del sandbox de merlin (`MERLIN_SANDBOX=1`) no se puede abrir otro
/// sandbox ni hay red local: este test se salta y lo dice. En el CI y en una
/// terminal corre completo.
#[allow(clippy::print_stderr)] // avisa que el test se salta
fn dentro_del_sandbox() -> bool {
    let dentro = std::env::var_os("MERLIN_SANDBOX").is_some_and(|v| v == "1");
    if dentro {
        eprintln!("se salta: dentro del sandbox de merlin");
    }
    dentro
}
