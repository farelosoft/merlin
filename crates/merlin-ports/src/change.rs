//! Puerto de cambios del workspace: qué cambió en la rama respecto de su base
//! (ADR-0018). Lo usa Melba para armar su paquete de revisión.
//!
//! El adaptador de v0.1 ejecuta `git` dentro del sandbox con el workspace en
//! solo lectura; en M4 lo puede reemplazar uno con git2 sin tocar Melba.

use crate::PortError;
use merlin_domain::PermissionClass;
use serde::{Deserialize, Serialize};
use std::future::Future;

/// Leer el estado de git no modifica nada.
pub const READ_CHANGES_CLASS: PermissionClass = PermissionClass::Read;

/// Ramas base que se prueban, en orden, si el perfil no fija una.
pub const DEFAULT_BASES: &[&str] = &["main", "master"];

/// Qué se compara.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeRequest {
    /// `--base <ref>`: reemplaza a las ramas candidatas.
    pub base: Option<String>,
    /// Ramas base candidatas, en orden (la del perfil, o `main` y `master`).
    pub candidates: Vec<String>,
}

impl ChangeRequest {
    /// `base` es la que pasa la persona; `profile_base`, la del perfil del
    /// proyecto. Sin ninguna, se prueban [`DEFAULT_BASES`].
    pub fn new(base: Option<String>, profile_base: Option<String>) -> Self {
        let candidates = match profile_base {
            Some(b) => vec![b],
            None => DEFAULT_BASES.iter().map(|s| (*s).to_owned()).collect(),
        };
        Self { base, candidates }
    }
}

/// Por qué se compara contra el árbol vacío (todo el repo como nuevo).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmptyTreeReason {
    /// El repo no tiene commits.
    NoCommits,
    /// `HEAD` desacoplado y sin `--base`.
    DetachedHead,
}

/// Contra qué se compara.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ChangeBase {
    /// `merge-base` entre `HEAD` y `with`.
    MergeBase {
        with: String,
        sha: String,
    },
    EmptyTree {
        reason: EmptyTreeReason,
    },
}

/// Archivo nuevo que git no rastrea y `.gitignore` no ignora.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UntrackedFile {
    /// Relativa al workspace.
    pub path: String,
    pub size: u64,
    /// Contenido; `None` si pasa el tope de lectura del adaptador.
    pub bytes: Option<Vec<u8>>,
}

/// Foto de lo que cambió. Las rutas son relativas al workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeSnapshot {
    /// Sha de `HEAD`; `None` si el repo no tiene commits.
    pub head: Option<String>,
    pub base: ChangeBase,
    /// Diff unificado de la base contra el árbol de trabajo (commits de la
    /// rama + staged + unstaged), con prefijos `a/` y `b/` y renames.
    pub diff: String,
    pub untracked: Vec<UntrackedFile>,
    /// Rutas marcadas `linguist-generated` en `.gitattributes`.
    pub generated: Vec<String>,
}

pub trait ChangeSource: Send + Sync {
    /// Errores: `Invalid` si el workspace no es un repo git; `NotFound` si no
    /// existe la base pedida ni ninguna candidata (el mensaje dice qué pasar
    /// en `--base`).
    fn snapshot(
        &self,
        req: &ChangeRequest,
    ) -> impl Future<Output = Result<ChangeSnapshot, PortError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidatas_del_perfil_o_main_y_master() {
        assert_eq!(
            ChangeRequest::new(None, None).candidates,
            ["main", "master"]
        );
        let r = ChangeRequest::new(Some("v1".into()), Some("develop".into()));
        assert_eq!(r.candidates, ["develop"]);
        assert_eq!(r.base.as_deref(), Some("v1"));
    }
}
