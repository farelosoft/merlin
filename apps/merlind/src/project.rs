//! Proyectos (ADR-0012): el daemon recuerda los repos donde se trabajó. Se
//! registran solos al abrir una sesión dentro de un repo, o a mano.

use crate::{State, log};
use merlin_domain::Project;
use merlin_ports::ProjectStore;
use std::path::{Path, PathBuf};

/// La raíz del repo git que contiene `path` (la carpeta con `.git`, que es
/// un directorio o, en un worktree, un archivo), ya canónica. Sube por las
/// carpetas sin lanzar `git`: es más rápido y no depende de que esté
/// instalado.
pub fn git_root(path: &Path) -> std::io::Result<Option<PathBuf>> {
    let path = path.canonicalize()?;
    Ok(path
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf))
}

/// `merlin project add <ruta>`.
pub async fn add<B>(state: &State<B>, path: &str) -> Result<(Project, bool), String> {
    let root = git_root(Path::new(path))
        .map_err(|e| format!("{path}: {e}"))?
        .ok_or_else(|| format!("{path} no es un repo git (no hay .git en ella ni más arriba)"))?;
    state
        .store
        .add_project(&root.to_string_lossy())
        .await
        .map_err(|e| format!("registrando {}: {e}", root.display()))
}

/// Al abrir una sesión: si `workspace` está en un repo, lo registra y
/// devuelve su nombre. Un fallo aquí no impide abrir la sesión.
pub async fn register<B>(state: &State<B>, workspace: &Path) -> Option<String> {
    let root = git_root(workspace).ok().flatten()?;
    match state.store.add_project(&root.to_string_lossy()).await {
        Ok((p, _)) => Some(p.name),
        Err(e) => {
            log(&format!("registrando {}: {e}", root.display()));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use super::*;

    #[test]
    fn la_raiz_es_la_carpeta_con_git_mas_cercana() {
        let dir = tempfile::tempdir().expect("tmp");
        let repo = dir.path().join("pagos");
        std::fs::create_dir_all(repo.join(".git")).expect("git");
        std::fs::create_dir_all(repo.join("src/cobro")).expect("src");
        let root = repo.canonicalize().expect("canon");
        assert_eq!(
            git_root(&repo.join("src/cobro")).expect("io"),
            Some(root.clone())
        );
        assert_eq!(git_root(&repo).expect("io"), Some(root));
        // Un worktree tiene `.git` como archivo.
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(&wt).expect("wt");
        std::fs::write(wt.join(".git"), "gitdir: ../pagos/.git/worktrees/wt").expect("w");
        assert_eq!(
            git_root(&wt).expect("io"),
            Some(wt.canonicalize().expect("c"))
        );
    }

    #[test]
    fn fuera_de_un_repo_no_hay_raiz() {
        let dir = tempfile::tempdir().expect("tmp");
        // El tempdir podría estar dentro de un repo en alguna máquina: se
        // mira solo que no invente una raíz debajo de él.
        let root = git_root(dir.path()).expect("io");
        assert!(root.is_none_or(|r| !r.starts_with(dir.path().canonicalize().expect("c"))));
        assert!(git_root(&dir.path().join("no-existe")).is_err());
    }
}
