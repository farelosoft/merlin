//! Tareas (ADR-0009): la unidad de trabajo. Una tarea nace de un issue,
//! agrupa sus sesiones y sobrevive a cualquiera de ellas.

use serde::{Deserialize, Serialize};

/// Lo que se guarda de una tarea.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    /// [`task_id`]: la misma siempre que se abra el mismo issue.
    pub id: String,
    /// Nombre del proyecto registrado, si la carpeta está en uno.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub issue: u64,
    pub title: String,
    pub url: String,
    pub branch: String,
    /// La carpeta donde se trabaja.
    pub workspace: String,
    pub state: TaskState,
    /// Número y enlace de su PR.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<(u64, String)>,
    /// Último cambio, ms Unix.
    pub updated: u64,
}

/// El estado que se guarda. «En curso» y «pausada» no se guardan: dependen
/// de si hay un agente vivo ([`TaskStatus::of`]), así un daemon que se cae
/// no deja una tarea «en curso» para siempre.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Open,
    InReview,
    Done,
    Dropped,
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskState::Open => "open",
            TaskState::InReview => "in_review",
            TaskState::Done => "done",
            TaskState::Dropped => "dropped",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Open, Self::InReview, Self::Done, Self::Dropped]
            .into_iter()
            .find(|t| t.as_str() == s)
    }
}

/// El estado que ve la persona.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    /// Tiene un agente vivo.
    Active,
    /// Sin agente: se retoma cuando la persona quiera.
    Paused,
    /// Con el PR abierto.
    InReview,
    Done,
    Dropped,
}

impl TaskStatus {
    pub fn of(state: TaskState, live: bool) -> Self {
        match state {
            TaskState::Open if live => Self::Active,
            TaskState::Open => Self::Paused,
            TaskState::InReview => Self::InReview,
            TaskState::Done => Self::Done,
            TaskState::Dropped => Self::Dropped,
        }
    }

    /// Terminada: no se muestra entre lo pendiente.
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Done | Self::Dropped)
    }
}

/// Un cambio sobre una tarea guardada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskChange {
    State(TaskState),
    /// Se abrió (o actualizó) su PR: pasa a revisión.
    PullRequest {
        number: u64,
        url: String,
    },
}

/// Identidad de la tarea del issue `issue` de `repo` (`dueño/nombre`).
pub fn task_id(repo: &str, issue: u64) -> String {
    format!("{repo}#{issue}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sin_agente_vivo_una_tarea_abierta_esta_pausada() {
        assert_eq!(TaskStatus::of(TaskState::Open, true), TaskStatus::Active);
        assert_eq!(TaskStatus::of(TaskState::Open, false), TaskStatus::Paused);
        for live in [true, false] {
            assert_eq!(
                TaskStatus::of(TaskState::InReview, live),
                TaskStatus::InReview
            );
            assert!(TaskStatus::of(TaskState::Done, live).is_closed());
        }
    }

    #[test]
    fn el_estado_guardado_va_y_vuelve() {
        for s in [
            TaskState::Open,
            TaskState::InReview,
            TaskState::Done,
            TaskState::Dropped,
        ] {
            assert_eq!(TaskState::parse(s.as_str()), Some(s));
        }
        assert_eq!(TaskState::parse("x"), None);
    }
}
