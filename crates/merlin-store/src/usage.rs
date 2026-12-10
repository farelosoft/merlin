//! Lectura del consumo y de los precios (ADR-0019), con una conexión propia:
//! `merlin usage` y `merlin prices` funcionan sin el daemon (la base es WAL y
//! los lectores no bloquean al escritor).
//!
//! El costo se calcula al leer, fila por fila, con el [`PriceBook`]: un
//! precio agregado después corrige la historia de forma explícita y una
//! llamada sin precio nunca suma 0.

use crate::error::{db, from_sql};
use crate::schema;
use merlin_domain::{MicroUsd, PriceBook, PriceEntry, Pricing, SessionId, Spend, Usage};
use merlin_ports::PortError;
use rusqlite::{Connection, params};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

/// Cómo se agrupa `merlin usage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    /// Día local de la máquina.
    Day,
    Session,
    Project,
    Model,
    /// `agent` o `melba`; las revisiones lanzadas solas, `melba (auto)`.
    Role,
}

impl GroupBy {
    pub const VALUES: &[&str] = &["day", "session", "project", "model", "role"];

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "day" => Self::Day,
            "session" => Self::Session,
            "project" => Self::Project,
            "model" => Self::Model,
            "role" => Self::Role,
            _ => return None,
        })
    }
}

/// Un grupo de `merlin usage`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageRow {
    pub key: String,
    pub calls: u64,
    /// Llamadas sin tokens informados: no son gratis, no se sabe.
    pub no_usage: u64,
    pub usage: Usage,
    pub spend: Spend,
}

/// Un paso de una sesión (`merlin usage --session`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepRow {
    pub offset: u64,
    pub ts: u64,
    pub usage: Usage,
    pub latency_ms: Option<u64>,
    pub ttft_ms: Option<u64>,
    pub cost: Option<MicroUsd>,
}

/// Conexión de lectura (y de precios) sobre `merlin.db`.
#[derive(Debug)]
pub struct UsageDb {
    conn: Connection,
}

