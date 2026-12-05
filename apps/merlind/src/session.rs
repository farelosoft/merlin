//! Sesiones vivas: cada una es una tarea del runtime que posee su `Agent` y
//! corre los turnos en orden, a medida que llegan los mensajes.

use crate::backend::{Backend, Parts};
use crate::hub::Live;
use crate::{State, log};
use merlin_core::{
    Agent, AgentConfig, AgentDeps, ApprovalRequest, Approver, Observer, Stored, SystemClock,
    UlidGen,
};
use merlin_domain::{SessionId, TurnId};
use merlin_ports::{IdGen, ModelEvent, ModelSink};
use merlin_protocol::Event;
use merlin_protocol::wire::{EventFrame, ServerMsg};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{broadcast, mpsc};

/// Mensajes que una sesión acepta en cola mientras corre un turno.
const PENDING_MESSAGES: usize = 8;

/// Sesiones con agente vivo en este daemon.
#[derive(Debug, Default)]
pub struct Sessions(Mutex<HashMap<SessionId, mpsc::Sender<String>>>);

impl Sessions {
    pub fn is_live(&self, s: SessionId) -> bool {
        self.lock().contains_key(&s)
    }

    /// Encola un mensaje del usuario para la sesión.
    pub fn send(&self, s: SessionId, text: String) -> Result<(), &'static str> {
        let tx = self
            .lock()
            .get(&s)
            .cloned()
            .ok_or("sesión sin agente vivo en este daemon")?;
        tx.try_send(text).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => "la sesión tiene demasiados mensajes en cola",
            mpsc::error::TrySendError::Closed(_) => "la sesión ya terminó",
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SessionId, mpsc::Sender<String>>> {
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
    let mut obs = HubObserver {
        session: id,
        tx: state.hub.sender(id),
        turn: None,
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
    let (tx, rx) = mpsc::channel(PENDING_MESSAGES);
    state.sessions.lock().insert(id, tx);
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
    while let Some(text) = rx.recv().await {
        // Un error aquí es del store (sin fuente de verdad no se sigue) o
        // del dominio; los fallos del modelo cierran el turno, no la sesión.
        if let Err(e) = agent.run_turn(&text, &mut PendingApprover, &mut obs).await {
            log(&format!("sesión {id}: {e}"));
            break;
        }
    }
    state.sessions.lock().remove(&id);
}

/// Hasta #48 no hay aprobaciones remotas: lo que pide confirmación se
/// rechaza y el modelo ajusta su plan.
struct PendingApprover;

impl Approver for PendingApprover {
    async fn approve(&mut self, _req: &ApprovalRequest<'_>) -> bool {
        false
    }
}

/// Publica en el canal de la sesión cada evento guardado y cada delta.
struct HubObserver {
    session: SessionId,
    tx: broadcast::Sender<Live>,
    turn: Option<TurnId>,
}

impl HubObserver {
    fn publish(&self, msg: ServerMsg) {
        // Sin suscriptores, `send` falla: no es un error, nadie mira.
        let _ = self.tx.send(Arc::new(msg));
    }
}

impl Observer for HubObserver {
    fn on_stored(&mut self, ev: &Event, stored: Stored<'_>) {
        if let Event::TurnStarted { turn, .. } = ev {
            self.turn = Some(*turn);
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
