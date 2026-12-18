//! Capacidad de seguimiento de issues: leer un issue para empezar una sesión
//! desde él (ADR-0021) y, al refinarlo, reescribir su cuerpo, sumarle
//! etiquetas y moverlo de estado en su tablero (ADR-0023 §0). Crear y
//! comentar llegan en la v0.2.

use crate::{PortError, RepoRef};
use merlin_domain::PermissionClass;
use serde::{Deserialize, Serialize};
use std::future::Future;

/// Leer un issue no cambia nada.
pub const READ_ISSUE_CLASS: PermissionClass = PermissionClass::Read;
/// Cambiar el cuerpo, las etiquetas o el estado de un issue escribe.
pub const UPDATE_ISSUE_CLASS: PermissionClass = PermissionClass::Write;

/// Lo que cambia `update_issue`: lo que es `None` o está vacío queda igual.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueUpdate {
    pub body: Option<String>,
    /// Se suman a las que tiene; una que ya está no se repite.
    pub add_labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    /// Cuerpo en Markdown; vacío si el issue no tiene descripción.
    pub body: String,
    pub labels: Vec<String>,
    pub open: bool,
    pub url: String,
    /// El issue del que cuelga (sub-issue), si hay.
    #[serde(default)]
    pub parent: Option<u64>,
}

pub trait IssueTracker: Send + Sync {
    /// El issue `number`. `NotFound` si no existe o no hay permiso para verlo;
    /// `Invalid` si el número es de un PR.
    fn issue(
        &self,
        repo: &RepoRef,
        number: u64,
    ) -> impl Future<Output = Result<Issue, PortError>> + Send;

    /// Los sub-issues de `number`, en el orden del tracker. Vacío si no
    /// tiene; `NotFound` si el issue no existe.
    fn sub_issues(
        &self,
        repo: &RepoRef,
        number: u64,
    ) -> impl Future<Output = Result<Vec<Issue>, PortError>> + Send;

    /// Reescribe el cuerpo y suma etiquetas ([`UPDATE_ISSUE_CLASS`]).
    /// `NotFound` si el issue no existe; `Unauthorized` sin permiso.
    fn update_issue(
        &self,
        repo: &RepoRef,
        number: u64,
        update: &IssueUpdate,
    ) -> impl Future<Output = Result<(), PortError>> + Send;

    /// Lleva el issue al estado `status` (la columna del campo «Status») en
    /// cada tablero donde está ([`UPDATE_ISSUE_CLASS`]). `NotFound` si no
    /// está en ningún tablero que tenga ese estado.
    fn set_status(
        &self,
        repo: &RepoRef,
        number: u64,
        status: &str,
    ) -> impl Future<Output = Result<(), PortError>> + Send;
}
