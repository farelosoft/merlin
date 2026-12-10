//! Configuración del repo: `merlin.toml` en la raíz del workspace. La leen
//! igual la CLI y el daemon.

use merlin_domain::PermissionPolicy;
use merlin_domain::git_template::{self, Enforce, GitProfile};
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const REPO_CONFIG: &str = "merlin.toml";

#[derive(Debug, thiserror::Error)]
pub enum RepoConfigError {
    #[error("leyendo {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path} inválido: {message}")]
    Invalid { path: PathBuf, message: String },
}

#[derive(Debug, Default, Deserialize)]
struct RepoConfig {
    #[serde(default)]
    permissions: PermissionPolicy,
    #[serde(default)]
    context: ContextConfig,
    #[serde(default)]
    profile: ProfileConfig,
}

#[derive(Debug, Default, Deserialize)]
struct ProfileConfig {
    git: Option<GitConfig>,
}

/// `[profile.git]` (ADR-0015). Lo que falta toma el valor por defecto.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GitConfig {
    pub(crate) enforce: Option<String>,
    pub(crate) types: Option<Vec<String>>,
    pub(crate) branch: Option<String>,
    pub(crate) commit_title: Option<String>,
    pub(crate) pr_title: Option<String>,
    /// Texto en línea, o ruta relativa al repo de un `.md`.
    pub(crate) pr_body: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextConfig {
    /// Ventana de trabajo del proyecto (ADR-0008); manda sobre la global.
    work_window: Option<u32>,
}

fn read(workspace: &Path) -> Result<RepoConfig, RepoConfigError> {
    read_file(&workspace.join(REPO_CONFIG))
}

fn read_file(path: &Path) -> Result<RepoConfig, RepoConfigError> {
    let path = path.to_path_buf();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(RepoConfig::default()),
        Err(source) => return Err(RepoConfigError::Read { path, source }),
    };
    toml::from_str(&text).map_err(|e| RepoConfigError::Invalid {
        path,
        message: e.to_string(),
    })
}

/// Ventana de trabajo que fija el repo, si la fija.
///
/// ```toml
/// [context]
/// work_window = 128000
/// ```
pub fn repo_work_window(workspace: &Path) -> Result<Option<u32>, RepoConfigError> {
    let Some(n) = read(workspace)?.context.work_window else {
        return Ok(None);
    };
    merlin_domain::settings::validate(merlin_domain::settings::WORK_WINDOW, &n.to_string())
        .map(|_| Some(n))
        .map_err(|message| RepoConfigError::Invalid {
            path: workspace.join(REPO_CONFIG),
            message: format!("[context] work_window: {message}"),
        })
}

/// Política del repo desde `merlin.toml` (sin archivo: la política por defecto).
///
/// ```toml
/// [[permissions.rules]]
/// tool = "shell"
/// decision = "allow"
/// ```
pub fn repo_policy(workspace: &Path) -> Result<PermissionPolicy, RepoConfigError> {
    Ok(read(workspace)?.permissions)
}

/// Plantilla de git del proyecto (ADR-0015): la del `merlin.toml` del repo;
/// si el repo no tiene `[profile.git]`, la del perfil personal
/// (`~/.merlin/merlin.toml`); si tampoco, la de merlin.
pub fn git_profile(workspace: &Path, home: Option<&Path>) -> Result<GitProfile, RepoConfigError> {
    let repo = workspace.join(REPO_CONFIG);
    if let Some(git) = read_file(&repo)?.profile.git {
        return build_git(git, workspace, &repo);
    }
    if let Some(home) = home {
        let personal = home.join(".merlin").join(REPO_CONFIG);
        if let Some(git) = read_file(&personal)?.profile.git {
            return build_git(git, workspace, &personal);
        }
    }
    Ok(GitProfile::default())
}

pub(crate) fn build_git(
    git: GitConfig,
    workspace: &Path,
    path: &Path,
) -> Result<GitProfile, RepoConfigError> {
    let invalid = |message: String| RepoConfigError::Invalid {
        path: path.to_path_buf(),
        message: format!("[profile.git] {message}"),
    };
    let enforce = match git.enforce.as_deref() {
        None => Enforce::default(),
        Some(e) => Enforce::parse(e)
            .ok_or_else(|| invalid(format!("enforce: {e:?} no vale; usa \"block\" o \"warn\"")))?,
    };
    let types = git.types.unwrap_or_else(|| {
        git_template::DEFAULT_TYPES
            .iter()
            .map(|t| (*t).to_owned())
            .collect()
    });
    let pr_body = match git.pr_body {
        None => git_template::DEFAULT_PR_BODY.to_owned(),
        Some(b) if b.contains('\n') || !b.ends_with(".md") => b,
        Some(rel) => read_body(workspace, &rel).map_err(invalid)?,
    };
    GitProfile::new(
        enforce,
        types,
        git.branch
            .as_deref()
            .unwrap_or(git_template::DEFAULT_BRANCH),
        git.commit_title
            .as_deref()
            .unwrap_or(git_template::DEFAULT_TITLE),
        git.pr_title
            .as_deref()
            .unwrap_or(git_template::DEFAULT_TITLE),
        pr_body,
    )
    .map_err(|e| invalid(e.to_string()))
}

