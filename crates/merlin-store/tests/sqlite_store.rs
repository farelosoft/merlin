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
fn cumple_el_contrato_de_task_store() {
    let dir = tempfile::tempdir().expect("tmp");
    block_on(contract::task_store(&open(&dir.path().join("m.db")))).expect("contrato de TaskStore");
}

#[test]
fn cumple_el_contrato_de_project_store() {
    let (_dir, path) = temp_db();
    block_on(contract::project_store(&open(&path))).expect("contrato de ProjectStore");
}

#[test]
fn cumple_el_contrato_de_config_store() {
    let (_dir, path) = temp_db();
    block_on(contract::config_store(&open(&path))).expect("contrato de ConfigStore");
}

#[test]
fn los_proyectos_sobreviven_a_reabrir() {
    use merlin_ports::ProjectStore;
    let (_dir, path) = temp_db();
    let a = block_on(open(&path).add_project("/repos/pagos"))
        .expect("add")
        .0;
    let all = block_on(open(&path).projects()).expect("projects");
    assert_eq!(all, [a]);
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

/// Bytes distinguibles por posición: un tramo mal cortado no pasa.
fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

/// Tramos que empiezan, terminan o cruzan bordes de trozo (64 KiB).
fn check_ranges(store: &SqliteStore, id: &merlin_ports::ArtifactId, data: &[u8]) {
    use merlin_ports::ArtifactStore;
    const K: usize = 64 * 1024;
    for (offset, len) in [
        (0, 10),
        (K - 3, 6),
        (K, K),
        (K - 1, 2 * K + 2),
        (3 * K - 5, 100),
        (0, data.len() + 1),
        (data.len() - 1, 10),
        (data.len(), 10),
    ] {
        let chunk = block_on(store.get(id, offset as u64, len)).expect("get");
        let end = (offset + len).min(data.len());
        assert_eq!(
            chunk.bytes,
            data[offset.min(end)..end],
            "offset {offset} len {len}"
        );
        assert_eq!(chunk.total_bytes, data.len() as u64);
    }
}

#[test]
fn artifacts_grandes_se_leen_por_tramos_sin_errores_de_borde() {
    use merlin_ports::ArtifactStore;
    let (_dir, path) = temp_db();
    let store = open(&path);
    let data = pattern(3 * 64 * 1024 + 123);
    let id = block_on(store.put("shell.stdout", data.clone())).expect("put");
    check_ranges(&store, &id, &data);
}

#[test]
fn migrar_desde_v2_parte_los_artifacts_existentes_en_trozos() {
    let (_dir, path) = temp_db();
    let data = pattern(3 * 64 * 1024 + 123);
    {
        let conn = rusqlite_conn(&path);
        conn.execute_batch(
            "CREATE TABLE events (session_id TEXT NOT NULL, event_offset INTEGER NOT NULL CHECK (event_offset > 0), ts INTEGER NOT NULL, kind TEXT NOT NULL, payload BLOB NOT NULL, PRIMARY KEY (session_id, event_offset)) WITHOUT ROWID;
             CREATE TABLE sessions (session_id TEXT PRIMARY KEY, last_offset INTEGER NOT NULL CHECK (last_offset > 0), seq INTEGER NOT NULL) WITHOUT ROWID;
             CREATE UNIQUE INDEX sessions_by_seq ON sessions (seq);
             CREATE TABLE artifacts (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, bytes BLOB NOT NULL);
             PRAGMA user_version = 2;",
        )
        .expect("esquema v2");
        conn.execute(
            "INSERT INTO artifacts (kind, bytes) VALUES ('shell.stdout', ?1), ('vacío', x'')",
            [&data],
        )
        .expect("artifacts v2");
    }
    use merlin_ports::{ArtifactId, ArtifactStore};
    let store = open(&path);
    check_ranges(&store, &ArtifactId("art-1".into()), &data);
    let empty = block_on(store.get(&ArtifactId("art-2".into()), 0, 10)).expect("vacío");
    assert!(empty.bytes.is_empty() && empty.total_bytes == 0);
    let next = block_on(store.put("x", b"nuevo".to_vec())).expect("put");
    assert_eq!(next.0, "art-3", "los handles no se reutilizan");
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

#[test]
fn los_turnos_recientes_salen_del_indice_de_todas_las_sesiones() {
    let (_dir, path) = temp_db();
    let st = open(&path);
    let other = SessionId::from_u128(7);
    block_on(st.append(S, UnixMillis(1_000), &[("TurnFinished", b"viejo")])).expect("append");
    block_on(st.append(S, UnixMillis(5_000), &[("TurnStarted", b"no")])).expect("append");
    block_on(st.append(S, UnixMillis(6_000), &[("TurnFinished", b"a")])).expect("append");
    block_on(st.append(other, UnixMillis(7_000), &[("TurnFinished", b"b")])).expect("append");
    let mut got = block_on(st.turns_since(UnixMillis(5_000))).expect("turns");
    got.sort();
    assert_eq!(got, [b"a".to_vec(), b"b".to_vec()]);
}

#[test]
fn catalogo_de_modelos_por_proveedor() {
    use merlin_ports::{ModelCatalog, ModelInfo};
    let dir = tempfile::tempdir().expect("tmp");
    let store = SqliteStore::open(&dir.path().join("m.db")).expect("store");
    let m = |id: &str, ctx: Option<u32>| ModelInfo {
        id: id.into(),
        owner: Some("OpenAI".into()),
        ctx_window: ctx,
    };
    block_on(store.save_catalog("groq", 10, &[m("b", Some(131_072)), m("a", None)])).expect("groq");
    block_on(store.save_catalog("gemini", 20, &[m("g", Some(1_048_576))])).expect("gemini");
    // Volver a guardar reemplaza: «b» ya no está.
    block_on(store.save_catalog("groq", 30, &[m("a", Some(8_192))])).expect("groq 2");
    let all = block_on(store.catalog()).expect("leer");
    assert_eq!(all.len(), 2);
    assert_eq!(
        (all[0].provider.as_str(), all[0].fetched_at),
        ("gemini", 20)
    );
    assert_eq!((all[1].provider.as_str(), all[1].fetched_at), ("groq", 30));
    assert_eq!(all[1].models, [m("a", Some(8_192))]);
}
