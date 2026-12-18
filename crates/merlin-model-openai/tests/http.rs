#![allow(clippy::expect_used, clippy::panic)] // tests de integración
//! El adaptador contra un servidor HTTP local que imita a la API.

use merlin_domain::{PermissionClass, Usage};
use merlin_model_openai::{ApiKey, GENERIC, GROQ, OPENROUTER, OpenAiModel};
use merlin_ports::{
    Content, Message, ModelPort, ModelRequest, PortError, Role, StopReason, ToolSpec,
};
use pollster::block_on;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const KEY: &str = "sk-clave-de-prueba";

#[derive(Debug)]
struct Seen {
    request_line: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

fn read_request(stream: &mut TcpStream) -> Seen {
    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
    let mut request_line = String::new();
    reader.read_line(&mut request_line).expect("línea");
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).expect("cabecera");
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let (k, v) = line.split_once(':').expect("k: v");
        headers.push((k.trim().to_lowercase(), v.trim().to_owned()));
    }
    let len: usize = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .map(|(_, v)| v.parse().expect("len"))
        .unwrap_or(0);
    let mut body = vec![0; len];
    reader.read_exact(&mut body).expect("cuerpo");
    Seen {
        request_line: request_line.trim_end().to_owned(),
        headers,
        body: String::from_utf8(body).expect("utf8"),
    }
}

/// Servidor de una sola conexión: responde `status` con `body` y las
/// cabeceras extra, y devuelve lo recibido.
fn serve(status: &str, extra: &str, body: String) -> (String, mpsc::Receiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}/v1", listener.local_addr().expect("addr"));
    let (tx, rx) = mpsc::channel();
    let head = format!(
        "HTTP/1.1 {status}\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let seen = read_request(&mut stream);
        stream.write_all(head.as_bytes()).expect("head");
        stream.write_all(body.as_bytes()).expect("body");
        let _ = tx.send(seen);
    });
    (base, rx)
}

const SSE: &str = "content-type: text/event-stream\r\n";
const JSON: &str = "content-type: application/json\r\n";

fn model(base: &str) -> OpenAiModel {
    OpenAiModel::with_base_url(&GENERIC, Some(ApiKey::new(KEY).expect("key")), base)
}

fn request() -> ModelRequest {
    ModelRequest {
        model: "meta-llama/llama-4:free".into(),
        system: vec![],
        tools: vec![ToolSpec {
            name: "fs.read".into(),
            description: "lee un archivo".into(),
            input_schema_json: r#"{"type":"object","properties":{"path":{"type":"string"}}}"#
                .into(),
            class: PermissionClass::Read,
        }],
        messages: vec![Message {
            role: Role::User,
            content: vec![Content::Text {
                text: "lee a.txt y b.txt".into(),
                signature: None,
            }],
        }],
        max_tokens: 256,
        thinking_tokens: None,
    }
}

fn sse(chunks: &[&str]) -> String {
    chunks
        .iter()
        .map(|c| format!("data: {c}\n\n"))
        .collect::<String>()
        + "data: [DONE]\n\n"
}

