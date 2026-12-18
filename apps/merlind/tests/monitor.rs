#![allow(clippy::expect_used, clippy::panic)] // tests de integración
//! Monitor v0 de punta a punta (ADR-0019 §6 y §7): el US$ en vivo sale de
//! los precios, coincide con `merlin usage --session` y los avisos de gasto
//! se guardan una sola vez.

mod common;

use common::{Daemon, GASTA, subscribe};
use merlin_client::Client;
use merlin_domain::{MicroUsd, PriceEntry, Pricing, SessionId};
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlin_protocol::{Event, SpendScope};
use merlin_store::UsageDb;
use merlind::Limits;

/// Un turno que gasta; devuelve el último `Spend` y los avisos que llegaron.
fn turn(c: &mut Client, s: SessionId) -> (u64, Vec<Event>) {
    c.send(&ClientMsg::SendMessage {
        session: s,
        text: GASTA.into(),
    })
    .expect("send");
    let mut spent = None;
    let mut warnings = Vec::new();
    loop {
        match c.recv().expect("recv") {
            ServerMsg::Spend { cost_micro_usd, .. } => spent = Some(cost_micro_usd),
            ServerMsg::Event(f) => match f.event().expect("event") {
                w @ Event::SpendWarning { .. } => warnings.push(w),
                Event::TurnFinished { .. } => {
                    return (spent.expect("Spend en vivo"), warnings);
                }
                _ => {}
            },
            _ => {}
        }
    }
}

#[test]
fn el_usd_en_vivo_coincide_con_usage_y_el_aviso_sale_una_vez() {
    let d = Daemon::start(0, Limits::default());
    let db_path = d.home.path().join("merlin.db");
    UsageDb::open(&db_path)
        .expect("usage")
        .add_price(&PriceEntry {
            provider: "gated".into(),
            model: "falso".into(),
            valid_from: 0,
            above_input_tokens: 0,
            pricing: Pricing {
                input: MicroUsd(1_000_000),
                output: MicroUsd(10_000_000),
                cache_read: MicroUsd(100_000),
                cache_write: MicroUsd(0),
            },
            source: None,
        })
        .expect("precio");
    let mut c = d.client();
    // Aviso de sesión a US$ 0,003: el segundo paso (2 × 2.100 µUSD) lo pasa.
    assert!(matches!(
        c.request(&ClientMsg::SetConfig {
            key: "monitor.aviso_sesion_usd".into(),
            value: "0,003".into(),
        })
        .expect("config"),
        ServerMsg::Config { .. }
    ));
    let s = d.new_session(&mut c, None, None);
    let mut w = d.client();
    subscribe(&mut w, s, 1);

    // 1.000 entrada a 1 + 100 salida a 10 + 1.000 caché a 0,1 = 2.100 µUSD.
    let (spent, warnings) = turn(&mut w, s);
    assert_eq!(spent, 2_100);
    assert!(warnings.is_empty());
    let (spent, warnings) = turn(&mut w, s);
    assert_eq!(spent, 4_200);
    assert!(matches!(
        warnings.as_slice(),
        [Event::SpendWarning {
            scope: SpendScope::Session,
            limit_micro_usd: 3_000,
            spent_micro_usd: 4_200,
            unpriced: 0
        }]
    ));
    let (spent, warnings) = turn(&mut w, s);
    assert_eq!(spent, 6_300);
    assert!(warnings.is_empty(), "una sola vez: {warnings:?}");

    // Lo mismo que `merlin usage --session`.
    let steps = UsageDb::open(&db_path)
        .expect("usage")
        .session_steps(s)
        .expect("steps");
    let total: u64 = steps.iter().filter_map(|x| x.cost).map(|m| m.0).sum();
    assert_eq!(total, 6_300);

    // Quien se suscribe después recibe el total antes del replay.
    let mut late = d.client();
    subscribe(&mut late, s, 1);
    assert!(matches!(
        late.recv().expect("recv"),
        ServerMsg::Spend {
            cost_micro_usd: 6_300,
            ..
        }
    ));
}

#[test]
fn sin_umbral_no_hay_aviso_y_sin_precio_no_suma_cero() {
    let d = Daemon::start(0, Limits::default());
    let mut c = d.client();
    c.request(&ClientMsg::SetConfig {
        key: "monitor.aviso_sesion_usd".into(),
        value: String::new(),
    })
    .expect("config");
    let s = d.new_session(&mut c, None, None);
    let mut w = d.client();
    subscribe(&mut w, s, 1);
    for _ in 0..2 {
        let (spent, warnings) = turn(&mut w, s);
        assert_eq!(spent, 0, "sin precio: el costo no se suma");
        assert!(warnings.is_empty());
    }
    let steps = UsageDb::open(&d.home.path().join("merlin.db"))
        .expect("usage")
        .session_steps(s)
        .expect("steps");
    assert!(steps.iter().all(|x| x.cost.is_none()));
}

#[test]
fn marcar_gratis_desde_el_panel_pone_en_cero_tambien_lo_ya_usado() {
    // #213: con Groq o Cerebras gratis, la barra decía «US$ ? (26 sin precio)».
    let d = Daemon::start(0, Limits::default());
    let mut c = d.client();
    let s = d.new_session(&mut c, None, None);
    let mut w = d.client();
    subscribe(&mut w, s, 1);
    turn(&mut w, s);
    let db = d.home.path().join("merlin.db");
    let unpriced = || {
        UsageDb::open(&db)
            .expect("usage")
            .unpriced_models()
            .expect("sin precio")
    };
    assert_eq!(unpriced(), [("gated".to_owned(), "falso".to_owned())]);
    let reply = c
        .request(&ClientMsg::SetConfig {
            key: "price:gated/falso".into(),
            value: "gratis".into(),
        })
        .expect("config");
    assert!(matches!(reply, ServerMsg::Config { .. }), "{reply:?}");
    assert!(unpriced().is_empty(), "el primer precio cubre lo ya usado");
    let steps = UsageDb::open(&db)
        .expect("usage")
        .session_steps(s)
        .expect("steps");
    assert!(!steps.is_empty());
    assert!(steps.iter().all(|x| x.cost == Some(MicroUsd(0))));
}
