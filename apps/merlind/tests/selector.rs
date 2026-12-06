#![allow(clippy::expect_used, clippy::panic)] // tests de integración

//! HU #56: `WatchSessions` da la lista de sesiones con su estado y la
//! vuelve a mandar cada vez que algo cambia, sin que nadie pregunte.

mod common;

use common::{Daemon, USA_LA_TOOL, subscribe};
use merlin_client::Client;
use merlin_domain::SessionId;
use merlin_protocol::wire::{ClientMsg, ServerMsg, SessionInfo};
use merlind::Limits;

/// La próxima lista que cumpla `want`.
fn list_until(c: &mut Client, want: impl Fn(&[SessionInfo]) -> bool) -> Vec<SessionInfo> {
    loop {
        if let ServerMsg::Sessions { sessions, .. } = c.recv().expect("recv")
            && want(&sessions)
        {
            return sessions;
        }
    }
}

fn of(list: &[SessionInfo], s: SessionId) -> Option<&SessionInfo> {
    list.iter().find(|i| i.session == s)
}

#[test]
fn la_lista_sigue_al_estado_de_cada_sesion() {
    let d = Daemon::start(1, Limits::default());
    let mut watcher = d.client();
    watcher.send(&ClientMsg::WatchSessions).expect("watch");
    let first = list_until(&mut watcher, |_| true);
    assert!(first.is_empty());

    let mut c = d.client();
    let a = d.new_session(&mut c, Some("pagos"), None);
    let l = list_until(&mut watcher, |l| of(l, a).is_some());
    let info = of(&l, a).expect("a");
    assert!(info.live && !info.running && !info.approval && !info.queued);
    assert_eq!(info.project.as_deref(), Some("pagos"));
    assert_eq!(info.title, None, "sin turnos no hay título");

    // Un turno que pide permiso: en curso y esperando aprobación.
    let mut ca = d.client();
    subscribe(&mut ca, a, 0);
    ca.send(&ClientMsg::SendMessage {
        session: a,
        text: USA_LA_TOOL.into(),
    })
    .expect("send");
    let l = list_until(&mut watcher, |l| of(l, a).is_some_and(|i| i.approval));
    let info = of(&l, a).expect("a");
    assert!(info.running);
    assert_eq!(info.title.as_deref(), Some(USA_LA_TOOL));

    // Aprobada, el turno sigue y termina: ni en curso ni preguntando.
    let call = loop {
        if let ServerMsg::Event(f) = ca.recv().expect("recv")
            && f.kind == "ToolCallProposed"
            && let Ok(merlin_protocol::Event::ToolCallProposed { call, .. }) = f.event()
        {
            break call;
        }
    };
    ca.send(&ClientMsg::Approve { session: a, call })
        .expect("approve");
    list_until(&mut watcher, |l| {
        of(l, a).is_some_and(|i| !i.running && !i.approval)
    });

    // El inicio cuenta el turno terminado en el consumo reciente.
    match c.request(&ClientMsg::ListSessions).expect("list") {
        ServerMsg::Sessions {
            overview: Some(o), ..
        } => {
            // El modelo falso no informa tokens: basta con el turno.
            assert_eq!((o.max_agents, o.turns), (3, 1), "{o:?}");
        }
        other => panic!("esperaba Sessions con resumen: {other:?}"),
    }
}

#[test]
fn la_espera_tambien_se_ve() {
    let d = Daemon::start(1, Limits::default());
    let mut c = d.client();
    c.request(&ClientMsg::SetConfig {
        key: "max-agents".into(),
        value: "1".into(),
    })
    .expect("set");
    let a = d.new_session(&mut c, None, None);
    let b = d.new_session(&mut c, None, None);
    let mut watcher = d.client();
    watcher.send(&ClientMsg::WatchSessions).expect("watch");
    for (s, text) in [(a, "uno"), (b, "dos")] {
        c.send(&ClientMsg::SendMessage {
            session: s,
            text: text.into(),
        })
        .expect("send");
    }
    let l = list_until(&mut watcher, |l| {
        of(l, a).is_some_and(|i| i.running) && of(l, b).is_some_and(|i| i.queued)
    });
    assert!(!of(&l, b).expect("b").running);
    d.open_gate(2);
    list_until(&mut watcher, |l| {
        l.iter().all(|i| !i.running && !i.queued) && l.len() == 2
    });
}
