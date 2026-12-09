//! Esperar el CI sin modelo (ADR-0021 §4). Tras cada `Pushed` de una sesión,
//! el daemon consulta los checks con espera creciente (15 s, 30 s, 60 s,
//! tope 60 s) hasta que terminen o pasen 45 min, con `ETag` (una respuesta
//! `304` no gasta cuota). Cada cambio queda como `ChecksUpdated` en la
//! sesión; el modelo no está en un turno mientras tanto.
//!
//! Con un fallo, la persona decide: `PassCiFailure` le pasa al agente la
//! cola del log como un mensaje.

use crate::backend::Backend;
use crate::{State, log};
use merlin_domain::SessionId;
use merlin_flow::Remote;
use merlin_flow::ci::{LOG_TAIL_BYTES, deadline, next_delay, summarize};
use merlin_ports::{CiProvider, EventStore, Offset, RepoRef, WorkingTree};
use merlin_protocol::Event;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::time::Instant;

/// Consultas seguidas sin ningún check antes de rendirse: el repo no tiene
/// CI para esa rama.
const EMPTY_POLLS: u32 = 8;

/// Lo que hace falta para mirar el CI de una sesión.
pub struct CiWatch<H> {
    pub repo: RepoRef,
    pub remote: Arc<Remote<H>>,
}

/// Mira los pushes de la sesión: cada sha nuevo reemplaza la consulta del
/// anterior (sus checks ya no importan).
pub fn spawn<B: Backend>(
    state: Arc<State<B>>,
    session: SessionId,
    watch: CiWatch<B::Host>,
    mut shas: mpsc::UnboundedReceiver<String>,
) {
    tokio::spawn(async move {
        let mut current: Option<tokio::task::JoinHandle<()>> = None;
        while let Some(sha) = shas.recv().await {
            if let Some(h) = current.take() {
                h.abort();
            }
            current = Some(tokio::spawn(poll(
                Arc::clone(&state),
                session,
                watch.repo.clone(),
                Arc::clone(&watch.remote),
                sha,
            )));
        }
    });
}

async fn poll<B: Backend>(
    state: Arc<State<B>>,
    session: SessionId,
    repo: RepoRef,
    remote: Arc<Remote<B::Host>>,
    sha: String,
) {
    let unit = state.limits.ci_poll;
    let start = Instant::now();
    let mut delay = None;
    let mut last = None;
    let mut empty = 0;
    loop {
        let d = next_delay(delay, unit);
        delay = Some(d);
        tokio::time::sleep(d).await;
        match remote.host.checks(&repo, &sha).await {
            Ok(runs) if runs.is_empty() => {
                empty += 1;
                if empty >= EMPTY_POLLS {
                    return;
                }
            }
            Ok(runs) => {
                let s = summarize(&runs);
                if last.as_ref() != Some(&s) {
                    notify(&state, session, &s.event(&sha, false)).await;
                    last = Some(s.clone());
                }
                if s.done() {
                    return;
                }
            }
            Err(e) => log(&format!("checks de {sha} en {session}: {e}")),
        }
        if start.elapsed() >= deadline(unit) {
            if let Some(s) = &last {
                notify(&state, session, &s.event(&sha, true)).await;
            }
            return;
        }
    }
}

async fn notify<B>(state: &State<B>, session: SessionId, ev: &Event) {
    if let Err(e) = crate::review::notify_parent(state, session, ev).await {
        log(&format!("guardando {} en {session}: {e}", ev.kind()));
    }
}

/// `PassCiFailure`: la cola del log del check, como mensaje para la sesión.
pub async fn pass_failure<B: Backend>(
    state: &State<B>,
    session: SessionId,
    check_id: u64,
) -> Result<(), String> {
    let events = state
        .store
        .read(session, Offset(0), 1)
        .await
        .map_err(|e| e.to_string())?;
    let workspace = events
        .first()
        .and_then(|e| Event::decode(&e.payload).ok())
        .and_then(|e| match e {
            Event::SessionStarted { workspace, .. } => Some(workspace),
            _ => None,
        })
        .ok_or_else(|| format!("no encuentro la sesión {session}"))?;
    let tree = state.backend.tree(std::path::Path::new(&workspace))?;
    let repo = tree
        .origin()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("la carpeta de la sesión no tiene un remoto de GitHub")?;
    let remote = state.backend.remote()?;
    let tail = remote
        .host
        .failed_log(&repo, check_id, LOG_TAIL_BYTES)
        .await
        .map_err(|e| format!("no pude leer el log del check {check_id}: {e}"))?;
    let tail = merlin_domain::redact(&tail);
    state.sessions.send(
        session,
        format!(
            "El check {check_id} del CI falló. Esta es la cola de su log:\n```\n{tail}\n```\nArréglalo, haz commit con git.commit y vuelve a publicar con pr.open."
        ),
    )
}
