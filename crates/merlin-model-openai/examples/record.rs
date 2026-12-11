//! Graba respuestas SSE reales de cada proveedor para los tests (#143).
//!
//! ```sh
//! cargo run --release -p merlin-model-openai --example record
//! cargo run --release -p merlin-model-openai --example record -- cerebras/gpt-oss-120b
//! ```
//!
//! Sin argumentos usa los modelos de `docs/guia/modelos.md`. Por proveedor
//! corre la misma batería: texto, texto sin pedir `usage`, una tool, tools en
//! paralelo, razonamiento, contexto largo, una muestra fija de latencia y un
//! 429 forzado con una ráfaga. Escribe en `tests/fixtures/<dialecto>/`:
//! `<caso>.sse` (el cuerpo crudo), `<caso>.json` (estado, cabeceras de límite
//! y tiempos) y `resumen.md` (lo que la documentación no dice).
//!
//! Todo pasa por `merlin_domain::redact` y además se borran los ids de
//! organización, de petición y de generación. Falla si la key quedó en algo.
//! Las keys salen del entorno o del llavero y nunca se imprimen.
//!
//! Variables: `BURST` (peticiones de la ráfaga; por defecto 40, 22 en
//! OpenRouter, que da 50 al día), `LONG_TOKENS` (tamaño aproximado del
//! contexto largo; 6000) y `SKIP` (casos a saltar, separados por coma).
#![allow(clippy::print_stdout, clippy::expect_used)]

use merlin_domain::PermissionClass;
use merlin_model_openai::{ApiKey, Dialect, request_body, split_model};
use merlin_ports::{Content, Message, ModelRequest, Role, ToolSpec};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const DEFAULTS: &[&str] = &[
    "groq/openai/gpt-oss-120b",
    "cerebras/gpt-oss-120b",
    "openrouter/google/gemma-4-31b-it:free",
];

/// Cabeceras que se guardan: los límites. El resto (ids de petición,
/// región, Cloudflare) no aporta y puede identificar la cuenta.
fn keep_header(name: &str) -> bool {
    name.starts_with("x-ratelimit") || name == "retry-after" || name == "content-type"
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// Ids que identifican la cuenta o la petición: prefijo → reemplazo.
const IDS: &[&str] = &["org_", "req_", "chatcmpl-", "gen-", "user_", "proj_"];

/// Redactor general más los ids de cuenta y de petición.
fn scrub(text: &str, secret: &str) -> String {
    let mut out = merlin_domain::redact(text).into_owned();
    for prefix in IDS {
        let mut next = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(i) = rest.find(prefix) {
            let boundary = rest[..i]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_ascii_alphanumeric());
            let tail = &rest[i + prefix.len()..];
            let len = tail
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .unwrap_or(tail.len());
            next.push_str(&rest[..i + prefix.len()]);
            if boundary && len >= 6 {
                next.push_str("redactado");
            } else {
                next.push_str(&tail[..len]);
            }
            rest = &tail[len..];
        }
        next.push_str(rest);
        out = next;
    }
    assert!(!out.contains(secret), "la key quedó en una respuesta");
    out
}

fn tool(name: &str, description: &str) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema_json:
            r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}"#
                .into(),
        class: PermissionClass::Read,
    }
}

fn ask(model: &str, prompt: &str, tools: Vec<ToolSpec>, max: u32) -> ModelRequest {
    ModelRequest {
        model: model.into(),
        system: vec![],
        tools,
        messages: vec![Message {
            role: Role::User,
            content: vec![Content::Text {
                text: prompt.into(),
                signature: None,
            }],
        }],
        max_tokens: max,
        thinking_tokens: None,
    }
}

/// Texto determinista de ~`tokens` tokens con una aguja en el medio.
fn haystack(tokens: usize) -> String {
    let lines = tokens / 12;
    let mut s = String::with_capacity(lines * 60);
    for i in 0..lines {
        if i == lines / 2 {
            s.push_str("Dato clave: la piedra de Manolo pesa 314 gramos.\n");
        }
        s.push_str(&format!(
            "Línea {i}: el armadillo cava, come hormigas y duerme de día.\n"
        ));
    }
    s
}

