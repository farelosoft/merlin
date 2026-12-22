//! `merlin-ports`: los puertos de merlin.
//!
//! Cada puerto es un trait por **capacidad** (no por proveedor): el núcleo habla
//! con `ModelPort` o `CodeHost`, nunca con "Anthropic" o "GitHub". Los adaptadores
//! viven en sus propios crates e implementan uno o más puertos.
//!
//! Convenciones:
//! - Métodos asíncronos como `fn … -> impl Future<Output = …> + Send`: el núcleo
//!   corre en tokio multi-hilo y necesita futures `Send`. Los adaptadores pueden
//!   implementarlos con `async fn` normal.
//! - Un solo tipo de error, [`PortError`], para que el núcleo aplique la misma
//!   política de reintentos a cualquier adaptador.
//! - La clase de permiso de cada operación la fija el puerto (constantes `*_CLASS`).
//! - Con la feature `test-support`: fakes en memoria ([`fakes`]) y suites de
//!   contrato ([`contract`]) que todo adaptador nuevo debe pasar.

mod artifacts;
mod catalog;
mod change;
mod code_host;
mod config;
mod error;
mod events;
mod issue_tracker;
mod model;
mod projects;
mod sandbox;
mod tasks;
mod time;
mod tool;
mod working_tree;

#[cfg(feature = "test-support")]
pub mod contract;
#[cfg(feature = "test-support")]
pub mod fakes;

pub use artifacts::{ArtifactChunk, ArtifactStore};
pub use catalog::{ModelCatalog, ProviderCatalog};
pub use change::{
    ChangeBase, ChangeRequest, ChangeSnapshot, ChangeSource, DEFAULT_BASES, EmptyTreeReason,
    READ_CHANGES_CLASS, UntrackedFile,
};
pub use code_host::{
    CI_RERUN_CLASS, CheckConclusion, CheckRun, CheckStatus, CiProvider, CodeHost, NewPullRequest,
    OPEN_PR_CLASS, PUSH_CLASS, PullRequest, RepoRef,
};
pub use config::ConfigStore;
pub use error::PortError;
pub use events::{EventStore, Offset, StoredEvent};
pub use issue_tracker::{Issue, IssueTracker, IssueUpdate, READ_ISSUE_CLASS, UPDATE_ISSUE_CLASS};
pub use model::{
    Block, Capabilities, Content, LEGACY_SIGNER, Message, ModelEvent, ModelInfo, ModelPort,
    ModelRequest, ModelResponse, ModelSink, Role, StopReason, ToolSpec, seal, unseal,
};
pub use projects::ProjectStore;
pub use sandbox::{Access, Command, ExecOutput, NetworkAccess, Sandbox};
pub use tasks::TaskStore;
pub use time::{Clock, IdGen, UnixMillis};
pub use tool::{ArtifactId, ToolContext, ToolOutput, ToolPort};
pub use working_tree::{BRANCH_CLASS, BranchSwitch, Commit, GitAuth, WorkingTree};
