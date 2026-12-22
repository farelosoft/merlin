//! `SqliteStore`: un hilo escritor y varios lectores sobre el mismo archivo.

use crate::error::{closed, db, from_sql, to_sql};
use crate::schema::{self, ARTIFACT_CHUNK};
use futures_channel::oneshot;
use merlin_domain::{Project, SessionId, Task, TaskChange, project_name};
use merlin_ports::{
    ArtifactChunk, ArtifactId, ArtifactStore, ConfigStore, EventStore, ModelCatalog, ModelInfo,
    Offset, PortError, ProjectStore, ProviderCatalog, StoredEvent, TaskStore, UnixMillis,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// Trabajos pendientes como máximo por cola. Con la cola llena el store
/// responde `Unavailable` (reintentable) en vez de bloquear al llamador.
const QUEUE: usize = 1024;
/// Hilos lectores: el replay de un frontend no espera a otro.
const READERS: usize = 2;
/// Espera ante un lock de otro proceso antes de devolver `Unavailable`.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

type Reply<T> = oneshot::Sender<Result<T, PortError>>;

enum WriteJob {
    Append {
        session: String,
        ts: i64,
        events: Vec<(String, Vec<u8>)>,
        reply: Reply<Offset>,
    },
    PutArtifact {
        kind: String,
        bytes: Vec<u8>,
        reply: Reply<ArtifactId>,
    },
    AddProject {
        root: String,
        reply: Reply<(Project, bool)>,
    },
    RemoveProject {
        name: String,
        reply: Reply<bool>,
    },
    OpenTask {
        task: Task,
        reply: Reply<Task>,
    },
    ChangeTask {
        id: String,
        change: TaskChange,
        now: u64,
        reply: Reply<bool>,
    },
    SetConfig {
        key: String,
        value: String,
        reply: Reply<()>,
    },
    AddPrice {
        entry: merlin_domain::PriceEntry,
        reply: Reply<()>,
    },
    SaveCatalog {
        provider: String,
        fetched_at: u64,
        models: Vec<ModelInfo>,
        reply: Reply<()>,
    },
}

enum ReadJob {
    Read {
        session: String,
        from: i64,
        limit: i64,
        reply: Reply<Vec<StoredEvent>>,
    },
    LastOffset {
        session: String,
        reply: Reply<Offset>,
    },
    Sessions {
        reply: Reply<Vec<SessionId>>,
    },
    Projects {
        reply: Reply<Vec<Project>>,
    },
    Tasks {
        reply: Reply<Vec<Task>>,
    },
    Config {
        reply: Reply<Vec<(String, String)>>,
    },
    Catalog {
        reply: Reply<Vec<ProviderCatalog>>,
    },
    TurnsSince {
        since: i64,
        reply: Reply<Vec<Vec<u8>>>,
    },
    Spend {
        session: Option<String>,
        since: u64,
        reply: Reply<Monitor>,
    },
    GetArtifact {
        id: i64,
        offset: usize,
        len: usize,
        reply: Reply<Option<ArtifactChunk>>,
    },
}

/// Lo que el daemon necesita para el costo en vivo.
#[derive(Debug, Clone, Default)]
pub struct Monitor {
    pub book: merlin_domain::PriceBook,
    /// Comienzo del día local (ms Unix).
    pub today: u64,
    pub spent: merlin_domain::Spend,
    pub usage: merlin_domain::Usage,
    /// Modelos usados sin ningún precio (`proveedor`, `modelo`).
    pub unpriced: Vec<(String, String)>,
}

/// Event store sobre SQLite en modo WAL. Ver la documentación del crate.
///
/// Al soltarlo, espera a que los hilos terminen los trabajos ya encolados.
#[derive(Debug)]
pub struct SqliteStore {
    writes: Option<SyncSender<WriteJob>>,
    reads: Option<SyncSender<ReadJob>>,
    threads: Vec<JoinHandle<()>>,
}

impl SqliteStore {
    /// Los `TurnFinished` guardados desde `since` (ms Unix), en todas las
    /// sesiones, tal como están en el store. Usa un índice parcial: cuesta
    /// lo que haya en ese rato, no el largo de la historia.
    pub async fn turns_since(&self, since: UnixMillis) -> Result<Vec<Vec<u8>>, PortError> {
        let (reply, rx) = oneshot::channel();
        let since = i64::try_from(since.0).unwrap_or(i64::MAX);
        submit(self.reads.as_ref(), ReadJob::TurnsSince { since, reply })?;
        answer(rx).await
    }

    /// Para el monitor en vivo (ADR-0019 §6): los precios, el comienzo del
    /// día local y lo gastado desde `since` en `session` (o en todas).
    pub async fn spend(
        &self,
        session: Option<SessionId>,
        since: UnixMillis,
    ) -> Result<Monitor, PortError> {
        let (reply, rx) = oneshot::channel();
        submit(
            self.reads.as_ref(),
            ReadJob::Spend {
                session: session.map(|s| s.to_string()),
                since: since.0,
                reply,
            },
        )?;
        answer(rx).await
    }

    /// Agrega una versión de precio (nunca sobrescribe).
    pub async fn add_price(&self, entry: merlin_domain::PriceEntry) -> Result<(), PortError> {
        let (reply, rx) = oneshot::channel();
        submit(self.writes.as_ref(), WriteJob::AddPrice { entry, reply })?;
        answer(rx).await
    }

    /// Abre (o crea) la base en `path` y aplica las migraciones pendientes.
    ///
    /// Falla con `Invalid` si la base tiene un esquema más nuevo que el binario
    /// o si el archivo no admite WAL.
    pub fn open(path: &Path) -> Result<Self, PortError> {
        let mut writer = Connection::open(path).map_err(db)?;
        configure_writer(&writer)?;
        schema::migrate(&mut writer)?;

        let (wtx, wrx) = sync_channel(QUEUE);
        let (rtx, rrx) = sync_channel(QUEUE);
        let mut store = Self {
            writes: Some(wtx),
            reads: Some(rtx),
            threads: Vec::with_capacity(READERS + 1),
        };
        store
            .threads
            .push(spawn("merlin-store-w", move || writer_loop(writer, wrx))?);
        let rrx = Arc::new(Mutex::new(rrx));
        for _ in 0..READERS {
            let conn = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(db)?;
            conn.busy_timeout(BUSY_TIMEOUT).map_err(db)?;
            let rrx = Arc::clone(&rrx);
            store
                .threads
                .push(spawn("merlin-store-r", move || reader_loop(conn, rrx))?);
        }
        Ok(store)
    }
}

impl Drop for SqliteStore {
    fn drop(&mut self) {
        // Cerrar las colas termina los bucles cuando vacían lo pendiente.
        self.writes.take();
        self.reads.take();
        for t in self.threads.drain(..) {
            // Un hilo que terminó con panic ya no tiene nada que confirmar.
            let _ = t.join();
        }
    }
}

impl EventStore for SqliteStore {
    async fn append(
        &self,
        session: SessionId,
        ts: UnixMillis,
        events: &[(&str, &[u8])],
    ) -> Result<Offset, PortError> {
        let ts = to_sql(ts.0, "timestamp")?;
        let events = events
            .iter()
            .map(|(kind, payload)| ((*kind).to_owned(), payload.to_vec()))
            .collect();
        let (reply, rx) = oneshot::channel();
        submit(
            self.writes.as_ref(),
            WriteJob::Append {
                session: session.to_string(),
                ts,
                events,
                reply,
            },
        )?;
        answer(rx).await
    }

    async fn read(
        &self,
        session: SessionId,
        from: Offset,
        limit: usize,
    ) -> Result<Vec<StoredEvent>, PortError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let (reply, rx) = oneshot::channel();
        submit(
            self.reads.as_ref(),
            ReadJob::Read {
                session: session.to_string(),
                from: to_sql(from.0, "offset")?,
                limit: i64::try_from(limit).unwrap_or(i64::MAX),
                reply,
            },
        )?;
        answer(rx).await
    }

    async fn last_offset(&self, session: SessionId) -> Result<Offset, PortError> {
        let (reply, rx) = oneshot::channel();
        submit(
            self.reads.as_ref(),
            ReadJob::LastOffset {
                session: session.to_string(),
                reply,
            },
        )?;
        answer(rx).await
    }

    async fn sessions(&self) -> Result<Vec<SessionId>, PortError> {
        let (reply, rx) = oneshot::channel();
        submit(self.reads.as_ref(), ReadJob::Sessions { reply })?;
        answer(rx).await
    }
}

