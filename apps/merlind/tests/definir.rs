#![allow(clippy::expect_used, clippy::panic)] // tests de integración
//! Fase Definir en el daemon (HU #243, ADR-0023 §0): una sesión desde una
//! HU sin refinar no publica hasta que la persona aprueba o salta los
//! criterios; saltar con `SkipCriteria` deja `CriteriaSkipped` y habilita.

mod common;

use common::{Daemon, PROPONE, PUBLICA, SIN_REFINAR, subscribe};
use merlin_client::Client;
use merlin_ports::Content;
use merlin_protocol::Event;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlind::Limits;

fn until(c: &mut Client, kind: &str) -> Vec<Event> {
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

fn said(evs: &[Event]) -> String {
    evs.iter()
        .filter_map(|e| match e {
            Event::ModelResponded { content, .. } => Some(content),
            _ => None,
        })
        .flatten()
        .filter_map(|c| match c {
            Content::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn sin_refinar_no_publica_hasta_saltar_los_criterios() {
    let d = Daemon::start(1, Limits::default());
    d.tree.commits.lock().expect("lock").push((
        vec!["src/csv.rs".into()],
        "feat(csv): importar (#8)".into(),
        String::new(),
    ));
    let mut c = d.client();
    let ServerMsg::SessionCreated { session } = c
        .request(&ClientMsg::NewSession {
            workspace: d.home.path().display().to_string(),
            model: None,
            project: None,
            task: None,
            issue: Some(SIN_REFINAR),
        })
        .expect("new session")
    else {
        panic!("esperaba SessionCreated");
    };
    subscribe(&mut c, session, 1);
    d.open_gate(1);
    let first = until(&mut c, "TurnFinished");
    assert!(first.iter().any(|e| matches!(e,
        Event::TurnStarted { prompt, .. } if prompt.ends_with(merlin_core::DEFINE))));
    assert!(
        !first
            .iter()
            .any(|e| matches!(e, Event::CriteriaAgreed { .. }))
    );

    // En Definir, publicar se niega sin preguntar.
    let send = |c: &mut Client, text: &str| {
        c.send(&ClientMsg::SendMessage {
            session,
            text: text.into(),
        })
        .expect("send");
    };
    send(&mut c, PUBLICA);
    let evs = until(&mut c, "TurnFinished");
    assert!(said(&evs).contains("fase Definir"), "{}", said(&evs));
    assert!(
        !evs.iter()
            .any(|e| matches!(e, Event::PullRequestOpened { .. }))
    );

    // Propone; la persona salta con un motivo.
    send(&mut c, PROPONE);
    let evs = until(&mut c, "ToolCallProposed");
    let Some(Event::ToolCallProposed { call, tool, .. }) = evs.last() else {
        panic!("esperaba la propuesta");
    };
    assert_eq!(tool, "criteria.propose");
    // Sin motivo no se salta.
    let r = c
        .request(&ClientMsg::SkipCriteria {
            session,
            call: *call,
            reason: "  ".into(),
        })
        .expect("skip");
    assert!(matches!(r, ServerMsg::Error { .. }), "{r:?}");
    c.send(&ClientMsg::SkipCriteria {
        session,
        call: *call,
        reason: "es un arreglo chico".into(),
    })
    .expect("skip");
    let evs = until(&mut c, "TurnFinished");
    assert!(evs.iter().any(|e| matches!(e,
        Event::ApprovalResolved { approved: false, note: Some(n), .. } if n.contains("saltó el refinamiento"))));
    assert!(evs.iter().any(|e| matches!(e,
        Event::CriteriaSkipped { reason } if reason == "es un arreglo chico")));

    // Ya puede publicar: `pr.open` corre (y valida el cuerpo, que en este
    // guion es el del #7).
    send(&mut c, PUBLICA);
    let evs = until(&mut c, "TurnFinished");
    assert!(evs.iter().any(|e| matches!(e,
        Event::ToolCallProposed { tool, .. } if tool == "pr.open")));
    assert!(!said(&evs).contains("fase Definir"), "{}", said(&evs));
}
