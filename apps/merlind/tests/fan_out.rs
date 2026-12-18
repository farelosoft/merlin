#![allow(clippy::expect_used, clippy::panic)] // tests de integración

//! HU #47: varios clientes ven el mismo turno en vivo sin frenarse.
//!
//! El daemon corre en este mismo proceso (en su hilo, con su runtime) con un
//! modelo falso: emite deltas y espera una compuerta antes de responder, así
//! el test decide cuándo hay un turno "en curso".

mod common;

use common::{Daemon, Seen, assert_contiguous, read_turn, subscribe};
use merlin_domain::SessionId;
use merlin_ports::Offset;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlind::Limits;
use std::time::{Duration, Instant};

#[test]
fn dos_clientes_ven_los_mismos_eventos_en_el_mismo_orden() {
    let d = Daemon::start(20, Limits::default());
    let mut a = d.client();
    let session = d.new_session(&mut a, None, None);
    subscribe(&mut a, session, 0);
    a.send(&ClientMsg::SendMessage {
        session,
        text: "hola".into(),
    })
    .expect("send");

    // Turno en curso: A ya ve deltas y el modelo espera la compuerta.
    let mut seen_a = Seen::default();
    while seen_a.deltas == 0 {
        match a.recv().expect("recv") {
            ServerMsg::Event(f) => seen_a.events.push((f.offset.0, f.kind)),
            ServerMsg::Delta { .. } => seen_a.deltas += 1,
            ServerMsg::Spend { .. } => {}
            other => panic!("{other:?}"),
        }
    }

    // B llega a mitad del turno, desde el principio de la sesión.
    let mut b = d.client();
    subscribe(&mut b, session, 0);
    d.open_gate(1);

    let mut seen_b = Seen::default();
    read_turn(&mut a, &mut seen_a);
    read_turn(&mut b, &mut seen_b);
    assert!(seen_a.finished() && seen_b.finished());
    assert_eq!(seen_a.events, seen_b.events);
    assert_contiguous(&seen_a.events);
    let kinds: Vec<&str> = seen_a.events.iter().map(|(_, k)| k.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "SessionStarted",
            "TurnStarted",
            "ModelResponded",
            "TurnFinished"
        ]
    );
    assert_eq!(seen_a.deltas, 20, "A ve todos los deltas en vivo");
    assert!(seen_b.deltas <= 20, "B no recibe deltas repetidos");
}

#[test]
fn un_cliente_que_no_lee_recibe_lagged_y_no_frena_a_nadie() {
    // Deltas de sobra para desbordar el socket y las colas del lento. El
    // modelo los manda de a tandas de 128 y el rápido pide la siguiente al
    // leer la anterior (#218): nunca queda más de 128 atrás (la cola es de
    // 256), por lenta que esté la máquina. El lento no lee y se desborda.
    let limits = Limits {
        live_queue: 256,
        out_queue: 8,
        ..Limits::default()
    };
    const BATCH: usize = 128;
    let d = Daemon::start_paced(6_000, BATCH, limits);
    let mut rapido = d.client();
    let session = d.new_session(&mut rapido, None, None);
    let mut lento = d.client();
    subscribe(&mut lento, session, 0);
    subscribe(&mut rapido, session, 0);
    d.open_gate(1);
    rapido
        .send(&ClientMsg::SendMessage {
            session,
            text: "hola".into(),
        })
        .expect("send");

    // El turno termina y el rápido lo ve completo, sin que el lento lea nada.
    let t = Instant::now();
    let mut seen = Seen::default();
    while !seen.finished() && seen.lagged.is_none() {
        match rapido.recv().expect("recv") {
            ServerMsg::Event(f) => {
                seen.events.push((f.offset.0, f.kind.clone()));
                seen.decoded.push(f.event().expect("evento"));
            }
            ServerMsg::Delta { .. } => {
                seen.deltas += 1;
                if seen.deltas % BATCH == 0 {
                    d.pace();
                }
            }
            ServerMsg::Spend { .. } => {}
            ServerMsg::Lagged { last, .. } => seen.lagged = Some(last),
            other => panic!("mensaje inesperado: {other:?}"),
        }
    }
    assert!(seen.finished(), "el rápido no debe atrasarse: {seen:?}");
    assert_eq!(seen.lagged, None);
    assert_eq!(seen.deltas, 6_000);
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());

    // El lento descubre que se atrasó…
    let mut slow = Seen::default();
    read_turn(&mut lento, &mut slow);
    let last = slow.lagged.expect("el lento debía recibir Lagged");
    assert_eq!(slow.events.last().map_or(0, |(o, _)| *o), last.0);

    // …y se pone al día desde el store, sin huecos ni duplicados.
    subscribe(&mut lento, session, last.0 + 1);
    read_turn(&mut lento, &mut slow);
    assert!(slow.finished(), "{slow:?}");
    assert_contiguous(&slow.events);
    assert_eq!(slow.events, seen.events);
}

