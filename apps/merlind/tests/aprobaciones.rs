#![allow(clippy::expect_used, clippy::panic)] // tests de integración

//! HU #48: una tool que pide aprobación se responde desde cualquier cliente.

mod common;

use common::{Daemon, USA_LA_TOOL, subscribe};
use merlin_client::Client;
use merlin_domain::{Decision, SessionId, ToolCallId};
use merlin_protocol::Event;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlind::Limits;
use std::time::Duration;

/// Lo que llega por una suscripción, ya decodificado.
#[derive(Debug)]
enum Got {
    Ev(Event),
    Error,
}

/// Lee hasta que `stop` acepta un evento (incluido) y devuelve todo lo leído.
fn read_until(c: &mut Client, stop: impl Fn(&Event) -> bool) -> Vec<Got> {
    let mut got = Vec::new();
    loop {
        match c.recv().expect("recv") {
            ServerMsg::Event(f) => {
                let ev = Event::decode(&f.payload).expect("evento");
                let done = stop(&ev);
                got.push(Got::Ev(ev));
                if done {
                    return got;
                }
            }
            ServerMsg::Delta { .. } | ServerMsg::Spend { .. } => {}
            ServerMsg::Error { .. } => got.push(Got::Error),
            other => panic!("mensaje inesperado: {other:?}"),
        }
    }
}

fn is_ask(ev: &Event) -> bool {
    matches!(
        ev,
        Event::ToolCallProposed {
            decision: Decision::Ask,
            ..
        }
    )
}

fn is_end(ev: &Event) -> bool {
    matches!(ev, Event::TurnFinished { .. })
}

/// La llamada que espera aprobación (el último evento leído).
fn asked(got: &[Got]) -> ToolCallId {
    match got.last() {
        Some(Got::Ev(Event::ToolCallProposed { call, .. })) => *call,
        other => panic!("esperaba ToolCallProposed: {other:?}"),
    }
}

fn resolutions(got: &[Got]) -> Vec<(ToolCallId, bool)> {
    got.iter()
        .filter_map(|g| match g {
            Got::Ev(Event::ApprovalResolved { call, approved, .. }) => Some((*call, *approved)),
            _ => None,
        })
        .collect()
}

fn tool_output(got: &[Got]) -> (String, bool) {
    got.iter()
        .find_map(|g| match g {
            Got::Ev(Event::ToolCallFinished { head, is_error, .. }) => {
                Some((head.clone(), *is_error))
            }
            _ => None,
        })
        .expect("ToolCallFinished")
}

fn errors(got: &[Got]) -> usize {
    got.iter().filter(|g| matches!(g, Got::Error)).count()
}

/// Sesión con dos clientes suscritos; `a` pide la tool y ambos leen hasta la
/// pregunta.
fn two_clients_at_question(d: &Daemon) -> (Client, Client, SessionId, ToolCallId) {
    let mut a = d.client();
    let session = d.new_session(&mut a, None, None);
    subscribe(&mut a, session, 0);
    let mut b = d.client();
    subscribe(&mut b, session, 0);
    a.send(&ClientMsg::SendMessage {
        session,
        text: USA_LA_TOOL.into(),
    })
    .expect("send");
    let call = asked(&read_until(&mut a, is_ask));
    assert_eq!(asked(&read_until(&mut b, is_ask)), call);
    (a, b, session, call)
}

#[test]
fn aprobar_desde_otro_cliente_sigue_el_turno_y_todos_lo_ven() {
    let d = Daemon::start(0, Limits::default());
    let (mut a, mut b, session, call) = two_clients_at_question(&d);

    b.send(&ClientMsg::Approve { session, call })
        .expect("approve");

    let seen_a = read_until(&mut a, is_end);
    let seen_b = read_until(&mut b, is_end);
    for seen in [&seen_a, &seen_b] {
        assert_eq!(resolutions(seen), [(call, true)]);
        assert_eq!(tool_output(seen), ("escrito".to_owned(), false));
        assert_eq!(errors(seen), 0, "{seen:?}");
    }
}

#[test]
fn negar_sigue_el_turno_sin_correr_la_tool() {
    let d = Daemon::start(0, Limits::default());
    let (mut a, mut b, session, call) = two_clients_at_question(&d);

    a.send(&ClientMsg::Deny {
        session,
        call,
        note: None,
    })
    .expect("deny");

    let seen_a = read_until(&mut a, is_end);
    let seen_b = read_until(&mut b, is_end);
    for seen in [&seen_a, &seen_b] {
        assert_eq!(resolutions(seen), [(call, false)]);
        let (head, is_error) = tool_output(seen);
        assert!(is_error && head.contains("no aprobó"), "{head}");
    }
}