#[test]
fn fixture_tools_en_paralelo_y_la_key_solo_va_en_la_cabecera() {
    if dentro_del_sandbox() {
        return;
    }
    let (base, seen) = serve(
        "200 OK",
        SSE,
        include_str!("fixtures/generic/tools.sse").into(),
    );
    let mut sink: Vec<String> = Vec::new();
    let resp = block_on(model(&base).complete(&request(), &mut sink)).expect("respuesta");
    assert_eq!(
        sink,
        [
            "thinking:Necesito leer ",
            "thinking:los dos archivos.",
            "text:Leo ambos.",
            "tool:call_abc:fs.read",
            "tool:call_def:fs.read",
        ]
    );
    assert_eq!(resp.stop, StopReason::ToolUse);
    assert_eq!(
        resp.content[2..],
        [
            Content::ToolUse {
                id: "call_abc".into(),
                name: "fs.read".into(),
                input_json: r#"{"path":"a.txt"}"#.into(),
                signature: None
            },
            Content::ToolUse {
                id: "call_def".into(),
                name: "fs.read".into(),
                input_json: r#"{"path":"b.txt"}"#.into(),
                signature: None
            },
        ]
    );
    assert_eq!(
        resp.usage,
        Usage {
            input: 300,
            output: 64,
            cache_read: 512,
            cache_write: 0
        }
    );

    let seen = seen.recv_timeout(Duration::from_secs(5)).expect("petición");
    assert_eq!(seen.request_line, "POST /v1/chat/completions HTTP/1.1");
    assert_eq!(
        seen.header("authorization"),
        Some(format!("Bearer {KEY}").as_str())
    );
    assert!(!seen.request_line.contains(KEY), "la key no va en la URL");
    let body: serde_json::Value = serde_json::from_str(&seen.body).expect("json");
    assert_eq!(body["model"], "meta-llama/llama-4:free");
    assert_eq!(body["stream"], true);
    assert_eq!(body["tools"][0]["function"]["name"], "fs_read");
}

