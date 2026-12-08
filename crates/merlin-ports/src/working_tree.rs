//! Capacidad de la carpeta de trabajo con control de versiones: saber si está
//! limpia y crear o cambiar de rama (ADR-0021 §7). El harness la usa para
//! empezar una sesión desde un issue; el modelo no la toca.

use crate::{PortError, RepoRef};
use merlin_domain::PermissionClass;
use std::future::Future;

/// Crear una rama es local y se deshace con git.
pub const BRANCH_CLASS: PermissionClass = PermissionClass::Write;

/// La rama en la que quedó la carpeta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchSwitch {
    pub name: String,
    pub base: String,
    /// La rama ya existía (se retoma el trabajo): no se creó.
    pub existed: bool,
}

/// Un commit hecho por el harness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    /// Archivos que entraron.
    pub files: usize,
}

pub trait WorkingTree: Send + Sync {
    /// Archivos con cambios o sin rastrear (rutas relativas). Vacío: limpia.
    fn dirty(&self) -> impl Future<Output = Result<Vec<String>, PortError>> + Send;

    /// La rama de la que salen las ramas nuevas: la por defecto del remoto
    /// (`origin/HEAD`) o, si no se sabe, `main` o `master` locales.
    fn default_base(&self) -> impl Future<Output = Result<String, PortError>> + Send;

    /// Pasa a la rama `name`: la crea desde `base` si no existe, o cambia a
    /// ella si ya existe. Nunca descarta cambios.
    fn switch_branch(
        &self,
        name: &str,
        base: &str,
    ) -> impl Future<Output = Result<BranchSwitch, PortError>> + Send;

    /// Agrega `paths` (también borrados) al índice y hace el commit. Los
    /// hooks de commit del repo corren, sin red y sin token. `Invalid` si no
    /// se hizo (un hook lo rechazó, nada que agregar), con el motivo.
    fn commit(
        &self,
        paths: &[String],
        title: &str,
        body: &str,
    ) -> impl Future<Output = Result<Commit, PortError>> + Send;

    /// El repo del remoto `origin`, si es de un host conocido.
    fn origin(&self) -> impl Future<Output = Result<Option<RepoRef>, PortError>> + Send;
}