/// La plantilla del cuerpo del PR desde un archivo del repo. Solo rutas
/// relativas dentro del repo.
fn read_body(workspace: &Path, rel: &str) -> Result<String, String> {
    let p = Path::new(rel);
    if p.is_absolute()
        || p.components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(format!(
            "pr_body: {rel:?} tiene que ser una ruta relativa dentro del repo"
        ));
    }
    std::fs::read_to_string(workspace.join(p)).map_err(|e| format!("pr_body: leyendo {rel}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn politica_desde_merlin_toml() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(
            repo_policy(dir.path()).expect("sin archivo"),
            PermissionPolicy::default()
        );
        std::fs::write(
            dir.path().join(REPO_CONFIG),
            "[[permissions.rules]]\ntool = \"shell\"\ndecision = \"allow\"\n",
        )
        .expect("toml");
        assert_eq!(repo_policy(dir.path()).expect("política").rules.len(), 1);
        std::fs::write(
            dir.path().join(REPO_CONFIG),
            "[[permissions.rules]]\ndecision = 3\n",
        )
        .expect("toml");
        assert!(repo_policy(dir.path()).is_err());
    }

    #[test]
    fn ventana_de_trabajo_desde_merlin_toml() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(repo_work_window(dir.path()).expect("sin archivo"), None);
        std::fs::write(
            dir.path().join(REPO_CONFIG),
            "[context]\nwork_window = 64000\n",
        )
        .expect("toml");
        assert_eq!(repo_work_window(dir.path()).expect("toml"), Some(64_000));
        std::fs::write(
            dir.path().join(REPO_CONFIG),
            "[context]\nwork_window = 10\n",
        )
        .expect("toml");
        let e = repo_work_window(dir.path()).expect_err("fuera de rango");
        assert!(e.to_string().contains("work_window"), "{e}");
    }

    #[test]
    fn plantilla_de_git_repo_personal_y_por_defecto() {
        let repo = tempfile::tempdir().expect("repo");
        let home = tempfile::tempdir().expect("home");
        assert_eq!(
            git_profile(repo.path(), Some(home.path())).expect("sin nada"),
            GitProfile::default()
        );

        std::fs::create_dir(home.path().join(".merlin")).expect("dir");
        std::fs::write(
            home.path().join(".merlin").join(REPO_CONFIG),
            "[profile.git]\nenforce = \"warn\"\nbranch = \"{type}/{issue}-{slug}\"\n",
        )
        .expect("personal");
        let p = git_profile(repo.path(), Some(home.path())).expect("personal");
        assert_eq!(p.enforce, Enforce::Warn);
        assert_eq!(p.branch.to_string(), "{type}/{issue}-{slug}");
        // Lo que no fija, por defecto.
        assert_eq!(p.commit_title.to_string(), git_template::DEFAULT_TITLE);

        // El del repo manda sobre el personal, aunque esté incompleto.
        std::fs::create_dir_all(repo.path().join(".merlin/plantillas")).expect("dir");
        std::fs::write(repo.path().join(".merlin/plantillas/pr.md"), "## Resumen\n")
            .expect("pr.md");
        std::fs::write(
            repo.path().join(REPO_CONFIG),
            "[profile.git]\ntypes = [\"feature\"]\npr_body = \".merlin/plantillas/pr.md\"\n",
        )
        .expect("repo");
        let p = git_profile(repo.path(), Some(home.path())).expect("repo");
        assert_eq!(p.enforce, Enforce::Block);
        assert_eq!(p.types, vec!["feature".to_owned()]);
        assert_eq!(p.branch.to_string(), git_template::DEFAULT_BRANCH);
        assert_eq!(p.pr_body, "## Resumen\n");
    }

    #[test]
    fn plantilla_de_git_invalida_dice_que_falla() {
        let repo = tempfile::tempdir().expect("repo");
        for (toml, needle) in [
            ("[profile.git]\nenforce = \"nunca\"\n", "enforce"),
            ("[profile.git]\nbranch = \"{user}/{tipo}\"\n", "tipo"),
            ("[profile.git]\npr_body = \"../fuera.md\"\n", "relativa"),
            ("[profile.git]\nbranchs = \"x\"\n", "branchs"),
        ] {
            std::fs::write(repo.path().join(REPO_CONFIG), toml).expect("toml");
            let e = git_profile(repo.path(), None).expect_err(toml);
            assert!(e.to_string().contains(needle), "{toml}: {e}");
        }
    }
}
