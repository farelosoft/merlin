#![allow(clippy::expect_used, clippy::panic)] // tests de integración
//! `NewSession { issue }` (HU #165): la sesión arranca en la rama del issue,
//! con el issue como primer mensaje, o no arranca si la carpeta está sucia.

mod common;

use common::{Daemon, ISSUE, Seen, read_turn, subscribe};
use merlin_protocol::Event;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlind::Limits;

fn new_from_issue(d: &Daemon, c: &mut merlin_client::Client, n: u64) -> ServerMsg {
    c.request(&ClientMsg::NewSession {
        workspace: d.home.path().display().to_string(),
        model: None,
        project: None,
        task: None,
        issue: Some(n),
        refine: None,
    })
    .expect("new session")
}

#[test]
fn arranca_en_la_rama_con_el_issue_como_primer_mensaje() {
    let d = Daemon::start(1, Limits::default());
    let mut c = d.client();
    let ServerMsg::SessionCreated { session } = new_from_issue(&d, &mut c, ISSUE) else {
        panic!("esperaba SessionCreated");
    };
    subscribe(&mut c, session, 1);
    d.open_gate(1);
    let mut seen = Seen::default();
    read_turn(&mut c, &mut seen);
    let kinds: Vec<&str> = seen.events.iter().map(|(_, k)| k.as_str()).collect();
    // La HU ya está refinada: entra con sus criterios, sin Definir.
    assert_eq!(
        &kinds[..5],
        [
            "SessionStarted",
            "IssueLoaded",
            "BranchCreated",
            "CriteriaAgreed",
            "TurnStarted"
        ],
        "{kinds:?}"
    );
    let prompt = seen
        .decoded
        .iter()
        .find_map(|e| match e {
            Event::TurnStarted { prompt, .. } => Some(prompt.clone()),
            _ => None,
        })
        .expect("turno");
    assert!(
        prompt.starts_with("Trabaja en el issue #7 de farelosoft/merlin: HU: exportar a CSV"),
        "{prompt}"
    );
    assert!(prompt.contains("`yo/feat/7-hu-exportar-a-csv`"), "{prompt}");
}

#[test]
fn carpeta_sucia_no_abre_la_sesion() {
    let d = Daemon::start(1, Limits::default());
    std::fs::write(d.home.path().join("sucio.txt"), "x").expect("write");
    let mut c = d.client();
    match new_from_issue(&d, &mut c, ISSUE) {
        ServerMsg::Error { message } => {
            assert!(message.contains("sucio.txt"), "{message}");
            assert!(message.contains("no creé la rama"), "{message}");
        }
        other => panic!("esperaba un error: {other:?}"),
    }
    std::fs::remove_file(d.home.path().join("sucio.txt")).expect("rm");
    match new_from_issue(&d, &mut c, 99) {
        ServerMsg::Error { message } => assert!(message.contains("#99"), "{message}"),
        other => panic!("esperaba un error: {other:?}"),
    }
}
