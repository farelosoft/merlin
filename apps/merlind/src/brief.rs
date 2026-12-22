//! El resumen de la tarea para seguir con el contexto limpio (ADR-0008,
//! enmienda 1): sale de los eventos de la sesión y de git, sin modelo.

use crate::backend::Backend;
use crate::{State, session};
use merlin_domain::SessionId;
use merlin_ports::{EventStore, Offset, WorkingTree};
use merlin_protocol::Event;
use std::path::Path;
use std::sync::{Arc, PoisonError};

/// Archivos cambiados que se nombran; el resto se cuenta.
const SHOW_FILES: usize = 50;

/// Los tipos de evento que dicen en qué trabaja la sesión.
const KINDS: &[&str] = &[
    "IssueLoaded",
    "CriteriaAgreed",
    "CriteriaSkipped",
    "PullRequestOpened",
    "ContextCleared",
];

/// Lo que el modelo necesita para seguir: la tarea (issue y criterios, o la
/// HU de turno de un lote), la rama y lo que ya cambió. Vacío si la sesión
/// no tiene ni issue ni repo.
pub async fn brief<B: Backend>(
    state: &Arc<State<B>>,
    session: SessionId,
    workspace: &Path,
) -> Result<String, String> {
    build(state, session, workspace, CLEARED).await
}

/// Como [`brief`], para una sesión nueva que retoma la tarea de otra.
pub async fn resumed<B: Backend>(
    state: &Arc<State<B>>,
    session: SessionId,
    workspace: &Path,
) -> Result<String, String> {
    build(state, session, workspace, RESUMED).await
}

const CLEARED: &str = "El contexto de esta sesión se limpió: la conversación anterior ya no está aquí. Esto es lo que sigue valiendo; lee lo que necesites antes de editar.";
const RESUMED: &str = "Retomas una tarea que quedó a medias en otra sesión, sin su conversación. Esto es lo que se sabe; revisa el estado de los archivos antes de seguir y no repitas lo hecho.";

async fn build<B: Backend>(
    state: &Arc<State<B>>,
    session: SessionId,
    workspace: &Path,
    head: &str,
) -> Result<String, String> {
    let mut out = Vec::new();
    let mut defining = false;
    let mut batch = None;
    if let Some(flow) = state.sessions.flow(session) {
        let f = flow.lock().unwrap_or_else(PoisonError::into_inner);
        defining = f.defining();
        batch = f.batch().map(merlin_flow::batch::intro);
    }
    let in_batch = batch.is_some();
    match batch {
        Some(text) => out.push(text),
        None => out.extend(task(&events(state, session).await?)),
    }
    if defining && !in_batch {
        out.push(merlin_core::DEFINE.to_owned());
    }
    out.extend(work(state, workspace).await);
    if !out.is_empty() {
        out.insert(0, head.to_owned());
    }
    Ok(out.join("\n\n"))
}

async fn events<B: Backend>(state: &State<B>, session: SessionId) -> Result<Vec<Event>, String> {
    let stored = state
        .store
        .read(session, Offset(0), usize::MAX)
        .await
        .map_err(|e| e.to_string())?;
    Ok(stored
        .iter()
        .filter(|e| KINDS.contains(&e.kind.as_str()))
        .filter_map(|e| Event::decode(&e.payload).ok())
        .collect())
}

