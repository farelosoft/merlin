#![allow(clippy::expect_used)] // tests de integración

use merlin_domain::SessionId;
use merlin_ports::{EventStore, Offset, PortError, UnixMillis, contract};
use merlin_store::SqliteStore;
use pollster::block_on;
use std::sync::Arc;
use std::time::Instant;

fn temp_db() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("merlin.db");
    (dir, path)
}

fn open(path: &std::path::Path) -> SqliteStore {
    SqliteStore::open(path).expect("abre el store")
}

const S: SessionId = SessionId::from_u128(42);

#[test]
fn cumple_el_contrato_de_event_store() {
    let (_dir, path) = temp_db();
    block_on(contract::event_store(&open(&path))).expect("contrato de EventStore");
}

#[test]
fn cumple_el_contrato_de_artifact_store() {
    let (_dir, path) = temp_db();
    block_on(contract::artifact_store(&open(&path))).expect("contrato de ArtifactStore");
}

#[test]
fn artifacts_sobreviven_a_reabrir_y_a_migrar_desde_v1() {
    use merlin_ports::ArtifactStore;
    let (_dir, path) = temp_db();
    // Base creada por un binario que solo conocía v1.
    {
        let conn = rusqlite_conn(&path);
        conn.execute_batch(
            "CREATE TABLE events (session_id TEXT NOT NULL, event_offset INTEGER NOT NULL CHECK (event_offset > 0), ts INTEGER NOT NULL, kind TEXT NOT NULL, payload BLOB NOT NULL, PRIMARY KEY (session_id, event_offset)) WITHOUT ROWID;
             CREATE TABLE sessions (session_id TEXT PRIMARY KEY, last_offset INTEGER NOT NULL CHECK (last_offset > 0), seq INTEGER NOT NULL) WITHOUT ROWID;
             CREATE UNIQUE INDEX sessions_by_seq ON sessions (seq);
             INSERT INTO sessions VALUES ('01ARZ3NDEKTSV4RRFFQ69G5FAV', 1, 1);
             PRAGMA user_version = 1;",
        )
        .expect("esquema v1");
    }
    let id = {
        let store = open(&path);
        block_on(store.put("shell.stdout", b"salida larga".to_vec())).expect("put")
    };
    let store = open(&path);
    let chunk = block_on(store.get(&id, 7, 100)).expect("get");
    assert_eq!(chunk.bytes, b"larga");
    assert_eq!(
        block_on(store.sessions()).expect("sessions").len(),
        1,
        "los datos de v1 siguen ahí"
    );
}

#[test]
fn los_futures_son_send() {
    fn assert_send<T: Send>(_: &T) {}
    let (_dir, path) = temp_db();
    let store = open(&path);
    assert_send(&store.append(S, UnixMillis(1), &[("A", b"")]));
    assert_send(&store.read(S, Offset(1), 1));
    assert_send(&store.last_offset(S));
    assert_send(&store.sessions());
}

#[test]
fn los_eventos_sobreviven_a_reabrir_la_base() {
    let (_dir, path) = temp_db();
    {
        let store = open(&path);
        block_on(store.append(S, UnixMillis(5), &[("A", b"uno"), ("B", b"dos")])).expect("append");
    }
    let store = open(&path);
    assert_eq!(block_on(store.last_offset(S)).expect("last"), Offset(2));
    let all = block_on(store.read(S, Offset(1), 10)).expect("read");
    assert_eq!(all[1].payload, b"dos");
    assert_eq!(all[1].ts, UnixMillis(5));
    assert_eq!(block_on(store.sessions()).expect("sessions"), [S]);
    let next = block_on(store.append(S, UnixMillis(6), &[("C", b"")])).expect("append");
    assert_eq!(next, Offset(3), "sigue numerando tras reabrir");
}

#[test]
fn appends_concurrentes_no_dejan_huecos_ni_duplicados() {
    let (_dir, path) = temp_db();
    let store = Arc::new(open(&path));
    let hilos: Vec<_> = (0..8)
        .map(|h| {
            let store = Arc::clone(&store);
            std::thread::spawn(move || {
                for i in 0..25 {
                    let kind = format!("h{h}-{i}");
                    block_on(store.append(
                        S,
                        UnixMillis(1),
                        &[(kind.as_str(), b"x"), ("par", b"y")],
                    ))
                    .expect("append");
                }
            })
        })
        .collect();
    for h in hilos {
        h.join().expect("hilo");
    }
    let all = block_on(store.read(S, Offset(1), 1_000)).expect("read");
    let offsets: Vec<u64> = all.iter().map(|e| e.offset.0).collect();
    assert_eq!(offsets, (1..=400).collect::<Vec<_>>());
    // Cada lote quedó contiguo: tras cada evento hN-i viene su "par".
    for pair in all.chunks(2) {
        assert_ne!(pair[0].kind, "par");
        assert_eq!(pair[1].kind, "par");
    }
}

#[test]
fn limit_cero_y_offset_cero() {
    let (_dir, path) = temp_db();
    let store = open(&path);
    block_on(store.append(S, UnixMillis(1), &[("A", b""), ("B", b"")])).expect("append");
    assert!(
        block_on(store.read(S, Offset(1), 0))
            .expect("read")
            .is_empty()
    );
    let all = block_on(store.read(S, Offset(0), 10)).expect("read");
    assert_eq!(all.len(), 2, "desde 0 equivale a desde el principio");
}

#[test]
fn timestamp_fuera_de_rango_no_escribe_nada() {
    let (_dir, path) = temp_db();
    let store = open(&path);
    let err = block_on(store.append(S, UnixMillis(u64::MAX), &[("A", b"")])).expect_err("rango");
    assert!(matches!(err, PortError::Invalid(_)));
    assert_eq!(block_on(store.last_offset(S)).expect("last"), Offset(0));
}

#[test]
fn rechaza_una_base_con_esquema_mas_nuevo() {
    let (_dir, path) = temp_db();
    drop(open(&path));
    let conn = rusqlite_conn(&path);
    conn.execute_batch("PRAGMA user_version = 999;")
        .expect("pragma");
    drop(conn);
    let err = SqliteStore::open(&path).expect_err("esquema futuro");
    assert!(
        matches!(err, PortError::Invalid(ref m) if m.contains("v999")),
        "{err}"
    );
}

fn rusqlite_conn(path: &std::path::Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).expect("conexión directa")
}

#[test]
fn replay_de_10_000_eventos_en_menos_de_200_ms() {
    let (_dir, path) = temp_db();
    let store = open(&path);
    let payload = vec![7u8; 200];
    let lote: Vec<(&str, &[u8])> = (0..1_000)
        .map(|_| ("TextDelta", payload.as_slice()))
        .collect();
    for _ in 0..10 {
        block_on(store.append(S, UnixMillis(1), &lote)).expect("append");
    }
    let t = Instant::now();
    let all = block_on(store.read(S, Offset(1), 10_000)).expect("read");
    let ms = t.elapsed().as_millis();
    assert_eq!(all.len(), 10_000);
    assert!(ms < 200, "replay tardó {ms} ms");
}
