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

use crate::backend::{Backend, Parts};
use crate::hub::Live;
use crate::{State, log};
use merlin_core::{
    Agent, AgentConfig, AgentDeps, ApprovalRequest, Approver, Observer, Stored, SystemClock,
    UlidGen,
};
use merlin_domain::{Decision, SessionId, ToolCallId, TurnId};
use merlin_ports::{IdGen, ModelEvent, ModelSink};
use merlin_protocol::Event;
use merlin_protocol::wire::{EventFrame, ServerMsg};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{broadcast, mpsc, oneshot};

/// Mensajes que una sesión acepta en cola mientras corre un turno.
const PENDING_MESSAGES: usize = 8;

const NOT_LIVE: &str = "sesión sin agente vivo en este daemon";

/// La aprobación que espera respuesta en una sesión (como mucho una: el
/// agente pregunta de a una llamada).
type Waiting = Arc<Mutex<Option<(ToolCallId, oneshot::Sender<bool>)>>>;

/// Lo que el daemon guarda de cada sesión viva.
#[derive(Debug)]
struct Handle {
    messages: mpsc::Sender<String>,
    approval: Waiting,
}

/// Sesiones con agente vivo en este daemon.
#[derive(Debug, Default)]
pub struct Sessions(Mutex<HashMap<SessionId, Handle>>);

impl Sessions {
    pub fn is_live(&self, s: SessionId) -> bool {
        self.lock().contains_key(&s)
    }

    /// Encola un mensaje del usuario para la sesión.
    pub fn send(&self, s: SessionId, text: String) -> Result<(), String> {
        let tx = self
            .lock()
            .get(&s)
            .map(|h| h.messages.clone())
            .ok_or(NOT_LIVE)?;
        tx.try_send(text).map_err(|e| {
            match e {
                mpsc::error::TrySendError::Full(_) => "la sesión tiene demasiados mensajes en cola",
                mpsc::error::TrySendError::Closed(_) => "la sesión ya terminó",
            }
            .to_owned()
        })
    }

    /// Responde la aprobación pendiente de `call`. Solo la primera respuesta
    /// cuenta: después ya no está pendiente y es un error.
    pub fn resolve(&self, s: SessionId, call: ToolCallId, approved: bool) -> Result<(), String> {
        let waiting = self
            .lock()
            .get(&s)
            .map(|h| Arc::clone(&h.approval))
            .ok_or(NOT_LIVE)?;
        let mut slot = waiting.lock().unwrap_or_else(PoisonError::into_inner);
        match slot.take() {
            Some((pending, tx)) if pending == call => tx
                .send(approved)
                .map_err(|_| "la sesión ya terminó".to_owned()),
            other => {
                *slot = other;
                Err(format!(
                    "la llamada {call} no tiene una aprobación pendiente (ya se respondió o no la pidió)"
                ))
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SessionId, Handle>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Pide al daemon una sesión nueva: la abre (registra `SessionStarted`) y
/// deja su tarea esperando mensajes.
pub async fn create<B: Backend>(
    state: &Arc<State<B>>,
    workspace: String,
    model: Option<String>,
    project: Option<String>,
    task: Option<String>,
) -> Result<SessionId, String> {
    let workspace = PathBuf::from(&workspace)
        .canonicalize()
        .map_err(|e| format!("workspace {workspace}: {e}"))?;
    let Parts {
        model: port,
        tools,
        policy,
    } = state.backend.build(&workspace, &state.store)?;
    let id = UlidGen.session_id();
    let approval = Waiting::default();
    let mut obs = HubObserver {
        session: id,
        tx: state.hub.sender(id),
        turn: None,
        approval: Arc::clone(&approval),
        answer: Answer::default(),
    };
    let config = AgentConfig {
        model: model.unwrap_or_else(|| state.backend.default_model()),
        project,
        task,
        ..AgentConfig::default()
    };
    let deps = AgentDeps {
        model: port,
        tools,
        store: Arc::clone(&state.store),
        clock: SystemClock,
    };
    let agent = Agent::start(deps, id, workspace, policy, config, &mut obs)
        .await
        .map_err(|e| e.to_string())?;
    let (messages, rx) = mpsc::channel(PENDING_MESSAGES);
    state
        .sessions
        .lock()
        .insert(id, Handle { messages, approval });
    tokio::spawn(run(agent, rx, obs, Arc::clone(state)));
    Ok(id)
}

async fn run<B: Backend>(
    mut agent: Agent<B::Model, B::Tool, merlin_store::SqliteStore, SystemClock>,
    mut rx: mpsc::Receiver<String>,
    mut obs: HubObserver,
    state: Arc<State<B>>,
) {
    let id = agent.session_id();
    let mut approver = RemoteApprover(Arc::clone(&obs.answer));
    while let Some(text) = rx.recv().await {
        // Un error aquí es del store (sin fuente de verdad no se sigue) o
        // del dominio; los fallos del modelo cierran el turno, no la sesión.
        if let Err(e) = agent.run_turn(&text, &mut approver, &mut obs).await {
            log(&format!("sesión {id}: {e}"));
            break;
        }
    }
    state.sessions.lock().remove(&id);
}

/// Donde el observer deja, para el approver, la respuesta por llegar.
type Answer = Arc<Mutex<Option<(ToolCallId, oneshot::Receiver<bool>)>>>;

/// Espera la respuesta de un cliente a la pregunta que registró el observer.
struct RemoteApprover(Answer);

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
        rx.await.unwrap_or(false)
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
}

impl HubObserver {
    fn await_answer(&self, call: ToolCallId) {
        let (tx, rx) = oneshot::channel();
        *self.approval.lock().unwrap_or_else(PoisonError::into_inner) = Some((call, tx));
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some((call, rx));
    }
}

impl HubObserver {
    fn publish(&self, msg: ServerMsg) {
        // Sin suscriptores, `send` falla: no es un error, nadie mira.
        let _ = self.tx.send(Arc::new(msg));
    }
}

impl Observer for HubObserver {
    fn on_stored(&mut self, ev: &Event, stored: Stored<'_>) {
        match ev {
            Event::TurnStarted { turn, .. } => self.turn = Some(*turn),
            Event::ToolCallProposed {
                call,
                decision: Decision::Ask,
                ..
            } => self.await_answer(*call),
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
