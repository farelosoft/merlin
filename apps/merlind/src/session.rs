//! Sesiones vivas: cada una es una tarea del runtime que posee su `Agent` y
//! corre los turnos en orden, a medida que llegan los mensajes.
//!
//! ## Aprobaciones
//!
//! Cuando la política dice `Ask`, el turno espera a que **cualquier** cliente
//! responda `Approve` o `Deny`, sin plazo: si nadie está conectado, espera.
//! La pregunta es el `ToolCallProposed` guardado, así que un cliente que
//! llega tarde la ve en el replay. La espera se registra al guardar ese
//! evento y antes de publicarlo: un cliente rápido no puede responder antes
//! de que exista. La primera respuesta la consume; la segunda es un error.
//!
//! ## Cancelación
//!
//! Cada turno deja en su sesión un "botón" (un `oneshot`) mientras corre.
//! `Cancel` lo pulsa; el agente suelta lo que estaba esperando (el modelo,
//! la aprobación o las tools, cuyo grupo de procesos mata el sandbox) y
//! cierra el turno como `Cancelled`. Sin turno en curso no hay botón y
//! `Cancel` es un error. Los mensajes que esperaban en cola siguen ahí.
//!
//! ## Cambio de modelo
//!
//! `SetSessionModel` (#259) entra por el mismo canal que los mensajes, así
//! que se aplica entre dos turnos y en orden. Con un turno en curso, una
//! aprobación pendiente o un turno en la cola se niega de entrada.

use crate::backend::{Backend, Parts};
use crate::hub::Live;
use crate::{State, log};
use merlin_core::{
    Agent, AgentConfig, AgentDeps, ApprovalRequest, Approver, Observer, Stored, SystemClock,
    UlidGen,
};
use merlin_domain::Settings;
use merlin_domain::{Decision, PermissionClass, SessionId, Task, ToolCallId, TurnId};
use merlin_flow::{Flow, SharedFlow, Tracked, with_flow};
use merlin_melba::{Review, SessionTool};
use merlin_ports::Clock;
use merlin_ports::WorkingTree;
use merlin_ports::{ConfigStore, IdGen, ModelEvent, ModelSink, TaskStore};
use merlin_protocol::Event;
use merlin_protocol::wire::{self, EventFrame, ServerMsg};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{broadcast, mpsc, oneshot};

/// Lo que entra a la tarea de una sesión, en orden.
#[derive(Debug)]
enum Input {
    Message(String),
    /// La persona eligió el modelo de la sesión (#259); `done` dice si se
    /// cambió o por qué no.
    Model {
        spec: String,
        done: oneshot::Sender<Result<(), String>>,
    },
    /// La sesión retoma una tarea: el resumen que recibe el modelo.
    Resume {
        task: String,
        brief: String,
    },
    /// Limpiar el contexto entre turnos (`/clear`); `all`, también el issue.
    Clear {
        all: bool,
        done: oneshot::Sender<Result<(), String>>,
    },
}

/// Mensajes que una sesión acepta en cola mientras corre un turno.
const PENDING_MESSAGES: usize = 8;

const NOT_LIVE: &str = "sesión sin agente vivo en este daemon";

/// La aprobación que espera respuesta en una sesión (como mucho una: el
/// agente pregunta de a una llamada).
/// La respuesta a una aprobación: si se aprueba y, al negar, una nota
/// opcional para el modelo.
type Reply = (bool, Option<String>);

type Waiting = Arc<Mutex<Option<(ToolCallId, oneshot::Sender<Reply>)>>>;

/// El botón de cancelar del turno en curso; `None` entre turnos.
type CancelSlot = Arc<Mutex<Option<oneshot::Sender<()>>>>;

/// El turno que espera lugar, si hay uno.
type Queue = Arc<Mutex<Option<wire::Waiting>>>;

/// La pausa por la ventana de trabajo que espera respuesta (como mucho una).
type PauseWait = Arc<Mutex<Option<oneshot::Sender<PauseReply>>>>;
/// Donde el observer deja, para el approver, la respuesta a la pausa.
type PauseAnswer = Arc<Mutex<Option<oneshot::Receiver<PauseReply>>>>;

/// Qué decidió la persona en la pausa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PauseReply {
    /// Ampliar (`true`) o terminar.
    Extend(bool),
    /// Limpiar el contexto y seguir con este resumen de la tarea.
    Clear(String),
}

/// Lo que el daemon guarda de cada sesión viva.
#[derive(Debug)]
struct Handle {
    messages: mpsc::Sender<Input>,
    /// El flujo de git: ahí llega la revisión de Melba que pide `pr.open`.
    flow: Option<SharedFlow>,
    approval: Waiting,
    cancel: CancelSlot,
    queued: Queue,
    /// Tiene un turno corriendo.
    busy: Arc<AtomicBool>,
    pause: PauseWait,
    workspace: PathBuf,
    /// Es una revisión de Melba: su contexto es el paquete, no se limpia.
    review: bool,
}

/// Cómo está una sesión viva, para la lista de sesiones.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Status {
    pub running: bool,
    pub approval: bool,
    pub queued: bool,
    pub paused: bool,
}

/// Sesiones con agente vivo en este daemon.
#[derive(Debug, Default)]
pub struct Sessions(Mutex<HashMap<SessionId, Handle>>);

impl Sessions {
    pub fn is_live(&self, s: SessionId) -> bool {
        self.lock().contains_key(&s)
    }

    /// `None` si la sesión no tiene agente vivo.
    pub fn status(&self, s: SessionId) -> Option<Status> {
        let g = self.lock();
        let h = g.get(&s)?;
        Some(Status {
            running: h.busy.load(Ordering::Relaxed),
            approval: h
                .approval
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some(),
            queued: h
                .queued
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some(),
            paused: h
                .pause
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some(),
        })
    }

