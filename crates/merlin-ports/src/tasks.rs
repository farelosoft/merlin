//! Puerto de tareas (ADR-0009).

use crate::PortError;
use merlin_domain::{Task, TaskChange};
use std::future::Future;

pub trait TaskStore: Send + Sync {
    /// Guarda la tarea o, si ya existe, la reabre: actualiza lo que viene
    /// del issue y la carpeta, y conserva su PR. Una en revisión sigue en
    /// revisión; una hecha o descartada vuelve a abierta. Devuelve cómo
    /// quedó.
    fn open_task(&self, task: &Task) -> impl Future<Output = Result<Task, PortError>> + Send;

    /// Aplica `change`. `false` si no existe.
    fn change_task(
        &self,
        id: &str,
        change: &TaskChange,
        now_ms: u64,
    ) -> impl Future<Output = Result<bool, PortError>> + Send;

    /// Todas, de la que cambió último a la más vieja.
    fn tasks(&self) -> impl Future<Output = Result<Vec<Task>, PortError>> + Send;
}
