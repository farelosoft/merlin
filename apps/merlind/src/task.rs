//! Tareas del daemon (ADR-0009): la de cada issue, su estado para la lista
//! y retomarla en una sesión nueva sin la conversación vieja.

use crate::State;
use crate::backend::Backend;
use crate::session::{self, Intro};
use merlin_domain::{SessionId, Task, TaskChange, TaskState, TaskStatus, evidence};
use merlin_ports::{Clock, EventStore, Offset, PortError, TaskStore, WorkingTree};
use merlin_protocol::Event;
use merlin_protocol::wire::{SessionInfo, TaskInfo};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Lo que se copia de la sesión anterior a la que retoma: en qué trabaja.
fn carries(e: &Event) -> bool {
    matches!(
        e,
        Event::IssueLoaded { .. }
            | Event::BranchCreated { .. }
            | Event::CriteriaAgreed { .. }
            | Event::CriteriaSkipped { .. }
            | Event::PullRequestOpened { .. }
    )
}

/// Las tareas con su estado y su sesión, para `Sessions`. `sessions` va de
/// la más reciente a la más vieja.
pub async fn list<B>(
    state: &State<B>,
    sessions: &[SessionInfo],
) -> Result<Vec<TaskInfo>, PortError> {
    Ok(state
        .store
        .tasks()
        .await?
        .into_iter()
        .map(|task| {
            let mine = || {
                sessions
                    .iter()
                    .filter(|s| s.task.as_deref() == Some(&task.id))
            };
            let session = mine().find(|s| s.live).or_else(|| mine().next());
            TaskInfo {
                status: TaskStatus::of(task.state, session.is_some_and(|s| s.live)),
                session: session.map(|s| s.session),
                sessions: u32::try_from(mine().count()).unwrap_or(u32::MAX),
                task,
            }
        })
        .collect())
}

/// Las sesiones de la tarea, de la más reciente a la más vieja.
async fn sessions_of<B>(state: &State<B>, id: &str) -> Result<Vec<SessionId>, String> {
    let err = |e: PortError| e.to_string();
    let mut out = Vec::new();
    for s in state.store.sessions().await.map_err(err)? {
        let first = state.store.read(s, Offset(0), 1).await.map_err(err)?;
        if let Some(Ok(Event::SessionStarted { task: Some(t), .. })) =
            first.first().map(|e| Event::decode(&e.payload))
            && t == id
        {
            out.push(s);
        }
    }
    Ok(out)
}

/// La sesión de la tarea con agente vivo, si hay. Volver a una tarea hecha
/// o descartada la reabre: si no, su sesión no saldría en la lista.
pub async fn enter_live<B>(state: &State<B>, task: &Task) -> Result<Option<SessionId>, String> {
    let live = sessions_of(state, &task.id)
        .await?
        .into_iter()
        .find(|s| state.sessions.is_live(*s));
    if live.is_some() && matches!(task.state, TaskState::Done | TaskState::Dropped) {
        set_state(state, &task.id, TaskState::Open).await?;
    }
    Ok(live)
}

/// La tarea guardada, si existe.
pub async fn find<B>(state: &State<B>, id: &str) -> Result<Option<Task>, String> {
    Ok(state
        .store
        .tasks()
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|t| t.id == id))
}

/// Cambia el estado que pidió la persona y avisa a quien mira la lista.
pub async fn set_state<B>(state: &State<B>, id: &str, to: TaskState) -> Result<(), String> {
    change(state, id, &TaskChange::State(to)).await
}

pub async fn change<B>(state: &State<B>, id: &str, change: &TaskChange) -> Result<(), String> {
    let now = merlin_core::SystemClock.now().0;
    let found = state
        .store
        .change_task(id, change, now)
        .await
        .map_err(|e| e.to_string())?;
    if !found {
        return Err(format!("no existe la tarea {id}"));
    }
    state.touch();
    Ok(())
}

/// Lo que hace falta para seguir una tarea en una sesión nueva.
#[derive(Debug)]
pub struct Resume {
    /// Eventos de la sesión nueva: en qué trabaja.
    pub intro: Intro,
    /// La HU quedó sin acordar: sigue en Definir.
    pub defining: bool,
    /// Cómo terminó la última corrida de tests, para el resumen.
    pub tests: Option<String>,
}

