#![allow(clippy::expect_used, clippy::panic)] // tests de integración
//! Esperar el CI sin modelo (HU #168): tras el push de `pr.open`, el daemon
//! consulta los checks solo y guarda `ChecksUpdated`; `PassCiFailure` le
//! pasa al agente la cola del log del check fallido.

mod common;

use common::{Daemon, ISSUE, PUBLICA, Seen, read_turn, subscribe};
use merlin_ports::{CheckConclusion, CheckRun, CheckStatus};
use merlin_protocol::Event;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlind::Limits;
use std::time::Duration;

fn check(id: u64, name: &str, conclusion: CheckConclusion) -> CheckRun {
    CheckRun {
        id,
        name: name.into(),
        status: CheckStatus::Completed,
        conclusion: Some(conclusion),
    }
}

/// Eventos de la sesión hasta que aparezca uno de tipo `kind`.
fn until(c: &mut merlin_client::Client, kind: &str) -> Vec<Event> {
    let mut seen = Vec::new();
    loop {
        if let ServerMsg::Event(f) = c.recv().expect("recv") {
            let ev = f.event().expect("evento");
            let done = ev.kind() == kind;
            seen.push(ev);
            if done {
                return seen;
            }
        }
    }
}

#[test]
fn el_daemon_mira_el_ci_y_pasa_el_fallo_al_agente() {
    // Melba arma su paquete con git en un sandbox: dentro del de merlin no
    // se puede abrir otro.
    if std::env::var_os("MERLIN_SANDBOX").is_some_and(|v| v == "1") {
        return;
    }
    let d = Daemon::start(
        1,
        Limits {
            ci_poll: Duration::from_millis(5),
            ..Limits::default()
        },
    );
    d.tree.commits.lock().expect("lock").push((
        vec!["src/csv.rs".into()],
        "feat(csv): exportar a CSV (#7)".into(),
        String::new(),
    ));
    // El sha que devuelve el push falso con un commit.
    let sha = format!("{:040x}", 1);
    d.host.ci.checks.lock().expect("lock").insert(
        sha.clone(),
        vec![
            check(9, "test", CheckConclusion::Failure),
            check(10, "fmt", CheckConclusion::Success),
        ],
    );
    d.host
        .ci
        .logs
        .lock()
        .expect("lock")
        .insert(9, "running 3 tests\nerror: falta la columna total".into());

    // Un repo sin nada que Melba pueda revisar: `pr.open` pide la revisión
    // y el daemon lo deja pasar (#261).
    let ws = tempfile::tempdir().expect("tmp");
    let git = |args: &[&str]| {
        let st = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(ws.path())
            .status()
            .expect("git");
        assert!(st.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "base"]);
    let mut c = d.client();
    let ServerMsg::SessionCreated { session } = c
        .request(&ClientMsg::NewSession {
            workspace: ws.path().display().to_string(),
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
    subscribe(&mut c, session, 1);
    d.open_gate(1);
    read_turn(&mut c, &mut Seen::default());

    c.send(&ClientMsg::SendMessage {
        session,
        text: PUBLICA.into(),
    })
    .expect("send");
    let seen = until(&mut c, "TurnStarted");
    let seen = [seen, until(&mut c, "TurnStarted")].concat();
    let Some(Event::TurnStarted { prompt, .. }) = seen.last() else {
        panic!("esperaba TurnStarted");
    };
    assert!(
        prompt.starts_with("Melba no tiene nada que revisar"),
        "{prompt}"
    );
    d.open_gate(1);
    until(&mut c, "TurnFinished");
    c.send(&ClientMsg::SendMessage {
        session,
        text: PUBLICA.into(),
    })
    .expect("send");
    let seen = until(&mut c, "ChecksUpdated");
    let kinds: Vec<&str> = seen.iter().map(Event::kind).collect();
    let pushed = kinds.iter().position(|k| *k == "Pushed").expect("Pushed");
    let opened = kinds
        .iter()
        .position(|k| *k == "PullRequestOpened")
        .expect("PullRequestOpened");
    assert!(pushed < opened, "{kinds:?}");
    let Some(Event::ChecksUpdated {
        sha: got,
        passed,
        failed,
        pending,
        failed_names,
        failed_ids,
        timed_out,
    }) = seen.last()
    else {
        panic!("esperaba ChecksUpdated");
    };
    assert_eq!(got, &sha);
    assert_eq!((*passed, *failed, *pending, *timed_out), (1, 1, 0, false));
    assert_eq!(failed_names, &["test"]);
    assert_eq!(failed_ids, &[9]);

    // La persona decide pasarle el fallo al agente: entra como mensaje.
    c.send(&ClientMsg::PassCiFailure {
        session,
        check_id: 9,
    })
    .expect("pass");
    let seen = until(&mut c, "TurnStarted");
    let Some(Event::TurnStarted { prompt, .. }) = seen.last() else {
        panic!("esperaba TurnStarted");
    };
    assert!(prompt.starts_with("El check 9 del CI falló"), "{prompt}");
    assert!(prompt.contains("error: falta la columna total"), "{prompt}");
    d.open_gate(1);
}
