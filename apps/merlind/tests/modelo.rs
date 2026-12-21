#![allow(clippy::expect_used, clippy::panic)] // tests de integración

//! HU #259: la persona cambia el modelo de la sesión abierta entre turnos.

mod common;

use common::{Daemon, Seen, USA_LA_TOOL, read_turn, subscribe};
use merlin_client::Client;
use merlin_domain::{Decision, SessionId};
use merlin_ports::{ModelCatalog, ModelInfo};
use merlin_protocol::Event;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlind::Limits;

fn choose(session: SessionId, model: &str) -> ClientMsg {
    ClientMsg::SetSessionModel {
        session,
        model: model.into(),
    }
}

/// Lo que responde el daemon a un pedido que se niega.
fn refused(c: &mut Client, session: SessionId, model: &str) -> String {
    match c.request(&choose(session, model)).expect("pedido") {
        ServerMsg::Error { message } => message,
        other => panic!("esperaba Error: {other:?}"),
    }
}

/// Lee eventos hasta que `stop` acepta uno y lo devuelve.
fn until(c: &mut Client, stop: impl Fn(&Event) -> bool) -> Event {
    loop {
        if let ServerMsg::Event(f) = c.recv().expect("recv") {
            let ev = f.event().expect("evento");
            if stop(&ev) {
                return ev;
            }
        }
    }
}

fn turn(d: &Daemon, c: &mut Client, session: SessionId, text: &str) -> Seen {
    c.send(&ClientMsg::SendMessage {
        session,
        text: text.into(),
    })
    .expect("send");
    d.open_gate(1);
    let mut seen = Seen::default();
    read_turn(c, &mut seen);
    seen
}

fn responded_by(seen: &Seen) -> Option<Option<String>> {
    seen.decoded.iter().find_map(|e| match e {
        Event::ModelResponded { model, .. } => Some(model.clone()),
        _ => None,
    })
}

#[test]
fn entre_turnos_cambia_el_modelo_y_el_siguiente_turno_lo_usa() {
    let d = Daemon::start(0, Limits::default());
    let mut c = d.client();
    let session = d.new_session(&mut c, None, None);
    subscribe(&mut c, session, 0);
    let first = turn(&d, &mut c, session, "hola");
    assert_eq!(responded_by(&first), Some(None), "el de la sesión");

    c.send(&choose(session, "gemini/flash")).expect("elegir");
    let ev = until(&mut c, |e| matches!(e, Event::ModelSwitched { .. }));
    let Event::ModelSwitched {
        from, to, reason, ..
    } = ev
    else {
        unreachable!()
    };
    assert_eq!(
        (from.as_str(), to.as_str(), reason.as_str()),
        ("gated/falso", "gemini/flash", merlin_core::CHOSEN)
    );

    let second = turn(&d, &mut c, session, "sigue");
    assert_eq!(responded_by(&second), Some(Some("flash".into())));

    // Quien abre la sesión después ve el cambio en el replay.
    let mut late = d.client();
    subscribe(&mut late, session, 0);
    assert!(matches!(
        until(&mut late, |e| matches!(e, Event::ModelSwitched { .. })),
        Event::ModelSwitched { to, .. } if to == "gemini/flash"
    ));
}

#[test]
fn con_un_turno_en_curso_no_cambia_y_dice_por_que() {
    let d = Daemon::start(0, Limits::default());
    let mut c = d.client();
    let session = d.new_session(&mut c, None, None);
    subscribe(&mut c, session, 0);
    c.send(&ClientMsg::SendMessage {
        session,
        text: "hola".into(),
    })
    .expect("send");
    // La compuerta cerrada deja el turno corriendo.
    until(&mut c, |e| matches!(e, Event::TurnStarted { .. }));
    let mut other = d.client();
    let why = refused(&mut other, session, "gemini/flash");
    assert!(why.contains("turno en curso"), "{why}");
    d.open_gate(1);
    let mut seen = Seen::default();
    read_turn(&mut c, &mut seen);
    assert!(
        !seen
            .decoded
            .iter()
            .any(|e| matches!(e, Event::ModelSwitched { .. }))
    );
}