#[test]
fn negar_con_una_nota_la_guarda_y_se_la_dice_al_modelo() {
    let d = Daemon::start(0, Limits::default());
    let (mut a, mut b, session, call) = two_clients_at_question(&d);

    let note = "explica por qué antes de pedirlo otra vez";
    a.send(&ClientMsg::Deny {
        session,
        call,
        note: Some(note.into()),
    })
    .expect("deny");

    for c in [&mut a, &mut b] {
        let seen = read_until(c, is_end);
        let saved = seen.iter().find_map(|g| match g {
            Got::Ev(Event::ApprovalResolved { note, .. }) => Some(note.clone()),
            _ => None,
        });
        assert_eq!(saved, Some(Some(note.to_owned())));
        let (head, _) = tool_output(&seen);
        assert!(head.contains(note), "lo que ve el modelo: {head}");
    }
}

#[test]
fn sin_nadie_conectado_espera_y_quien_llega_la_ve_en_el_replay() {
    let d = Daemon::start(0, Limits::default());
    let mut a = d.client();
    let session = d.new_session(&mut a, None, None);
    subscribe(&mut a, session, 0);
    a.send(&ClientMsg::SendMessage {
        session,
        text: USA_LA_TOOL.into(),
    })
    .expect("send");
    let call = asked(&read_until(&mut a, is_ask));
    drop(a);

    // Nadie mira: el turno no debe resolverse solo.
    std::thread::sleep(Duration::from_millis(300));

    let mut c = d.client();
    subscribe(&mut c, session, 0);
    let replay = read_until(&mut c, is_ask);
    assert_eq!(asked(&replay), call, "la pregunta llega en el replay");
    assert!(resolutions(&replay).is_empty());

    c.send(&ClientMsg::Approve { session, call })
        .expect("approve");
    let rest = read_until(&mut c, is_end);
    // Lo siguiente a la pregunta es su respuesta: no había otra guardada.
    assert!(
        matches!(
            rest.first(),
            Some(Got::Ev(Event::ApprovalResolved { approved: true, .. }))
        ),
        "{rest:?}"
    );
    assert_eq!(tool_output(&rest), ("escrito".to_owned(), false));
}

#[test]
fn una_segunda_respuesta_es_error_y_no_cambia_nada() {
    let d = Daemon::start(0, Limits::default());
    let (mut a, mut b, session, call) = two_clients_at_question(&d);

    // Una llamada equivocada es error y no consume la pregunta (B no tiene
    // otros mensajes por llegar: el turno está detenido en la pregunta).
    let otra = ToolCallId::new(call.get() + 100);
    let reply = b
        .request(&ClientMsg::Deny {
            session,
            call: otra,
            note: None,
        })
        .expect("deny");
    assert!(matches!(reply, ServerMsg::Error { .. }), "{reply:?}");

    // A aprueba; cuando ya se resolvió, B intenta negar.
    a.send(&ClientMsg::Approve { session, call })
        .expect("approve");
    let mut seen_a = read_until(&mut a, |e| matches!(e, Event::ApprovalResolved { .. }));
    b.send(&ClientMsg::Deny {
        session,
        call,
        note: None,
    })
    .expect("deny");

    seen_a.extend(read_until(&mut a, is_end));
    assert_eq!(resolutions(&seen_a), [(call, true)]);
    assert_eq!(tool_output(&seen_a), ("escrito".to_owned(), false));
    assert_eq!(errors(&seen_a), 0);

    // B ve el mismo resultado y su error (antes o después del final).
    let mut seen_b = read_until(&mut b, is_end);
    while errors(&seen_b) < 1 {
        match b.recv().expect("recv") {
            ServerMsg::Error { .. } => seen_b.push(Got::Error),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(resolutions(&seen_b), [(call, true)]);
    assert_eq!(tool_output(&seen_b), ("escrito".to_owned(), false));

    // Con el turno cerrado, responder otra vez sigue siendo error.
    let reply = a
        .request(&ClientMsg::Approve { session, call })
        .expect("request");
    assert!(matches!(reply, ServerMsg::Error { .. }), "{reply:?}");
}

#[test]
fn aprobar_en_una_sesion_sin_agente_es_error() {
    let d = Daemon::start(0, Limits::default());
    let mut c = d.client();
    let reply = c
        .request(&ClientMsg::Approve {
            session: SessionId::from_u128(42),
            call: ToolCallId::new(1),
        })
        .expect("request");
    assert!(matches!(reply, ServerMsg::Error { .. }), "{reply:?}");
}
