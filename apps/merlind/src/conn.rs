//! Una conexión: saludo (`Hello` → `Welcome` o `Incompatible`), un bucle que
//! lee comandos, una tarea que escribe y una tarea por suscripción.
//!
//! ```text
//! socket ─► lector ─► comandos ─┐
//!                               ├─► cola acotada ─► escritor ─► socket
//! broadcast ─► suscripción(es) ─┘
//! ```
//!
//! Si el cliente no lee, se llena su cola y se detienen solo sus
//! suscripciones; el `broadcast` las marca atrasadas y reciben `Lagged`.

use crate::backend::Backend;
use crate::hub::Live;
use crate::{State, log, project, session};
use merlin_domain::{SessionId, settings};
use merlin_ports::{ConfigStore, EventStore, Offset, PortError, ProjectStore, UnixMillis};
use merlin_protocol::wire::{
    ClientMsg, Codec, ConfigEntry, EventFrame, MAX_FRAME, Overview, ServerMsg, SessionInfo,
    frame_len,
};
use merlin_protocol::{Event, PROTOCOL_VERSION};
use merlin_store::SqliteStore;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{broadcast, mpsc};
use tokio::task::AbortHandle;

/// Plazo para que un cliente salude; uno que conecta y calla no ocupa nada
/// para siempre.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Tope del primer frame: un `Hello` cabe de sobra. Antes del saludo nadie
/// reserva los 64 MiB de [`MAX_FRAME`].
const HELLO_MAX: usize = 4 << 10;
/// Capacidad que conserva un buffer entre frames; uno grande se devuelve
/// para no inflar el RSS en idle.
const KEEP_BUF: usize = 64 << 10;
/// Eventos por lectura del store durante el replay.
const REPLAY_PAGE: usize = 256;

const SERVER: &str = concat!("merlind ", env!("CARGO_PKG_VERSION"));

type Out = mpsc::Sender<Live>;

pub async fn connection<B: Backend>(stream: UnixStream, state: Arc<State<B>>) {
    if let Err(e) = handle(stream, state).await {
        log(&format!("conexión: {e}"));
    }
}

async fn handle<B: Backend>(stream: UnixStream, state: Arc<State<B>>) -> std::io::Result<()> {
    let (mut rd, mut wr) = stream.into_split();
    let mut buf = Vec::new();

    let first = tokio::time::timeout(HELLO_TIMEOUT, read_body(&mut rd, &mut buf, HELLO_MAX)).await;
    let Ok(Some(())) = first.unwrap_or(Ok(None)) else {
        return Ok(());
    };
    let codec = Codec::sniff(&buf);
    let mut scratch = Vec::new();
    match codec.decode::<ClientMsg>(&buf) {
        Ok(ClientMsg::Hello { protocol, .. }) if protocol == PROTOCOL_VERSION => {
            let welcome = ServerMsg::Welcome {
                protocol: PROTOCOL_VERSION,
                server: SERVER.into(),
            };
            write_now(&mut wr, codec, &welcome, &mut scratch).await?;
        }
        Ok(ClientMsg::Hello { .. }) => {
            let msg = ServerMsg::Incompatible {
                protocol: PROTOCOL_VERSION,
            };
            return write_now(&mut wr, codec, &msg, &mut scratch).await;
        }
        _ => {
            let msg = error("el primer mensaje debe ser Hello");
            return write_now(&mut wr, codec, &msg, &mut scratch).await;
        }
    }

    let (out, rx) = mpsc::channel(state.limits.out_queue.max(1));
    let writer = tokio::spawn(writer(wr, codec, rx));
    let mut subs: HashMap<SessionId, AbortHandle> = HashMap::new();
    let mut watch: Option<AbortHandle> = None;

    let res = loop {
        match read_body(&mut rd, &mut buf, MAX_FRAME).await {
            Ok(Some(())) => {}
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        }
        let msg = codec.decode::<ClientMsg>(&buf);
        if buf.capacity() > KEEP_BUF {
            buf = Vec::new();
        }
        let reply = match msg {
            Ok(ClientMsg::WatchSessions) => {
                if let Some(old) = watch.replace(
                    tokio::spawn(watch_sessions(Arc::clone(&state), out.clone())).abort_handle(),
                ) {
                    old.abort();
                }
                None
            }
            Ok(msg) => command(msg, &state, &out, &mut subs).await,
            Err(e) => Some(error(&e.to_string())),
        };
        if let Some(reply) = reply
            && out.send(Arc::new(reply)).await.is_err()
        {
            break Ok(()); // el escritor terminó: el socket se cerró
        }
    };

    if let Some(w) = watch.take() {
        w.abort();
    }
    for (session, sub) in subs.drain() {
        sub.abort();
        state.hub.release(session, state.sessions.is_live(session));
    }
    drop(out);
    let _ = writer.await;
    res
}