#[test]
fn con_una_aprobacion_pendiente_no_cambia_y_dice_por_que() {
    let d = Daemon::start(0, Limits::default());
    let mut c = d.client();
    let session = d.new_session(&mut c, None, None);
    subscribe(&mut c, session, 0);
    c.send(&ClientMsg::SendMessage {
        session,
        text: USA_LA_TOOL.into(),
    })
    .expect("send");
    until(&mut c, |e| {
        matches!(
            e,
            Event::ToolCallProposed {
                decision: Decision::Ask,
                ..
            }
        )
    });
    let mut other = d.client();
    let why = refused(&mut other, session, "gemini/flash");
    assert!(why.contains("esperando tu aprobación"), "{why}");
}

#[test]
fn un_modelo_sin_key_o_fuera_del_catalogo_se_rechaza_y_sigue_el_de_antes() {
    let d = Daemon::start(0, Limits::default());
    // El catálogo guardado de gemini solo tiene `flash`.
    let store = merlin_store::SqliteStore::open(&d.home.path().join("merlin.db")).expect("store");
    let flash = ModelInfo {
        id: "flash".into(),
        owner: None,
        ctx_window: None,
    };
    tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime")
        .block_on(store.save_catalog("gemini", 1, &[flash]))
        .expect("catálogo");

    let mut c = d.client();
    let session = d.new_session(&mut c, None, None);
    subscribe(&mut c, session, 0);
    turn(&d, &mut c, session, "hola");
    let mut other = d.client();
    let why = refused(&mut other, session, "groq/llama");
    assert!(
        why.contains("no se puede usar groq/llama") && why.contains("sin adaptador"),
        "{why}"
    );
    let why = refused(&mut other, session, "gemini/no-existe");
    assert!(why.contains("no está en el catálogo de gemini"), "{why}");

    let after = turn(&d, &mut c, session, "sigue");
    assert_eq!(responded_by(&after), Some(None), "sigue con el de antes");
    assert!(
        !after
            .decoded
            .iter()
            .any(|e| matches!(e, Event::ModelSwitched { .. }))
    );
}

/// Lo último que dijo el costo en vivo al terminar un turno que gasta.
fn spend_turn(c: &mut Client, session: SessionId) -> u64 {
    c.send(&ClientMsg::SendMessage {
        session,
        text: common::GASTA.into(),
    })
    .expect("send");
    let mut spent = None;
    loop {
        match c.recv().expect("recv") {
            ServerMsg::Spend { cost_micro_usd, .. } => spent = Some(cost_micro_usd),
            ServerMsg::Event(f) if f.kind == "TurnFinished" => {
                return spent.expect("Spend en vivo");
            }
            _ => {}
        }
    }
}

#[test]
fn despues_del_cambio_el_costo_en_vivo_usa_el_precio_del_modelo_nuevo() {
    use merlin_domain::{MicroUsd, PriceEntry, Pricing};
    let d = Daemon::start(0, Limits::default());
    let usage = merlin_store::UsageDb::open(&d.home.path().join("merlin.db")).expect("usage");
    for (provider, model, input) in [
        ("gated", "falso", 1_000_000),
        ("gemini", "flash", 2_000_000),
    ] {
        usage
            .add_price(&PriceEntry {
                provider: provider.into(),
                model: model.into(),
                valid_from: 0,
                above_input_tokens: 0,
                pricing: Pricing {
                    input: MicroUsd(input),
                    output: MicroUsd(10_000_000),
                    cache_read: MicroUsd(100_000),
                    cache_write: MicroUsd(0),
                },
                source: None,
            })
            .expect("precio");
    }
    let mut c = d.client();
    let session = d.new_session(&mut c, None, None);
    subscribe(&mut c, session, 0);
    // 1.000 entrada a 1 + 100 salida a 10 + 1.000 caché a 0,1 = 2.100 µUSD.
    assert_eq!(spend_turn(&mut c, session), 2_100);
    c.send(&choose(session, "gemini/flash")).expect("elegir");
    until(&mut c, |e| matches!(e, Event::ModelSwitched { .. }));
    // Con la entrada a 2: 3.100 µUSD más.
    assert_eq!(spend_turn(&mut c, session), 5_200);
}