    /// Salta el refinamiento de la HU mientras `call` (un `criteria.propose`)
    /// espera respuesta: `CriteriaSkipped` en la sesión y la propuesta
    /// negada con el motivo (ADR-0023 §0).
    pub fn skip_criteria(
        &self,
        s: SessionId,
        call: ToolCallId,
        reason: &str,
    ) -> Result<(), String> {
        let reason = reason.trim();
        if reason.is_empty() {
            return Err("saltar el refinamiento pide un motivo".into());
        }
        let flow = self.flow(s).ok_or("la sesión no trabaja un issue")?;
        let note = {
            let mut f = flow.lock().unwrap_or_else(PoisonError::into_inner);
            if !f.defining() {
                return Err("la sesión no está en Definir".into());
            }
            f.skip(reason.to_owned())
        };
        self.resolve(s, call, false, Some(note))
    }

    /// El flujo de git de la sesión viva, si tiene.
    pub fn flow(&self, s: SessionId) -> Option<SharedFlow> {
        self.lock().get(&s)?.flow.clone()
    }

    /// Responde la pausa del turno: la primera respuesta cuenta.
    pub fn resolve_pause(&self, s: SessionId, reply: PauseReply) -> Result<(), String> {
        let wait = self
            .lock()
            .get(&s)
            .map(|h| Arc::clone(&h.pause))
            .ok_or(NOT_LIVE)?;
        let tx = wait
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or("la sesión no tiene un turno en pausa")?;
        tx.send(reply)
            .map_err(|_| "la sesión no tiene un turno en pausa".to_owned())
    }