#[test]
fn sin_key_no_manda_authorization() {
    if dentro_del_sandbox() {
        return;
    }
    let body = sse(&[r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#]);
    let (base, seen) = serve("200 OK", SSE, body);
    let m = OpenAiModel::with_base_url(&GENERIC, None, &base);
    let mut sink: Vec<String> = Vec::new();
    let resp = block_on(m.complete(&request(), &mut sink)).expect("respuesta");
    assert_eq!(resp.stop, StopReason::EndTurn);
    let seen = seen.recv_timeout(Duration::from_secs(5)).expect("petición");
    assert_eq!(seen.header("authorization"), None);
}

#[test]
fn rate_limit_con_retry_after() {
    if dentro_del_sandbox() {
        return;
    }
    let body = r#"{"error":{"message":"Rate limit reached","type":"tokens","code":"rate_limit_exceeded"}}"#;
    let (base, _seen) = serve(
        "429 Too Many Requests",
        &format!("{JSON}retry-after: 7\r\n"),
        body.into(),
    );
    let mut sink: Vec<String> = Vec::new();
    let err = block_on(model(&base).complete(&request(), &mut sink)).expect_err("429");
    assert_eq!(
        err,
        PortError::RateLimited {
            retry_after_ms: 7_000
        }
    );
}

#[test]
fn rate_limit_con_reset_estilo_go() {
    if dentro_del_sandbox() {
        return;
    }
    let (base, _seen) = serve(
        "429 Too Many Requests",
        &format!("{JSON}x-ratelimit-reset-requests: 1m30s\r\n"),
        r#"{"error":{"message":"slow down"}}"#.into(),
    );
    let mut sink: Vec<String> = Vec::new();
    let err = block_on(model(&base).complete(&request(), &mut sink)).expect_err("429");
    assert_eq!(
        err,
        PortError::RateLimited {
            retry_after_ms: 90_000
        }
    );
}

#[test]
fn cuota_agotada_no_se_reintenta() {
    if dentro_del_sandbox() {
        return;
    }
    let body = r#"{"error":{"message":"You exceeded your current quota","type":"insufficient_quota","code":"insufficient_quota"}}"#;
    let (base, _seen) = serve("429 Too Many Requests", JSON, body.into());
    let mut sink: Vec<String> = Vec::new();
    let err = block_on(model(&base).complete(&request(), &mut sink)).expect_err("cuota");
    assert_eq!(err, PortError::QuotaExhausted { until_ms: None });
    assert!(!err.is_retryable());
}

#[test]
fn key_invalida_es_unauthorized_y_no_filtra_la_key() {
    if dentro_del_sandbox() {
        return;
    }
    let body = r#"{"error":{"message":"Invalid API Key","type":"invalid_request_error","code":"invalid_api_key"}}"#;
    let (base, _seen) = serve("401 Unauthorized", JSON, body.into());
    let mut sink: Vec<String> = Vec::new();
    let err = block_on(model(&base).complete(&request(), &mut sink)).expect_err("401");
    assert!(
        matches!(&err, PortError::Unauthorized(m) if m.contains("Invalid API Key")),
        "{err:?}"
    );
    assert!(!err.to_string().contains(KEY));
}

#[test]
fn error_a_mitad_del_stream_con_http_200() {
    if dentro_del_sandbox() {
        return;
    }
    let body = sse(&[
        r#"{"choices":[{"delta":{"content":"parcial"}}]}"#,
        r#"{"error":{"code":"server_error","message":"upstream cayó"},"choices":[{"delta":{"content":""},"finish_reason":"error"}]}"#,
    ]);
    let (base, _seen) = serve("200 OK", SSE, format!(": OPENROUTER PROCESSING\n\n{body}"));
    let mut sink: Vec<String> = Vec::new();
    let err = block_on(model(&base).complete(&request(), &mut sink)).expect_err("error");
    assert!(
        matches!(&err, PortError::Unavailable(m) if m.contains("upstream cayó")),
        "{err:?}"
    );
    assert!(err.is_retryable());
}

#[test]
fn servidor_caido_es_reintentable() {
    if dentro_del_sandbox() {
        return;
    }
    let port = TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port();
    let mut sink: Vec<String> = Vec::new();
    let err = block_on(model(&format!("http://127.0.0.1:{port}")).complete(&request(), &mut sink))
        .expect_err("sin servidor");
    assert!(err.is_retryable(), "{err:?}");
    assert!(!err.to_string().contains(KEY));
}

#[test]
fn modelo_vacio_se_rechaza_sin_red() {
    let mut sink: Vec<String> = Vec::new();
    for bad in ["", "  ", "a\nb"] {
        let mut req = request();
        req.model = bad.into();
        let err =
            block_on(model("http://127.0.0.1:9").complete(&req, &mut sink)).expect_err("inválido");
        assert!(matches!(err, PortError::Invalid(_)), "{bad:?}: {err:?}");
    }
}

#[test]
fn soltar_el_futuro_corta_la_conexion() {
    if dentro_del_sandbox() {
        return;
    }
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        read_request(&mut stream);
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
            )
            .expect("head");
        // Comentarios sin fin: el cliente debe cortar al soltarse el futuro.
        let start = Instant::now();
        let cut = loop {
            if stream.write_all(b"data: {\"choices\":[]}\n\n").is_err() {
                break true;
            }
            if start.elapsed() > Duration::from_secs(10) {
                break false;
            }
            thread::sleep(Duration::from_millis(20));
        };
        let _ = tx.send(cut);
    });

    let m = model(&base);
    let req = request();
    let mut sink: Vec<String> = Vec::new();
    let mut fut = Box::pin(m.complete(&req, &mut sink));
    let mut cx = Context::from_waker(Waker::noop());
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(300) {
        assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
        thread::sleep(Duration::from_millis(10));
    }
    drop(fut);
    assert!(
        rx.recv_timeout(Duration::from_secs(10)).expect("servidor"),
        "la conexión siguió abierta tras soltar el futuro"
    );
}

#[test]
fn catalogo_filtra_y_ordena() {
    if dentro_del_sandbox() {
        return;
    }
    let body = r#"{"object":"list","data":[
        {"id":"whisper-large-v3","owned_by":"OpenAI","context_window":448},
        {"id":"qwen/qwen3.8-27b","owned_by":"Alibaba Cloud","context_window":131072,"context_length":131072},
        {"id":"openai/gpt-oss-120b","owned_by":"OpenAI","context_window":131072},
        {"id":"viejo","owned_by":"X","context_window":131072,"active":false},
        {"id":"allam-2-7b","owned_by":"SDAIA","context_window":4096}
    ]}"#;
    let (base, seen) = serve("200 OK", JSON, body.into());
    let models = block_on(model(&base).list_models()).expect("catálogo");
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["openai/gpt-oss-120b", "qwen/qwen3.8-27b"]);
    assert_eq!(models[0].ctx_window, Some(131_072));
    assert_eq!(models[0].owner.as_deref(), Some("OpenAI"));
    let seen = seen.recv_timeout(Duration::from_secs(5)).expect("petición");
    assert_eq!(seen.request_line, "GET /v1/models HTTP/1.1");
    assert_eq!(
        seen.header("authorization"),
        Some(format!("Bearer {KEY}").as_str())
    );
}

