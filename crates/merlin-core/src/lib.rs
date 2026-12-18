//! Núcleo de merlin: el loop del agente sobre los puertos.
//!
//! Un turno: el usuario pide algo; el modelo responde; si pide tools, la
//! política decide (permitir, preguntar o denegar), las aprobadas corren en
//! paralelo y sus resultados vuelven al modelo; así hasta que responde sin
//! tools o se agotan los pasos. Cada hecho queda como `Event` en el store
//! antes de mostrarse: el store es la fuente de verdad.
//!
//! El núcleo no depende de un runtime: los adaptadores hacen su trabajo
//! bloqueante en hilos propios y los futuros se pueden manejar con cualquier
//! ejecutor (la CLI usa `pollster`).

mod agent;
mod clock;
mod context;
mod issue;

pub use agent::{
    Agent, AgentConfig, AgentDeps, ApprovalRequest, Approver, CoreError, Observer, PauseOffer,
    Stored, TurnOutcome,
};
mod profile_assist;
mod profile_edit;
mod refine;
mod repo;
pub use clock::{SystemClock, UlidGen};
pub use context::{AGENTS_FILE, MAX_GUIDE_BYTES, system_blocks};
pub use issue::{IssueError, IssueStart, branch_kind, start_from_issue};
pub use profile_assist::propose as propose_git_section;
pub use profile_edit::{GitSection, save_git};
pub use refine::{Refined, preview as preview_refined, refine_issue};
pub use repo::{REPO_CONFIG, RepoConfigError, git_profile, repo_policy, repo_work_window};