impl ProjectStore for SqliteStore {
    async fn add_project(&self, root: &str) -> Result<(Project, bool), PortError> {
        let (reply, rx) = oneshot::channel();
        submit(
            self.writes.as_ref(),
            WriteJob::AddProject {
                root: root.to_owned(),
                reply,
            },
        )?;
        answer(rx).await
    }

    async fn remove_project(&self, name: &str) -> Result<bool, PortError> {
        let (reply, rx) = oneshot::channel();
        submit(
            self.writes.as_ref(),
            WriteJob::RemoveProject {
                name: name.to_owned(),
                reply,
            },
        )?;
        answer(rx).await
    }

    async fn projects(&self) -> Result<Vec<Project>, PortError> {
        let (reply, rx) = oneshot::channel();
        submit(self.reads.as_ref(), ReadJob::Projects { reply })?;
        answer(rx).await
    }
}

impl TaskStore for SqliteStore {
    async fn open_task(&self, task: &Task) -> Result<Task, PortError> {
        let (reply, rx) = oneshot::channel();
        let task = task.clone();
        submit(self.writes.as_ref(), WriteJob::OpenTask { task, reply })?;
        answer(rx).await
    }

    async fn change_task(
        &self,
        id: &str,
        change: &TaskChange,
        now_ms: u64,
    ) -> Result<bool, PortError> {
        let (reply, rx) = oneshot::channel();
        submit(
            self.writes.as_ref(),
            WriteJob::ChangeTask {
                id: id.to_owned(),
                change: change.clone(),
                now: now_ms,
                reply,
            },
        )?;
        answer(rx).await
    }

