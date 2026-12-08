//! Graba respuestas reales de la API para los tests de contrato
//! (`tests/fixtures/*.json`). Solo hace lecturas (GET); las escrituras que
//! no se pueden grabar sin abrir un PR de verdad se arman con el cuerpo real
//! de una lectura equivalente y quedan marcadas en `origin`.
//!
//! ```sh
//! GITHUB_TOKEN="$(gh auth token)" cargo run -p merlin-github --example record
//! ```
//!
//! Variables (por defecto, el repo de merlin):
//! `REPO` (owner/name), `ISSUE`, `PR`, `PR_HEAD`, `SHA` (commit con un check
//! fallido) y `JOB` (id de ese check).
#![allow(clippy::print_stdout, clippy::expect_used)]

use merlin_github::Token;
use merlin_github::http::{Http, Overflow, Request, Response, UreqHttp};
use serde_json::{Value, json};
use std::path::PathBuf;

fn var(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

/// Cuerpo como texto, redactado. Falla si el token aparece igual.
fn body(resp: &Response, secret: &str) -> String {
    let text = String::from_utf8_lossy(&resp.body);
    let red = merlin_domain::redact(&text).into_owned();
    assert!(!red.contains(secret), "el token quedó en una respuesta");
    red
}

fn exchange(method: &str, path: &str, resp: &Response, secret: &str, origin: &str) -> Value {
    json!({
        "method": method,
        "path": path,
        "status": resp.status,
        "etag": resp.etag,
        "body": body(resp, secret),
        "origin": origin,
    })
}

fn get(http: &UreqHttp, path: &str) -> Response {
    let r = http.send(&Request::get(path)).expect("GET");
    println!("GET {path} → {}", r.status);
    r
}

fn main() {
    // Con GITHUB_TOKEN: así se puede comprobar que no quedó en ningún cuerpo.
    let raw = std::env::var("GITHUB_TOKEN").unwrap_or_default();
    assert!(!raw.trim().is_empty(), "define GITHUB_TOKEN para grabar");
    let raw = raw.trim().to_owned();
    let (token, _) = Token::load().expect("token");
    let http = UreqHttp::new(token);
    let repo = var("REPO", "farelosoft/merlin");
    let owner = repo.split('/').next().unwrap_or_default().to_owned();
    let issue = var("ISSUE", "161");
    let pr = var("PR", "158");
    let head = var("PR_HEAD", "victorfrl/test/134-corpus-de-bugs");
    let sha = var("SHA", "0a1a0b5372b375f1d2519ac3a194898141000899");
    let job = var("JOB", "147192897759");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    std::fs::create_dir_all(&dir).expect("dir");
    let r = format!("/repos/{repo}");
    let live = "respuesta real grabada";

    // Issues: uno real, un PR y uno que no existe.
    let mut ex = Vec::new();
    for (n, why) in [
        (issue.as_str(), live),
        (pr.as_str(), live),
        ("999999", live),
    ] {
        let path = format!("{r}/issues/{n}");
        ex.push(exchange("GET", &path, &get(&http, &path), &raw, why));
    }
    write(&dir, "issues", &ex);

    // Contrato de CodeHost sobre la rama `head`: buscar (nada) → abrir →
    // buscar (lo encuentra) → abrir otra vez (422).
    let find = format!("{r}/pulls?state=open&per_page=1&head={owner}:{head}");
    let empty_path = format!("{r}/pulls?state=open&per_page=1&head={owner}:merlin-contrato-sin-pr");
    let empty = get(&http, &empty_path);
    let pull = get(&http, &format!("{r}/pulls/{pr}"));
    let found = get(&http, &find);
    let dup = Response {
        status: 422,
        body: format!(
            r#"{{"message":"Validation Failed","errors":[{{"resource":"PullRequest","code":"custom","message":"A pull request already exists for {owner}:{head}."}}],"documentation_url":"https://docs.github.com/rest/pulls/pulls#create-a-pull-request","status":"422"}}"#
        )
        .into_bytes(),
        ..Response::default()
    };
    let mut created = pull.clone();
    created.status = 201;
    write(
        &dir,
        "pulls",
        &[
            exchange(
                "GET",
                &find,
                &empty,
                &raw,
                "cuerpo real de buscar una rama sin PR",
            ),
            exchange(
                "POST",
                &format!("{r}/pulls"),
                &created,
                &raw,
                "cuerpo real de GET /pulls/{n}: misma forma que el 201 de crear",
            ),
            exchange("GET", &find, &found, &raw, live),
            exchange(
                "POST",
                &format!("{r}/pulls"),
                &dup,
                &raw,
                "escrito a mano con la forma documentada del 422 de GitHub",
            ),
        ],
    );

    // Checks: primera consulta, la misma con If-None-Match (304), la cola
    // del log del job fallido y el log de un job que no existe.
    let checks = format!("{r}/commits/{sha}/check-runs?per_page=100");
    let first = get(&http, &checks);
    let mut again = Request::get(checks.clone());
    again.if_none_match = first.etag.clone();
    let not_modified = http.send(&again).expect("304");
    println!("GET {checks} (If-None-Match) → {}", not_modified.status);
    let logs = format!("{r}/actions/jobs/{job}/logs");
    let mut tail = Request::get(logs.clone());
    tail.max_body = 4096;
    tail.overflow = Overflow::Tail;
    let log = http.send(&tail).expect("log");
    println!(
        "GET {logs} → {} ({} bytes de cola)",
        log.status,
        log.body.len()
    );
    let missing = format!("{r}/actions/jobs/1/logs");
    let mut ex = vec![
        exchange("GET", &checks, &first, &raw, live),
        exchange("GET", &checks, &not_modified, &raw, live),
        exchange(
            "GET",
            &logs,
            &log,
            &raw,
            "respuesta real grabada (últimos 4 KiB)",
        ),
        exchange("GET", &missing, &get(&http, &missing), &raw, live),
    ];
    if let Some(e) = ex.get_mut(1) {
        e["expect_if_none_match"] = json!(true);
    }
    write(&dir, "checks", &ex);
}

fn write(dir: &std::path::Path, name: &str, exchanges: &[Value]) {
    let path = dir.join(format!("{name}.json"));
    let text = serde_json::to_string_pretty(exchanges).expect("json");
    std::fs::write(&path, text + "\n").expect("escribir");
    println!("→ {}", path.display());
}