/// Atiende un comando; `None` si no lleva respuesta directa (sus efectos
/// llegan como eventos).
async fn command<B: Backend>(
    msg: ClientMsg,
    state: &Arc<State<B>>,
    out: &Out,
    subs: &mut HashMap<SessionId, AbortHandle>,
) -> Option<ServerMsg> {
    match msg {
        ClientMsg::ListSessions => Some(sessions(state).await),
        ClientMsg::NewSession {
            workspace,
            model,
            project,
            task,
            issue,
            refine,
        } => Some(
            match session::create(state, workspace, model, project, task, issue, refine).await {
                Ok(session) => ServerMsg::SessionCreated { session },
                Err(e) => error(&e),
            },
        ),
        ClientMsg::StartReview {
            workspace,
            parent,
            base,
            focus,
        } => Some(
            crate::review::start(state, &workspace, parent, base, focus)
                .await
                .unwrap_or_else(|e| error(&e)),
        ),
        ClientMsg::PassFindings { review } => crate::review::pass_findings(state, review)
            .await
            .err()
            .map(|e| error(&e)),
        ClientMsg::PassCiFailure { session, check_id } => {
            crate::ci::pass_failure(state, session, check_id)
                .await
                .err()
                .map(|e| error(&e))
        }
        ClientMsg::SendMessage { session, text } => {
            state.sessions.send(session, text).err().map(|e| error(&e))
        }
        ClientMsg::Approve { session, call } => state
            .sessions
            .resolve(session, call, true, None)
            .err()
            .map(|e| error(&e)),
        ClientMsg::Deny {
            session,
            call,
            note,
        } => state
            .sessions
            .resolve(session, call, false, note)
            .err()
            .map(|e| error(&e)),
        ClientMsg::SkipCriteria {
            session,
            call,
            reason,
        } => state
            .sessions
            .skip_criteria(session, call, &reason)
            .err()
            .map(|e| error(&e)),
        ClientMsg::Cancel { session } => state.sessions.cancel(session).err().map(|e| error(&e)),
        ClientMsg::OpenTask { task } => Some(match crate::task::open(state, &task).await {
            Ok(session) => ServerMsg::SessionCreated { session },
            Err(e) => error(&e),
        }),
        ClientMsg::SetTaskState { task, state: to } => crate::task::set_state(state, &task, to)
            .await
            .err()
            .map(|e| error(&e)),
        ClientMsg::ClearContext { session, all } => {
            let paused = state.sessions.status(session).is_some_and(|s| s.paused);
            if paused && all {
                Some(error(
                    "hay un turno en pausa: /clear limpia y sigue; para olvidar también el issue, termínalo antes",
                ))
            } else if paused {
                // Armar el resumen mira git: sin frenar los demás comandos.
                let (state, out) = (Arc::clone(state), out.clone());
                tokio::spawn(async move {
                    if let Err(e) = crate::brief::clear_paused(&state, session).await {
                        let _ = out.send(Arc::new(error(&e))).await;
                    }
                });
                None
            } else {
                match state.sessions.clear(session, all) {
                    Err(e) => Some(error(&e)),
                    // Como el cambio de modelo: llega como evento o `Error`.
                    Ok(done) => {
                        let out = out.clone();
                        tokio::spawn(async move {
                            if let Ok(Err(e)) = done.await {
                                let _ = out.send(Arc::new(error(&e))).await;
                            }
                        });
                        None
                    }
                }
            }
        }
        ClientMsg::SetSessionModel { session, model } => {
            match state.sessions.set_model(session, model) {
                Err(e) => Some(error(&e)),
                // El cambio llega como `ModelSwitched`; un rechazo, como
                // `Error`, sin frenar los demás comandos de la conexión.
                Ok(done) => {
                    let out = out.clone();
                    tokio::spawn(async move {
                        if let Ok(Err(e)) = done.await {
                            let _ = out.send(Arc::new(error(&e))).await;
                        }
                    });
                    None
                }
            }
        }
        ClientMsg::ResolvePause { session, extend } => state
            .sessions
            .resolve_pause(session, session::PauseReply::Extend(extend))
            .err()
            .map(|e| error(&e)),
        ClientMsg::Subscribe { session, from } => {
            // Primero el canal y después el store: lo que se guarde mientras
            // tanto llega por los dos lados y se descarta por offset.
            let live = state.hub.subscribe(session);
            let task = tokio::spawn(forward(
                Arc::clone(&state.store),
                session,
                from,
                live,
                out.clone(),
            ));
            if let Some(old) = subs.insert(session, task.abort_handle()) {
                old.abort();
            }
            // Lo que no se guarda (como los deltas) no llega en el replay:
            // si un turno espera lugar, se dice ahora.
            state.sessions.queued(session).map(|w| ServerMsg::Queued {
                session,
                waiting: Some(w),
            })
        }
        ClientMsg::Unsubscribe { session } => {
            if let Some(sub) = subs.remove(&session) {
                sub.abort();
            }
            state.hub.release(session, state.sessions.is_live(session));
            None
        }
        ClientMsg::AddProject { path } => Some(match project::add(state, &path).await {
            Ok((project, new)) => ServerMsg::ProjectAdded { project, new },
            Err(e) => error(&e),
        }),
        ClientMsg::RemoveProject { name } => Some(match state.store.remove_project(&name).await {
            Ok(true) => ServerMsg::ProjectRemoved { name },
            Ok(false) => error(&format!("no hay un proyecto llamado {name}")),
            Err(e) => error(&format!("quitando {name}: {e}")),
        }),
        ClientMsg::ListProjects => Some(match state.store.projects().await {
            Ok(projects) => ServerMsg::Projects { projects },
            Err(e) => error(&format!("leyendo proyectos: {e}")),
        }),
        ClientMsg::SetConfig { key, value } => Some(set_config(state, &key, &value).await),
        ClientMsg::GetConfig => Some(get_config(state).await),
        ClientMsg::ListModels { refresh } => Some(list_models(state, refresh).await),
        ClientMsg::Hello { .. } => Some(error("Hello repetido")),
        _ => Some(error("comando aún no disponible en este daemon")),
    }
}

