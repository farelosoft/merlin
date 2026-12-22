#![allow(clippy::expect_used)] // tests de integración
//! Monitor v0 (ADR-0019): la proyección de consumo y el costo al leer.

use merlin_domain::{MicroUsd, PriceEntry, Pricing, SessionId, TurnId, Usage};
use merlin_ports::{EventStore, StopReason, UnixMillis};
use merlin_protocol::{Event, SessionRole};
use merlin_store::{GroupBy, SqliteStore, UsageDb};
use pollster::block_on;

fn started(model: &str, project: Option<&str>, role: Option<SessionRole>) -> Event {
    Event::SessionStarted {
        protocol: 1,
        workspace: "/w".into(),
        provider: "gemini".into(),
        model: model.into(),
        project: project.map(Into::into),
        task: None,
        work_window: None,
        window_clamped_from: None,
        role,
        parent: None,
    }
}

fn responded(input: u64, output: u64, cache_read: u64) -> Event {
    Event::ModelResponded {
        turn: TurnId::new(1),
        step: 1,
        content: Vec::new(),
        stop: StopReason::EndTurn,
        usage: Usage {
            input,
            output,
            cache_read,
            cache_write: 0,
        },
        parts: None,
        latency_ms: Some(900),
        ttft_ms: Some(150),
        provider: None,
        model: None,
    }
}

fn append(store: &SqliteStore, s: SessionId, ts: u64, evs: &[Event]) {
    let enc: Vec<(String, Vec<u8>)> = evs
        .iter()
        .map(|e| (e.kind().to_owned(), e.encode().expect("encode")))
        .collect();
    let refs: Vec<(&str, &[u8])> = enc
        .iter()
        .map(|(k, p)| (k.as_str(), p.as_slice()))
        .collect();
    block_on(store.append(s, UnixMillis(ts), &refs)).expect("append");
}

/// Una sesión con 3 pasos de `gemini-4-hydrogen` y otra con un modelo sin
/// precio; un paso de la primera sin tokens informados.
fn fill(store: &SqliteStore) -> (SessionId, SessionId, Usage) {
    let a = SessionId::from_u128(1);
    let b = SessionId::from_u128(2);
    append(
        store,
        a,
        1_000,
        &[started("gemini-4-hydrogen", Some("pagos"), None)],
    );
    let steps = [(1_000, 200, 0), (500, 100, 1_000), (0, 0, 0)];
    let mut total = Usage::default();
    for (i, (inp, out, cr)) in steps.iter().enumerate() {
        append(store, a, 2_000 + i as u64, &[responded(*inp, *out, *cr)]);
        total += Usage {
            input: *inp,
            output: *out,
            cache_read: *cr,
            cache_write: 0,
        };
    }
    append(
        store,
        b,
        3_000,
        &[
            started("modelo-nuevo", None, Some(SessionRole::Melba)),
            responded(10, 10, 0),
        ],
    );
    (a, b, total)
}

#[test]
fn la_suma_de_usage_events_es_la_de_los_eventos_tambien_tras_el_rebuild() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("merlin.db");
    let store = SqliteStore::open(&path).expect("store");
    let (a, _, total) = fill(&store);
    // Repetir no duplica: la fila apunta al evento.
    drop(store);
    let mut db = UsageDb::open(&path).expect("usage");
    let steps = db.session_steps(a).expect("steps");
    let sum = steps.iter().fold(Usage::default(), |acc, s| acc + s.usage);
    assert_eq!(sum, total);
    assert_eq!(steps.len(), 3);
    assert_eq!(
        (steps[0].latency_ms, steps[0].ttft_ms),
        (Some(900), Some(150))
    );
    assert_eq!(db.rebuild().expect("rebuild"), 4);
    let again = db.session_steps(a).expect("steps");
    assert_eq!(again, steps);
}