impl UsageDb {
    /// Abre la base y aplica las migraciones pendientes (la primera vez
    /// después de actualizar merlin, rellena el consumo desde los eventos).
    pub fn open(path: &Path) -> Result<Self, PortError> {
        let mut conn = Connection::open(path).map_err(db)?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(db)?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(db)?;
        schema::migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// Todas las versiones de precios.
    pub fn price_book(&self) -> Result<PriceBook, PortError> {
        price_book(&self.conn)
    }

    /// Agrega una versión de precio. Nunca sobrescribe: si ya hay una con
    /// la misma fecha y tramo, es un error.
    pub fn add_price(&self, e: &PriceEntry) -> Result<(), PortError> {
        add_price(&self.conn, e)
    }

    /// Modelos usados (`proveedor`, `modelo`) que no tienen ningún precio.
    pub fn unpriced_models(&self) -> Result<Vec<(String, String)>, PortError> {
        unpriced_models(&self.conn)
    }

    /// El consumo desde `since` (ms Unix) hasta `until` (exclusivo),
    /// agrupado. Ordenado por la clave.
    pub fn report(
        &self,
        since: u64,
        until: Option<u64>,
        by: GroupBy,
    ) -> Result<Vec<UsageRow>, PortError> {
        let book = self.price_book()?;
        let key = match by {
            GroupBy::Day => "date(u.ts / 1000, 'unixepoch', 'localtime')",
            GroupBy::Session => "u.session_id",
            GroupBy::Project => "COALESCE(s.project, '(sin proyecto)')",
            GroupBy::Model => {
                "COALESCE(u.provider, s.provider, '?') || '/' || COALESCE(u.model, s.model, '?')"
            }
            GroupBy::Role => {
                "COALESCE(s.role, 'agent') || CASE WHEN s.auto = 1 THEN ' (auto)' ELSE '' END"
            }
        };
        // El `auto` de una revisión está en su `ReviewStarted`: se mira solo
        // al agrupar por rol.
        // Solo en las sesiones de Melba, que son cortas.
        let auto = if by == GroupBy::Role {
            "CASE WHEN role = 'melba' THEN (SELECT 1 FROM events e
                WHERE e.session_id = u.session_id AND e.kind = 'ReviewStarted'
                AND json_extract(CAST(e.payload AS TEXT), '$.auto') = 1) END"
        } else {
            "0"
        };
        let q = format!(
            "SELECT {key}, COALESCE(u.provider, s.provider), COALESCE(u.model, s.model), u.ts,
                    u.input, u.output, u.cache_read, u.cache_write
             FROM usage_events u
             LEFT JOIN (SELECT session_id, provider, model, project, role,
                               {auto_sub} AS auto FROM sessions) s
                 ON s.session_id = u.session_id
             WHERE u.ts >= ?1 AND u.ts < ?2",
            auto_sub = auto.replace("u.session_id", "sessions.session_id"),
        );
        let mut st = self.conn.prepare_cached(&q).map_err(db)?;
        let rows = st
            .query_map(params![sql(since), sql(until.unwrap_or(u64::MAX))], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, i64>(3)?,
                    usage_at(r, 4)?,
                ))
            })
            .map_err(db)?;
        let mut out: BTreeMap<String, UsageRow> = BTreeMap::new();
        for row in rows {
            let (key, provider, model, ts, u) = row.map_err(db)?;
            let g = out.entry(key.clone()).or_insert_with(|| UsageRow {
                key,
                ..UsageRow::default()
            });
            g.calls += 1;
            if is_zero(&u) {
                g.no_usage += 1;
            }
            g.usage += u;
            g.spend.add(cost(&book, provider, model, ts, &u));
        }
        Ok(out.into_values().collect())
    }

    /// Los pasos de una sesión, con su costo.
    pub fn session_steps(&self, session: SessionId) -> Result<Vec<StepRow>, PortError> {
        let book = self.price_book()?;
        let mut st = self
            .conn
            .prepare_cached(
                "SELECT u.event_offset, u.ts, u.input, u.output, u.cache_read, u.cache_write,
                        u.latency_ms, u.ttft_ms, COALESCE(u.provider, s.provider),
                        COALESCE(u.model, s.model)
                 FROM usage_events u LEFT JOIN sessions s ON s.session_id = u.session_id
                 WHERE u.session_id = ?1 ORDER BY u.event_offset",
            )
            .map_err(db)?;
        let rows = st
            .query_map([session.to_string()], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    usage_at(r, 2)?,
                    r.get::<_, Option<i64>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                ))
            })
            .map_err(db)?;
        rows.map(|row| {
            let (offset, ts, u, lat, ttft, provider, model) = row.map_err(db)?;
            Ok(StepRow {
                offset: from_sql(offset, "offset")?,
                ts: from_sql(ts, "timestamp")?,
                usage: u,
                latency_ms: lat.and_then(|n| u64::try_from(n).ok()),
                ttft_ms: ttft.and_then(|n| u64::try_from(n).ok()),
                cost: cost(&book, provider, model, ts, &u),
            })
        })
        .collect()
    }

    /// El comienzo (ms Unix) del día local `date` (`AAAA-MM-DD`) o, sin
    /// él, de hoy menos `days_back` días. La hora local la sabe SQLite.
    pub fn local_day_start(&self, date: Option<&str>, days_back: u32) -> Result<u64, PortError> {
        let (q, arg) = match date {
            Some(d) => (
                "SELECT unixepoch(date(?1), 'utc') * 1000",
                d.trim().to_owned(),
            ),
            None => (
                "SELECT unixepoch(date('now', 'localtime', ?1), 'utc') * 1000",
                format!("-{days_back} days"),
            ),
        };
        let ms: Option<i64> = self.conn.query_row(q, [&arg], |r| r.get(0)).map_err(db)?;
        let ms =
            ms.ok_or_else(|| PortError::Invalid(format!("fecha inválida: {arg} (AAAA-MM-DD)")))?;
        from_sql(ms, "fecha")
    }

    /// Rehace la proyección desde los eventos (`merlin usage --rebuild`).
    /// Devuelve cuántas filas quedaron.
    pub fn rebuild(&mut self) -> Result<u64, PortError> {
        let tx = self.conn.transaction().map_err(db)?;
        tx.execute_batch(
            "DELETE FROM usage_events;
             INSERT INTO usage_events
                (session_id, event_offset, ts, input, output, cache_read, cache_write,
                 latency_ms, ttft_ms, provider, model)
             SELECT session_id, event_offset, ts,
                COALESCE(json_extract(CAST(payload AS TEXT), '$.usage.input'), 0),
                COALESCE(json_extract(CAST(payload AS TEXT), '$.usage.output'), 0),
                COALESCE(json_extract(CAST(payload AS TEXT), '$.usage.cache_read'), 0),
                COALESCE(json_extract(CAST(payload AS TEXT), '$.usage.cache_write'), 0),
                json_extract(CAST(payload AS TEXT), '$.latency_ms'),
                json_extract(CAST(payload AS TEXT), '$.ttft_ms'),
                json_extract(CAST(payload AS TEXT), '$.provider'),
                json_extract(CAST(payload AS TEXT), '$.model')
             FROM events WHERE kind = 'ModelResponded';
             UPDATE sessions SET
                provider = json_extract(CAST(e.payload AS TEXT), '$.provider'),
                model = json_extract(CAST(e.payload AS TEXT), '$.model'),
                project = json_extract(CAST(e.payload AS TEXT), '$.project'),
                role = COALESCE(json_extract(CAST(e.payload AS TEXT), '$.role'), 'agent'),
                started_ts = e.ts
             FROM events AS e
             WHERE e.session_id = sessions.session_id AND e.kind = 'SessionStarted';",
        )
        .map_err(db)?;
        let n: i64 = tx
            .query_row("SELECT count(*) FROM usage_events", [], |r| r.get(0))
            .map_err(db)?;
        tx.commit().map_err(db)?;
        from_sql(n, "filas")
    }
}

