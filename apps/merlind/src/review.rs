//! Revisiones de Melba (ADR-0018): arma el paquete con git en el sandbox de
//! solo lectura, abre una sesión con `role: melba` y, al terminar, avisa a
//! la sesión de origen.

use crate::State;
use crate::backend::{Backend, Parts};
use crate::session::{self, ReviewRun};
use merlin_core::{AgentConfig, SystemClock};
use merlin_domain::melba::route;
use merlin_domain::{SessionId, settings};
use merlin_git::GitChangeSource;
use merlin_melba::{INSTRUCTIONS, PackageOptions, Prepared, Review, review_tools};
use merlin_ports::{ChangeRequest, Clock, ConfigStore, EventStore, Offset};
use merlin_protocol::wire::{EventFrame, ServerMsg};
use merlin_protocol::{Event, SessionRole};
use std::sync::{Arc, Mutex};

/// Eventos de la sesión de origen que se miran para hallar su spec.
const SPEC_SCAN: usize = 8;

/// `StartReview`: responde `ReviewCreated`. Sin cambios revisables no se
/// abre sesión ni se llama al modelo.
pub async fn start<B: Backend>(
    state: &Arc<State<B>>,
    workspace: &str,
    parent: Option<SessionId>,
    base: Option<String>,
    focus: Option<String>,
) -> Result<ServerMsg, String> {
    let workspace = session::canonical(workspace)?;
    if let Some(p) = parent {
        let last = state
            .store
            .last_offset(p)
            .await
            .map_err(|e| e.to_string())?;
        if last == Offset(0) {
            return Err(format!("la sesión de origen {p} no existe"));
        }
    }
    let (parts, sandbox) = state.backend.build_review(&workspace, &state.store)?;
    let window = session::work_window(state, &workspace).await?;
    let changes = GitChangeSource::new(Arc::clone(&sandbox));
    let prepared = merlin_melba::prepare(
        &changes,
        &*state.store,
        &ChangeRequest::new(base, None),
        PackageOptions {
            window_tokens: window,
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    let package = match prepared {
        Prepared::Ready(p) => p,
        Prepared::NoChanges { omitted } => {
            let note = if omitted.is_empty() {
                "no hay cambios que revisar".to_owned()
            } else {
                format!(
                    "no hay cambios revisables: los {} archivos cambiados son binarios, lockfiles o generados",
                    omitted.len()
                )
            };
            return Ok(ServerMsg::ReviewCreated {
                session: None,
                note: Some(note),
            });
        }
    };
    let note = package.warning();
    let origin = match parent {
        Some(p) => origin(state, p).await,
        None => Origin::default(),
    };
    let spec = focus.or(origin.spec);
    // Riesgo y modelo: los decide el harness con la configuración global.
    let pairs = state.store.config().await.map_err(|e| e.to_string())?;
    let pairs: Vec<(&str, &str)> = pairs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let (routing, rules) = settings::melba(&pairs);
    let risk = merlin_melba::risk(&package, &rules);
    let session_model = origin
        .model
        .unwrap_or_else(|| state.backend.default_model());
    let routed = route(
        &routing,
        risk.level,
        package.diff_tokens(),
        &session_model,
        |m| state.backend.available(&m.provider),
    );
    let model = routed.used.clone();
    let prompt = merlin_melba::prompt(&package, spec.as_deref());
    let review = Arc::new(Mutex::new(Review::with(package, Some(risk), Some(routed))));
    let project = crate::project::register(state, &workspace).await;
    let config = AgentConfig {
        work_window: window,
        model,
        project,
        instructions: Some(INSTRUCTIONS.to_owned()),
        role: Some(SessionRole::Melba),
        parent: parent.map(|p| p.to_string()),
        ..AgentConfig::default()
    };
    let parts = Parts {
        model: parts.model,
        tools: review_tools(parts.tools, Arc::clone(&review), sandbox),
        policy: parts.policy,
    };
    let run = ReviewRun {
        review,
        parent,
        prompt,
    };
    let id = session::open(state, workspace, parts, config, Some(run)).await?;
    Ok(ServerMsg::ReviewCreated {
        session: Some(id),
        note,
    })
}

/// Lo que se toma de la sesión de origen.
#[derive(Debug, Default)]
struct Origin {
    /// Su primer mensaje y, si la tiene, su tarea. Nunca la conversación.
    spec: Option<String>,
    /// Su modelo: el último respaldo del ruteo.
    model: Option<String>,
}

async fn origin<B>(state: &State<B>, parent: SessionId) -> Origin {
    let mut out = Origin::default();
    let Ok(events) = state.store.read(parent, Offset(0), SPEC_SCAN).await else {
        return out;
    };
    let mut task = None;
    for e in events {
        match Event::decode(&e.payload) {
            Ok(Event::SessionStarted { task: t, model, .. }) => {
                task = t;
                out.model = Some(model);
            }
            Ok(Event::TurnStarted { prompt, .. }) => {
                out.spec = Some(match task.take() {
                    Some(t) => format!("Tarea {t}.\n{prompt}"),
                    None => prompt,
                });
                return out;
            }
            _ => {}
        }
    }
    out.spec = task.map(|t| format!("Tarea {t}."));
    out
}

/// Deja `ev` en la sesión de origen y lo publica a quien la mire.
pub async fn notify_parent<B>(
    state: &State<B>,
    parent: SessionId,
    ev: &Event,
) -> Result<(), String> {
    let bytes = ev.encode().map_err(|e| e.to_string())?;
    let ts = SystemClock.now();
    let offset = state
        .store
        .append(parent, ts, &[(ev.kind(), &bytes)])
        .await
        .map_err(|e| e.to_string())?;
    let tx = state.hub.sender(parent);
    // Sin suscriptores, `send` falla: nadie mira, no es un error.
    let _ = tx.send(Arc::new(ServerMsg::Event(EventFrame {
        session: parent,
        offset,
        ts,
        kind: ev.kind().to_owned(),
        payload: bytes,
    })));
    drop(tx);
    state.hub.release(parent, state.sessions.is_live(parent));
    Ok(())
}