    async fn tasks(&self) -> Result<Vec<Task>, PortError> {
        let (reply, rx) = oneshot::channel();
        submit(self.reads.as_ref(), ReadJob::Tasks { reply })?;
        answer(rx).await
    }
}

impl ConfigStore for SqliteStore {
    async fn set_config(&self, key: &str, value: &str) -> Result<(), PortError> {
        let (reply, rx) = oneshot::channel();
        submit(
            self.writes.as_ref(),
            WriteJob::SetConfig {
                key: key.to_owned(),
                value: value.to_owned(),
                reply,
            },
        )?;
        answer(rx).await
    }

    async fn config(&self) -> Result<Vec<(String, String)>, PortError> {
        let (reply, rx) = oneshot::channel();
        submit(self.reads.as_ref(), ReadJob::Config { reply })?;
        answer(rx).await
    }
}

impl ModelCatalog for SqliteStore {
    async fn save_catalog(
        &self,
        provider: &str,
        fetched_at: u64,
        models: &[ModelInfo],
    ) -> Result<(), PortError> {
        let (reply, rx) = oneshot::channel();
        submit(
            self.writes.as_ref(),
            WriteJob::SaveCatalog {
                provider: provider.to_owned(),
                fetched_at,
                models: models.to_vec(),
                reply,
            },
        )?;
        answer(rx).await
    }

    async fn catalog(&self) -> Result<Vec<ProviderCatalog>, PortError> {
        let (reply, rx) = oneshot::channel();
        submit(self.reads.as_ref(), ReadJob::Catalog { reply })?;
        answer(rx).await
    }
}

