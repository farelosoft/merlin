#![allow(clippy::expect_used, clippy::panic)] // tests de integración

//! HU #55: nunca trabajan más agentes que `max-agents`; los turnos de más
//! esperan su lugar a la vista y `Cancel` los saca de la cola.

mod common;

use common::{Daemon, subscribe};
use merlin_client::Client;
use merlin_domain::SessionId;
use merlin_protocol::wire::{ClientMsg, ConfigEntry, ServerMsg};
use merlind::Limits;

fn set(c: &mut Client, key: &str, value: &str) -> ServerMsg {
    c.request(&ClientMsg::SetConfig {
        key: key.into(),
        value: value.into(),
    })
    .expect("set")
}

fn max_agents(reply: &ServerMsg) -> String {
    match reply {
        ServerMsg::Config { entries } => entries
            .iter()
            .find(|e| e.key == "max-agents")
            .map(|e| e.value.clone())
            .expect("max-agents"),
        other => panic!("esperaba Config: {other:?}"),
    }
}

/// Lee hasta que llegue algo que cumpla `want`; descarta lo demás.
fn wait_for(c: &mut Client, want: impl Fn(&ServerMsg) -> bool) -> ServerMsg {
    loop {
        let m = c.recv().expect("recv");
        if want(&m) {
            return m;
        }
    }
}

fn kind(m: &ServerMsg, k: &str) -> bool {
    matches!(m, ServerMsg::Event(f) if f.kind == k)
}

fn send(c: &mut Client, session: SessionId, text: &str) {
    c.send(&ClientMsg::SendMessage {
        session,
        text: text.into(),
    })
    .expect("send");
}

fn info(c: &mut Client, s: SessionId) -> (u64, bool) {
    let ServerMsg::Sessions { sessions, .. } = c.request(&ClientMsg::ListSessions).expect("ls")
    else {
        panic!("esperaba Sessions");
    };
    let i = sessions.iter().find(|i| i.session == s).expect("sesión");
    (i.last_offset.0, i.queued)
}

#[test]
fn por_defecto_tres_y_se_cambia_sin_reiniciar() {
    let d = Daemon::start(1, Limits::default());
    let mut c = d.client();
    let reply = c.request(&ClientMsg::GetConfig).expect("get");
    assert_eq!(max_agents(&reply), "3");
    let ServerMsg::Config { entries } = &reply else {
        unreachable!()
    };
    assert!(
        entries
            .iter()
            .any(|ConfigEntry { key, default, .. }| key == "max-agents" && default == "3")
    );
    assert_eq!(max_agents(&set(&mut c, "max-agents", "5")), "5");
    match set(&mut c, "max-agents", "0") {
        ServerMsg::Error { message } => assert!(message.contains("de 1 a 32"), "{message}"),
        other => panic!("esperaba Error: {other:?}"),
    }
    match set(&mut c, "agentes", "2") {
        ServerMsg::Error { message } => assert!(message.contains("max-agents"), "{message}"),
        other => panic!("esperaba Error: {other:?}"),
    }
    assert_eq!(
        max_agents(&c.request(&ClientMsg::GetConfig).expect("get")),
        "5"
    );
}

