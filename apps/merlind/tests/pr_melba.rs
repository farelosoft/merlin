#![allow(clippy::expect_used, clippy::panic)] // tests de integración
//! `pr.open` no publica sin una revisión de Melba del cambio (#261): la
//! pide, el daemon lanza a Melba al terminar el turno y le cuenta el
//! resultado al agente, que sigue solo.

mod common;

use common::{Daemon, ISSUE, MELBA_ARCHIVO, PUBLICA, Seen, read_turn, subscribe};
use merlin_ports::{ChangeRequest, ChangeSource};
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlin_protocol::{Event, Verdict};
use merlind::Limits;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

fn git(dir: &Path, args: &[&str]) {
    let st = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .expect("git");
    assert!(st.success(), "git {args:?}");
}

/// Repo con `main` y la rama `feat`; con `changed`, un cambio sin commit.
fn repo(changed: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tmp");
    let p = dir.path();
    git(p, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(p.join("src")).expect("src");
    std::fs::write(
        p.join(MELBA_ARCHIVO),
        "fn div(a: u32, b: u32) -> u32 {\n    a\n}\n",
    )
    .expect("w");
    git(p, &["add", "."]);
    git(p, &["commit", "-q", "-m", "base"]);
    git(p, &["checkout", "-q", "-b", "feat"]);
    if let Some(c) = changed {
        std::fs::write(p.join(MELBA_ARCHIVO), c).expect("w");
    }
    dir
}

/// La huella que mide Melba (la misma que `GitTree::change_hash`).
fn real_hash(ws: &Path) -> String {
    let mut cfg = merlin_sandbox::SandboxConfig::new(ws, None);
    cfg.read_only = true;
    let sb = Arc::new(merlin_sandbox::NativeSandbox::new(cfg, None).expect("sandbox"));
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt")
        .block_on(async {
            merlin_git::GitChangeSource::new(sb)
                .snapshot(&ChangeRequest::new(None, None))
                .await
                .expect("snapshot")
                .diff_hash()
        })
}

/// Eventos de la sesión hasta que `stop` diga basta.
fn until(c: &mut merlin_client::Client, stop: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut seen = Vec::new();
    loop {
        if let ServerMsg::Event(f) = c.recv().expect("recv") {
            let ev = f.event().expect("evento");
            let done = stop(&ev);
            seen.push(ev);
            if done {
                return seen;
            }
        }
    }
}

fn issue_session(d: &Daemon, c: &mut merlin_client::Client, ws: &Path) -> merlin_domain::SessionId {
    let ServerMsg::SessionCreated { session } = c
        .request(&ClientMsg::NewSession {
            workspace: ws.display().to_string(),
            model: None,
            project: None,
            task: None,
            issue: Some(ISSUE),
            refine: None,
        })
        .expect("new session")
    else {
        panic!("esperaba SessionCreated");
    };
    d.tree.commits.lock().expect("lock").push((
        vec![MELBA_ARCHIVO.into()],
        "feat(csv): exportar a CSV (#7)".into(),
        String::new(),
    ));
    session
}

#[test]
fn pr_open_sin_revision_lanza_a_melba_y_su_rechazo_vuelve_al_agente() {
    if std::env::var_os("MERLIN_SANDBOX").is_some_and(|v| v == "1") {
        return;
    }
    let d = Daemon::start(1, Limits::default());
    let ws = repo(Some("fn div(a: u32, b: u32) -> u32 {\n    a / b\n}\n"));
    let ws = ws.path().canonicalize().expect("canon");
    *d.tree.change_hash.lock().expect("lock") = real_hash(&ws);
    let mut c = d.client();
    let session = issue_session(&d, &mut c, &ws);
    subscribe(&mut c, session, 1);
    // El primer turno de una sesión desde un issue.
    d.open_gate(1);
    read_turn(&mut c, &mut Seen::default());

    c.send(&ClientMsg::SendMessage {
        session,
        text: PUBLICA.into(),
    })
    .expect("send");
    // pr.open no publica y le dice al agente que espere a Melba.
    let seen = until(&mut c, |e| matches!(e, Event::TurnFinished { .. }));
    let head = seen
        .iter()
        .find_map(|e| match e {
            Event::ToolCallFinished {
                tool_use_id,
                head,
                is_error: true,
                ..
            } if tool_use_id == "p1" => Some(head.clone()),
            _ => None,
        })
        .expect("pr.open terminó con error");
    assert!(head.contains("esperando la revisión de Melba"), "{head}");
    // Melba revisa sola (el modelo falso siempre encuentra la división) y
    // el agente recibe el rechazo con el hallazgo, sin que nadie escriba.
    let seen = until(&mut c, |e| matches!(e, Event::TurnStarted { .. }));
    assert!(
        seen.iter().any(|e| matches!(
            e,
            Event::ReviewFinished {
                verdict: Verdict::Rejected,
                ..
            }
        )),
        "{seen:?}"
    );
    let Some(Event::TurnStarted { prompt, .. }) = seen.last() else {
        panic!("esperaba TurnStarted");
    };
    assert!(
        prompt.starts_with("Melba revisó el cambio y lo rechazó"),
        "{prompt}"
    );
    assert!(prompt.contains("división por cero"), "{prompt}");
    d.open_gate(1);
    until(&mut c, |e| matches!(e, Event::TurnFinished { .. }));
    // Pedir el PR otra vez con el mismo cambio: Melba ya lo rechazó.
    c.send(&ClientMsg::SendMessage {
        session,
        text: PUBLICA.into(),
    })
    .expect("send");
    let seen = until(&mut c, |e| matches!(e, Event::TurnFinished { .. }));
    assert!(seen.iter().any(|e| matches!(e,
        Event::ToolCallFinished { tool_use_id, head, is_error: true, .. }
        if tool_use_id == "p1" && head.contains("Melba rechazó este cambio"))));
    assert!(d.tree.pushes.lock().expect("lock").is_empty(), "no empujó");
}