/// Junta lo que dejaron las sesiones de la tarea. `None` si ninguna llegó a
/// cargar el issue: se empieza desde él, como la primera vez.
pub async fn gather<B>(state: &State<B>, id: &str) -> Result<Option<Resume>, String> {
    let mut tests = None;
    for s in sessions_of(state, id).await? {
        let events: Vec<Event> = state
            .store
            .read(s, Offset(0), usize::MAX)
            .await
            .map_err(|e| e.to_string())?
            .iter()
            .filter_map(|e| Event::decode(&e.payload).ok())
            .collect();
        if tests.is_none() {
            tests = last_tests(&events);
        }
        if !events
            .iter()
            .any(|e| matches!(e, Event::IssueLoaded { .. }))
        {
            continue;
        }
        let defining = !events.iter().any(|e| {
            matches!(
                e,
                Event::CriteriaAgreed { .. } | Event::CriteriaSkipped { .. }
            )
        });
        let events: Vec<Event> = events.into_iter().filter(carries).collect();
        return Ok(Some(Resume {
            intro: Intro {
                events: latest(events),
                prompt: None,
            },
            defining,
            tests,
        }));
    }
    Ok(None)
}

/// El último de cada tipo, en el orden en que pasaron: retomar varias veces
/// no acumula copias.
fn latest(events: Vec<Event>) -> Vec<Event> {
    let mut last = HashMap::new();
    for (i, e) in events.iter().enumerate() {
        last.insert(e.kind(), i);
    }
    events
        .into_iter()
        .enumerate()
        .filter(|(i, e)| last.get(e.kind()) == Some(i))
        .map(|(_, e)| e)
        .collect()
}

/// «La última corrida de tests terminó bien/mal: `comando`».
fn last_tests(events: &[Event]) -> Option<String> {
    let mut asked = HashMap::new();
    let mut calls = Vec::new();
    for e in events {
        match e {
            Event::ToolCallProposed {
                call,
                tool,
                args_json,
                ..
            } => {
                asked.insert(*call, (tool.as_str(), args_json.as_str()));
            }
            Event::ToolCallFinished { call, is_error, .. } => {
                if let Some((tool, args_json)) = asked.remove(call) {
                    calls.push(evidence::Call {
                        tool,
                        args_json,
                        ok: !is_error,
                    });
                }
            }
            _ => {}
        }
    }
    let (args, ok) = evidence::last_tests(&calls)?;
    let end = if ok { "terminó bien" } else { "falló" };
    Some(format!("La última corrida de tests {end}: {args}"))
}

/// Deja la carpeta en la rama de la tarea. Si ya está en ella, los cambios
/// sin commit son de la tarea y se quedan; si no, exige la carpeta limpia.
pub async fn checkout<T: WorkingTree>(tree: &T, branch: &str) -> Result<(), String> {
    let err = |e: PortError| e.to_string();
    if tree.current_branch().await.map_err(err)?.as_deref() == Some(branch) {
        return Ok(());
    }
    let untracked = tree.untracked().await.map_err(err)?;
    let dirty: Vec<String> = tree
        .dirty()
        .await
        .map_err(err)?
        .into_iter()
        .filter(|f| !untracked.contains(f))
        .collect();
    if !dirty.is_empty() {
        return Err(format!(
            "la carpeta está en otra rama y tiene cambios sin commit: {}. Haz commit o stash antes de retomar la tarea",
            dirty
                .iter()
                .take(10)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let base = tree.default_base().await.map_err(err)?;
    tree.switch_branch(branch, &base).await.map_err(err)?;
    Ok(())
}

/// Abre la tarea `id`: su sesión viva o una nueva que la retoma.
pub async fn open<B: Backend>(state: &Arc<State<B>>, id: &str) -> Result<SessionId, String> {
    let task = find(state, id)
        .await?
        .ok_or_else(|| format!("no existe la tarea {id}"))?;
    if let Some(s) = enter_live(state, &task).await? {
        return Ok(s);
    }
    session::resume(state, PathBuf::from(&task.workspace), None, task).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retomar_dos_veces_no_acumula_copias() {
        let branch = |n: &str| Event::BranchCreated {
            name: n.into(),
            base: "main".into(),
            existed: true,
        };
        let skip = Event::CriteriaSkipped {
            reason: "x".into(),
            issue: None,
        };
        let got = latest(vec![branch("a"), skip.clone(), branch("b")]);
        assert_eq!(got, [skip, branch("b")]);
    }
}