#[test]
fn con_el_tope_lleno_el_turno_espera_a_la_vista_y_arranca_al_liberarse() {
    let d = Daemon::start(1, Limits::default());
    let mut c = d.client();
    set(&mut c, "max-agents", "1");
    let a = d.new_session(&mut c, None, None);
    let b = d.new_session(&mut c, None, None);
    let mut ca = d.client();
    subscribe(&mut ca, a, 0);
    let mut cb = d.client();
    subscribe(&mut cb, b, 0);

    send(&mut ca, a, "hola");
    // A trabaja: el modelo emite su delta y espera la compuerta.
    wait_for(&mut ca, |m| matches!(m, ServerMsg::Delta { .. }));
    send(&mut cb, b, "y yo");
    let ServerMsg::Queued {
        waiting: Some(w), ..
    } = wait_for(&mut cb, |m| matches!(m, ServerMsg::Queued { .. }))
    else {
        panic!("esperaba Queued con espera");
    };
    assert_eq!(w.prompt, "y yo");
    assert_eq!(w.max_agents, 1);
    // B no empezó: solo tiene su SessionStarted, y figura en espera.
    assert_eq!(info(&mut c, b), (1, true));

    // Quien llega tarde a B ve la espera después del replay.
    let mut tarde = d.client();
    subscribe(&mut tarde, b, 0);
    wait_for(&mut tarde, |m| {
        matches!(
            m,
            ServerMsg::Queued {
                waiting: Some(_),
                ..
            }
        )
    });

    // Termina A: B deja de esperar y arranca.
    d.open_gate(1);
    wait_for(&mut ca, |m| kind(m, "TurnFinished"));
    wait_for(&mut cb, |m| {
        matches!(m, ServerMsg::Queued { waiting: None, .. })
    });
    wait_for(&mut cb, |m| kind(m, "TurnStarted"));
    assert!(!info(&mut c, b).1);
    d.open_gate(1);
    wait_for(&mut cb, |m| kind(m, "TurnFinished"));
}

#[test]
fn cancelar_un_turno_en_cola_lo_saca_sin_correrlo() {
    let d = Daemon::start(1, Limits::default());
    let mut c = d.client();
    set(&mut c, "max-agents", "1");
    let a = d.new_session(&mut c, None, None);
    let b = d.new_session(&mut c, None, None);
    let mut ca = d.client();
    subscribe(&mut ca, a, 0);
    let mut cb = d.client();
    subscribe(&mut cb, b, 0);

    send(&mut ca, a, "hola");
    wait_for(&mut ca, |m| matches!(m, ServerMsg::Delta { .. }));
    send(&mut cb, b, "en cola");
    wait_for(&mut cb, |m| {
        matches!(
            m,
            ServerMsg::Queued {
                waiting: Some(_),
                ..
            }
        )
    });
    cb.send(&ClientMsg::Cancel { session: b }).expect("cancel");
    wait_for(&mut cb, |m| {
        matches!(m, ServerMsg::Queued { waiting: None, .. })
    });

    d.open_gate(1);
    wait_for(&mut ca, |m| kind(m, "TurnFinished"));
    // B nunca corrió y su lugar no quedó tomado: un turno nuevo de B corre.
    assert_eq!(info(&mut c, b), (1, false));
    send(&mut cb, b, "ahora sí");
    wait_for(&mut cb, |m| kind(m, "TurnStarted"));
    d.open_gate(1);
    wait_for(&mut cb, |m| kind(m, "TurnFinished"));
}

#[test]
fn subir_el_tope_despierta_al_que_espera() {
    let d = Daemon::start(1, Limits::default());
    let mut c = d.client();
    set(&mut c, "max-agents", "1");
    let a = d.new_session(&mut c, None, None);
    let b = d.new_session(&mut c, None, None);
    let mut ca = d.client();
    subscribe(&mut ca, a, 0);
    let mut cb = d.client();
    subscribe(&mut cb, b, 0);
    send(&mut ca, a, "hola");
    wait_for(&mut ca, |m| matches!(m, ServerMsg::Delta { .. }));
    send(&mut cb, b, "espero");
    wait_for(&mut cb, |m| {
        matches!(
            m,
            ServerMsg::Queued {
                waiting: Some(_),
                ..
            }
        )
    });
    set(&mut c, "max-agents", "2");
    // Arranca sin que A termine.
    wait_for(&mut cb, |m| kind(m, "TurnStarted"));
    d.open_gate(2);
    wait_for(&mut ca, |m| kind(m, "TurnFinished"));
    wait_for(&mut cb, |m| kind(m, "TurnFinished"));
}