#[test]
fn el_costo_usa_el_precio_base_y_sin_precio_no_es_cero() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("merlin.db");
    let store = SqliteStore::open(&path).expect("store");
    fill(&store);
    drop(store);
    let db = UsageDb::open(&path).expect("usage");
    let by_model = db.report(0, None, GroupBy::Model).expect("report");
    let keys: Vec<&str> = by_model.iter().map(|r| r.key.as_str()).collect();
    assert_eq!(keys, ["gemini/gemini-4-hydrogen", "gemini/modelo-nuevo"]);
    let g = &by_model[0];
    assert_eq!((g.calls, g.no_usage), (3, 1));
    // Paso 1: 1.000 entrada a 1,50 y 200 salida a 7,50 por Mtok = 3.000.
    // Paso 2: 500 a 1,50 + 100 a 7,50 + 1.000 de caché a 0,075 = 1.575.
    assert_eq!(g.spend.cost, MicroUsd(3_000 + 1_575));
    assert_eq!(
        g.spend.unpriced, 1,
        "el paso sin tokens no cuenta como gratis"
    );
    assert_eq!(by_model[1].spend.unpriced, 1);
    assert_eq!(by_model[1].spend.cost, MicroUsd(0));
    assert_eq!(
        db.unpriced_models().expect("sin precio"),
        [("gemini".to_owned(), "modelo-nuevo".to_owned())]
    );

    let by_role = db.report(0, None, GroupBy::Role).expect("report");
    let keys: Vec<&str> = by_role.iter().map(|r| r.key.as_str()).collect();
    assert_eq!(keys, ["agent", "melba"]);
    let by_project = db.report(0, None, GroupBy::Project).expect("report");
    assert_eq!(by_project[1].key, "pagos");
    // El período corta por `ts`.
    let late = db.report(2_002, None, GroupBy::Session).expect("report");
    assert_eq!(late.iter().map(|r| r.calls).sum::<u64>(), 2);
}

#[test]
fn un_precio_nuevo_vale_desde_su_fecha_y_no_sobrescribe() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("merlin.db");
    let store = SqliteStore::open(&path).expect("store");
    let (a, _, _) = fill(&store);
    drop(store);
    let db = UsageDb::open(&path).expect("usage");
    let entry = PriceEntry {
        provider: "gemini".into(),
        model: "gemini-4-hydrogen".into(),
        valid_from: 2_001,
        above_input_tokens: 0,
        pricing: Pricing {
            input: MicroUsd(0),
            output: MicroUsd(0),
            cache_read: MicroUsd(0),
            cache_write: MicroUsd(0),
        },
        source: None,
    };
    db.add_price(&entry).expect("precio");
    assert!(db.add_price(&entry).is_err(), "la misma versión no se pisa");
    let steps = db.session_steps(a).expect("steps");
    assert_eq!(
        steps[0].cost,
        Some(MicroUsd(1_500 + 1_500)),
        "antes: precio base"
    );
    assert_eq!(steps[1].cost, Some(MicroUsd(0)), "después: el nuevo");
}

#[test]
fn una_base_de_antes_del_monitor_se_rellena_al_migrar() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("merlin.db");
    let store = SqliteStore::open(&path).expect("store");
    let (a, _, total) = fill(&store);
    drop(store);
    // Vuelve la base a v6: sin las tablas ni las columnas del monitor.
    let conn = rusqlite::Connection::open(&path).expect("conn");
    conn.execute_batch(
        "DROP TABLE tasks; DROP TABLE models; DROP TABLE usage_events; DROP TABLE prices;
         ALTER TABLE sessions DROP COLUMN provider; ALTER TABLE sessions DROP COLUMN model;
         ALTER TABLE sessions DROP COLUMN project; ALTER TABLE sessions DROP COLUMN role;
         ALTER TABLE sessions DROP COLUMN started_ts; PRAGMA user_version = 6;",
    )
    .expect("v6");
    drop(conn);
    let db = UsageDb::open(&path).expect("migra");
    let sum = db
        .session_steps(a)
        .expect("steps")
        .iter()
        .fold(Usage::default(), |acc, s| acc + s.usage);
    assert_eq!(sum, total);
    let by_model = db.report(0, None, GroupBy::Model).expect("report");
    assert_eq!(by_model[0].key, "gemini/gemini-4-hydrogen");
}

#[test]
fn tras_un_cambio_de_modelo_el_costo_va_al_proveedor_que_respondio() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("merlin.db");
    let store = SqliteStore::open(&path).expect("store");
    let s = SessionId::from_u128(9);
    let mut groq = responded(400, 40, 0);
    if let Event::ModelResponded {
        provider, model, ..
    } = &mut groq
    {
        *provider = Some("groq".into());
        *model = Some("openai/gpt-oss-120b".into());
    }
    append(
        &store,
        s,
        1_000,
        &[
            started("gemini-4-hydrogen", None, None),
            responded(1_000, 200, 0),
        ],
    );
    append(&store, s, 2_000, &[groq]);
    drop(store);
    let mut db = UsageDb::open(&path).expect("usage");
    let check = |db: &UsageDb| {
        let by_model = db.report(0, None, GroupBy::Model).expect("report");
        let rows: Vec<(&str, u64)> = by_model.iter().map(|r| (r.key.as_str(), r.calls)).collect();
        assert_eq!(
            rows,
            [
                ("gemini/gemini-4-hydrogen", 1),
                ("groq/openai/gpt-oss-120b", 1)
            ]
        );
        let steps = db.session_steps(s).expect("steps");
        assert_eq!(steps.len(), 2);
    };
    check(&db);
    db.rebuild().expect("rebuild");
    check(&db);
}