#[test]
fn una_sesion_terminada_se_reproduce_entera_desde_cualquier_offset() {
    let d = Daemon::start(3, Limits::default());
    let mut a = d.client();
    let session = d.new_session(&mut a, None, None);
    subscribe(&mut a, session, 0);
    d.open_gate(1);
    a.send(&ClientMsg::SendMessage {
        session,
        text: "hola".into(),
    })
    .expect("send");
    let mut all = Seen::default();
    read_turn(&mut a, &mut all);

    let mut b = d.client();
    subscribe(&mut b, session, 3);
    let mut tail = Seen::default();
    read_turn(&mut b, &mut tail);
    assert_eq!(tail.events, all.events[2..]);
    assert_eq!(
        tail.deltas, 0,
        "los deltas no se guardan: no hay replay de deltas"
    );
}

#[test]
fn list_sessions_devuelve_proyecto_y_tarea() {
    let d = Daemon::start(1, Limits::default());
    let mut c = d.client();
    let con = d.new_session(&mut c, Some("pagos"), Some("HU-12"));
    let suelta = d.new_session(&mut c, None, None);
    let ServerMsg::Sessions { sessions, .. } = c.request(&ClientMsg::ListSessions).expect("list")
    else {
        panic!("esperaba Sessions");
    };
    let find = |s| {
        sessions
            .iter()
            .find(|i| i.session == s)
            .expect("sesión listada")
    };
    assert_eq!(find(con).project.as_deref(), Some("pagos"));
    assert_eq!(find(con).task.as_deref(), Some("HU-12"));
    assert_eq!(find(con).last_offset, Offset(1));
    assert!(find(con).live, "creada en este daemon: tiene agente");
    assert_eq!(find(suelta).project, None);
    assert_eq!(find(suelta).task, None);
}

#[test]
fn mensaje_a_una_sesion_sin_agente_es_error() {
    let d = Daemon::start(1, Limits::default());
    let mut c = d.client();
    let reply = c
        .request(&ClientMsg::SendMessage {
            session: SessionId::from_u128(42),
            text: "hola".into(),
        })
        .expect("request");
    assert!(matches!(reply, ServerMsg::Error { .. }), "{reply:?}");
}

/// `cargo test --release -p merlind --test fan_out bench_ -- --ignored --nocapture`
#[test]
#[ignore = "medición, no prueba"]
#[allow(clippy::print_stderr)]
fn bench_costo_por_suscriptor() {
    const DELTAS: usize = 5_000;
    for extra in [0usize, 1, 4, 16] {
        let d = Daemon::start(DELTAS, Limits::default());
        let mut a = d.client();
        let session = d.new_session(&mut a, None, None);
        let lectores: Vec<_> = (0..extra)
            .map(|_| {
                let mut c = d.client();
                subscribe(&mut c, session, 0);
                std::thread::spawn(move || {
                    let mut s = Seen::default();
                    read_turn(&mut c, &mut s);
                    s.finished()
                })
            })
            .collect();
        subscribe(&mut a, session, 0);
        d.open_gate(1);
        // Que todas las suscripciones terminen su replay antes de medir.
        std::thread::sleep(Duration::from_millis(50));
        let t = Instant::now();
        a.send(&ClientMsg::SendMessage {
            session,
            text: "hola".into(),
        })
        .expect("send");
        let mut s = Seen::default();
        read_turn(&mut a, &mut s);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        for l in lectores {
            assert!(l.join().expect("lector"));
        }
        assert!(s.finished());
        eprintln!(
            "{DELTAS} deltas, {} clientes: {ms:.1} ms ({:.2} µs por delta)",
            extra + 1,
            ms * 1000.0 / DELTAS as f64
        );
    }
}