fn save_catalog(
    conn: &mut Connection,
    provider: &str,
    fetched_at: u64,
    models: &[ModelInfo],
) -> Result<(), PortError> {
    let ts =
        i64::try_from(fetched_at).map_err(|_| PortError::Invalid("fecha fuera de rango".into()))?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db)?;
    tx.execute("DELETE FROM models WHERE provider = ?1", [provider])
        .map_err(db)?;
    {
        let mut st = tx
            .prepare_cached(
                "INSERT OR REPLACE INTO models (provider, id, owner, ctx_window, fetched_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .map_err(db)?;
        for m in models {
            st.execute(params![provider, m.id, m.owner, m.ctx_window, ts])
                .map_err(db)?;
        }
    }
    tx.commit().map_err(db)
}

fn read_catalog(conn: &Connection) -> Result<Vec<ProviderCatalog>, PortError> {
    let mut st = conn
        .prepare_cached(
            "SELECT provider, id, owner, ctx_window, fetched_at FROM models
             ORDER BY provider, id",
        )
        .map_err(db)?;
    let rows = st
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                ModelInfo {
                    id: r.get(1)?,
                    owner: r.get(2)?,
                    ctx_window: r.get(3)?,
                },
                r.get::<_, i64>(4)?,
            ))
        })
        .map_err(db)?;
    let mut out: Vec<ProviderCatalog> = Vec::new();
    for row in rows {
        let (provider, info, ts) = row.map_err(db)?;
        let ts = u64::try_from(ts).unwrap_or(0);
        match out.last_mut() {
            Some(c) if c.provider == provider => {
                c.fetched_at = c.fetched_at.min(ts);
                c.models.push(info);
            }
            _ => out.push(ProviderCatalog {
                provider,
                fetched_at: ts,
                models: vec![info],
            }),
        }
    }
    Ok(out)
}

/// Busca el repo por su raíz y, si no está, lo agrega con un nombre libre;
/// todo en una transacción, así dos registros a la vez no chocan.
fn add_project(conn: &mut Connection, root: &str) -> Result<(Project, bool), PortError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db)?;
    let found: Option<String> = tx
        .prepare_cached("SELECT name FROM projects WHERE root = ?1")
        .and_then(|mut st| st.query_row([root], |r| r.get(0)).optional())
        .map_err(db)?;
    if let Some(name) = found {
        let p = Project {
            name,
            root: root.to_owned(),
        };
        return Ok((p, false));
    }
    let names: Vec<String> = tx
        .prepare_cached("SELECT name FROM projects")
        .and_then(|mut st| st.query_map([], |r| r.get(0))?.collect())
        .map_err(db)?;
    let name = project_name(root, |n| names.iter().any(|t| t == n));
    tx.prepare_cached("INSERT INTO projects (root, name) VALUES (?1, ?2)")
        .and_then(|mut st| st.execute(params![root, name]))
        .map_err(db)?;
    tx.commit().map_err(db)?;
    Ok((
        Project {
            name,
            root: root.to_owned(),
        },
        true,
    ))
}

fn projects(conn: &Connection) -> Result<Vec<Project>, PortError> {
    conn.prepare_cached("SELECT name, root FROM projects ORDER BY name")
        .and_then(|mut st| {
            st.query_map([], |r| {
                Ok(Project {
                    name: r.get(0)?,
                    root: r.get(1)?,
                })
            })?
            .collect()
        })
        .map_err(db)
}

/// Prefijo de los handles: `art-<rowid>`.
const ARTIFACT_PREFIX: &str = "art-";

impl ArtifactStore for SqliteStore {
    async fn put(&self, kind: &str, bytes: Vec<u8>) -> Result<ArtifactId, PortError> {
        let (reply, rx) = oneshot::channel();
        submit(
            self.writes.as_ref(),
            WriteJob::PutArtifact {
                kind: kind.to_owned(),
                bytes,
                reply,
            },
        )?;
        answer(rx).await
    }

