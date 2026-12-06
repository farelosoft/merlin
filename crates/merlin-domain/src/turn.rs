//! Un turno: una petición del usuario y los pasos del agente hasta responder.

use crate::{DomainError, ToolCall, ToolCallId, ToolCallState, TurnId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnFailure {
    /// Se alcanzó `max_steps` sin terminar.
    StepLimit,
    /// Error del modelo o del harness (mensaje redactado).
    Error(String),
}

/// Estado persistente del turno.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum TurnState {
    Open,
    Finished,
    Cancelled,
    Failed(TurnFailure),
}

/// Fase visible de un turno abierto; se deriva de sus tool calls (no se guarda).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnPhase {
    Running,
    AwaitingApproval,
    /// Llegó al 85 % de la ventana de trabajo y espera que alguien decida
    /// si sigue (ADR-0008).
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub id: TurnId,
    pub max_steps: u32,
    steps: u32,
    state: TurnState,
    calls: Vec<ToolCall>,
    #[serde(default)]
    paused: bool,
}

impl Turn {
    pub(crate) fn new(id: TurnId, max_steps: u32) -> Self {
        Self {
            id,
            max_steps,
            steps: 0,
            state: TurnState::Open,
            calls: Vec::new(),
            paused: false,
        }
    }

    pub fn state(&self) -> &TurnState {
        &self.state
    }
    pub fn steps(&self) -> u32 {
        self.steps
    }
    pub fn tool_calls(&self) -> &[ToolCall] {
        &self.calls
    }
    pub fn is_open(&self) -> bool {
        self.state == TurnState::Open
    }

    /// `None` si el turno ya terminó.
    pub fn phase(&self) -> Option<TurnPhase> {
        if !self.is_open() {
            return None;
        }
        if self.paused {
            return Some(TurnPhase::Paused);
        }
        let waiting = self
            .calls
            .iter()
            .any(|c| *c.state() == ToolCallState::AwaitingApproval);
        Some(if waiting {
            TurnPhase::AwaitingApproval
        } else {
            TurnPhase::Running
        })
    }

    pub fn call(&self, id: ToolCallId) -> Option<&ToolCall> {
        self.calls.iter().find(|c| c.id == id)
    }

    fn ensure_open(&self) -> Result<(), DomainError> {
        if self.is_open() {
            Ok(())
        } else {
            Err(DomainError::TurnClosed(self.id))
        }
    }

    fn call_mut(&mut self, id: ToolCallId) -> Result<&mut ToolCall, DomainError> {
        self.ensure_open()?;
        self.calls
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or(DomainError::UnknownToolCall(id))
    }

    /// Pausa el turno por la ventana de trabajo: no da otro paso hasta
    /// [`Turn::resume`] (o hasta cerrarse).
    pub fn pause(&mut self) -> Result<(), DomainError> {
        self.ensure_open()?;
        self.paused = true;
        Ok(())
    }

    pub fn resume(&mut self) -> Result<(), DomainError> {
        self.ensure_open()?;
        self.paused = false;
        Ok(())
    }

    /// Una llamada al modelo. Al pasar `max_steps` el turno falla con `StepLimit`.
    pub fn begin_step(&mut self) -> Result<u32, DomainError> {
        self.ensure_open()?;
        if self.paused {
            return Err(DomainError::TurnPaused(self.id));
        }
        if self.steps >= self.max_steps {
            self.close(TurnState::Failed(TurnFailure::StepLimit));
            return Err(DomainError::StepLimit(self.max_steps));
        }
        self.steps += 1;
        Ok(self.steps)
    }

    pub(crate) fn push_call(&mut self, call: ToolCall) -> Result<(), DomainError> {
        self.ensure_open()?;
        self.calls.push(call);
        Ok(())
    }

    /// Decisión humana sobre una tool call en `AwaitingApproval`.
    pub fn resolve_approval(&mut self, id: ToolCallId, approve: bool) -> Result<(), DomainError> {
        self.call_mut(id)?.resolve(approve)
    }

    /// Solo arranca desde `Approved`: esta es la regla "nada corre sin aprobación".
    pub fn start_call(&mut self, id: ToolCallId) -> Result<(), DomainError> {
        self.call_mut(id)?.start()
    }

    pub fn finish_call(
        &mut self,
        id: ToolCallId,
        result: Result<(), String>,
    ) -> Result<(), DomainError> {
        self.call_mut(id)?.finish(result)
    }

    /// Termina el turno. Exige que todas las tool calls hayan terminado.
    pub fn finish(&mut self) -> Result<(), DomainError> {
        self.ensure_open()?;
        let pending = self
            .calls
            .iter()
            .filter(|c| !c.state().is_terminal())
            .count();
        if pending > 0 {
            return Err(DomainError::PendingToolCalls(pending));
        }
        self.close(TurnState::Finished);
        Ok(())
    }

    /// Falla el turno (error del modelo o del harness). Cancela lo pendiente.
    pub fn fail(&mut self, reason: String) -> Result<(), DomainError> {
        self.ensure_open()?;
        self.close(TurnState::Failed(TurnFailure::Error(reason)));
        Ok(())
    }

    /// Cancela el turno: las tool calls no terminadas pasan a `Failed(Cancelled)`.
    pub fn cancel(&mut self) -> Result<(), DomainError> {
        self.ensure_open()?;
        self.close(TurnState::Cancelled);
        Ok(())
    }

    fn close(&mut self, to: TurnState) {
        self.paused = false;
        for c in &mut self.calls {
            c.cancel();
        }
        self.state = to;
    }
}
