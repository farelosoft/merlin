//! `merlin-github` contra las suites de contrato de los puertos, sobre
//! respuestas reales grabadas (`examples/record.rs`). Un transporte de
//! repetición sirve cada intercambio en orden por método y ruta, y falla si
//! el adaptador pide algo que no está grabado.
#![allow(clippy::expect_used, clippy::panic)]

use merlin_github::GitHub;
use merlin_github::http::{Http, Request, Response, read_body};
use merlin_ports::{CiProvider, PortError, RepoRef, contract};
use pollster::block_on;
use serde::Deserialize;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

#[derive(Debug, Deserialize)]
struct Exchange {
    method: String,
    path: String,
    status: u16,
    etag: Option<String>,
    body: String,
    #[serde(default)]
    expect_if_none_match: bool,
}

#[derive(Debug, Default)]
struct Replay {
    queue: Mutex<HashMap<(String, String), VecDeque<Exchange>>>,
    /// Peticiones hechas, para comprobar qué pidió el adaptador.
    seen: Mutex<Vec<Request>>,
}

impl Replay {
    fn load(names: &[&str]) -> Self {
        let replay = Replay::default();
        for name in names {
            let path = format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
            let text = std::fs::read_to_string(&path).expect("fixture");
            let list: Vec<Exchange> = serde_json::from_str(&text).expect("json");
            let mut q = replay.queue.lock().expect("lock");
            for e in list {
                q.entry((e.method.clone(), e.path.clone()))
                    .or_default()
                    .push_back(e);
            }
        }
        replay
    }

    fn pending(&self) -> usize {
        self.queue
            .lock()
            .expect("lock")
            .values()
            .map(VecDeque::len)
            .sum()
    }
}

impl Http for Replay {
    fn send(&self, req: &Request) -> Result<Response, PortError> {
        self.seen.lock().expect("lock").push(req.clone());
        let key = (req.method.as_str().to_owned(), req.path.clone());
        let e = self
            .queue
            .lock()
            .expect("lock")
            .get_mut(&key)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| panic!("petición no grabada: {} {}", key.0, key.1));
        if e.expect_if_none_match {
            assert!(
                req.if_none_match.is_some(),
                "la segunda consulta de checks debe mandar If-None-Match"
            );
        }
        let body = read_body(e.body.as_bytes(), req.max_body, req.overflow)
            .expect("leer")
            .ok_or_else(|| PortError::Invalid("cuerpo demasiado grande".into()))?;
        Ok(Response {
            status: e.status,
            etag: e.etag,
            body,
            ..Response::default()
        })
    }
}

/// El transporte compartido, para mirar después qué quedó sin pedir.
#[derive(Debug, Clone)]
struct Shared(Arc<Replay>);

impl Http for Shared {
    fn send(&self, req: &Request) -> Result<Response, PortError> {
        self.0.send(req)
    }
}

fn replay(names: &[&str]) -> (GitHub<Shared>, Arc<Replay>) {
    let r = Arc::new(Replay::load(names));
    (GitHub::new(Shared(Arc::clone(&r))), r)
}

fn merlin() -> RepoRef {
    RepoRef {
        owner: "farelosoft".into(),
        name: "merlin".into(),
    }
}

#[test]
fn issue_tracker_cumple_el_contrato() {
    let (gh, r) = replay(&["issues"]);
    block_on(contract::issue_tracker(&gh, &merlin(), 161, 158, 999_999))
        .expect("contrato de IssueTracker");
    assert_eq!(r.pending(), 0, "todo lo grabado se usó");
}

#[test]
fn el_arbol_de_issues_cumple_el_contrato() {
    // Grabado con `TREE=1`: los sub-issues de la Feature #242 y la HU #249.
    let (gh, r) = replay(&["issues-tree"]);
    block_on(contract::issue_tracker_tree(
        &gh,
        &merlin(),
        242,
        249,
        999_999,
    ))
    .expect("contrato del árbol");
    assert_eq!(r.pending(), 0, "todo lo grabado se usó");
}