    async fn get(
        &self,
        id: &ArtifactId,
        offset: u64,
        len: usize,
    ) -> Result<ArtifactChunk, PortError> {
        let not_found = || PortError::NotFound(format!("artifact {}", id.0));
        let rowid: i64 =
            id.0.strip_prefix(ARTIFACT_PREFIX)
                .and_then(|n| n.parse().ok())
                .ok_or_else(not_found)?;
        // Más allá de lo que cabe en un blob de SQLite (< 2 GiB) no hay datos.
        let offset = usize::try_from(offset).unwrap_or(usize::MAX);
        let (reply, rx) = oneshot::channel();
        submit(
            self.reads.as_ref(),
            ReadJob::GetArtifact {
                id: rowid,
                offset,
                len,
                reply,
            },
        )?;
        answer(rx).await?.ok_or_else(not_found)
    }
}

fn configure_writer(conn: &Connection) -> Result<(), PortError> {
    let mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
        .map_err(db)?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(PortError::Invalid(format!(
            "la base no admite WAL (journal_mode = {mode})"
        )));
    }
    // FULL: un evento confirmado sobrevive a un corte de luz, no solo a un
    // crash del proceso. El costo es un fsync por append.
    conn.execute_batch("PRAGMA synchronous = FULL;")
        .map_err(db)?;
    conn.busy_timeout(BUSY_TIMEOUT).map_err(db)
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Result<JoinHandle<()>, PortError> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(f)
        .map_err(|e| PortError::Other(format!("no se pudo lanzar el hilo {name}: {e}")))
}

fn submit<J>(queue: Option<&SyncSender<J>>, job: J) -> Result<(), PortError> {
    queue
        .ok_or_else(closed)?
        .try_send(job)
        .map_err(|e| match e {
            TrySendError::Full(_) => PortError::Unavailable("la cola del store está llena".into()),
            TrySendError::Disconnected(_) => closed(),
        })
}

async fn answer<T>(rx: oneshot::Receiver<Result<T, PortError>>) -> Result<T, PortError> {
    rx.await.map_err(|_| closed())?
}

fn writer_loop(mut conn: Connection, jobs: Receiver<WriteJob>) {
    while let Ok(job) = jobs.recv() {
        match job {
            WriteJob::Append {
                session,
                ts,
                events,
                reply,
            } => {
                // Si el llamador ya no espera, el resultado se descarta.
                let _ = reply.send(append(&mut conn, &session, ts, &events));
            }
            WriteJob::PutArtifact { kind, bytes, reply } => {
                let _ = reply.send(put_artifact(&mut conn, &kind, &bytes));
            }
            WriteJob::AddProject { root, reply } => {
                let _ = reply.send(add_project(&mut conn, &root));
            }
            WriteJob::OpenTask { task, reply } => {
                let _ = reply.send(crate::tasks::open(&conn, &task));
            }
            WriteJob::ChangeTask {
                id,
                change,
                now,
                reply,
            } => {
                let _ = reply.send(crate::tasks::change(&conn, &id, &change, now));
            }
            WriteJob::AddPrice { entry, reply } => {
                let _ = reply.send(crate::usage::add_price(&conn, &entry));
            }
            WriteJob::SaveCatalog {
                provider,
                fetched_at,
                models,
                reply,
            } => {
                let _ = reply.send(save_catalog(&mut conn, &provider, fetched_at, &models));
            }
            WriteJob::SetConfig { key, value, reply } => {
                let _ = reply.send(
                    conn.prepare_cached(
                        "INSERT INTO config (key, value) VALUES (?1, ?2)
                         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    )
                    .and_then(|mut st| st.execute(params![key, value]))
                    .map(|_| ())
                    .map_err(db),
                );
            }
            WriteJob::RemoveProject { name, reply } => {
                let _ = reply.send(
                    conn.prepare_cached("DELETE FROM projects WHERE name = ?1")
                        .and_then(|mut st| st.execute([&name]))
                        .map(|n| n > 0)
                        .map_err(db),
                );
            }
        }
    }
}

