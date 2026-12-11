#![allow(clippy::expect_used)] // tests de integración
//! El adaptador contra un servidor HTTP local que imita a la API.

use merlin_model_gemini::{ApiKey, GeminiModel};
use merlin_ports::{Content, Message, ModelPort, ModelRequest, PortError, Role, StopReason};
use pollster::block_on;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const KEY: &str = "AIza-clave-de-prueba";

/// Petición tal como llegó al servidor.
#[derive(Debug)]
struct Seen {
    request_line: String,
    headers: Vec<(String, String)>,
    body: String,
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

/// Servidor de una sola conexión: responde `status` con `body` y devuelve lo recibido.
fn serve(status: &str, content_type: &str, body: String) -> (String, mpsc::Receiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let (tx, rx) = mpsc::channel();
    let status = status.to_owned();
    let content_type = content_type.to_owned();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let seen = read_request(&mut stream);
        let head = format!(
            "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).expect("head");
        stream.write_all(body.as_bytes()).expect("body");
        let _ = tx.send(seen);
    });
    (base, rx)
}

fn model(base: &str) -> GeminiModel {
    GeminiModel::with_base_url(ApiKey::new(KEY).expect("key"), base)
}

fn request(model: &str) -> ModelRequest {
    ModelRequest {
        model: model.into(),
        system: vec![],
        tools: vec![],
        messages: vec![Message {
            role: Role::User,
            content: vec![Content::Text {
                text: "hola".into(),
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
        .map(|c| format!("data: {c}\r\n\r\n"))
        .collect()
}

#[test]
fn stream_completo_y_la_key_solo_va_en_la_cabecera() {
    if dentro_del_sandbox() {
        return;
    }
    let body = sse(&[
        r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"Ho"}]}}]}"#,
        r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"la"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":2}}"#,
    ]);
    let (base, seen) = serve("200 OK", "text/event-stream", body);
    let mut sink: Vec<String> = Vec::new();
    let resp = block_on(model(&base).complete(&request("gemini-4-hydrogen"), &mut sink))
        .expect("respuesta");
    assert_eq!(sink, ["text:Ho", "text:la"]);
    assert_eq!(resp.stop, StopReason::EndTurn);
    assert_eq!(resp.usage.input, 3);
    assert_eq!(
        resp.content,
        [Content::Text {
            text: "Hola".into(),
            signature: None
        }]
    );

    let seen = seen.recv_timeout(Duration::from_secs(5)).expect("petición");
    assert_eq!(
        seen.request_line,
        "POST /v1beta/models/gemini-4-hydrogen:streamGenerateContent?alt=sse HTTP/1.1"
    );
    assert!(!seen.request_line.contains(KEY), "la key no va en la URL");
    assert!(
        seen.headers
            .contains(&("x-goog-api-key".into(), KEY.into()))
    );
    let body: serde_json::Value = serde_json::from_str(&seen.body).expect("json");
    assert_eq!(body["contents"][0]["parts"][0]["text"], "hola");
    assert_eq!(
        body["generationConfig"]["thinkingConfig"]["includeThoughts"],
        true
    );
}

#[test]
fn rate_limit_con_retry_delay() {
    if dentro_del_sandbox() {
        return;
    }
    let body = r#"{"error":{"code":429,"message":"Quota exceeded","status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"7s"}]}}"#;
    let (base, _seen) = serve("429 Too Many Requests", "application/json", body.into());
    let mut sink: Vec<String> = Vec::new();
    let err =
        block_on(model(&base).complete(&request("gemini-4-hydrogen"), &mut sink)).expect_err("429");
    assert_eq!(
        err,
        PortError::RateLimited {
            retry_after_ms: 7_000
        }
    );
}

#[test]
fn key_invalida_es_unauthorized_y_no_filtra_la_key() {
    if dentro_del_sandbox() {
        return;
    }
    let body = r#"{"error":{"code":403,"message":"API key not valid. Please pass a valid API key.","status":"PERMISSION_DENIED"}}"#;
    let (base, _seen) = serve("403 Forbidden", "application/json", body.into());
    let mut sink: Vec<String> = Vec::new();
    let err =
        block_on(model(&base).complete(&request("gemini-4-hydrogen"), &mut sink)).expect_err("403");
    assert!(matches!(err, PortError::Unauthorized(_)), "{err:?}");
    assert!(!err.to_string().contains(KEY));
}

#[test]
fn servidor_caido_es_unavailable() {
    if dentro_del_sandbox() {
        return;
    }
    // Un puerto recién liberado: nadie escucha.
    let port = TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port();
    let mut sink: Vec<String> = Vec::new();
    let err = block_on(
        model(&format!("http://127.0.0.1:{port}"))
            .complete(&request("gemini-4-hydrogen"), &mut sink),
    )
    .expect_err("sin servidor");
    assert!(err.is_retryable(), "{err:?}");
    assert!(!err.to_string().contains(KEY));
}

#[test]
fn modelo_con_caracteres_raros_se_rechaza_sin_red() {
    let mut sink: Vec<String> = Vec::new();
    for bad in ["", "../admin", "gemini?key=x", "a/b"] {
        let err = block_on(model("http://127.0.0.1:9").complete(&request(bad), &mut sink))
            .expect_err("inválido");
        assert!(matches!(err, PortError::Invalid(_)), "{bad}: {err:?}");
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
        // Fragmentos vacíos sin fin: el cliente debe cortar al soltarse el futuro.
        let start = Instant::now();
        let cut = loop {
            if stream.write_all(b"data: {}\r\n\r\n").is_err() {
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
    let req = request("gemini-4-hydrogen");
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
fn catalogo_solo_modelos_de_chat() {
    if dentro_del_sandbox() {
        return;
    }
    let body = r#"{"models":[
        {"name":"models/gemini-4-hydrogen","inputTokenLimit":1048576,"supportedGenerationMethods":["generateContent","countTokens"]},
        {"name":"models/text-embedding-004","inputTokenLimit":2048,"supportedGenerationMethods":["embedContent"]},
        {"name":"models/gemini-2.5-flash-preview-tts","inputTokenLimit":8192,"supportedGenerationMethods":["generateContent"]},
        {"name":"models/gemma-3-27b-it","inputTokenLimit":131072,"supportedGenerationMethods":["generateContent"]}
    ]}"#;
    let (base, seen) = serve("200 OK", "application/json", body.into());
    let list = block_on(model(&base).list_models()).expect("catálogo");
    let ids: Vec<&str> = list.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["gemini-4-hydrogen", "gemma-3-27b-it"]);
    assert_eq!(list[0].ctx_window, Some(1_048_576));
    let seen = seen.recv_timeout(Duration::from_secs(5)).expect("petición");
    assert!(
        seen.request_line
            .starts_with("GET /v1beta/models?pageSize=1000 ")
    );
    assert!(!seen.request_line.contains(KEY));
}

#[test]
fn acepta_el_prefijo_gemini() {
    if dentro_del_sandbox() {
        return;
    }
    let body = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"ok\"}]},\"finishReason\":\"STOP\"}]}\r\n\r\n".to_owned();
    let (base, seen) = serve("200 OK", "text/event-stream", body);
    let mut sink: Vec<String> = Vec::new();
    block_on(model(&base).complete(&request("gemini/gemini-4-neon"), &mut sink))
        .expect("respuesta");
    let seen = seen.recv_timeout(Duration::from_secs(5)).expect("petición");
    assert!(
        seen.request_line
            .contains("/models/gemini-4-neon:streamGenerateContent"),
        "{}",
        seen.request_line
    );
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
