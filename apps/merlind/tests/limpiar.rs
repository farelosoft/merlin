#![allow(clippy::expect_used, clippy::panic)] // tests de integración

//! HU #270: limpiar el contexto de la sesión sin perder la tarea.

mod common;

use common::{Daemon, ISSUE, LLENA, REPITE, Seen, USA_LA_TOOL, read_turn, subscribe};
use merlin_client::Client;
use merlin_domain::{SessionId, TurnState};
use merlin_protocol::Event;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlind::Limits;

fn until(c: &mut Client, want: impl Fn(&Event) -> bool) -> Event {
    loop {
        match c.recv().expect("recv") {
            ServerMsg::Event(f) => {
                let ev = f.event().expect("evento");
                if want(&ev) {
                    return ev;
                }
            }
            ServerMsg::Error { message } => panic!("{message}"),
            _ => {}
        }
    }
}

fn say(c: &mut Client, session: SessionId, text: &str) {
    c.send(&ClientMsg::SendMessage {
        session,
        text: text.into(),
    })
    .expect("send");
}

fn clear(c: &mut Client, session: SessionId, all: bool) -> Event {
    c.send(&ClientMsg::ClearContext { session, all })
        .expect("clear");
    until(c, |e| matches!(e, Event::ContextCleared { .. }))
}

fn refused(d: &Daemon, session: SessionId, all: bool) -> String {
    match d
        .client()
        .request(&ClientMsg::ClearContext { session, all })
        .expect("pedido")
    {
        ServerMsg::Error { message } => message,
        other => panic!("esperaba Error: {other:?}"),
    }
}

/// Lo que recibe el modelo en un turno nuevo.
fn sees(c: &mut Client, session: SessionId) -> String {
    say(c, session, REPITE);
    let Event::ModelResponded { content, .. } =
        until(c, |e| matches!(e, Event::ModelResponded { .. }))
    else {
        unreachable!()
    };
    until(c, |e| matches!(e, Event::TurnFinished { .. }));
    format!("{content:?}")
}

/// Una sesión desde el issue, con su primer turno terminado.
fn from_issue(d: &Daemon) -> (Client, SessionId) {
    let mut c = d.client();
    let ServerMsg::SessionCreated { session } = c
        .request(&ClientMsg::NewSession {
            workspace: d.home.path().display().to_string(),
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
    (c, session)
}

#[test]
fn con_issue_sigue_sabiendo_en_que_trabaja_y_todo_lo_olvida() {
    let d = Daemon::start(1, Limits::default());
    let (mut c, s) = from_issue(&d);
    say(&mut c, s, "charla vieja");
    d.open_gate(1);
    read_turn(&mut c, &mut Seen::default());
    assert!(matches!(
        clear(&mut c, s, false),
        Event::ContextCleared {
            kept_task: true,
            ..
        }
    ));
    let seen = sees(&mut c, s);
    for want in [
        "Trabaja en el issue #7 de farelosoft/merlin",
        "yo/feat/7-hu-exportar-a-csv",
    ] {
        assert!(seen.contains(want), "{want}: {seen}");
    }
    assert!(!seen.contains("charla vieja"), "{seen}");

    clear(&mut c, s, true);
    let seen = sees(&mut c, s);
    assert!(!seen.contains("issue #7"), "{seen}");
    // Y un /clear después no lo revive.
    clear(&mut c, s, false);
    assert!(!sees(&mut c, s).contains("issue #7"));

    // Nada se borró: quien llega después ve la conversación entera.
    let mut late = d.client();
    subscribe(&mut late, s, 0);
    until(
        &mut late,
        |e| matches!(e, Event::TurnStarted { prompt, .. } if prompt == "charla vieja"),
    );
}

#[test]
fn con_un_turno_en_curso_o_una_aprobacion_se_niega() {
    let d = Daemon::start(0, Limits::default());
    let mut c = d.client();
    let s = d.new_session(&mut c, None, None);
    subscribe(&mut c, s, 0);
    let why = refused(&d, s, false);
    assert!(why.contains("ya está limpio"), "{why}");
    say(&mut c, s, "hola");
    until(&mut c, |e| matches!(e, Event::TurnStarted { .. }));
    let why = refused(&d, s, false);
    assert!(why.contains("turno en curso"), "{why}");
    d.open_gate(1);
    until(&mut c, |e| matches!(e, Event::TurnFinished { .. }));
    say(&mut c, s, USA_LA_TOOL);
    until(&mut c, |e| matches!(e, Event::ToolCallProposed { .. }));
    let why = refused(&d, s, false);
    assert!(why.contains("esperando tu aprobación"), "{why}");
}

#[test]
fn en_la_pausa_limpia_y_el_turno_termina_solo() {
    let d = Daemon::start(0, Limits::default());
    let mut c = d.client();
    let s = d.new_session(&mut c, None, None);
    subscribe(&mut c, s, 0);
    say(&mut c, s, LLENA);
    until(&mut c, |e| matches!(e, Event::TurnPaused { .. }));
    let why = refused(&d, s, true);
    assert!(why.contains("en pausa"), "{why}");
    let Event::ContextCleared { before, after, .. } = clear(&mut c, s, false) else {
        unreachable!()
    };
    assert_eq!(before, 180_000);
    assert!(after > 0);
    d.open_gate(1);
    let Event::TurnFinished { state, .. } =
        until(&mut c, |e| matches!(e, Event::TurnFinished { .. }))
    else {
        unreachable!()
    };
    assert_eq!(state, TurnState::Finished);
}
