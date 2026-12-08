//! Capacidad de seguimiento de issues. En la v0.1 solo se lee un issue para
//! empezar una sesión desde él (ADR-0021); crear, comentar y mover estado
//! llegan en la v0.2.

use crate::{PortError, RepoRef};
use merlin_domain::PermissionClass;
use serde::{Deserialize, Serialize};
use std::future::Future;

/// Leer un issue no cambia nada.
pub const READ_ISSUE_CLASS: PermissionClass = PermissionClass::Read;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    /// Cuerpo en Markdown; vacío si el issue no tiene descripción.
    pub body: String,
    pub labels: Vec<String>,
    pub open: bool,
    pub url: String,
}

pub trait IssueTracker: Send + Sync {
    /// El issue `number`. `NotFound` si no existe o no hay permiso para verlo;
    /// `Invalid` si el número es de un PR.
    fn issue(
        &self,
        repo: &RepoRef,
        number: u64,
    ) -> impl Future<Output = Result<Issue, PortError>> + Send;
}
