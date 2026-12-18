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

impl ChangeSnapshot {
    /// La huella del cambio: FNV-1a de 64 bits por archivo, en orden de
    /// ruta. No es criptográfica: solo detecta que el cambio es otro.
    ///
    /// Depende del contenido, no de los commits: un archivo nuevo cuenta
    /// igual sin rastrear que ya en un commit (su contenido, sacado del
    /// diff o leído), así que hacer el commit de lo revisado no la cambia.
    pub fn diff_hash(&self) -> String {
        let mut files: Vec<(&str, Vec<u8>)> = sections(&self.diff)
            .map(|sec| (section_path(sec), section_key(sec)))
            .collect();
        for f in &self.untracked {
            let key = match &f.bytes {
                Some(b) => [b"A\0".as_slice(), b].concat(),
                // Sin contenido (pasa el tope): el tamaño.
                None => format!("A?\0{}", f.size).into_bytes(),
            };
            files.push((&f.path, key));
        }
        files.sort();
        let mut h = Fnv::default();
        for (path, key) in &files {
            h.write(path.as_bytes());
            h.write(&[0]);
            h.write(key);
            h.write(&[0]);
        }
        format!("{:016x}", h.0)
    }
}

/// Las secciones `diff --git …` de un diff unificado.
fn sections(diff: &str) -> impl Iterator<Item = &str> {
    let starts: Vec<usize> = diff
        .match_indices("diff --git ")
        .map(|(i, _)| i)
        .filter(|&i| i == 0 || diff.as_bytes()[i - 1] == b'\n')
        .collect();
    let ends: Vec<usize> = starts.iter().skip(1).copied().chain([diff.len()]).collect();
    starts.into_iter().zip(ends).map(move |(a, b)| &diff[a..b])
}

/// La ruta del lado nuevo (`+++ b/x`), o la de la cabecera si se borró.
fn section_path(sec: &str) -> &str {
    let mut deleted = None;
    for l in sec.lines() {
        if let Some(p) = l.strip_prefix("+++ b/") {
            return p;
        }
        if let Some(p) = l.strip_prefix("--- a/") {
            deleted = Some(p);
        }
        if l.starts_with("@@") {
            break;
        }
    }
    deleted
        .or_else(|| sec.lines().next()?.rsplit_once(" b/").map(|(_, p)| p))
        .unwrap_or(sec)
}

/// Un archivo nuevo vale por su contenido (lo mismo que si estuviera sin
/// rastrear); los demás, por su sección del diff.
fn section_key(sec: &str) -> Vec<u8> {
    let new = sec
        .lines()
        .take_while(|l| !l.starts_with("@@"))
        .any(|l| l.starts_with("new file mode"));
    if !new || !sec.contains("\n@@") {
        return [b"M\0".as_slice(), sec.as_bytes()].concat();
    }
    let mut content = String::new();
    let mut lines = sec.lines().skip_while(|l| !l.starts_with("@@")).peekable();
    while let Some(l) = lines.next() {
        if let Some(t) = l.strip_prefix('+') {
            content.push_str(t);
            if !lines.peek().is_some_and(|n| n.starts_with("\\ No newline")) {
                content.push('\n');
            }
        }
    }
    [b"A\0".as_slice(), content.as_bytes()].concat()
}

struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv {
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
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

    fn snap(diff: &str, untracked: Vec<UntrackedFile>) -> ChangeSnapshot {
        ChangeSnapshot {
            head: None,
            base: ChangeBase::MergeBase {
                with: "main".into(),
                sha: "0".into(),
            },
            diff: diff.into(),
            untracked,
            generated: Vec::new(),
        }
    }

    const MOD: &str = "diff --git a/a.txt b/a.txt\nindex 1..2 100644\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-uno\n+dos\n";

    #[test]
    fn la_huella_no_cambia_al_hacer_commit_de_un_archivo_nuevo() {
        let untracked = snap(
            MOD,
            vec![UntrackedFile {
                path: "nuevo.txt".into(),
                size: 4,
                bytes: Some(b"x\ny\n".to_vec()),
            }],
        );
        let committed = snap(
            &format!(
                "{MOD}diff --git a/nuevo.txt b/nuevo.txt\nnew file mode 100644\nindex 0000000..3\n--- /dev/null\n+++ b/nuevo.txt\n@@ -0,0 +1,2 @@\n+x\n+y\n"
            ),
            Vec::new(),
        );
        assert_eq!(untracked.diff_hash(), committed.diff_hash());
        // Sin el salto final, es otro contenido.
        let no_eol = snap(
            &format!(
                "{MOD}diff --git a/nuevo.txt b/nuevo.txt\nnew file mode 100644\n--- /dev/null\n+++ b/nuevo.txt\n@@ -0,0 +1,2 @@\n+x\n+y\n\\ No newline at end of file\n"
            ),
            Vec::new(),
        );
        assert_ne!(untracked.diff_hash(), no_eol.diff_hash());
        assert_ne!(snap(MOD, Vec::new()).diff_hash(), untracked.diff_hash());
        assert_ne!(
            snap(MOD, Vec::new()).diff_hash(),
            snap(&MOD.replace("+dos", "+tres"), Vec::new()).diff_hash()
        );
    }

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