#[test]
fn el_catalogo_de_openrouter_respeta_la_privacidad_de_la_cuenta() {
    // #200: `/models/user` deja fuera los `:free` cuyo único proveedor
    // entrena con los prompts (los que dan 404 «data policy»).
    if dentro_del_sandbox() {
        return;
    }
    let body = r#"{"data":[
        {"id":"google/gemma-4-31b-it:free","context_length":262144,"supported_parameters":["tools"]},
        {"id":"openai/gpt-oss-120b","context_length":131072,"supported_parameters":["tools"]}
    ],"total_count":2}"#;
    let (base, seen) = serve("200 OK", JSON, body.into());
    let m = OpenAiModel::with_base_url(&OPENROUTER, Some(ApiKey::new(KEY).expect("key")), &base);
    let models = block_on(m.list_models()).expect("catálogo");
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["google/gemma-4-31b-it:free"]);
    let seen = seen.recv_timeout(Duration::from_secs(5)).expect("petición");
    assert_eq!(seen.request_line, "GET /v1/models/user?limit=1000 HTTP/1.1");
}

#[test]
fn groq_sin_peticiones_del_dia_es_cuota_agotada() {
    if dentro_del_sandbox() {
        return;
    }
    let (base, _seen) = serve(
        "429 Too Many Requests",
        &format!("{JSON}retry-after: 2\r\nx-ratelimit-remaining-requests: 0\r\nx-ratelimit-reset-requests: 2h\r\n"),
        r#"{"error":{"message":"Rate limit reached for requests per day (RPD)","type":"requests","code":"rate_limit_exceeded"}}"#.into(),
    );
    let m = OpenAiModel::with_base_url(&GROQ, Some(ApiKey::new(KEY).expect("key")), &base);
    let mut sink: Vec<String> = Vec::new();
    let mut req = request();
    req.model = "groq/openai/gpt-oss-120b".into();
    let err = block_on(m.complete(&req, &mut sink)).expect_err("cuota");
    let PortError::QuotaExhausted {
        until_ms: Some(until),
    } = err
    else {
        panic!("se esperaba QuotaExhausted con hora: {err:?}");
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("reloj")
        .as_millis() as u64;
    assert!(
        until > now + 7_000_000 && until <= now + 7_200_000,
        "{until} vs {now}"
    );
}

#[test]
fn groq_quita_su_prefijo_antes_de_llamar() {
    if dentro_del_sandbox() {
        return;
    }
    let body = sse(&[r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#]);
    let (base, seen) = serve("200 OK", SSE, body);
    let m = OpenAiModel::with_base_url(&GROQ, Some(ApiKey::new(KEY).expect("key")), &base);
    let mut req = request();
    req.model = "groq/openai/gpt-oss-120b".into();
    req.thinking_tokens = Some(30_000);
    let mut sink: Vec<String> = Vec::new();
    block_on(m.complete(&req, &mut sink)).expect("respuesta");
    let seen = seen.recv_timeout(Duration::from_secs(5)).expect("petición");
    let body: serde_json::Value = serde_json::from_str(&seen.body).expect("json");
    assert_eq!(body["model"], "openai/gpt-oss-120b");
    assert_eq!(body["reasoning_effort"], "high");
    assert_eq!(m.provider(), "groq");
    assert!(!m.capabilities("groq/openai/gpt-oss-120b").parallel_tools);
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
