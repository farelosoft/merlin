#![allow(clippy::expect_used, clippy::panic)] // tests de integración

//! HU #49: cancelar el turno en curso desde cualquier cliente.

mod common;

use common::{Daemon, LANZA_PROCESOS, USA_LA_TOOL, sleeps_alive, subscribe};
use merlin_client::Client;
use merlin_domain::{Decision, SessionId, TurnState};
use merlin_protocol::Event;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlind::Limits;
use std::time::{Duration, Instant};

/// Lee eventos hasta que `stop` acepta uno (incluido). Ignora los deltas;
/// cualquier otro mensaje es un fallo.
fn read_until(c: &mut Client, stop: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut got = Vec::new();
    loop {
        match c.recv().expect("recv") {
            ServerMsg::Event(f) => {
                let ev = Event::decode(&f.payload).expect("evento");
                let done = stop(&ev);
                got.push(ev);
                if done {
                    return got;
                }
            }
            ServerMsg::Delta { .. } | ServerMsg::Spend { .. } => {}
            other => panic!("mensaje inesperado: {other:?}"),
        }
    }
}

fn is_end(ev: &Event) -> bool {
    matches!(ev, Event::TurnFinished { .. })
}

fn end_state(got: &[Event]) -> &TurnState {
    match got.last() {
        Some(Event::TurnFinished { state, .. }) => state,
        other => panic!("esperaba TurnFinished: {other:?}"),
    }
}

fn send(c: &mut Client, session: SessionId, text: &str) {
    c.send(&ClientMsg::SendMessage {
        session,
        text: text.into(),
    })
    .expect("send");
}

