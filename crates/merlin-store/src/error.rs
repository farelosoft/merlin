//! Traducción de errores de SQLite a `PortError`.
//!
//! Los mensajes de rusqlite describen la operación, nunca el contenido de los
//! payloads: no hay riesgo de filtrar datos de eventos en un error.

use merlin_ports::PortError;
use rusqlite::ErrorCode;

pub(crate) fn db(e: rusqlite::Error) -> PortError {
    match e.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => {
            PortError::Unavailable(format!("base de datos ocupada: {e}"))
        }
        _ => PortError::Other(format!("sqlite: {e}")),
    }
}

/// Un `u64` del dominio como entero de SQLite (`i64`).
pub(crate) fn to_sql(n: u64, what: &str) -> Result<i64, PortError> {
    i64::try_from(n).map_err(|_| PortError::Invalid(format!("{what} fuera de rango: {n}")))
}

/// Un entero leído de SQLite como `u64` del dominio.
pub(crate) fn from_sql(n: i64, what: &str) -> Result<u64, PortError> {
    u64::try_from(n).map_err(|_| PortError::Other(format!("{what} negativo en la base: {n}")))
}

pub(crate) fn closed() -> PortError {
    PortError::Other("el store está cerrado".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversiones_rechazan_valores_fuera_de_rango() {
        assert_eq!(to_sql(7, "ts"), Ok(7));
        assert!(matches!(to_sql(u64::MAX, "ts"), Err(PortError::Invalid(_))));
        assert_eq!(from_sql(7, "offset"), Ok(7));
        assert!(matches!(from_sql(-1, "offset"), Err(PortError::Other(_))));
    }

    #[test]
    fn base_ocupada_es_reintentable() {
        let busy = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            None,
        );
        assert!(db(busy).is_retryable());
        assert!(!db(rusqlite::Error::InvalidQuery).is_retryable());
    }
}
