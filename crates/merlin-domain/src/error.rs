use crate::{ToolCallId, TurnId};

/// Transición inválida en el modelo de sesión. Nunca hay `panic`: el llamador decide.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("ya hay un turno abierto ({0})")]
    TurnAlreadyOpen(TurnId),
    #[error("no hay turno abierto")]
    NoOpenTurn,
    #[error("el turno {0} ya terminó")]
    TurnClosed(TurnId),
    #[error("el turno alcanzó su límite de {0} pasos")]
    StepLimit(u32),
    #[error("la tool call {0} no existe en el turno")]
    UnknownToolCall(ToolCallId),
    #[error("la tool call {id} no puede pasar de {from} a {to}")]
    InvalidToolTransition {
        id: ToolCallId,
        from: &'static str,
        to: &'static str,
    },
    #[error("el turno tiene {0} tool calls sin terminar")]
    PendingToolCalls(usize),
    #[error("el turno {0} está en pausa: primero hay que decidir si sigue")]
    TurnPaused(TurnId),
    #[error("presupuesto de contexto inválido: {0}")]
    InvalidBudget(&'static str),
}