/// El issue, sus criterios acordados y el PR, si hay. Un `/clear todo` los
/// olvida: solo cuenta lo que vino después.
fn task(events: &[Event]) -> Vec<String> {
    let from = events
        .iter()
        .rposition(|e| {
            matches!(
                e,
                Event::ContextCleared {
                    kept_task: false,
                    ..
                }
            )
        })
        .map_or(0, |i| i + 1);
    let events = &events[from..];
    let mut out = Vec::new();
    let mut body = "";
    let issue = events.iter().rev().find_map(|e| match e {
        Event::IssueLoaded {
            repo,
            number,
            title,
            url,
            body,
        } => Some((repo, *number, title, url, body.as_deref().unwrap_or(""))),
        _ => None,
    });
    if let Some((repo, number, title, url, b)) = issue {
        body = b;
        out.push(merlin_core::issue_text(number, repo, title, url, b));
    }
    for e in events.iter().rev() {
        match e {
            Event::CriteriaAgreed {
                criteria,
                scope,
                decisions,
                ..
            } => {
                let mut text = Vec::new();
                // Una HU refinada ya los trae en el cuerpo.
                if !criteria.iter().all(|c| body.contains(c.as_str())) {
                    text.push("Criterios acordados con la persona (mandan sobre el issue):".into());
                    text.extend(criteria.iter().zip(1..).map(|(c, n)| format!("{n}. {c}")));
                }
                if !scope.is_empty() {
                    text.push(format!("Alcance: {scope}"));
                }
                text.extend(decisions.iter().map(|d| format!("Decisión: {d}")));
                if !text.is_empty() {
                    out.push(text.join("\n"));
                }
                break;
            }
            Event::CriteriaSkipped { reason, .. } => {
                out.push(format!(
                    "La persona saltó el refinamiento ({reason}): valen los criterios del issue."
                ));
                break;
            }
            _ => {}
        }
    }
    if let Some(Event::PullRequestOpened { number, url, .. }) = events
        .iter()
        .rev()
        .find(|e| matches!(e, Event::PullRequestOpened { .. }))
    {
        out.push(format!("Ya abriste el PR #{number}: {url}"));
    }
    out
}

/// La rama y los archivos que cambian contra su base. `None` fuera de un
/// repo.
async fn work<B: Backend>(state: &Arc<State<B>>, workspace: &Path) -> Option<String> {
    let branch = state
        .backend
        .tree(workspace)
        .ok()?
        .current_branch()
        .await
        .ok()??;
    let files = crate::review::changed_files(state, workspace).await;
    let mut out = format!("Estás en la rama `{branch}`.");
    if files.is_empty() {
        out.push_str(" Todavía no hay archivos cambiados contra la base.");
        return Some(out);
    }
    out.push_str(" Archivos cambiados contra la base, con commit o sin él:");
    for f in files.iter().take(SHOW_FILES) {
        out.push_str("\n- ");
        out.push_str(f);
    }
    if files.len() > SHOW_FILES {
        out.push_str(&format!("\n- … y {} más", files.len() - SHOW_FILES));
    }
    Some(out)
}

/// Limpia el contexto de la sesión en pausa y deja que el turno siga.
pub async fn clear_paused<B: Backend>(
    state: &Arc<State<B>>,
    session: SessionId,
) -> Result<(), String> {
    let workspace = state.sessions.workspace(session)?;
    let text = brief(state, session, &workspace).await?;
    state
        .sessions
        .resolve_pause(session, session::PauseReply::Clear(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_domain::TurnId;

    fn issue(n: u64, body: &str) -> Event {
        Event::IssueLoaded {
            repo: "o/r".into(),
            number: n,
            title: "T".into(),
            url: "u".into(),
            body: Some(body.into()),
        }
    }

    fn agreed(c: &str) -> Event {
        Event::CriteriaAgreed {
            criteria: vec![c.into()],
            scope: "solo la CLI".into(),
            decisions: vec![],
            issue: Some(1),
            approved_by: "yo".into(),
            at: 0,
        }
    }

    fn cleared(kept_task: bool) -> Event {
        Event::ContextCleared {
            turn: TurnId::new(1),
            before: 1,
            after: 1,
            kept_task,
        }
    }

    #[test]
    fn issue_con_el_ultimo_acuerdo() {
        let t = task(&[
            issue(1, "cuerpo"),
            agreed("viejo"),
            agreed("nuevo"),
            cleared(true),
        ])
        .join("\n");
        assert!(
            t.contains("issue #1 de o/r: T") && t.contains("cuerpo"),
            "{t}"
        );
        assert!(t.contains("1. nuevo") && !t.contains("viejo"), "{t}");
        assert!(t.contains("Alcance: solo la CLI"), "{t}");
        // Los que ya están en el cuerpo no se repiten.
        let t = task(&[issue(1, "- [ ] nuevo"), agreed("nuevo")]).join("\n");
        assert_eq!(t.matches("nuevo").count(), 1, "{t}");
    }

    #[test]
    fn clear_todo_olvida_lo_de_antes() {
        assert!(task(&[issue(1, "c"), agreed("x"), cleared(false), cleared(true)]).is_empty());
    }
}