fn reader_loop(conn: Connection, jobs: Arc<Mutex<Receiver<ReadJob>>>) {
    loop {
        let job = match jobs.lock() {
            Ok(rx) => rx.recv(),
            Err(_) => return,
        };
        let Ok(job) = job else { return };
        match job {
            ReadJob::Read {
                session,
                from,
                limit,
                reply,
            } => {
                let _ = reply.send(read(&conn, &session, from, limit));
            }
            ReadJob::LastOffset { session, reply } => {
                let _ = reply.send(last_offset(&conn, &session).and_then(to_offset));
            }
            ReadJob::Sessions { reply } => {
                let _ = reply.send(sessions(&conn));
            }
            ReadJob::Tasks { reply } => {
                let _ = reply.send(crate::tasks::all(&conn));
            }
            ReadJob::Projects { reply } => {
                let _ = reply.send(projects(&conn));
            }
            ReadJob::Spend {
                session,
                since,
                reply,
            } => {
                let _ = reply.send((|| {
                    let book = crate::usage::price_book(&conn)?;
                    let (spent, usage) =
                        crate::usage::spend(&conn, &book, session.as_deref(), since)?;
                    Ok(Monitor {
                        today: crate::usage::today_start(&conn)?,
                        unpriced: crate::usage::unpriced_models(&conn)?,
                        book,
                        spent,
                        usage,
                    })
                })());
            }
            ReadJob::TurnsSince { since, reply } => {
                let _ = reply.send(
                    conn.prepare_cached(
                        "SELECT payload FROM events WHERE kind = 'TurnFinished' AND ts >= ?1",
                    )
                    .and_then(|mut st| st.query_map([since], |r| r.get(0))?.collect())
                    .map_err(db),
                );
            }
            ReadJob::Catalog { reply } => {
                let _ = reply.send(read_catalog(&conn));
            }
            ReadJob::Config { reply } => {
                let _ = reply.send(
                    conn.prepare_cached("SELECT key, value FROM config ORDER BY key")
                        .and_then(|mut st| {
                            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
                        })
                        .map_err(db),
                );
            }
            ReadJob::GetArtifact {
                id,
                offset,
                len,
                reply,
            } => {
                let _ = reply.send(get_artifact(&conn, id, offset, len));
            }
        }
    }
}

fn to_offset(n: i64) -> Result<Offset, PortError> {
    from_sql(n, "offset").map(Offset)
}

fn last_offset(conn: &Connection, session: &str) -> Result<i64, PortError> {
    conn.prepare_cached("SELECT last_offset FROM sessions WHERE session_id = ?1")
        .and_then(|mut st| st.query_row([session], |r| r.get(0)).optional())
        .map(|last| last.unwrap_or(0))
        .map_err(db)
}

/// Todo el lote o nada: si algo falla, la transacción se descarta y el
/// siguiente append reutiliza los mismos offsets, sin huecos.
fn append(
    conn: &mut Connection,
    session: &str,
    ts: i64,
    events: &[(String, Vec<u8>)],
) -> Result<Offset, PortError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db)?;
    let last = last_offset(&tx, session)?;
    if events.is_empty() {
        return to_offset(last);
    }
    let mut offset = last;
    let mut started = None;
    {
        let mut insert = tx
            .prepare_cached(
                "INSERT INTO events (session_id, event_offset, ts, kind, payload)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .map_err(db)?;
        for (kind, payload) in events {
            offset = offset
                .checked_add(1)
                .ok_or_else(|| PortError::Invalid("offset fuera de rango".into()))?;
            insert
                .execute(params![session, offset, ts, kind, payload])
                .map_err(db)?;
            match kind.as_str() {
                "ModelResponded" => project_usage(&tx, session, offset, ts, payload)?,
                "SessionStarted" => started = Some(payload),
                _ => {}
            }
        }
    }
    tx.prepare_cached(
        "INSERT INTO sessions (session_id, last_offset, seq)
         VALUES (?1, ?2, (SELECT COALESCE(MAX(seq), 0) + 1 FROM sessions))
         ON CONFLICT (session_id) DO UPDATE
         SET last_offset = excluded.last_offset, seq = excluded.seq",
    )
    .and_then(|mut st| st.execute(params![session, offset]))
    .map_err(db)?;
    if let Some(payload) = started {
        project_session(&tx, session, ts, payload)?;
    }
    tx.commit().map_err(db)?;
    to_offset(offset)
}