#[test]
fn las_escrituras_de_issue_tracker_cumplen_el_contrato() {
    // Grabado con `WRITES=1` sobre #244 (ADR-0023 §0): cuerpo, etiqueta y
    // estado en el Project, sin cambiar el issue.
    let (gh, r) = replay(&["issues-write"]);
    block_on(contract::issue_tracker_writes(
        &gh,
        &merlin(),
        244,
        "Lista",
        999_999,
    ))
    .expect("contrato de escrituras de IssueTracker");
    assert_eq!(r.pending(), 0, "todo lo grabado se usó");
    let seen = r.seen.lock().expect("lock");
    let sent: Vec<serde_json::Value> = seen
        .iter()
        .filter_map(|q| q.body.as_deref())
        .map(|b| serde_json::from_slice(b).expect("json"))
        .collect();
    assert!(sent[0].get("body").is_some() && sent[0].as_object().map(|o| o.len()) == Some(1));
    assert_eq!(sent[1], serde_json::json!({ "labels": ["refinada"] }));
    assert!(
        sent[2]["query"]
            .as_str()
            .is_some_and(|q| q.contains("projectItems"))
    );
    assert!(
        sent[3]["query"]
            .as_str()
            .is_some_and(|q| q.contains("updateProjectV2ItemFieldValue"))
    );
}

#[test]
fn code_host_cumple_el_contrato() {
    let (gh, r) = replay(&["pulls"]);
    block_on(contract::code_host(
        &gh,
        &merlin(),
        "victorfrl/test/134-corpus-de-bugs",
    ))
    .expect("contrato de CodeHost");
    assert_eq!(r.pending(), 0, "todo lo grabado se usó");
    let seen = r.seen.lock().expect("lock");
    let post = seen
        .iter()
        .find_map(|q| q.body.as_ref())
        .expect("abrió un PR");
    let body: serde_json::Value = serde_json::from_slice(post).expect("json");
    assert_eq!(body["head"], "victorfrl/test/134-corpus-de-bugs");
    assert_eq!(body["base"], "main");
}

#[test]
fn editar_el_cuerpo_manda_patch_solo_con_el_cuerpo() {
    use merlin_ports::CodeHost;
    let (gh, r) = replay(&["pulls-edit"]);
    block_on(gh.update_pull_request_body(&merlin(), 253, "nuevo")).expect("editar");
    assert!(matches!(
        block_on(gh.update_pull_request_body(&merlin(), 999_999, "x")),
        Err(PortError::NotFound(_))
    ));
    assert_eq!(r.pending(), 0, "todo lo grabado se usó");
    let seen = r.seen.lock().expect("lock");
    let sent: serde_json::Value =
        serde_json::from_slice(seen[0].body.as_deref().expect("cuerpo")).expect("json");
    assert_eq!(
        sent,
        serde_json::json!({ "body": "nuevo" }),
        "ni título ni estado"
    );
}

#[test]
fn ci_provider_cumple_el_contrato_y_usa_etag() {
    let (gh, r) = replay(&["checks"]);
    block_on(contract::ci_provider(
        &gh,
        &merlin(),
        "0a1a0b5372b375f1d2519ac3a194898141000899",
        1,
    ))
    .expect("contrato de CiProvider");
    assert_eq!(r.pending(), 0, "todo lo grabado se usó (incluido el 304)");
}

#[test]
fn los_checks_grabados_se_leen_bien() {
    let (gh, _) = replay(&["checks"]);
    let checks =
        block_on(gh.checks(&merlin(), "0a1a0b5372b375f1d2519ac3a194898141000899")).expect("checks");
    let deny = checks
        .iter()
        .find(|c| c.name == "cargo deny")
        .expect("está el check de cargo deny");
    assert!(deny.is_failed());
    assert_eq!(
        deny.id, 147_192_897_759,
        "en Actions, el id del check es el del job"
    );
}