    /// El turno de la sesión que espera lugar, si hay uno.
    pub fn queued(&self, s: SessionId) -> Option<wire::Waiting> {
        let q = self.lock().get(&s).map(|h| Arc::clone(&h.queued))?;
        q.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Encola un mensaje del usuario para la sesión.
    pub fn send(&self, s: SessionId, text: String) -> Result<(), String> {
        let tx = self
            .lock()
            .get(&s)
            .map(|h| h.messages.clone())
            .ok_or(NOT_LIVE)?;
        tx.try_send(Input::Message(text)).map_err(full_or_closed)
    }

    /// Pide cambiar el modelo de la sesión entre turnos (#259). Se niega si
    /// hay un turno en curso, uno en la cola o una aprobación pendiente; si
    /// no, lo que responde la tarea de la sesión llega por el `Receiver`.
    pub fn set_model(
        &self,
        s: SessionId,
        spec: String,
    ) -> Result<oneshot::Receiver<Result<(), String>>, String> {
        let tx = self.between_turns(s, "cambiar el modelo")?;
        let (done, rx) = oneshot::channel();
        tx.try_send(Input::Model { spec, done })
            .map_err(full_or_closed)?;
        Ok(rx)
    }

    /// Pide limpiar el contexto de la sesión entre turnos (ADR-0008,
    /// enmienda 1), con las mismas reglas que [`Self::set_model`].
    pub fn clear(
        &self,
        s: SessionId,
        all: bool,
    ) -> Result<oneshot::Receiver<Result<(), String>>, String> {
        self.workspace(s)?;
        if all
            && self.flow(s).is_some_and(|f| {
                f.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .batch()
                    .is_some()
            })
        {
            return Err("esta sesión refina un lote de HU: usa /clear, sin «todo»".into());
        }
        let tx = self.between_turns(s, "limpiar el contexto")?;
        let (done, rx) = oneshot::channel();
        tx.try_send(Input::Clear { all, done })
            .map_err(full_or_closed)?;
        Ok(rx)
    }

    /// La carpeta de una sesión viva a la que se le puede limpiar el
    /// contexto.
    pub fn workspace(&self, s: SessionId) -> Result<PathBuf, String> {
        let g = self.lock();
        let h = g.get(&s).ok_or(NOT_LIVE)?;
        if h.review {
            return Err("es una revisión de Melba: su contexto no se limpia".into());
        }
        Ok(h.workspace.clone())
    }

    /// El canal de la sesión, solo si no tiene nada en curso ni en cola.
    fn between_turns(&self, s: SessionId, what: &str) -> Result<mpsc::Sender<Input>, String> {
        let status = self.status(s).ok_or(NOT_LIVE)?;
        if status.approval {
            return Err(format!(
                "hay una tool esperando tu aprobación: respóndela antes de {what}"
            ));
        }
        if status.running || status.paused {
            return Err("hay un turno en curso: espera a que termine o córtalo con ctrl-c".into());
        }
        if status.queued {
            return Err("hay un turno esperando lugar: espera a que corra o cancélalo".into());
        }
        let tx = self
            .lock()
            .get(&s)
            .map(|h| h.messages.clone())
            .ok_or(NOT_LIVE)?;
        // Un mensaje ya encolado corre antes: el cambio llega después de él.
        if tx.capacity() < tx.max_capacity() {
            return Err("hay mensajes en cola: espera a que corran".into());
        }
        Ok(tx)
    }

    /// Responde la aprobación pendiente de `call`. Solo la primera respuesta
    /// cuenta: después ya no está pendiente y es un error.
    pub fn resolve(
        &self,
        s: SessionId,
        call: ToolCallId,
        approved: bool,
        note: Option<String>,
    ) -> Result<(), String> {
        let waiting = self
            .lock()
            .get(&s)
            .map(|h| Arc::clone(&h.approval))
            .ok_or(NOT_LIVE)?;
        let mut slot = waiting.lock().unwrap_or_else(PoisonError::into_inner);
        match slot.take() {
            Some((pending, tx)) if pending == call => tx
                .send((approved, note))
                .map_err(|_| "la sesión ya terminó".to_owned()),
            other => {
                *slot = other;
                Err(format!(
                    "la llamada {call} no tiene una aprobación pendiente (ya se respondió o no la pidió)"
                ))
            }
        }
    }

    /// Corta el turno en curso de la sesión. Su efecto llega como eventos
    /// (`TurnFinished` con `Cancelled`).
    pub fn cancel(&self, s: SessionId) -> Result<(), String> {
        let slot = self
            .lock()
            .get(&s)
            .map(|h| Arc::clone(&h.cancel))
            .ok_or(NOT_LIVE)?;
        let button = slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or("la sesión no tiene un turno en curso")?;
        // Falla si el turno acaba de terminar por su cuenta.
        button
            .send(())
            .map_err(|()| "la sesión no tiene un turno en curso".to_owned())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SessionId, Handle>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn full_or_closed<T>(e: mpsc::error::TrySendError<T>) -> String {
    match e {
        mpsc::error::TrySendError::Full(_) => "la sesión tiene demasiados mensajes en cola",
        mpsc::error::TrySendError::Closed(_) => "la sesión ya terminó",
    }
    .to_owned()
}

/// Las tools base de una sesión: las del backend, anotando lo que escriben
/// para el flujo de git (ADR-0021), más `git.commit`.
pub type BaseTool<B> = Tracked<<B as Backend>::Tool, <B as Backend>::Tree, <B as Backend>::Host>;

/// El agente de una sesión del daemon.
type SessionAgent<B> = Agent<
    <B as Backend>::Model,
    SessionTool<BaseTool<B>, <B as Backend>::Sandbox>,
    merlin_store::SqliteStore,
    SystemClock,
>;

/// Las partes de una sesión, con sus tools ya envueltas.
pub type SessionParts<B> =
    Parts<<B as Backend>::Model, SessionTool<BaseTool<B>, <B as Backend>::Sandbox>>;

/// Una sesión que es una revisión de Melba: corre un solo turno con
/// `prompt` y, al terminar, cierra la revisión (ADR-0018 §6).
#[derive(Debug)]
pub struct ReviewRun {
    pub review: Arc<Mutex<Review>>,
    pub parent: Option<SessionId>,
    pub prompt: String,
}

/// Canonicaliza la ruta que manda un cliente.
pub fn canonical(workspace: &str) -> Result<PathBuf, String> {
    PathBuf::from(workspace)
        .canonicalize()
        .map_err(|e| format!("workspace {workspace}: {e}"))
}

/// Ventana de trabajo (ADR-0008): la del repo o la global.
/// Modelo de una sesión nueva sin modelo pedido: `model.default` de la
/// configuración, si no `$MERLIN_MODEL` o el de fábrica del backend.
pub async fn default_model<B: Backend>(state: &State<B>) -> String {
    let pairs = state.store.config().await.unwrap_or_default();
    pairs
        .iter()
        .find(|(k, v)| k == merlin_domain::settings::MODEL_DEFAULT && !v.trim().is_empty())
        .map(|(_, v)| v.trim().to_owned())
        .unwrap_or_else(|| state.backend.default_model())
}

/// Cuánto esperar la primera respuesta del modelo (`model.sin_respuesta_s`, #258).
pub async fn stall_ms<B: Backend>(state: &State<B>) -> u64 {
    let pairs = state.store.config().await.unwrap_or_default();
    let refs: Vec<(&str, &str)> = pairs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    merlin_domain::settings::stall_ms(&refs)
}

/// Los modelos de respaldo de `model.fallback` (#150) ya armados. Los que no
/// tienen adaptador o key quedan fuera: lo dice el log.
pub async fn fallback<B: Backend>(state: &State<B>) -> Vec<(String, B::Model)> {
    let pairs = state.store.config().await.unwrap_or_default();
    let value = pairs
        .iter()
        .find(|(k, _)| k == merlin_domain::settings::MODEL_FALLBACK)
        .map(|(_, v)| v.as_str())
        .unwrap_or_default();
    let specs = merlin_domain::settings::fallback_list(value).unwrap_or_default();
    let mut out = Vec::with_capacity(specs.len());
    for spec in specs {
        let provider = merlin_models::provider_of(&spec);
        match state
            .backend
            .available(provider)
            .and_then(|()| state.backend.model(&spec))
        {
            Ok(m) => out.push((spec, m)),
            Err(e) => log(&format!("respaldo {spec} fuera: {e}")),
        }
    }
    out
}

pub async fn work_window<B>(state: &State<B>, workspace: &std::path::Path) -> Result<u32, String> {
    match merlin_core::repo_work_window(workspace).map_err(|e| e.to_string())? {
        Some(n) => Ok(n),
        None => {
            let pairs = state.store.config().await.map_err(|e| e.to_string())?;
            Ok(
                Settings::from_pairs(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                    .work_window,
            )
        }
    }
}

/// Lo que el harness deja en la sesión antes del primer turno: sus eventos
/// y el primer mensaje (una sesión desde un issue, ADR-0021 §7).
#[derive(Debug)]
pub struct Intro {
    pub events: Vec<Event>,
    /// `None`: la sesión espera a la persona (una tarea que se retoma).
    pub prompt: Option<String>,
}

/// Pide al daemon una sesión nueva: la abre (registra `SessionStarted`) y
/// deja su tarea esperando mensajes. Con `issue`, antes deja la carpeta en
/// la rama del issue y se lo manda como primer mensaje.
pub async fn create<B: Backend>(
    state: &Arc<State<B>>,
    workspace: String,
    model: Option<String>,
    project: Option<String>,
    task: Option<String>,
    issue: Option<u64>,
    refine: Option<wire::Refine>,
) -> Result<SessionId, String> {
    if issue.is_some() && refine.is_some() {
        return Err("una sesión trabaja un issue o refina un lote, no las dos".into());
    }
    let workspace = canonical(&workspace)?;
    // El issue ya tiene tarea: se sigue en ella, no se empieza de nuevo.
    if let Some(n) = issue
        && let Some(id) = task_of(state, &workspace, n).await
        && let Some(t) = crate::task::find(state, &id).await?
    {
        if let Some(s) = crate::task::enter_live(state, &t).await? {
            return Ok(s);
        }
        if crate::task::gather(state, &id).await?.is_some() {
            return resume(state, workspace, model, t).await;
        }
    }
    // Dentro de un repo, el proyecto queda registrado y la sesión lo lleva
    // (salvo que quien la abre diga otro).
    let registered = crate::project::register(state, &workspace).await;
    let project = project.or(registered);
    let model = match model {
        Some(m) => m,
        None => default_model(state).await,
    };
    let Parts {
        model: port,
        tools,
        policy,
    } = state.backend.build(&workspace, &state.store, &model)?;
    let mut config = AgentConfig {
        work_window: work_window(state, &workspace).await?,
        stall_ms: stall_ms(state).await,
        model: merlin_models::bare(&model).to_owned(),
        project,
        task,
        ..AgentConfig::default()
    };
    // Después de armar el modelo: sin key no se toca la rama.
    let mut user = None;
    let mut defining = false;
    let intro = match issue {
        Some(n) => {
            let src = state.backend.issue_source(&workspace).await?;
            user = Some(src.user.clone());
            let start = merlin_core::start_from_issue(
                &src.tree,
                &src.issues,
                &src.profile,
                &src.user,
                None,
                n,
            )
            .await
            .map_err(|e| e.to_string())?;
            defining = start.defining();
            let repo = format!("{}/{}", start.repo.owner, start.repo.name);
            let task = Task {
                id: merlin_domain::task_id(&repo, n),
                project: config.project.clone(),
                issue: n,
                title: start.issue.title.clone(),
                url: start.issue.url.clone(),
                branch: start.branch.name.clone(),
                workspace: workspace.display().to_string(),
                state: merlin_domain::TaskState::Open,
                pr: None,
                updated: SystemClock.now().0,
            };
            let task = state
                .store
                .open_task(&task)
                .await
                .map_err(|e| e.to_string())?;
            config.task = Some(task.id);
            Some(Intro {
                events: start.events(),
                prompt: Some(start.prompt()),
            })
        }
        None => None,
    };
    // Sesión de refinamiento (#249): el lote, sin tocar la rama.
    let mut batch = None;
    let intro = match (intro, refine) {
        (None, Some(r)) => {
            let src = state.backend.issue_source(&workspace).await?;
            user = Some(src.user.clone());
            let repo = src
                .tree
                .origin()
                .await
                .map_err(|e| e.to_string())?
                .ok_or("la carpeta no tiene un `origin` de GitHub")?;
            let b = merlin_flow::batch::select(&src.issues, &repo, &r.issues, r.parent)
                .await
                .map_err(|e| e.to_string())?;
            if b.current().is_none() {
                return Err(format!("no hay HU por refinar:\n{}", b.summary()));
            }
            let prompt = merlin_flow::batch::intro(&b);
            batch = Some(b);
            Some(Intro {
                events: Vec::new(),
                prompt: Some(prompt),
            })
        }
        (intro, _) => intro,
    };
    let parts = Parts {
        model: port,
        tools,
        policy,
    };
    launch(
        state, workspace, parts, config, user, issue, intro, defining, batch,
    )
    .await
}

/// La identidad de la tarea del issue `n` del repo de `workspace`. `None`
/// si no se sabe de qué repo es.
async fn task_of<B: Backend>(
    state: &State<B>,
    workspace: &std::path::Path,
    n: u64,
) -> Option<String> {
    let repo = state.backend.tree(workspace).ok()?.origin().await.ok()??;
    Some(merlin_domain::task_id(
        &format!("{}/{}", repo.owner, repo.name),
        n,
    ))
}

/// Una sesión nueva que retoma `task` (ADR-0009) sin la conversación vieja:
/// deja la carpeta en su rama, copia en qué trabaja y le da al modelo un
/// resumen. Espera a la persona: no gasta hasta que ella escriba.
pub async fn resume<B: Backend>(
    state: &Arc<State<B>>,
    workspace: PathBuf,
    model: Option<String>,
    task: Task,
) -> Result<SessionId, String> {
    let r = crate::task::gather(state, &task.id)
        .await?
        .ok_or("la tarea no tiene sesiones que retomar: empieza desde su issue")?;
    let model = match model {
        Some(m) => m,
        None => default_model(state).await,
    };
    let parts = state.backend.build(&workspace, &state.store, &model)?;
    let config = AgentConfig {
        work_window: work_window(state, &workspace).await?,
        stall_ms: stall_ms(state).await,
        model: merlin_models::bare(&model).to_owned(),
        project: task.project.clone(),
        task: Some(task.id.clone()),
        ..AgentConfig::default()
    };
    // La rama, lo último que puede fallar: antes no se tocó la carpeta.
    crate::task::checkout(&state.backend.tree(&workspace)?, &task.branch).await?;
    let task = state
        .store
        .open_task(&Task {
            workspace: workspace.display().to_string(),
            updated: SystemClock.now().0,
            ..task
        })
        .await
        .map_err(|e| e.to_string())?;
    let (issue, dir) = (Some(task.issue), workspace.clone());
    let id = launch(
        state,
        workspace,
        parts,
        config,
        None,
        issue,
        Some(r.intro),
        r.defining,
        None,
    )
    .await?;
    let mut brief = crate::brief::resumed(state, id, &dir).await?;
    if let Some(t) = r.tests {
        brief.push_str("\n\n");
        brief.push_str(&t);
    }
    let tx = state
        .sessions
        .lock()
        .get(&id)
        .map(|h| h.messages.clone())
        .ok_or(NOT_LIVE)?;
    // Nadie más conoce la sesión todavía: es lo primero que entra.
    tx.try_send(Input::Resume {
        task: task.id,
        brief,
    })
    .map_err(full_or_closed)?;
    Ok(id)
}

/// Arma el flujo de git y abre la sesión.
#[allow(clippy::too_many_arguments)] // interno: lo que ya resolvió quien llama
async fn launch<B: Backend>(
    state: &Arc<State<B>>,
    workspace: PathBuf,
    parts: Parts<B::Model, B::Tool>,
    config: AgentConfig,
    user: Option<String>,
    issue: Option<u64>,
    intro: Option<Intro>,
    defining: bool,
    batch: Option<merlin_flow::batch::Batch>,
) -> Result<SessionId, String> {
    let Parts {
        model: port,
        tools,
        policy,
    } = parts;
    let flow = flow(state, &workspace, user, issue).await;
    if let Some(b) = batch {
        let (f, _) = flow
            .as_ref()
            .ok_or("refinar necesita un repo git con `origin`")?;
        f.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .start_batch(b);
    }
    // Una HU sin refinar empieza en Definir (ADR-0023 §0).
    if let (true, Some((f, _))) = (defining, &flow) {
        f.lock().unwrap_or_else(PoisonError::into_inner).define();
    }
    let mut ci = None;
    let tools: Vec<BaseTool<B>> = match &flow {
        Some((flow, tree)) => {
            let remote = state.backend.remote().map(Arc::new);
            // Con remoto y repo de GitHub, el daemon mira el CI de cada push.
            if let (Ok(remote), Ok(Some(repo))) = (&remote, tree.origin().await) {
                ci = Some(crate::ci::CiWatch {
                    repo,
                    remote: Arc::clone(remote),
                });
            }
            with_flow(tools, Arc::clone(flow), Arc::clone(tree), remote)
                .map_err(|e| e.to_string())?
        }
        None => tools.into_iter().map(Tracked::Plain).collect(),
    };
    let parts = Parts {
        model: port,
        tools: tools.into_iter().map(SessionTool::Base).collect(),
        policy,
    };
    let extras = Extras {
        intro,
        flow: flow.map(|(f, _)| f),
        ci,
    };
    open(state, workspace, parts, config, None, extras).await
}

/// Lo que una sesión normal suma al abrirse (una revisión no lleva nada).
pub struct Extras<B: Backend> {
    /// Eventos y primer mensaje (sesión desde un issue).
    pub intro: Option<Intro>,
    /// El flujo de git: sus eventos los guarda el observador.
    pub flow: Option<SharedFlow>,
    /// Mirar el CI de cada push.
    pub ci: Option<crate::ci::CiWatch<B::Host>>,
}

impl<B: Backend> Default for Extras<B> {
    fn default() -> Self {
        Self {
            intro: None,
            flow: None,
            ci: None,
        }
    }
}

/// El flujo de git de la sesión, si la carpeta es un repo: lo que ya está
/// sucio no es de esta sesión. Con un perfil git inválido no hay flujo (se
/// avisa en el log; las demás tools siguen).
async fn flow<B: Backend>(
    state: &State<B>,
    workspace: &std::path::Path,
    user: Option<String>,
    issue: Option<u64>,
) -> Option<(SharedFlow, Arc<B::Tree>)> {
    let tree = match state.backend.tree(workspace) {
        Ok(t) => Arc::new(t),
        Err(e) => {
            log(&format!("sin flujo git en {}: {e}", workspace.display()));
            return None;
        }
    };
    // Fuera de un repo, `dirty` falla: sin flujo, en silencio.
    let baseline = tree.dirty().await.ok()?;
    let home = std::env::home_dir();
    let profile = match merlin_core::git_profile(workspace, home.as_deref()) {
        Ok(p) => p,
        Err(e) => {
            log(&format!("sin git.commit en {}: {e}", workspace.display()));
            return None;
        }
    };
    Some((Flow::new(profile, user, issue, baseline).shared(), tree))
}

/// Abre la sesión con sus partes y deja su tarea esperando mensajes. Con
/// `review`, le manda el primer mensaje y la cierra después de ese turno;
/// con `extras.intro`, guarda sus eventos y le manda su primer mensaje.
pub async fn open<B: Backend>(
    state: &Arc<State<B>>,
    workspace: PathBuf,
    parts: SessionParts<B>,
    config: AgentConfig,
    review: Option<ReviewRun>,
    extras: Extras<B>,
) -> Result<SessionId, String> {
    let Extras { intro, flow, ci } = extras;
    let (pushes, shas) = match ci {
        Some(_) => {
            let (tx, rx) = mpsc::unbounded_channel();
            (Some(tx), Some(rx))
        }
        None => (None, None),
    };
    let Parts {
        model: port,
        tools,
        policy,
    } = parts;
    let id = UlidGen.session_id();
    let approval = Waiting::default();
    let mut obs = HubObserver {
        session: id,
        tx: state.hub.sender(id),
        turn: None,
        approval: Arc::clone(&approval),
        answer: Answer::default(),
        pause: PauseWait::default(),
        pause_answer: PauseAnswer::default(),
        changes: state.changes.clone(),
        review: review.as_ref().map(|r| Arc::clone(&r.review)),
        flow,
        pushes,
        writes: HashSet::new(),
        wrote: false,
        task: config.task.clone(),
        pr: None,
        monitor: Arc::clone(&state.monitor),
        spend: crate::monitor::SessionSpend::default(),
        warnings: Vec::new(),
    };
    let deps = AgentDeps {
        model: port,
        tools,
        store: Arc::clone(&state.store),
        clock: SystemClock,
    };
    let agent = Agent::start(deps, id, workspace.clone(), policy, config, &mut obs)
        .await
        .map_err(|e| e.to_string())?
        .with_fallback(fallback(state).await);
    let (messages, rx) = mpsc::channel(PENDING_MESSAGES);
    if let Some(intro) = intro {
        for ev in intro.events {
            agent
                .record(ev, &mut obs)
                .await
                .map_err(|e| e.to_string())?;
        }
        if let Some(prompt) = intro.prompt {
            // El canal está vacío: entra seguro.
            messages
                .try_send(Input::Message(prompt))
                .map_err(|_| "no se pudo encolar el issue".to_owned())?;
        }
    }
    let mut finish = None;
    if let Some(r) = review {
        // El canal está vacío: entra seguro.
        messages
            .try_send(Input::Message(r.prompt))
            .map_err(|_| "no se pudo encolar la revisión".to_owned())?;
        finish = Some(r.parent);
    }
    let cancel = CancelSlot::default();
    let queued = Queue::default();
    let busy = Arc::new(AtomicBool::new(false));
    state.sessions.lock().insert(
        id,
        Handle {
            messages,
            flow: obs.flow.clone(),
            approval,
            cancel: Arc::clone(&cancel),
            queued: Arc::clone(&queued),
            busy: Arc::clone(&busy),
            pause: Arc::clone(&obs.pause),
            workspace: workspace.clone(),
            review: finish.is_some(),
        },
    );
    state.touch();
    let parts = Running {
        cancel,
        queued,
        busy,
        review: finish,
        workspace,
    };
    if let (Some(watch), Some(shas)) = (ci, shas) {
        crate::ci::spawn(Arc::clone(state), id, watch, shas);
    }
    tokio::spawn(run(agent, rx, obs, parts, Arc::clone(state)));
    Ok(id)
}

async fn run<B: Backend>(
    mut agent: SessionAgent<B>,
    mut rx: mpsc::Receiver<Input>,
    mut obs: HubObserver,
    parts: Running,
    state: Arc<State<B>>,
) {
    let Running {
        cancel,
        queued,
        busy,
        review,
        workspace,
    } = parts;
    let id = agent.session_id();
    let mut approver = RemoteApprover(
        Arc::clone(&obs.answer),
        Arc::clone(&obs.pause_answer),
        None,
        None,
    );
    while let Some(input) = rx.recv().await {
        let text = match input {
            Input::Message(text) => text,
            Input::Model { spec, done } => {
                let res = choose_model(&mut agent, &state, &spec, &mut obs).await;
                let _ = done.send(res);
                continue;
            }
            Input::Resume { task, brief } => {
                if let Err(e) = agent.resume_task(task, brief, &mut obs).await {
                    log(&format!("sesión {id}: {e}"));
                }
                continue;
            }
            Input::Clear { all, done } => {
                let res = clear_context(&mut agent, &state, &workspace, all, &mut obs).await;
                let _ = done.send(res);
                continue;
            }
        };
        let (button, mut pressed) = oneshot::channel();
        *cancel.lock().unwrap_or_else(PoisonError::into_inner) = Some(button);
        // Un lugar entre los `max-agents`; sin lugar, el turno espera en
        // la cola, a la vista, y `Cancel` lo saca sin correrlo.
        let _slot = match state.slots.try_take() {
            Ok(slot) => slot,
            Err(turn) => {
                let waiting = wire::Waiting {
                    prompt: text.clone(),
                    since: SystemClock.now(),
                    max_agents: u32::try_from(state.slots.max()).unwrap_or(u32::MAX),
                };
                set_queued(&queued, &obs, Some(waiting));
                let got = tokio::select! {
                    slot = turn => slot.ok(),
                    _ = &mut pressed => None,
                };
                set_queued(&queued, &obs, None);
                match got {
                    Some(slot) => slot,
                    None => {
                        cancel.lock().unwrap_or_else(PoisonError::into_inner).take();
                        // Una revisión cancelada antes de empezar se cierra
                        // igual: incompleta, sin hallazgos.
                        if let Some(parent) = review {
                            if let Err(e) = finish_review(&agent, &mut obs, parent, &state).await {
                                log(&format!("revisión {id}: {e}"));
                            }
                            break;
                        }
                        continue;
                    }
                }
            }
        };
        // Precios y umbrales al día (`merlin prices set` no pasa por el
        // daemon). Después de tomar el lugar: así no se altera el orden en
        // que los turnos esperan.
        crate::monitor::refresh(&state.store, &state.monitor).await;
        // Solo cuenta un `Cancel`: si el botón se suelta sin pulsar, se
        // espera para siempre.
        let cancelled = async {
            if pressed.await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        // Un error aquí es del store (sin fuente de verdad no se sigue) o
        // del dominio; los fallos del modelo cierran el turno, no la sesión.
        busy.store(true, Ordering::Relaxed);
        let res = agent
            .run_turn_until(&text, &mut approver, &mut obs, cancelled)
            .await;
        busy.store(false, Ordering::Relaxed);
        // El `TurnFinished` ya avisó, pero antes de bajar `busy`.
        state.touch();
        cancel.lock().unwrap_or_else(PoisonError::into_inner).take();
        // Un turno cancelado puede dejar una pregunta sin responder.
        obs.forget_pending();
        if let Err(e) = res {
            log(&format!("sesión {id}: {e}"));
            break;
        }
        if let (Some(task), Some((number, url))) = (&obs.task, obs.pr.take()) {
            let change = merlin_domain::TaskChange::PullRequest { number, url };
            if let Err(e) = crate::task::change(&state, task, &change).await {
                log(&format!("sesión {id}: {e}"));
            }
        }
        // Escribió archivos: quizá Melba deba revisar sola (ADR-0018 §8).
        if review.is_none() && std::mem::take(&mut obs.wrote) {
            crate::review::after_turn(&state, id, &workspace).await;
        }
        // `pr.open` pidió una revisión del cambio (#261).
        let asked = obs.flow.as_ref().and_then(|f| {
            f.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take_asked()
        });
        if let (Some(hash), Some(flow)) = (asked, obs.flow.clone()) {
            crate::review::for_pr(&state, id, &workspace, &flow, hash).await;
        }
        // Una revisión es un solo turno: termine como termine, se cierra.
        if let Some(parent) = review {
            if let Err(e) = finish_review(&agent, &mut obs, parent, &state).await {
                log(&format!("revisión {id}: {e}"));
            }
            break;
        }
    }
    state.sessions.lock().remove(&id);
    state.touch();
}

/// Limpia el contexto de la sesión entre turnos (ADR-0008, enmienda 1).
/// `all` también olvida el issue: el flujo de git deja de nombrarlo.
async fn clear_context<B: Backend>(
    agent: &mut SessionAgent<B>,
    state: &Arc<State<B>>,
    workspace: &std::path::Path,
    all: bool,
    obs: &mut HubObserver,
) -> Result<(), String> {
    let brief = if all {
        None
    } else {
        let text = crate::brief::brief(state, agent.session_id(), workspace).await?;
        (!text.is_empty()).then_some(text)
    };
    agent
        .clear_context(brief, !all, obs)
        .await
        .map_err(|e| e.to_string())?;
    if let (true, Some(f)) = (all, &obs.flow) {
        f.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .forget_issue();
    }
    Ok(())
}

/// Cambia el modelo de la sesión a `spec` (#259) si se puede usar: con
/// adaptador y key, y en el catálogo guardado de su proveedor (si hay uno).
async fn choose_model<B: Backend>(
    agent: &mut SessionAgent<B>,
    state: &State<B>,
    spec: &str,
    obs: &mut HubObserver,
) -> Result<(), String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("falta el modelo".into());
    }
    let provider = merlin_models::provider_of(spec);
    let id = merlin_models::bare(spec);
    // Siempre `proveedor/modelo`, como lo guarda la cadena del agente.
    let spec = format!("{provider}/{id}");
    state
        .backend
        .available(provider)
        .map_err(|e| format!("no se puede usar {spec}: {e}"))?;
    let listing = merlin_models::listing(&*state.store).await;
    if let Some(p) = listing.iter().find(|p| p.provider == provider)
        && !p.models.is_empty()
        && !p.models.iter().any(|m| m.id == id)
    {
        return Err(format!(
            "{spec} no está en el catálogo de {provider} (⌃R en la lista de modelos lo actualiza)"
        ));
    }
    let model = state
        .backend
        .model(&spec)
        .map_err(|e| format!("no se puede usar {spec}: {e}"))?;
    agent
        .choose_model(&spec, model, obs)
        .await
        .map_err(|e| e.to_string())
}

/// Lo que comparte el bucle de una sesión con su [`Handle`].
struct Running {
    cancel: CancelSlot,
    queued: Queue,
    busy: Arc<AtomicBool>,
    /// Es una revisión: `Some(parent)`.
    review: Option<Option<SessionId>>,
    workspace: PathBuf,
}

/// Cierra la revisión: `ReviewFinished` en la sesión de Melba y, si hay
/// sesión de origen, un resumen igual en ella (con el id de la revisión),
/// para que su TUI lo vea sin suscribirse a otra.
async fn finish_review<B: Backend>(
    agent: &SessionAgent<B>,
    obs: &mut HubObserver,
    parent: Option<SessionId>,
    state: &State<B>,
) -> Result<(), String> {
    // El costo de la revisión, si todas sus llamadas tienen precio.
    let spent = obs.spend.spent;
    let cost = (spent.unpriced == 0).then_some(spent.cost.0);
    let mut blocked = None;
    let finished = obs.review.as_ref().and_then(|r| {
        let mut r = r.lock().unwrap_or_else(PoisonError::into_inner);
        r.set_cost(cost);
        let ev = r.finish();
        blocked = crate::review::blocked(&r, ev.as_ref());
        ev
    });
    agent.flush(obs).await.map_err(|e| e.to_string())?;
    let (Some(parent), Some(mut ev)) = (parent, finished) else {
        return Ok(());
    };
    if let Event::ReviewFinished {
        review_session,
        diff_hash,
        criteria,
        ..
    } = &mut ev
    {
        *review_session = Some(agent.session_id().to_string());
        // `pr.open` de la sesión de origen escribe las casillas con esto
        // (ADR-0023 §5) y no publica si la revisión rechazó (#261).
        let resume = state.sessions.flow(parent).is_some_and(|f| {
            f.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .note_review(diff_hash.clone(), criteria.clone(), blocked.clone())
        });
        crate::review::notify_parent(state, parent, &ev).await?;
        if resume {
            // `pr.open` esperaba esta revisión: el agente sigue solo.
            let text = crate::review::resume_text(blocked.as_deref());
            if let Err(e) = state.sessions.send(parent, text) {
                log(&format!("sesión {parent}: no pude retomar tras Melba: {e}"));
            }
        }
        return Ok(());
    }
    crate::review::notify_parent(state, parent, &ev).await
}

fn set_queued(queued: &Queue, obs: &HubObserver, waiting: Option<wire::Waiting>) {
    *queued.lock().unwrap_or_else(PoisonError::into_inner) = waiting.clone();
    crate::touch(&obs.changes);
    obs.publish(ServerMsg::Queued {
        session: obs.session,
        waiting,
    });
}

/// Donde el observer deja, para el approver, la respuesta por llegar.
type Answer = Arc<Mutex<Option<(ToolCallId, oneshot::Receiver<Reply>)>>>;

/// Espera la respuesta de un cliente a la pregunta (o a la pausa) que
/// registró el observer.
/// Los dos últimos son lo que acompañó la respuesta: la nota y el resumen
/// con que sigue un contexto limpio.
struct RemoteApprover(Answer, PauseAnswer, Option<String>, Option<String>);

impl Approver for RemoteApprover {
    async fn approve(&mut self, req: &ApprovalRequest<'_>) -> bool {
        let rx = {
            let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            match slot.take() {
                Some((call, rx)) if call == req.call => rx,
                // No pasa: el observer registra cada `Ask` antes de que el
                // agente pregunte. Si pasara, negar es lo seguro.
                _ => {
                    log(&format!("aprobación de {} sin registrar", req.call));
                    return false;
                }
            }
        };
        // Sin plazo: espera a que alguien responda. Solo falla si la sesión
        // se desarma, y entonces nadie aprobó.
        let (approved, note) = rx.await.unwrap_or((false, None));
        self.2 = note;
        approved
    }

    fn note(&mut self) -> Option<String> {
        self.2.take()
    }

    fn cleared(&mut self) -> Option<String> {
        self.3.take()
    }

    /// Sin plazo, como las aprobaciones: el turno espera al humano y nunca
    /// amplía solo (ADR-0008).
    async fn extend(&mut self, _: &merlin_core::PauseOffer) -> bool {
        let rx = self.1.lock().unwrap_or_else(PoisonError::into_inner).take();
        match rx {
            Some(rx) => match rx.await {
                Ok(PauseReply::Extend(wants)) => wants,
                Ok(PauseReply::Clear(brief)) => {
                    self.3 = Some(brief);
                    false
                }
                Err(_) => false,
            },
            None => {
                log("pausa sin registrar");
                false
            }
        }
    }
}

/// Publica en el canal de la sesión cada evento guardado y cada delta, y
/// abre la espera de cada aprobación antes de publicar su pregunta.
struct HubObserver {
    session: SessionId,
    tx: broadcast::Sender<Live>,
    turn: Option<TurnId>,
    approval: Waiting,
    answer: Answer,
    pause: PauseWait,
    pause_answer: PauseAnswer,
    changes: tokio::sync::watch::Sender<u64>,
    /// La revisión, si la sesión es de Melba.
    review: Option<Arc<Mutex<Review>>>,
    /// El flujo de git (commits…), si la sesión tiene.
    flow: Option<SharedFlow>,
    /// Cada push va al vigilante del CI de la sesión.
    pushes: Option<mpsc::UnboundedSender<String>>,
    /// Llamadas de clase `write` del turno, hasta que terminan.
    writes: HashSet<ToolCallId>,
    /// El turno escribió algo con éxito.
    wrote: bool,
    /// La tarea de la sesión.
    task: Option<String>,
    /// El PR que se abrió en el turno, para anotarlo en la tarea.
    pr: Option<(u64, String)>,
    /// Precios, gasto del día y umbrales, compartidos (ADR-0019).
    monitor: crate::monitor::Shared,
    /// Lo gastado en esta sesión.
    spend: crate::monitor::SessionSpend,
    /// Avisos de gasto por guardar.
    warnings: Vec<Event>,
}

impl HubObserver {
    fn await_answer(&self, call: ToolCallId) {
        let (tx, rx) = oneshot::channel();
        *self.approval.lock().unwrap_or_else(PoisonError::into_inner) = Some((call, tx));
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some((call, rx));
    }
}

impl HubObserver {
    /// Suma el costo de un paso del modelo, lo manda en vivo y deja los
    /// avisos de gasto que correspondan (ADR-0019 §6 y §7).
    fn on_spend(&mut self, usage: merlin_domain::Usage, ts: u64) {
        let (cost, day_warning, limit) = {
            let mut m = self.monitor.lock().unwrap_or_else(PoisonError::into_inner);
            let cost = m.cost(&self.spend.provider, &self.spend.model, ts, &usage);
            let day = m.add_to_day(ts, cost);
            (cost, day, m.session_limit())
        };
        if let Some(w) = self.spend.add(cost, usage, limit) {
            self.warnings.push(w);
        }
        self.warnings.extend(day_warning);
        self.publish(ServerMsg::Spend {
            session: self.session,
            cost_micro_usd: self.spend.spent.cost.0,
            unpriced: self.spend.spent.unpriced,
            cache_pct: self.spend.cache_pct(),
        });
    }

    /// Descarta la aprobación pendiente, si quedó una: responderla ahora es
    /// un error, no un envío a un turno que ya no existe.
    fn forget_pending(&self) {
        self.approval
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.pause
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.pause_answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    fn publish(&self, msg: ServerMsg) {
        // Sin suscriptores, `send` falla: no es un error, nadie mira.
        let _ = self.tx.send(Arc::new(msg));
    }
}

impl Observer for HubObserver {
    fn take_extra(&mut self) -> Vec<Event> {
        let mut out = self.review.as_ref().map_or_else(Vec::new, |r| {
            r.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take_events()
        });
        if let Some(f) = &self.flow {
            out.extend(
                f.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take_events(),
            );
        }
        out.append(&mut self.warnings);
        out
    }

    fn on_stored(&mut self, ev: &Event, stored: Stored<'_>) {
        if let Some(r) = &self.review {
            match ev {
                // Melba leyó un archivo: cuenta para «revisión superficial».
                Event::ToolCallProposed { tool, paths, .. } if tool == "fs.read" => {
                    let mut r = r.lock().unwrap_or_else(PoisonError::into_inner);
                    for p in paths {
                        r.note_read(p);
                    }
                }
                Event::ModelResponded { usage, .. } => {
                    r.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .add_usage(*usage);
                }
                _ => {}
            }
        }
        if let Some(f) = &self.flow {
            f.lock().unwrap_or_else(PoisonError::into_inner).observe(ev);
        }
        match ev {
            Event::Pushed { sha, .. } => {
                if let Some(tx) = &self.pushes {
                    let _ = tx.send(sha.clone());
                }
            }
            Event::SessionStarted {
                provider, model, ..
            } => {
                self.spend.provider.clone_from(provider);
                self.spend.model.clone_from(model);
            }
            // Desde ahí los pasos se cobran con el modelo nuevo.
            Event::ModelSwitched { to, .. } => {
                merlin_models::provider_of(to).clone_into(&mut self.spend.provider);
                merlin_models::bare(to).clone_into(&mut self.spend.model);
            }
            Event::ModelResponded { usage, .. } => self.on_spend(*usage, stored.ts.0),
            Event::ToolCallProposed {
                call,
                class: PermissionClass::Write,
                ..
            } => {
                self.writes.insert(*call);
            }
            Event::PullRequestOpened { number, url, .. } => {
                self.pr = Some((*number, url.clone()));
            }
            Event::ToolCallFinished { call, is_error, .. } => {
                let was_write = self.writes.remove(call);
                self.wrote |= was_write && !is_error;
            }
            _ => {}
        }
        match ev {
            Event::TurnStarted { turn, .. } => {
                self.turn = Some(*turn);
                self.writes.clear();
                self.wrote = false;
                crate::touch(&self.changes);
            }
            Event::ToolCallProposed {
                call,
                decision: Decision::Ask,
                ..
            } => {
                self.await_answer(*call);
                crate::touch(&self.changes);
            }
            Event::TurnPaused { .. } => {
                // La espera existe antes de que nadie vea la pregunta.
                let (tx, rx) = oneshot::channel();
                *self.pause.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
                *self
                    .pause_answer
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(rx);
                crate::touch(&self.changes);
            }
            Event::ApprovalResolved { .. }
            | Event::TurnFinished { .. }
            | Event::ContextCleared { .. }
            | Event::PauseResolved { .. } => {
                crate::touch(&self.changes);
            }
            _ => {}
        }
        if self.tx.receiver_count() == 0 {
            return;
        }
        self.publish(ServerMsg::Event(EventFrame {
            session: self.session,
            offset: stored.offset,
            ts: stored.ts,
            kind: stored.kind.to_owned(),
            payload: stored.payload.to_vec(),
        }));
    }
}

impl ModelSink for HubObserver {
    fn on_event(&mut self, ev: ModelEvent<'_>) {
        let (thinking, text) = match ev {
            ModelEvent::TextDelta(t) => (false, t),
            ModelEvent::ThinkingDelta(t) => (true, t),
            ModelEvent::ToolUseStarted { .. } => return,
        };
        let Some(turn) = self.turn else { return };
        if self.tx.receiver_count() == 0 {
            return;
        }
        self.publish(ServerMsg::Delta {
            session: self.session,
            turn,
            thinking,
            text: text.to_owned(),
        });
    }
}