/// El catálogo por proveedor y el modelo por defecto, siempre como
/// `proveedor/modelo`.
async fn list_models<B: Backend>(state: &Arc<State<B>>, refresh: bool) -> ServerMsg {
    use merlin_protocol::wire::{ModelEntry, ProviderModels};
    let listing = state.backend.catalog(&state.store, refresh).await;
    let default = crate::session::default_model(state).await;
    let provider = merlin_models::provider_of(&default);
    let default = format!("{provider}/{}", merlin_models::bare(&default));
    ServerMsg::Models {
        providers: listing
            .into_iter()
            .map(|p| ProviderModels {
                provider: p.provider,
                models: p
                    .models
                    .into_iter()
                    .map(|m| ModelEntry {
                        id: m.id,
                        owner: m.owner,
                        ctx_window: m.ctx_window,
                    })
                    .collect(),
                fetched_at: p.fetched_at,
                problem: p.problem,
            })
            .collect(),
        default,
    }
}

/// Una suscripción: replay desde el store y luego en vivo, sin huecos ni
/// duplicados. Termina con `Lagged` si el cliente se atrasa.
async fn forward(
    store: Arc<SqliteStore>,
    session: SessionId,
    from: Offset,
    mut live: broadcast::Receiver<Live>,
    out: Out,
) {
    // Lo gastado hasta ahora (no se guarda: sale del consumo y los precios).
    // Va antes del replay: es un total, y así quien abre la sesión lo tiene
    // desde el primer cuadro.
    if let Ok(m) = store
        .spend(Some(session), merlin_ports::UnixMillis(0))
        .await
        && m.usage != merlin_domain::Usage::default()
    {
        let cache = (m.usage.cache_hit_ratio() * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8;
        let msg = ServerMsg::Spend {
            session,
            cost_micro_usd: m.spent.cost.0,
            unpriced: m.spent.unpriced,
            cache_pct: cache,
        };
        if out.send(Arc::new(msg)).await.is_err() {
            return;
        }
    }
    // Siguiente offset que le falta al cliente.
    let mut next = from.0.max(1);
    if replay(&store, session, &mut next, &out).await.is_err() {
        return;
    }

    // Lo que se acumuló en el canal durante el replay: los eventos hasta el
    // último ya reproducido son duplicados, y los deltas anteriores a él son
    // de pasos que el cliente ya tiene completos.
    let mut backlog = Vec::with_capacity(live.len());
    loop {
        match live.try_recv() {
            Ok(m) => backlog.push(m),
            Err(broadcast::error::TryRecvError::Lagged(_)) => {
                let _ = lagged(session, next, &out).await;
                return;
            }
            Err(_) => break,
        }
    }
    let stale = backlog
        .iter()
        .rposition(|m| matches!(&**m, ServerMsg::Event(f) if f.offset.0 < next))
        .map_or(0, |i| i + 1);
    for m in backlog.drain(..).skip(stale) {
        if deliver(&store, session, m, &mut next, &out).await.is_err() {
            return;
        }
    }
    drop(backlog);

    loop {
        let m = match live.recv().await {
            Ok(m) => m,
            Err(broadcast::error::RecvError::Lagged(_)) => {
                let _ = lagged(session, next, &out).await;
                return;
            }
            Err(broadcast::error::RecvError::Closed) => return,
        };
        if deliver(&store, session, m, &mut next, &out).await.is_err() {
            return;
        }
    }
}

/// Manda los eventos del store desde `next` hasta el final.
async fn replay(
    store: &SqliteStore,
    session: SessionId,
    next: &mut u64,
    out: &Out,
) -> Result<(), ()> {
    loop {
        let page = match store.read(session, Offset(*next), REPLAY_PAGE).await {
            Ok(p) => p,
            Err(e) => {
                let _ = out.send(Arc::new(error(&format!("replay: {e}")))).await;
                return Err(());
            }
        };
        let n = page.len();
        for e in page {
            *next = e.offset.0 + 1;
            let frame = EventFrame {
                session,
                offset: e.offset,
                ts: e.ts,
                kind: e.kind,
                payload: e.payload,
            };
            out.send(Arc::new(ServerMsg::Event(frame)))
                .await
                .map_err(drop)?;
        }
        if n < REPLAY_PAGE {
            return Ok(());
        }
    }
}

/// Entrega un mensaje en vivo respetando el orden por offset.
async fn deliver(
    store: &SqliteStore,
    session: SessionId,
    m: Live,
    next: &mut u64,
    out: &Out,
) -> Result<(), ()> {
    if let ServerMsg::Event(f) = &*m {
        if f.offset.0 < *next {
            return Ok(()); // ya llegó en el replay
        }
        if f.offset.0 > *next {
            // No debería pasar (el agente publica en orden tras guardar),
            // pero si pasa el store tiene lo que falta.
            replay(store, session, next, out).await?;
            return Ok(());
        }
        *next += 1;
    }
    out.send(m).await.map_err(drop)
}

async fn lagged(session: SessionId, next: u64, out: &Out) -> Result<(), ()> {
    let last = Offset(next.saturating_sub(1));
    out.send(Arc::new(ServerMsg::Lagged { session, last }))
        .await
        .map_err(drop)
}

/// Escribe lo que llega a la cola; junta en una sola escritura lo que ya
/// esté esperando.
async fn writer(mut wr: OwnedWriteHalf, codec: Codec, mut rx: mpsc::Receiver<Live>) {
    let mut buf = Vec::new();
    while let Some(first) = rx.recv().await {
        buf.clear();
        let mut ok = encode(codec, &first, &mut buf);
        while ok && buf.len() < KEEP_BUF {
            match rx.try_recv() {
                Ok(m) => ok = encode(codec, &m, &mut buf),
                Err(_) => break,
            }
        }
        if wr.write_all(&buf).await.is_err() {
            return;
        }
        if buf.capacity() > KEEP_BUF {
            buf = Vec::new();
        }
    }
}

fn encode(codec: Codec, msg: &ServerMsg, buf: &mut Vec<u8>) -> bool {
    match codec.encode(msg, buf) {
        Ok(()) => true,
        Err(e) => {
            log(&format!("codificando: {e}"));
            false
        }
    }
}

/// Espera entre un cambio y la lista que lo cuenta: una ráfaga de cambios
/// (un turno que empieza y pide permiso enseguida) sale en una sola lista.
const WATCH_DEBOUNCE: Duration = Duration::from_millis(50);

/// `WatchSessions`: la lista ahora y cada vez que algo cambia. Sin cambios
/// no hace nada (duerme en el canal).
async fn watch_sessions<B: Backend>(state: Arc<State<B>>, out: Out) {
    let mut changes = state.changes.subscribe();
    loop {
        changes.mark_unchanged();
        let msg = sessions(&state).await;
        if out.send(Arc::new(msg)).await.is_err() || changes.changed().await.is_err() {
            return;
        }
        tokio::time::sleep(WATCH_DEBOUNCE).await;
    }
}

/// La lista de sesiones y tareas, con el resumen del inicio.
async fn sessions<B: Backend>(state: &State<B>) -> ServerMsg {
    let list = async {
        let sessions = list_sessions(state).await?;
        let tasks = crate::task::list(state, &sessions).await?;
        Ok::<_, PortError>((sessions, tasks))
    };
    match list.await {
        Ok((sessions, tasks)) => ServerMsg::Sessions {
            sessions,
            overview: Some(overview(state).await),
            tasks,
        },
        Err(e) => error(&format!("leyendo sesiones: {e}")),
    }
}

/// La rama de git de `dir` (de `.git/HEAD`, sin lanzar `git`). Con un
/// worktree, `.git` es un archivo que dice dónde está su `HEAD`. `None` si
/// no es un repo o HEAD no apunta a una rama.
fn git_branch(dir: &std::path::Path) -> Option<String> {
    let dot = dir.join(".git");
    let git_dir = if dot.is_file() {
        let text = std::fs::read_to_string(&dot).ok()?;
        let to = text.strip_prefix("gitdir:")?.trim();
        dir.join(to)
    } else {
        dot
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_owned)
}

/// El rato del consumo reciente que muestra el inicio de la TUI.
const RECENT_MS: u64 = 24 * 60 * 60 * 1000;

/// Agentes y consumo de las últimas 24 h. Si el store falla, el consumo va
/// en cero: es un dato de vista, no vale la pena cortar la lista por él.
async fn overview<B>(state: &State<B>) -> Overview {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    let mut o = Overview {
        max_agents: u32::try_from(state.slots.max()).unwrap_or(u32::MAX),
        ..Overview::default()
    };
    let turns = state
        .store
        .turns_since(UnixMillis(now.saturating_sub(RECENT_MS)))
        .await
        .unwrap_or_default();
    for payload in turns {
        if let Ok(Event::TurnFinished { usage, .. }) = Event::decode(&payload) {
            o.turns += 1;
            o.input += usage.input + usage.cache_read + usage.cache_write;
            o.output += usage.output;
        }
    }
    o
}

/// Largo máximo del título de una sesión en la lista.
const TITLE: usize = 80;

/// Sesiones con su último offset, su estado si tienen agente vivo y, si
/// los tienen, proyecto y tarea (del `SessionStarted`, siempre el primer
/// evento) y título (el mensaje del primer turno, el segundo evento).
async fn list_sessions<B: Backend>(state: &State<B>) -> Result<Vec<SessionInfo>, PortError> {
    let store = &state.store;
    let ids = store.sessions().await?;
    let mut out = Vec::with_capacity(ids.len());
    for session in ids {
        let last_offset = store.last_offset(session).await?;
        let mut project = None;
        let mut task = None;
        let mut title = None;
        let mut branch = None;
        for e in store.read(session, Offset(0), 2).await? {
            match Event::decode(&e.payload) {
                Ok(Event::SessionStarted {
                    project: p,
                    task: t,
                    workspace,
                    ..
                }) => {
                    (project, task) = (p, t);
                    branch = git_branch(std::path::Path::new(&workspace));
                }
                Ok(Event::IssueLoaded {
                    number, title: t, ..
                }) => title = Some(format!("#{number} {t}").chars().take(TITLE).collect()),
                Ok(Event::TurnStarted { prompt, .. }) => {
                    let line = prompt.lines().next().unwrap_or_default();
                    title = Some(line.chars().take(TITLE).collect());
                }
                _ => {}
            }
        }
        let status = state.sessions.status(session);
        let st = status.unwrap_or_default();
        out.push(SessionInfo {
            session,
            last_offset,
            live: status.is_some(),
            queued: st.queued,
            running: st.running,
            approval: st.approval,
            paused: st.paused,
            title,
            project,
            task,
            branch,
        });
    }
    Ok(out)
}

/// Valida, guarda y aplica en caliente una opción de la configuración.
async fn set_config<B>(state: &State<B>, key: &str, value: &str) -> ServerMsg {
    if let Some((provider, model)) = merlin_domain::price_key(key) {
        return set_price(state, provider, model, value).await;
    }
    let value = match settings::validate(key, value) {
        Ok(v) => v,
        Err(e) => return error(&e),
    };
    if let Err(e) = state.store.set_config(key, &value).await {
        return error(&format!("guardando {key}: {e}"));
    }
    if key == settings::MAX_AGENTS
        && let Ok(n) = value.parse::<usize>()
    {
        state.slots.set_max(n);
    }
    if key == settings::SPEND_SESSION || key == settings::SPEND_DAY {
        crate::monitor::refresh(&state.store, &state.monitor).await;
    }
    get_config(state).await
}

/// Una fila de precio del panel: agrega una versión desde ahora; la
/// historia queda (ADR-0019 §4).
async fn set_price<B>(state: &State<B>, provider: &str, model: &str, value: &str) -> ServerMsg {
    let pricing = match merlin_domain::parse_price_value(value) {
        Ok(p) => p,
        Err(e) => return error(&format!("precio de {provider}/{model}: {e}")),
    };
    let now = merlin_ports::Clock::now(&merlin_core::SystemClock).0;
    let valid_from = match state
        .store
        .spend(None, merlin_ports::UnixMillis(u64::MAX))
        .await
    {
        Ok(m) => m.book.first_valid_from(provider, model, now),
        Err(_) => now,
    };
    let entry = merlin_domain::PriceEntry {
        provider: provider.to_owned(),
        model: model.to_owned(),
        valid_from,
        above_input_tokens: 0,
        pricing,
        source: Some("panel de configuración".into()),
    };
    if let Err(e) = entry.validate(now) {
        return error(&e.to_string());
    }
    if let Err(e) = state.store.add_price(entry).await {
        return error(&format!("guardando el precio: {e}"));
    }
    crate::monitor::refresh(&state.store, &state.monitor).await;
    get_config(state).await
}

/// Las filas de precios del panel: el vigente (tramo base) de cada modelo
/// y, vacíos, los usados sin precio.
async fn price_entries<B>(state: &State<B>) -> Vec<ConfigEntry> {
    let Ok(m) = state
        .store
        .spend(None, merlin_ports::UnixMillis(u64::MAX))
        .await
    else {
        return Vec::new();
    };
    let now = merlin_ports::Clock::now(&merlin_core::SystemClock).0;
    let mut current: std::collections::BTreeMap<(String, String), String> =
        std::collections::BTreeMap::new();
    for e in m.book.entries() {
        if e.above_input_tokens == 0 && e.valid_from <= now {
            current.insert(
                (e.provider.clone(), e.model.clone()),
                merlin_domain::price_value(&e.pricing),
            );
        }
    }
    let mut out: Vec<ConfigEntry> = current
        .into_iter()
        .map(|((p, model), value)| price_entry(&p, &model, value, false))
        .collect();
    out.extend(
        m.unpriced
            .iter()
            .map(|(p, model)| price_entry(p, model, String::new(), true)),
    );
    out
}

fn price_entry(provider: &str, model: &str, value: String, missing: bool) -> ConfigEntry {
    let label = if missing {
        format!("Precio · {provider}/{model} (sin precio)")
    } else {
        format!("Precio · {provider}/{model}")
    };
    ConfigEntry {
        key: format!("{}{provider}/{model}", merlin_domain::PRICE_KEY),
        value,
        default: String::new(),
        about: "US$ por millón de tokens: entrada salida [caché leída] [caché escrita]. Guardar agrega una versión desde ahora; lo anterior se sigue costeando con su precio.".into(),
        label: Some(label),
        kind: Some(merlin_protocol::wire::ConfigKind::Text {
            hint: "p. ej. 1,5 7,5 0,075, o «gratis»".into(),
        }),
    }
}

async fn get_config<B>(state: &State<B>) -> ServerMsg {
    let pairs = match state.store.config().await {
        Ok(p) => p,
        Err(e) => return error(&format!("leyendo la configuración: {e}")),
    };
    let stored: Vec<(&str, &str)> = pairs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let entries = settings::KEYS
        .iter()
        .map(|(key, default, about)| ConfigEntry {
            key: (*key).to_owned(),
            value: settings::value_of(&stored, key),
            default: (*default).to_owned(),
            about: (*about).to_owned(),
            label: settings::spec(key).map(|(l, _)| l.to_owned()),
            kind: settings::spec(key).map(|(_, k)| k.into()),
        })
        .collect::<Vec<_>>();
    let mut entries = entries;
    entries.extend(price_entries(state).await);
    ServerMsg::Config { entries }
}

/// Lee un frame en `buf`. `Ok(None)` si el cliente cerró entre frames.
async fn read_body(
    rd: &mut OwnedReadHalf,
    buf: &mut Vec<u8>,
    max: usize,
) -> std::io::Result<Option<()>> {
    let mut header = [0u8; 4];
    match rd.read_exact(&mut header).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = frame_len(header).map_err(std::io::Error::other)?;
    if len > max {
        return Err(std::io::Error::other(format!(
            "frame de {len} bytes supera el máximo de {max}"
        )));
    }
    buf.clear();
    buf.resize(len, 0);
    rd.read_exact(buf).await?;
    Ok(Some(()))
}

/// Escritura directa, antes de que exista el escritor (saludo).
async fn write_now(
    wr: &mut OwnedWriteHalf,
    codec: Codec,
    msg: &ServerMsg,
    buf: &mut Vec<u8>,
) -> std::io::Result<()> {
    buf.clear();
    codec.encode(msg, buf).map_err(std::io::Error::other)?;
    wr.write_all(buf).await
}

fn error(message: &str) -> ServerMsg {
    ServerMsg::Error {
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::git_branch;

    #[test]
    fn la_rama_sale_de_git_head_tambien_en_un_worktree() {
        let dir = tempfile::tempdir().expect("tmp");
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).expect("git");
        assert_eq!(git_branch(&repo), None, "sin HEAD");
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feat/12-x\n").expect("w");
        assert_eq!(git_branch(&repo).as_deref(), Some("feat/12-x"));
        // HEAD suelto: no hay rama.
        std::fs::write(repo.join(".git/HEAD"), "0123abcd\n").expect("w");
        assert_eq!(git_branch(&repo), None);
        // Worktree: `.git` es un archivo que apunta a su HEAD.
        let wt = dir.path().join("wt");
        let meta = repo.join(".git/worktrees/wt");
        std::fs::create_dir_all(&meta).expect("meta");
        std::fs::write(meta.join("HEAD"), "ref: refs/heads/tarea\n").expect("w");
        std::fs::create_dir_all(&wt).expect("wt");
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", meta.display())).expect("w");
        assert_eq!(git_branch(&wt).as_deref(), Some("tarea"));
        assert_eq!(git_branch(dir.path()), None, "no es un repo");
    }
}