/// Lo que la fila de uso toma de un `ModelResponded`. Se lee en Rust en
/// una pasada (el resto del payload se salta sin copiarlo): `json_extract`
/// parseaba el JSON una vez por campo y costaba un 20 % del append.
#[derive(Default, serde::Deserialize)]
struct UsageFields {
    #[serde(default)]
    usage: Usage,
    latency_ms: Option<i64>,
    ttft_ms: Option<i64>,
    provider: Option<String>,
    model: Option<String>,
}

#[derive(Default, serde::Deserialize)]
struct Usage {
    #[serde(default)]
    input: i64,
    #[serde(default)]
    output: i64,
    #[serde(default)]
    cache_read: i64,
    #[serde(default)]
    cache_write: i64,
}

/// La fila de uso de un `ModelResponded` (ADR-0019), en la misma
/// transacción que el evento. Un payload ilegible o sin `usage` da ceros:
/// el evento ya se guardó y la fila queda marcada `no_usage`.
fn project_usage(
    tx: &Connection,
    session: &str,
    offset: i64,
    ts: i64,
    payload: &[u8],
) -> Result<(), PortError> {
    let f: UsageFields = serde_json::from_slice(payload).unwrap_or_default();
    tx.prepare_cached(
        "INSERT OR IGNORE INTO usage_events
            (session_id, event_offset, ts, input, output, cache_read, cache_write, latency_ms,
             ttft_ms, provider, model)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )
    .and_then(|mut st| {
        st.execute(params![
            session,
            offset,
            ts,
            f.usage.input,
            f.usage.output,
            f.usage.cache_read,
            f.usage.cache_write,
            f.latency_ms,
            f.ttft_ms,
            f.provider,
            f.model
        ])
    })
    .map_err(db)?;
    Ok(())
}

/// Proveedor, modelo, proyecto y rol de la sesión, de su `SessionStarted`.
fn project_session(
    tx: &Connection,
    session: &str,
    ts: i64,
    payload: &[u8],
) -> Result<(), PortError> {
    tx.prepare_cached(
        "UPDATE sessions SET
            provider = json_extract(j, '$.provider'),
            model = json_extract(j, '$.model'),
            project = json_extract(j, '$.project'),
            role = COALESCE(json_extract(j, '$.role'), 'agent'),
            started_ts = ?2
         FROM (SELECT CAST(?3 AS TEXT) AS j)
         WHERE session_id = ?1",
    )
    .and_then(|mut st| st.execute(params![session, ts, payload]))
    .map_err(db)?;
    Ok(())
}

fn read(
    conn: &Connection,
    session: &str,
    from: i64,
    limit: i64,
) -> Result<Vec<StoredEvent>, PortError> {
    let mut st = conn
        .prepare_cached(
            "SELECT event_offset, ts, kind, payload FROM events
             WHERE session_id = ?1 AND event_offset >= ?2
             ORDER BY event_offset LIMIT ?3",
        )
        .map_err(db)?;
    let rows = st
        .query_map(params![session, from, limit], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Vec<u8>>(3)?,
            ))
        })
        .map_err(db)?;
    rows.map(|row| {
        let (offset, ts, kind, payload) = row.map_err(db)?;
        Ok(StoredEvent {
            offset: to_offset(offset)?,
            ts: UnixMillis(from_sql(ts, "timestamp")?),
            kind,
            payload,
        })
    })
    .collect()
}

