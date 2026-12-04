//! Eventos v1 de merlin.
//!
//! Son la fuente de verdad de una sesión: el store los guarda en orden y
//! cualquier frontend (CLI, TUI, web) puede reconstruir la sesión desde ellos.
//!
//! - **Persistencia:** JSON (legible con `sqlite3`).
//! - **Socket del daemon:** ver [`wire`]. Los mensajes de control van en
//!   MessagePack y los eventos viajan con los mismos bytes JSON del store.
//! - **Deltas compactados:** los `TextDelta` del streaming no se guardan; se
//!   guarda la respuesta completa de cada paso (`ModelResponded`).
//! - **Evolución:** `#[non_exhaustive]` y campos nuevos siempre opcionales
//!   (`#[serde(default)]`), para que un binario viejo lea eventos nuevos.

pub mod wire;

use merlin_domain::{Decision, PermissionClass, ToolCallId, TurnId, TurnState, Usage};
use merlin_ports::{ArtifactId, Content, StopReason};
use serde::{Deserialize, Serialize};

/// Versión mayor del protocolo. Cambia solo con cambios incompatibles.
pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Event {
    SessionStarted {
        protocol: u32,
        workspace: String,
        provider: String,
        model: String,
    },
    TurnStarted {
        turn: TurnId,
        prompt: String,
    },
    /// Un paso del modelo terminado (respuesta completa, con firmas).
    ModelResponded {
        turn: TurnId,
        step: u32,
        content: Vec<Content>,
        stop: StopReason,
        usage: Usage,
    },
    /// Error reintentable del modelo: se espera `wait_ms` y se repite el paso.
    ModelRetry {
        turn: TurnId,
        attempt: u32,
        error: String,
        wait_ms: u64,
    },
    ToolCallProposed {
        turn: TurnId,
        call: ToolCallId,
        /// Id que asignó el proveedor; enlaza con el `ToolUse` de la respuesta.
        tool_use_id: String,
        tool: String,
        class: PermissionClass,
        args_json: String,
        paths: Vec<String>,
        decision: Decision,
    },
    ApprovalResolved {
        call: ToolCallId,
        approved: bool,
    },
    ToolCallFinished {
        call: ToolCallId,
        tool_use_id: String,
        /// Lo que vio el modelo (la salida o el motivo del rechazo).
        head: String,
        #[serde(default)]
        artifact: Option<ArtifactId>,
        total_bytes: u64,
        is_error: bool,
    },
    TurnFinished {
        turn: TurnId,
        state: TurnState,
        usage: Usage,
    },
}

impl Event {
    /// Nombre estable del evento: columna `kind` del store, para filtrar sin
    /// deserializar.
    pub fn kind(&self) -> &'static str {
        match self {
            Event::SessionStarted { .. } => "SessionStarted",
            Event::TurnStarted { .. } => "TurnStarted",
            Event::ModelResponded { .. } => "ModelResponded",
            Event::ModelRetry { .. } => "ModelRetry",
            Event::ToolCallProposed { .. } => "ToolCallProposed",
            Event::ApprovalResolved { .. } => "ApprovalResolved",
            Event::ToolCallFinished { .. } => "ToolCallFinished",
            Event::TurnFinished { .. } => "TurnFinished",
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        serde_json::to_vec(self).map_err(|e| ProtocolError(e.to_string()))
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        serde_json::from_slice(bytes).map_err(|e| ProtocolError(e.to_string()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("evento inválido: {0}")]
pub struct ProtocolError(String);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ida_y_vuelta_y_kind_coincide_con_el_tag() {
        let events = [
            Event::SessionStarted {
                protocol: PROTOCOL_VERSION,
                workspace: "/ws".into(),
                provider: "gemini".into(),
                model: "gemini-4-hydrogen".into(),
            },
            Event::ToolCallProposed {
                turn: TurnId::new(1),
                call: ToolCallId::new(2),
                tool_use_id: "call_1".into(),
                tool: "fs.read".into(),
                class: PermissionClass::Read,
                args_json: r#"{"path":"a"}"#.into(),
                paths: vec!["a".into()],
                decision: Decision::Allow,
            },
            Event::TurnFinished {
                turn: TurnId::new(1),
                state: TurnState::Finished,
                usage: Usage::default(),
            },
        ];
        for ev in events {
            let bytes = ev.encode().expect("encode");
            let json: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
            let tag = json["type"].as_str().expect("type").replace('_', "");
            assert_eq!(tag, ev.kind().to_lowercase());
            assert_eq!(Event::decode(&bytes).expect("decode"), ev);
        }
    }

    #[test]
    fn tolera_campos_nuevos() {
        let ev = Event::decode(
            br#"{"type":"approval_resolved","call":3,"approved":true,"campo_futuro":1}"#,
        )
        .expect("decode");
        assert_eq!(
            ev,
            Event::ApprovalResolved {
                call: ToolCallId::new(3),
                approved: true
            }
        );
        assert!(Event::decode(b"{}").is_err());
    }
}
