//! Capacidades de alojamiento de código y CI (GitHub en v0.1).
//!
//! Commit y ramas locales son git (adaptador local); aquí solo lo remoto.

use crate::PortError;
use merlin_domain::PermissionClass;
use serde::{Deserialize, Serialize};
use std::future::Future;

/// Empujar una rama al remoto. Nunca forzado: ese caso no existe en el puerto.
pub const PUSH_CLASS: PermissionClass = PermissionClass::Write;
/// Abrir un PR publica trabajo hacia otras personas.
pub const OPEN_PR_CLASS: PermissionClass = PermissionClass::Write;
/// Re-ejecutar CI consume recursos compartidos.
pub const CI_RERUN_CLASS: PermissionClass = PermissionClass::Write;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RepoRef {
    pub owner: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewPullRequest {
    pub head: String,
    pub base: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    pub head: String,
    pub head_sha: String,
    pub open: bool,
}

pub trait CodeHost: Send + Sync {
    /// Empuja `branch` local al remoto (crea o avanza; nunca reescribe historia).
    fn push(
        &self,
        repo: &RepoRef,
        branch: &str,
    ) -> impl Future<Output = Result<String, PortError>> + Send;

    fn open_pull_request(
        &self,
        repo: &RepoRef,
        pr: &NewPullRequest,
    ) -> impl Future<Output = Result<PullRequest, PortError>> + Send;

    /// PR abierto cuya rama es `head`, si existe (para no duplicar).
    fn find_pull_request(
        &self,
        repo: &RepoRef,
        head: &str,
    ) -> impl Future<Output = Result<Option<PullRequest>, PortError>> + Send;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Queued,
    InProgress,
    Completed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckConclusion {
    Success,
    Failure,
    Cancelled,
    Skipped,
    TimedOut,
    Neutral,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRun {
    pub id: u64,
    pub name: String,
    pub status: CheckStatus,
    pub conclusion: Option<CheckConclusion>,
}

impl CheckRun {
    pub fn is_failed(&self) -> bool {
        matches!(
            self.conclusion,
            Some(CheckConclusion::Failure | CheckConclusion::TimedOut | CheckConclusion::Cancelled)
        )
    }
}

pub trait CiProvider: Send + Sync {
    fn checks(
        &self,
        repo: &RepoRef,
        sha: &str,
    ) -> impl Future<Output = Result<Vec<CheckRun>, PortError>> + Send;

    /// Cola del log de un check fallido (los últimos `max_bytes`), ya redactado.
    fn failed_log(
        &self,
        repo: &RepoRef,
        check_id: u64,
        max_bytes: usize,
    ) -> impl Future<Output = Result<String, PortError>> + Send;

    fn rerun(
        &self,
        repo: &RepoRef,
        check_id: u64,
    ) -> impl Future<Output = Result<(), PortError>> + Send;
}