fn sessions(conn: &Connection) -> Result<Vec<SessionId>, PortError> {
    let mut st = conn
        .prepare_cached("SELECT session_id FROM sessions ORDER BY seq DESC")
        .map_err(db)?;
    let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(db)?;
    rows.map(|row| {
        let id = row.map_err(db)?;
        id.parse()
            .map_err(|_| PortError::Other(format!("id de sesión inválido en la base: {id}")))
    })
    .collect()
}

fn put_artifact(conn: &mut Connection, kind: &str, bytes: &[u8]) -> Result<ArtifactId, PortError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db)?;
    let total = to_sql(bytes.len() as u64, "tamaño")?;
    tx.prepare_cached("INSERT INTO artifacts (kind, total_bytes) VALUES (?1, ?2)")
        .and_then(|mut st| st.execute(params![kind, total]))
        .map_err(db)?;
    let id = tx.last_insert_rowid();
    {
        let mut insert = tx
            .prepare_cached(
                "INSERT INTO artifact_chunks (artifact_id, seq, bytes) VALUES (?1, ?2, ?3)",
            )
            .map_err(db)?;
        for (seq, chunk) in bytes.chunks(ARTIFACT_CHUNK).enumerate() {
            insert
                .execute(params![id, to_sql(seq as u64, "trozo")?, chunk])
                .map_err(db)?;
        }
    }
    tx.commit().map_err(db)?;
    Ok(ArtifactId(format!("{ARTIFACT_PREFIX}{id}")))
}

/// `None` si el artifact no existe. Lee solo los trozos que cubren el tramo.
fn get_artifact(
    conn: &Connection,
    id: i64,
    offset: usize,
    len: usize,
) -> Result<Option<ArtifactChunk>, PortError> {
    let total = conn
        .prepare_cached("SELECT total_bytes FROM artifacts WHERE id = ?1")
        .and_then(|mut st| st.query_row([id], |r| r.get::<_, i64>(0)).optional())
        .map_err(db)?;
    let Some(total) = total else { return Ok(None) };
    let total_bytes = from_sql(total, "tamaño")?;
    let end = usize::try_from(total_bytes)
        .unwrap_or(usize::MAX)
        .min(offset.saturating_add(len));
    let mut bytes = Vec::with_capacity(end.saturating_sub(offset));
    if offset < end {
        let first = offset / ARTIFACT_CHUNK;
        let last = (end - 1) / ARTIFACT_CHUNK;
        let mut st = conn
            .prepare_cached(
                "SELECT seq, bytes FROM artifact_chunks
                 WHERE artifact_id = ?1 AND seq BETWEEN ?2 AND ?3 ORDER BY seq",
            )
            .map_err(db)?;
        let mut rows = st
            .query(params![
                id,
                to_sql(first as u64, "trozo")?,
                to_sql(last as u64, "trozo")?
            ])
            .map_err(db)?;
        while let Some(row) = rows.next().map_err(db)? {
            let seq = usize::try_from(row.get::<_, i64>(0).map_err(db)?).unwrap_or(0);
            let chunk: &[u8] = row
                .get_ref(1)
                .and_then(|v| v.as_blob().map_err(Into::into))
                .map_err(db)?;
            let base = seq * ARTIFACT_CHUNK;
            let from = offset.saturating_sub(base).min(chunk.len());
            let to = (end - base).min(chunk.len());
            bytes.extend_from_slice(chunk.get(from..to).unwrap_or_default());
        }
        if bytes.len() != end - offset {
            return Err(PortError::Other(format!(
                "artifact {id} incompleto en la base"
            )));
        }
    }
    Ok(Some(ArtifactChunk { bytes, total_bytes }))
}