/// Lo que dejó una petición.
struct Recorded {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
    /// Primer delta con texto, razonamiento o tool call.
    ttft_ms: Option<u128>,
    total_ms: u128,
}

struct Http {
    agent: ureq::Agent,
    url: String,
    key: String,
}

impl Http {
    fn new(dialect: &Dialect, key: String) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(600)))
            .build();
        Self {
            agent: config.into(),
            url: format!("{}/chat/completions", dialect.base_url),
            key,
        }
    }

    fn post(&self, body: &[u8]) -> Recorded {
        let t = Instant::now();
        let resp = self
            .agent
            .post(&self.url)
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .header("authorization", &format!("Bearer {}", self.key))
            .send(body)
            .expect("POST");
        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .filter(|(k, _)| keep_header(k.as_str()))
            .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_owned()))
            .collect();
        let mut reader = BufReader::new(resp.into_body().into_reader());
        let mut out = String::new();
        let mut ttft = None;
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            if ttft.is_none() && first_token(&line) {
                ttft = Some(t.elapsed().as_millis());
            }
            out.push_str(&line);
            line.clear();
        }
        let _ = reader.read_to_string(&mut out);
        Recorded {
            status,
            headers,
            body: out,
            ttft_ms: ttft,
            total_ms: t.elapsed().as_millis(),
        }
    }

    /// Como `post`, pero si el minuto ya se gastó espera y repite una vez:
    /// el caso quiere la respuesta, no el 429 (ese tiene su propio caso).
    fn post_patient(&self, body: &[u8]) -> Recorded {
        let r = self.post(body);
        if r.status != 429 {
            return r;
        }
        let wait = r
            .headers
            .iter()
            .find(|(k, _)| k == "retry-after")
            .and_then(|(_, v)| v.parse::<f64>().ok())
            .unwrap_or(30.0)
            .clamp(1.0, 65.0);
        println!("  429; espero {wait:.0} s y repito");
        std::thread::sleep(Duration::from_secs_f64(wait));
        self.post(body)
    }
}

fn first_token(line: &str) -> bool {
    let Some(data) = line.strip_prefix("data:") else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(data.trim()) else {
        return false;
    };
    let d = &v["choices"][0]["delta"];
    ["content", "reasoning", "reasoning_content"]
        .iter()
        .any(|k| d[k].as_str().is_some_and(|s| !s.is_empty()))
        || d["tool_calls"].is_array()
}

/// Lo que se aprende de un SSE: campos de los deltas, `usage` y
/// `finish_reason`.
#[derive(Default)]
struct Facts {
    delta_keys: BTreeSet<String>,
    top_keys: BTreeSet<String>,
    usage: bool,
    usage_keys: BTreeSet<String>,
    finish: BTreeSet<String>,
    completion_tokens: Option<u64>,
}

fn facts(body: &str) -> Facts {
    let mut f = Facts::default();
    for line in body.lines() {
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        if let Some(o) = v.as_object() {
            f.top_keys.extend(o.keys().cloned());
        }
        for c in v["choices"].as_array().into_iter().flatten() {
            if let Some(d) = c["delta"].as_object() {
                f.delta_keys.extend(d.keys().cloned());
            }
            if let Some(r) = c["finish_reason"].as_str() {
                f.finish.insert(r.to_owned());
            }
        }
        // Groq manda el usage también dentro de `x_groq`.
        for u in [&v["usage"], &v["x_groq"]["usage"]] {
            if let Some(o) = u.as_object() {
                f.usage = true;
                f.usage_keys.extend(o.keys().cloned());
                if let Some(n) = o.get("completion_tokens").and_then(Value::as_u64) {
                    f.completion_tokens = Some(n);
                }
            }
        }
    }
    f
}