fn wait_for(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !cond() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn cancelar_con_una_tool_corriendo_mata_sus_procesos_y_la_sesion_sigue() {
    if dentro_del_sandbox() {
        return;
    }
    let d = Daemon::start(0, Limits::default());
    let mut a = d.client();
    let session = d.new_session(&mut a, None, None);
    subscribe(&mut a, session, 0);
    let mut b = d.client();

    send(&mut a, session, LANZA_PROCESOS);
    read_until(&mut a, |e| {
        matches!(
            e,
            Event::ToolCallProposed {
                decision: Decision::Allow,
                ..
            }
        )
    });
    // El shell y sus dos `sleep`.
    wait_for("los procesos de la tool no arrancaron", || {
        sleeps_alive() >= 2
    });

    // Cancela otro cliente, que no está suscrito: el efecto es para todos.
    b.send(&ClientMsg::Cancel { session }).expect("cancel");

    let rest = read_until(&mut a, is_end);
    assert_eq!(*end_state(&rest), TurnState::Cancelled, "{rest:?}");
    assert!(
        rest.iter().any(|e| matches!(
            e,
            Event::ToolCallFinished { is_error: true, head, .. } if head.contains("cancelada")
        )),
        "{rest:?}"
    );
    wait_for("quedaron procesos de la tool vivos", || sleeps_alive() == 0);

    // `TurnFinished` está en el store: un cliente nuevo lo ve en el replay.
    let mut c = d.client();
    subscribe(&mut c, session, 0);
    let replay = read_until(&mut c, is_end);
    assert_eq!(*end_state(&replay), TurnState::Cancelled);

    // La sesión acepta un turno nuevo, que termina normal.
    send(&mut a, session, "otra cosa");
    d.open_gate(1);
    let next = read_until(&mut a, is_end);
    assert_eq!(*end_state(&next), TurnState::Finished, "{next:?}");
}

#[test]
fn cancelar_mientras_espera_aprobacion_cierra_la_pregunta() {
    let d = Daemon::start(0, Limits::default());
    let mut a = d.client();
    let session = d.new_session(&mut a, None, None);
    subscribe(&mut a, session, 0);

    send(&mut a, session, USA_LA_TOOL);
    let asked = read_until(&mut a, |e| {
        matches!(
            e,
            Event::ToolCallProposed {
                decision: Decision::Ask,
                ..
            }
        )
    });
    let Some(Event::ToolCallProposed { call, .. }) = asked.last() else {
        panic!("sin pregunta");
    };
    let call = *call;

    a.send(&ClientMsg::Cancel { session }).expect("cancel");
    let rest = read_until(&mut a, is_end);
    assert_eq!(*end_state(&rest), TurnState::Cancelled, "{rest:?}");
    assert!(
        !rest
            .iter()
            .any(|e| matches!(e, Event::ApprovalResolved { .. })),
        "{rest:?}"
    );

    // Responder la pregunta de un turno cancelado es un error.
    let reply = a
        .request(&ClientMsg::Approve { session, call })
        .expect("approve");
    assert!(matches!(reply, ServerMsg::Error { .. }), "{reply:?}");
}

#[test]
fn cancelar_mientras_el_modelo_responde_y_otro_turno_despues() {
    let d = Daemon::start(3, Limits::default());
    let mut a = d.client();
    let session = d.new_session(&mut a, None, None);
    subscribe(&mut a, session, 0);

    send(&mut a, session, "piensa");
    read_until(&mut a, |e| matches!(e, Event::TurnStarted { .. }));
    // El modelo queda en la compuerta, sin responder.
    a.send(&ClientMsg::Cancel { session }).expect("cancel");
    let rest = read_until(&mut a, is_end);
    assert_eq!(*end_state(&rest), TurnState::Cancelled, "{rest:?}");
    assert!(
        !rest
            .iter()
            .any(|e| matches!(e, Event::ModelResponded { .. })),
        "{rest:?}"
    );

    send(&mut a, session, "sigue");
    d.open_gate(1);
    let next = read_until(&mut a, is_end);
    assert_eq!(*end_state(&next), TurnState::Finished, "{next:?}");
}

#[test]
fn cancelar_sin_turno_abierto_es_error_y_no_cambia_nada() {
    let d = Daemon::start(0, Limits::default());
    let mut a = d.client();
    let session = d.new_session(&mut a, None, None);

    let reply = a.request(&ClientMsg::Cancel { session }).expect("cancel");
    assert!(matches!(reply, ServerMsg::Error { .. }), "{reply:?}");

    // Solo está `SessionStarted`: nada se registró.
    subscribe(&mut a, session, 0);
    let first = read_until(&mut a, |e| matches!(e, Event::SessionStarted { .. }));
    assert_eq!(first.len(), 1);
    let reply = a.request(&ClientMsg::ListSessions).expect("list");
    match reply {
        ServerMsg::Sessions { sessions, .. } => {
            let s = sessions
                .iter()
                .find(|s| s.session == session)
                .expect("sesión");
            assert_eq!(s.last_offset.0, 1, "solo SessionStarted");
        }
        other => panic!("{other:?}"),
    }

    // Tampoco después de un turno que ya terminó.
    send(&mut a, session, "hola");
    d.open_gate(1);
    read_until(&mut a, is_end);
    let reply = a.request(&ClientMsg::Cancel { session }).expect("cancel");
    assert!(matches!(reply, ServerMsg::Error { .. }), "{reply:?}");
}

#[test]
fn cancelar_una_sesion_sin_agente_es_error() {
    let d = Daemon::start(0, Limits::default());
    let mut c = d.client();
    let reply = c
        .request(&ClientMsg::Cancel {
            session: SessionId::from_u128(42),
        })
        .expect("cancel");
    assert!(matches!(reply, ServerMsg::Error { .. }), "{reply:?}");
}

/// Dentro del sandbox de merlin (`MERLIN_SANDBOX=1`) no se puede abrir otro
/// sandbox ni hay red local: este test se salta y lo dice. En el CI y en una
/// terminal corre completo.
#[allow(clippy::print_stderr)] // avisa que el test se salta
fn dentro_del_sandbox() -> bool {
    let dentro = std::env::var_os("MERLIN_SANDBOX").is_some_and(|v| v == "1");
    if dentro {
        eprintln!("se salta: dentro del sandbox de merlin");
    }
    dentro
}
