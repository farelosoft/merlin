//! Ciclo de vida de una tool call.
//!
//! ```text
//! (política) ─┬─ Allow ─► Approved(Policy) ─► Running ─► Done | Failed
//!             ├─ Ask ───► AwaitingApproval ─┬─► Approved(Human) ─► …
//!             │                              └─► Denied(Human)
//!             └─ Deny ──► Denied(Policy)
//! ```
//! La única entrada a `Running` es desde `Approved`.

use crate::{DomainError, PermissionClass, ToolCallId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovedBy {
    Policy,
    Human,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeniedBy {
    Policy,
    Human,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolFailure {
    /// El turno se canceló antes de que terminara. Matar el proceso es tarea del sandbox.
    Cancelled,
    /// La tool falló; el mensaje ya viene redactado (sin secretos).
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum ToolCallState {
    AwaitingApproval,
    Approved(ApprovedBy),
    Denied(DeniedBy),
    Running,
    Done,
    Failed(ToolFailure),
}

impl ToolCallState {
    pub fn name(&self) -> &'static str {
        match self {
            ToolCallState::AwaitingApproval => "awaiting_approval",
            ToolCallState::Approved(_) => "approved",
            ToolCallState::Denied(_) => "denied",
            ToolCallState::Running => "running",
            ToolCallState::Done => "done",
            ToolCallState::Failed(_) => "failed",
        }
    }

    /// No admite más transiciones.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            ToolCallState::Denied(_) | ToolCallState::Done | ToolCallState::Failed(_)
        )
    }
}

/// Una tool call. Los argumentos se guardan como JSON opaco: el dominio no los interpreta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: ToolCallId,
    pub tool: String,
    pub class: PermissionClass,
    pub args_json: String,
    state: ToolCallState,
}

impl ToolCall {
    pub(crate) fn new(
        id: ToolCallId,
        tool: String,
        class: PermissionClass,
        args_json: String,
        state: ToolCallState,
    ) -> Self {
        Self {
            id,
            tool,
            class,
            args_json,
            state,
        }
    }

    pub fn state(&self) -> &ToolCallState {
        &self.state
    }

    fn go(&mut self, to: ToolCallState, allowed: bool) -> Result<(), DomainError> {
        if !allowed {
            return Err(DomainError::InvalidToolTransition {
                id: self.id,
                from: self.state.name(),
                to: to.name(),
            });
        }
        self.state = to;
        Ok(())
    }

    pub(crate) fn resolve(&mut self, approve: bool) -> Result<(), DomainError> {
        let ok = self.state == ToolCallState::AwaitingApproval;
        let to = if approve {
            ToolCallState::Approved(ApprovedBy::Human)
        } else {
            ToolCallState::Denied(DeniedBy::Human)
        };
        self.go(to, ok)
    }

    pub(crate) fn start(&mut self) -> Result<(), DomainError> {
        let ok = matches!(self.state, ToolCallState::Approved(_));
        self.go(ToolCallState::Running, ok)
    }

    pub(crate) fn finish(&mut self, result: Result<(), String>) -> Result<(), DomainError> {
        let ok = self.state == ToolCallState::Running;
        let to = match result {
            Ok(()) => ToolCallState::Done,
            Err(e) => ToolCallState::Failed(ToolFailure::Error(e)),
        };
        self.go(to, ok)
    }

    /// Cancelación: todo lo no terminal pasa a `Failed(Cancelled)`.
    pub(crate) fn cancel(&mut self) {
        if !self.state.is_terminal() {
            self.state = ToolCallState::Failed(ToolFailure::Cancelled);
        }
    }
}