fn join(s: &BTreeSet<String>) -> String {
    if s.is_empty() {
        "—".into()
    } else {
        s.iter()
            .map(|k| format!("`{k}`"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn save(dir: &Path, case: &str, model: &str, r: &Recorded, secret: &str) {
    std::fs::write(dir.join(format!("{case}.sse")), scrub(&r.body, secret)).expect("sse");
    let headers: serde_json::Map<String, Value> = r
        .headers
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(scrub(v, secret))))
        .collect();
    let meta = json!({
        "model": model,
        "status": r.status,
        "headers": headers,
        "ttft_ms": r.ttft_ms,
        "total_ms": r.total_ms,
    });
    std::fs::write(
        dir.join(format!("{case}.json")),
        serde_json::to_string_pretty(&meta).expect("json") + "\n",
    )
    .expect("json");
}

fn body_of(dialect: &Dialect, req: &ModelRequest) -> Vec<u8> {
    request_body(dialect, req).expect("cuerpo")
}

/// Le quita a un cuerpo `stream_options` para ver si `usage` llega igual.
fn without_usage(body: &[u8]) -> Vec<u8> {
    let mut v: Value = serde_json::from_slice(body).expect("json");
    if let Some(o) = v.as_object_mut() {
        o.remove("stream_options");
    }
    serde_json::to_vec(&v).expect("json")
}

fn record(spec: &str, skip: &BTreeSet<String>) -> String {
    let (dialect, _) = split_model(spec).expect("dialecto/modelo");
    let key = ApiKey::for_dialect(dialect)
        .expect("key")
        .expect("el dialecto pide key");
    // La key solo se usa para la cabecera y para comprobar que no quedó.
    let secret = key_text(&key);
    let http = Http::new(dialect, secret.clone());
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(dialect.id);
    std::fs::create_dir_all(&dir).expect("dir");
    println!("== {spec}");

    let read = tool("fs.read", "Lee un archivo del proyecto.");
    let list = tool("fs.list", "Lista una carpeta del proyecto.");
    let mut cases: Vec<(&str, Vec<u8>)> = Vec::new();
    let texto = ask(spec, "Di en una frase qué es un armadillo.", vec![], 512);
    cases.push(("texto", body_of(dialect, &texto)));
    cases.push(("texto-sin-usage", without_usage(&body_of(dialect, &texto))));
    cases.push((
        "tool",
        body_of(
            dialect,
            &ask(
                spec,
                "Lee el archivo a.txt con la tool.",
                vec![read.clone()],
                1024,
            ),
        ),
    ));
    cases.push((
        "paralelo",
        body_of(
            dialect,
            &ask(
                spec,
                "En una sola respuesta y a la vez: lee a.txt con fs.read y lista la carpeta src con fs.list.",
                vec![read, list],
                1024,
            ),
        ),
    ));
    let mut think = ask(
        spec,
        "Un armadillo cava 3 m el lunes y cada día cava el doble que el anterior. ¿Cuántos metros lleva el domingo? Responde solo el número.",
        vec![],
        4096,
    );
    think.thinking_tokens = Some(30_000);
    cases.push(("razonamiento", body_of(dialect, &think)));
    let long_tokens = var("LONG_TOKENS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(6_000);
    let long = format!(
        "{}\n¿Cuánto pesa la piedra de Manolo? Responde en una frase.",
        haystack(long_tokens)
    );
    cases.push(("largo", body_of(dialect, &ask(spec, &long, vec![], 512))));

    let mut summary = vec![
        format!("# {} · `{spec}`\n", dialect.id),
        "Grabado con `cargo run --release -p merlin-model-openai --example record`.\n".into(),
        "| caso | estado | TTFT ms | total ms | campos del delta | `usage` | `finish_reason` |"
            .into(),
        "| --- | --- | --- | --- | --- | --- | --- |".into(),
    ];
    for (case, body) in &cases {
        if skip.contains(*case) {
            continue;
        }
        let r = http.post_patient(body);
        let f = facts(&r.body);
        println!(
            "  {case}: {} · ttft {:?} ms · {} ms",
            r.status, r.ttft_ms, r.total_ms
        );
        summary.push(format!(
            "| {case} | {} | {} | {} | {} | {} | {} |",
            r.status,
            r.ttft_ms.map_or("—".into(), |t| t.to_string()),
            r.total_ms,
            join(&f.delta_keys),
            if f.usage {
                join(&f.usage_keys)
            } else {
                "no".into()
            },
            join(&f.finish),
        ));
        save(&dir, case, spec, &r, &secret);
    }

    // Muestra fija de latencia: 3 veces la misma petición, se toma la mediana.
    if !skip.contains("muestra") {
        let mut sample = ask(
            spec,
            "Explica en unas 300 palabras cómo se defiende un armadillo.",
            vec![],
            1024,
        );
        sample.thinking_tokens = Some(1_000);
        let body = body_of(dialect, &sample);
        let mut runs: Vec<(u128, f64)> = Vec::new();
        for i in 0..3 {
            let r = http.post_patient(&body);
            let f = facts(&r.body);
            if let (200, Some(ttft), Some(n)) = (r.status, r.ttft_ms, f.completion_tokens) {
                let gen_s = (r.total_ms.saturating_sub(ttft)).max(1) as f64 / 1000.0;
                runs.push((ttft, n as f64 / gen_s));
            }
            if i == 0 {
                save(&dir, "muestra", spec, &r, &secret);
            }
        }
        runs.sort_by_key(|r| r.0);
        let ttft = runs.get(runs.len() / 2).map(|r| r.0);
        let mut tps: Vec<f64> = runs.iter().map(|r| r.1).collect();
        tps.sort_by(f64::total_cmp);
        let tps = tps.get(tps.len() / 2).copied();
        println!("  muestra: TTFT {ttft:?} ms · {tps:?} tokens/s");
        summary.push(format!(
            "\n**Muestra fija** (mediana de {}): TTFT {} ms · {} tokens/s.",
            runs.len(),
            ttft.map_or("—".into(), |t| t.to_string()),
            tps.map_or("—".into(), |t| format!("{t:.0}")),
        ));
    }

    // 429 forzado: una ráfaga en paralelo de peticiones mínimas.
    if !skip.contains("429") {
        let burst: usize = var("BURST")
            .and_then(|v| v.parse().ok())
            .unwrap_or(if dialect.id == "openrouter" { 22 } else { 40 });
        let mut tiny = ask(spec, "Di hola.", vec![], 16);
        tiny.thinking_tokens = Some(1);
        let body = body_of(dialect, &tiny);
        let t = Instant::now();
        let results: Vec<Recorded> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..burst).map(|_| s.spawn(|| http.post(&body))).collect();
            hs.into_iter().filter_map(|h| h.join().ok()).collect()
        });
        let ok = results.iter().filter(|r| r.status == 200).count();
        let first = results.iter().find(|r| r.status == 429);
        println!(
            "  429: {ok}/{burst} OK en {} ms; 429 {}",
            t.elapsed().as_millis(),
            if first.is_some() { "sí" } else { "no" }
        );
        summary.push(format!(
            "\n**Ráfaga de {burst}** en paralelo: {ok} con 200, {} con 429, otros {:?}.",
            results.iter().filter(|r| r.status == 429).count(),
            results
                .iter()
                .map(|r| r.status)
                .filter(|s| *s != 200 && *s != 429)
                .collect::<Vec<_>>(),
        ));
        if let Some(r) = first {
            save(&dir, "429", spec, r, &secret);
            summary.push(format!(
                "Cabeceras del 429: {}.",
                r.headers
                    .iter()
                    .map(|(k, v)| format!("`{k}: {}`", scrub(v, &secret)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        // Los límites que anuncia una respuesta normal.
        if let Some(r) = results.iter().find(|r| r.status == 200) {
            summary.push(format!(
                "Cabeceras de límite en un 200: {}.",
                r.headers
                    .iter()
                    .filter(|(k, _)| k != "content-type")
                    .map(|(k, v)| format!("`{k}: {}`", scrub(v, &secret)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }

    let text = summary.join("\n") + "\n";
    std::fs::write(dir.join("resumen.md"), &text).expect("resumen");
    text
}

/// El texto de la key, solo para la cabecera y la comprobación.
fn key_text(key: &ApiKey) -> String {
    key.expose().to_owned()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let specs: Vec<String> = if args.is_empty() {
        DEFAULTS.iter().map(|s| (*s).to_owned()).collect()
    } else {
        args
    };
    let skip: BTreeSet<String> = var("SKIP")
        .map(|s| s.split(',').map(|c| c.trim().to_owned()).collect())
        .unwrap_or_default();
    for spec in specs {
        let text = record(&spec, &skip);
        println!("{text}");
    }
}
