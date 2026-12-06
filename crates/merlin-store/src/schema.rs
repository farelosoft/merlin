//! Esquema y migraciones, versionadas con `PRAGMA user_version`.
//!
//! Las migraciones solo se agregan al final; nunca se editan las ya publicadas.
//! Las demás tablas del MVP (`usage_events`, `config`…) llegan con su primer uso.

use crate::error::db;
use merlin_ports::PortError;
use rusqlite::{Connection, TransactionBehavior};

const MIGRATIONS: &[&str] = &[
    // v1: eventos por sesión.
    // `sessions` evita un MAX() por append y ordena por recencia de escritura
    // con `seq`, un contador global que no depende del reloj.
    "CREATE TABLE events (
        session_id   TEXT    NOT NULL,
        event_offset INTEGER NOT NULL CHECK (event_offset > 0),
        ts           INTEGER NOT NULL,
        kind         TEXT    NOT NULL,
        payload      BLOB    NOT NULL,
        PRIMARY KEY (session_id, event_offset)
    ) WITHOUT ROWID;
    CREATE TABLE sessions (
        session_id  TEXT    PRIMARY KEY,
        last_offset INTEGER NOT NULL CHECK (last_offset > 0),
        seq         INTEGER NOT NULL
    ) WITHOUT ROWID;
    CREATE UNIQUE INDEX sessions_by_seq ON sessions (seq);",
    // v2: salidas grandes de tools, leídas por tramos (handle `art-<id>`).
    // AUTOINCREMENT: un handle nunca se reutiliza aunque se borren filas.
    "CREATE TABLE artifacts (
        id    INTEGER PRIMARY KEY AUTOINCREMENT,
        kind  TEXT NOT NULL,
        bytes BLOB NOT NULL
    );",
    // v3: el contenido de cada artifact en trozos de `ARTIFACT_CHUNK` bytes.
    // Un blob único obligaba a SQLite a recorrer su cadena de páginas desde el
    // principio en cada lectura: leerlo por tramos era cuadrático. Con trozos,
    // un tramo cuesta su tamaño, esté donde esté.
    "CREATE TABLE artifact_chunks (
        artifact_id INTEGER NOT NULL REFERENCES artifacts (id),
        seq         INTEGER NOT NULL CHECK (seq >= 0),
        bytes       BLOB    NOT NULL,
        PRIMARY KEY (artifact_id, seq)
    );
    ALTER TABLE artifacts ADD COLUMN total_bytes INTEGER NOT NULL DEFAULT 0;
    WITH RECURSIVE parts (id, seq, start, total) AS (
        SELECT id, 0, 1, length(bytes) FROM artifacts WHERE length(bytes) > 0
        UNION ALL
        SELECT id, seq + 1, start + 65536, total FROM parts WHERE start + 65536 <= total
    )
    INSERT INTO artifact_chunks (artifact_id, seq, bytes)
    SELECT parts.id, parts.seq, substr(artifacts.bytes, parts.start, 65536)
    FROM parts JOIN artifacts ON artifacts.id = parts.id;
    UPDATE artifacts SET total_bytes = length(bytes);
    ALTER TABLE artifacts DROP COLUMN bytes;",
    // v4: proyectos registrados (ADR-0012). La raíz es la identidad; el
    // nombre, único, es para las personas.
    "CREATE TABLE projects (
        root TEXT PRIMARY KEY,
        name TEXT NOT NULL UNIQUE
    ) WITHOUT ROWID;",
    // v5: configuración global (merlin_domain::settings), clave/valor.
    "CREATE TABLE config (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) WITHOUT ROWID;",
    // v6: los cierres de turno por hora, para el consumo reciente (inicio de
    // la TUI) sin recorrer todos los eventos. Parcial: solo esos eventos.
    "CREATE INDEX turns_by_ts ON events (ts) WHERE kind = 'TurnFinished';",
];

/// Tamaño de un trozo de artifact. Fijo: la migración v3 lo usa literal (65536).
pub(crate) const ARTIFACT_CHUNK: usize = 64 * 1024;

/// Versión de esquema que conoce este binario.
pub(crate) fn current_version() -> i64 {
    i64::try_from(MIGRATIONS.len()).unwrap_or(i64::MAX)
}

/// Aplica las migraciones pendientes en una sola transacción.
/// Una base con un esquema más nuevo que el binario no se toca.
pub(crate) fn migrate(conn: &mut Connection) -> Result<(), PortError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db)?;
    let found: i64 = tx
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(db)?;
    let known = current_version();
    if found > known {
        return Err(PortError::Invalid(format!(
            "la base tiene el esquema v{found}, más nuevo que el de este binario (v{known})"
        )));
    }
    let done = usize::try_from(found).unwrap_or(0);
    for sql in MIGRATIONS.iter().skip(done) {
        tx.execute_batch(sql).map_err(db)?;
    }
    tx.pragma_update(None, "user_version", known).map_err(db)?;
    tx.commit().map_err(db)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrar_dos_veces_no_falla_ni_duplica() {
        let mut conn = Connection::open_in_memory().expect("sqlite");
        assert_eq!(migrate(&mut conn), Ok(()));
        assert_eq!(migrate(&mut conn), Ok(()));
        let v: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .expect("sqlite");
        assert_eq!(v, current_version());
    }
}