pub(crate) fn add_price(conn: &Connection, e: &PriceEntry) -> Result<(), PortError> {
    let n = conn
        .execute(
            "INSERT OR IGNORE INTO prices
                (provider, model, valid_from, above_input_tokens,
                 input, output, cache_read, cache_write, source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                e.provider.trim(),
                e.model.trim(),
                sql(e.valid_from),
                sql(e.above_input_tokens),
                sql(e.pricing.input.0),
                sql(e.pricing.output.0),
                sql(e.pricing.cache_read.0),
                sql(e.pricing.cache_write.0),
                e.source
            ],
        )
        .map_err(db)?;
    if n == 0 {
        return Err(PortError::Invalid(
            "ya hay un precio de ese modelo con esa fecha y ese tramo; usa otra fecha (--from)"
                .into(),
        ));
    }
    Ok(())
}

pub(crate) fn unpriced_models(conn: &Connection) -> Result<Vec<(String, String)>, PortError> {
    let mut st = conn
        .prepare_cached(
            "SELECT DISTINCT provider, model FROM (
                SELECT COALESCE(u.provider, s.provider) AS provider,
                       COALESCE(u.model, s.model) AS model
                FROM usage_events u JOIN sessions s ON s.session_id = u.session_id) m
             WHERE provider IS NOT NULL AND model IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM prices p
                               WHERE p.provider = m.provider AND p.model = m.model)
             ORDER BY 1, 2",
        )
        .map_err(db)?;
    let rows = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(db)?;
    rows.collect::<Result<_, _>>().map_err(db)
}

/// Lo gastado desde `since` (ms Unix), en una sesión o en todas, con los
/// tokens que lo explican.
pub(crate) fn spend(
    conn: &Connection,
    book: &PriceBook,
    session: Option<&str>,
    since: u64,
) -> Result<(Spend, Usage), PortError> {
    let mut st = conn
        .prepare_cached(
            "SELECT COALESCE(u.provider, s.provider), COALESCE(u.model, s.model), u.ts,
                    u.input, u.output, u.cache_read, u.cache_write
             FROM usage_events u LEFT JOIN sessions s ON s.session_id = u.session_id
             WHERE u.ts >= ?1 AND (?2 IS NULL OR u.session_id = ?2)",
        )
        .map_err(db)?;
    let rows = st
        .query_map(params![sql(since), session], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, i64>(2)?,
                usage_at(r, 3)?,
            ))
        })
        .map_err(db)?;
    let mut out = (Spend::default(), Usage::default());
    for row in rows {
        let (provider, model, ts, u) = row.map_err(db)?;
        out.0.add(cost(book, provider, model, ts, &u));
        out.1 += u;
    }
    Ok(out)
}

/// El comienzo del día local de hoy, en ms Unix.
pub(crate) fn today_start(conn: &Connection) -> Result<u64, PortError> {
    let ms: i64 = conn
        .query_row(
            "SELECT unixepoch(date('now', 'localtime'), 'utc') * 1000",
            [],
            |r| r.get(0),
        )
        .map_err(db)?;
    from_sql(ms, "fecha")
}

/// El precio de las versiones guardadas, para quien ya tiene una conexión.
pub(crate) fn price_book(conn: &Connection) -> Result<PriceBook, PortError> {
    let mut st = conn
        .prepare_cached(
            "SELECT provider, model, valid_from, above_input_tokens,
                    input, output, cache_read, cache_write, source FROM prices",
        )
        .map_err(db)?;
    let rows = st
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                [
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                ],
                r.get::<_, Option<String>>(8)?,
            ))
        })
        .map_err(db)?;
    let mut entries = Vec::new();
    for row in rows {
        let (provider, model, n, source) = row.map_err(db)?;
        let [from, above, input, output, cache_read, cache_write] =
            n.map(|v| u64::try_from(v).unwrap_or(0));
        entries.push(PriceEntry {
            provider,
            model,
            valid_from: from,
            above_input_tokens: above,
            pricing: Pricing {
                input: MicroUsd(input),
                output: MicroUsd(output),
                cache_read: MicroUsd(cache_read),
                cache_write: MicroUsd(cache_write),
            },
            source,
        });
    }
    Ok(PriceBook::new(entries))
}

fn cost(
    book: &PriceBook,
    provider: Option<String>,
    model: Option<String>,
    ts: i64,
    u: &Usage,
) -> Option<MicroUsd> {
    // Una llamada sin tokens informados no se costea: no es gratis.
    if is_zero(u) {
        return None;
    }
    book.cost(
        provider.as_deref()?,
        model.as_deref()?,
        u64::try_from(ts).unwrap_or(0),
        u,
    )
}

fn is_zero(u: &Usage) -> bool {
    u.input + u.output + u.cache_read + u.cache_write == 0
}

fn usage_at(r: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<Usage> {
    let n = |i: usize| -> rusqlite::Result<u64> {
        Ok(u64::try_from(r.get::<_, i64>(at + i)?).unwrap_or(0))
    };
    Ok(Usage {
        input: n(0)?,
        output: n(1)?,
        cache_read: n(2)?,
        cache_write: n(3)?,
    })
}

fn sql(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}
