//! Registro de proyectos: los repos que merlin recuerda (ADR-0012).

use crate::PortError;
use merlin_domain::Project;
use std::future::Future;

pub trait ProjectStore: Send + Sync {
    /// Registra el repo con raíz `root` (absoluta y canónica). Si ya estaba,
    /// lo devuelve tal cual y `false`; si es nuevo, le pone un nombre que no
    /// choca con otro ([`merlin_domain::project_name`]) y devuelve `true`.
    fn add_project(
        &self,
        root: &str,
    ) -> impl Future<Output = Result<(Project, bool), PortError>> + Send;

    /// Quita el proyecto `name` del registro (sus sesiones quedan). `false`
    /// si no había uno con ese nombre.
    fn remove_project(&self, name: &str) -> impl Future<Output = Result<bool, PortError>> + Send;

    /// Los proyectos registrados, por nombre.
    fn projects(&self) -> impl Future<Output = Result<Vec<Project>, PortError>> + Send;
}
