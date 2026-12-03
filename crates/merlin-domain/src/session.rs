//! Sesión: secuencia de turnos sobre un workspace. Asigna los ids secuenciales.

use crate::{
    ApprovedBy, Decision, DeniedBy, DomainError, PermissionPolicy, SessionId, ToolCall, ToolCallId,
    ToolCallState, ToolRequest, Turn, TurnId,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: SessionId,
    turns: Vec<Turn>,
    next_call: u32,
}

impl Session {
    pub fn new(id: SessionId) -> Self {
        Self {
            id,
            turns: Vec::new(),
            next_call: 1,
        }
    }

    pub fn turns(&self) -> &[Turn] {
        &self.turns
    }

    pub fn open_turn(&self) -> Option<&Turn> {
        self.turns.last().filter(|t| t.is_open())
    }

    pub fn open_turn_mut(&mut self) -> Result<&mut Turn, DomainError> {
        self.turns
            .last_mut()
            .filter(|t| t.is_open())
            .ok_or(DomainError::NoOpenTurn)
    }

    /// Abre un turno. Falla si ya hay uno abierto.
    pub fn start_turn(&mut self, max_steps: u32) -> Result<TurnId, DomainError> {
        if let Some(t) = self.open_turn() {
            return Err(DomainError::TurnAlreadyOpen(t.id));
        }
        let n = u32::try_from(self.turns.len())
            .unwrap_or(u32::MAX)
            .saturating_add(1);
        let id = TurnId::new(n);
        self.turns.push(Turn::new(id, max_steps));
        Ok(id)
    }

    /// El modelo pide una tool. La política decide el estado inicial:
    /// `Allow → Approved(Policy)`, `Ask → AwaitingApproval`, `Deny → Denied(Policy)`.
    pub fn propose_tool(
        &mut self,
        policy: &PermissionPolicy,
        req: &ToolRequest<'_>,
        args_json: String,
    ) -> Result<(ToolCallId, Decision), DomainError> {
        let id = ToolCallId::new(self.next_call);
        let decision = policy.decide(req);
        let state = match decision {
            Decision::Allow => ToolCallState::Approved(ApprovedBy::Policy),
            Decision::Ask => ToolCallState::AwaitingApproval,
            Decision::Deny => ToolCallState::Denied(DeniedBy::Policy),
        };
        let call = ToolCall::new(id, req.tool.to_owned(), req.class, args_json, state);
        self.open_turn_mut()?.push_call(call)?;
        self.next_call = self.next_call.saturating_add(1);
        Ok((id, decision))
    }
}
