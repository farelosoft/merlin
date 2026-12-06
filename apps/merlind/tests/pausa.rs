#![allow(clippy::expect_used, clippy::panic)] // tests de integración

//! HU #52: al 85 % de la ventana de trabajo el turno se pausa y espera que
//! un cliente decida: Ampliar (sigue) o Terminar (cierra sin error).

mod common;

use common::{Daemon, LLENA, subscribe};
use merlin_client::Client;
use merlin_domain::{SessionId, TurnState};
use merlin_protocol::Event;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlind::Limits;

/// El próximo evento que cumpla `want`.
fn event(c: &mut Client, want: impl Fn(&Event) -> bool) -> Event {
    loop {
        if let ServerMsg::Event(f) = c.recv().expect("recv")
            && let Ok(ev) = f.event()
            && want(&ev)
        {
            return ev;
        }
    }
}

fn paused(c: &mut Client, s: SessionId) -> bool {
    let ServerMsg::Sessions { sessions, .. } = c.request(&ClientMsg::ListSessions).expect("ls")
    else {
        panic!("esperaba Sessions");
    };
    sessions.iter().any(|i| i.session == s && i.paused)
}

fn start(d: &Daemon) -> (Client, SessionId) {
    let mut c = d.client();
    let s = d.new_session(&mut c, None, None);
    let mut sub = d.client();
    subscribe(&mut sub, s, 0);
    sub.send(&ClientMsg::SendMessage {
        session: s,
        text: LLENA.into(),
    })
    .expect("send");
    let ev = event(&mut sub, |e| matches!(e, Event::TurnPaused { .. }));
    assert!(matches!(
        ev,
        Event::TurnPaused {
            used: 180_000,
            window: 200_000,
            extend_to: Some(400_000),
            ..
        }
    ));
    (sub, s)
}

#[test]
fn terminar_cierra_el_turno_sin_error() {
    let d = Daemon::start(1, Limits::default());
    let (mut sub, s) = start(&d);
    let mut c = d.client();
    assert!(paused(&mut c, s));
    sub.send(&ClientMsg::ResolvePause {
        session: s,
        extend: false,
    })
    .expect("resolve");
    assert_eq!(
        event(&mut sub, |e| matches!(e, Event::PauseResolved { .. })),
        Event::PauseResolved {
            turn: merlin_domain::TurnId::new(1),
            extend_to: None
        }
    );
    let Event::TurnFinished { state, .. } =
        event(&mut sub, |e| matches!(e, Event::TurnFinished { .. }))
    else {
        unreachable!()
    };
    assert_eq!(state, TurnState::Finished);
    assert!(!paused(&mut c, s));
    // Responder otra vez es un error claro.
    match c
        .request(&ClientMsg::ResolvePause {
            session: s,
            extend: true,
        })
        .expect("req")
    {
        ServerMsg::Error { message } => assert!(message.contains("en pausa"), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn ampliar_sigue_desde_donde_estaba() {
    let d = Daemon::start(1, Limits::default());
    let (mut sub, s) = start(&d);
    sub.send(&ClientMsg::ResolvePause {
        session: s,
        extend: true,
    })
    .expect("resolve");
    event(&mut sub, |e| {
        matches!(
            e,
            Event::PauseResolved {
                extend_to: Some(400_000),
                ..
            }
        )
    });
    // Sigue: la tool que había pedido llega a pedir permiso.
    let Event::ToolCallProposed { call, .. } =
        event(&mut sub, |e| matches!(e, Event::ToolCallProposed { .. }))
    else {
        unreachable!()
    };
    sub.send(&ClientMsg::Approve { session: s, call })
        .expect("approve");
    let Event::TurnFinished { state, .. } =
        event(&mut sub, |e| matches!(e, Event::TurnFinished { .. }))
    else {
        unreachable!()
    };
    assert_eq!(state, TurnState::Finished);
}

#[test]
fn quien_llega_tarde_ve_la_pausa_y_puede_resolverla() {
    let d = Daemon::start(1, Limits::default());
    let (_sub, s) = start(&d);
    let mut tarde = d.client();
    subscribe(&mut tarde, s, 0);
    event(&mut tarde, |e| matches!(e, Event::TurnPaused { .. }));
    tarde
        .send(&ClientMsg::ResolvePause {
            session: s,
            extend: false,
        })
        .expect("resolve");
    event(&mut tarde, |e| matches!(e, Event::TurnFinished { .. }));
}

#[test]
fn cancelar_en_pausa_cancela_el_turno() {
    let d = Daemon::start(1, Limits::default());
    let (mut sub, s) = start(&d);
    sub.send(&ClientMsg::Cancel { session: s }).expect("cancel");
    let Event::TurnFinished { state, .. } =
        event(&mut sub, |e| matches!(e, Event::TurnFinished { .. }))
    else {
        unreachable!()
    };
    assert_eq!(state, TurnState::Cancelled);
}
