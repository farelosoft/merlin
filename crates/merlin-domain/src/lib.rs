//! `merlin-domain`: el núcleo de merlin.
//!
//! Tipos y reglas puras: no hay I/O, reloj ni generación de ids aquí. El tiempo y
//! los ids entran desde fuera (puertos `Clock` e `IdGen` en `merlin-ports`), así
//! todo es determinista y se prueba sin mocks.
//!
//! Invariantes que este crate garantiza por construcción:
//! - Una sesión tiene a lo sumo un turno abierto.
//! - Ninguna tool corre sin aprobación (de la política o humana).
//! - `Destructive` nunca se aprueba sola: siempre pregunta o se niega.
//! - Un turno no supera su límite de pasos.
//! - Un `Finding` siempre trae `archivo:línea` y una falla observable.

mod budget;
pub mod criteria;
mod error;
pub mod evidence;
mod finding;
pub mod git_template;
mod ids;
pub mod melba;
mod permission;
mod project;
pub mod redact;
pub mod refine;
mod session;
pub mod settings;
mod task;
mod tool_call;
mod turn;
mod usage;

pub use budget::{ContextBudget, Section, SectionStatus};
pub use error::DomainError;
pub use finding::{Finding, FindingError, Location, Severity};
pub use git_template::{Enforce, GitProfile, slugify};
pub use ids::{SessionId, ToolCallId, TurnId};
pub use permission::{
    Decision, HUMAN_ONLY, PathPattern, PermissionClass, PermissionPolicy, Rule, ToolRequest,
};
pub use project::{Project, project_name};
pub use redact::redact;
pub use session::Session;
pub use settings::{Settings, WorkWindow, work_window};
pub use task::{Task, TaskChange, TaskState, TaskStatus, task_id};
pub use tool_call::{ApprovedBy, DeniedBy, ToolCall, ToolCallState, ToolFailure};
pub use turn::{Turn, TurnFailure, TurnPhase, TurnState};
pub use usage::{
    MicroUsd, PRICE_KEY, PriceBook, PriceEntry, PriceError, Pricing, Spend, Usage, format_usd,
    parse_price_value, parse_usd_per_mtok, price_key, price_value,
};
