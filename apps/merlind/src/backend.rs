//! Qué modelo y qué tools usa una sesión nueva. En producción, el adaptador
//! del proveedor del modelo (Gemini, Groq…) y las tools nativas en el
//! sandbox; en tests, un modelo guionizado.

use merlin_domain::PermissionPolicy;
use merlin_domain::git_template::GitProfile;
use merlin_flow::Remote;
use merlin_git::GitTree;
use merlin_github::GitHub;
use merlin_github::Token;
use merlin_models::AnyModel;
use merlin_ports::{CiProvider, CodeHost, IssueTracker, ModelPort, Sandbox, ToolPort, WorkingTree};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use merlin_store::SqliteStore;
use merlin_tools::{BuiltinTool, builtin_tools};
use std::future::Future;
use std::path::Path;
use std::sync::Arc;

pub use merlin_models::DEFAULT_MODEL;

/// Lo que necesita una sesión para arrancar.
#[derive(Debug)]
pub struct Parts<M, T> {
    pub model: M,
    pub tools: Vec<T>,
    pub policy: PermissionPolicy,
}

pub trait Backend: Send + Sync + 'static {
    type Model: ModelPort + 'static;
    type Tool: ToolPort + 'static;
    /// Sandbox de las revisiones: git y `melba.*` corren en él.
    type Sandbox: Sandbox + 'static;
    type Issues: IssueTracker + 'static;
    type Tree: WorkingTree + 'static;
    /// Dónde se publica (`pr.open`).
    type Host: CodeHost + CiProvider + IssueTracker + 'static;

    /// Modelo cuando `NewSession` no trae uno.
    fn default_model(&self) -> String;

    /// Arma modelo, tools y política para `workspace` (ya canonicalizado).
    /// `model` es `proveedor/modelo`: elige el adaptador.
    fn build(
        &self,
        workspace: &Path,
        store: &Arc<SqliteStore>,
        model: &str,
    ) -> Result<Parts<Self::Model, Self::Tool>, String>;

    /// Solo el modelo para `spec` (`proveedor/modelo`): Melba lo cambia
    /// después de rutear (ADR-0018 §9).
    fn model(&self, spec: &str) -> Result<Self::Model, String>;

    /// El catálogo para elegir modelo (ADR-0020, enmienda 1). Por defecto,
    /// vacío: un backend de prueba no toca la red.
    fn catalog(
        &self,
        _store: &Arc<SqliteStore>,
        _refresh: bool,
    ) -> impl Future<Output = merlin_models::Listing> + Send {
        std::future::ready(Vec::new())
    }

    /// Si se puede usar un modelo de `provider` (hay adaptador y key). El
    /// motivo, si no: lo ve la persona en `ReviewStarted` (ADR-0018 §9).
    fn available(&self, provider: &str) -> Result<(), String>;

    /// Para una revisión de Melba (ADR-0018 §3): el modelo y las tools sobre
    /// un sandbox con el workspace en **solo lectura**, y ese sandbox. El
    /// daemon se queda solo con las tools de clase `read`.
    fn build_review(
        &self,
        workspace: &Path,
        store: &Arc<SqliteStore>,
        model: &str,
    ) -> Result<Review<Self>, String>;

    /// La carpeta de trabajo para el flujo de git (`git.commit`), con el
    /// sandbox normal.
    fn tree(&self, workspace: &Path) -> Result<Self::Tree, String>;

    /// El host y la auth del push; el error dice cómo conectarlo.
    fn remote(&self) -> Result<Remote<Self::Host>, String>;

    /// El tracker, la carpeta (con el sandbox normal: crear la rama escribe
    /// en `.git`), la cuenta y el perfil git, para `NewSession { issue }`.
    fn issue_source(
        &self,
        workspace: &Path,
    ) -> impl Future<Output = Result<IssueSource<Self::Issues, Self::Tree>, String>> + Send;
}

/// Lo que hace falta para empezar desde un issue (ADR-0021 §7).
#[derive(Debug)]
pub struct IssueSource<I, W> {
    pub issues: I,
    pub tree: W,
    /// `{user}` de la plantilla de ramas: la cuenta del token.
    pub user: String,
    pub profile: GitProfile,
}

/// Lo que devuelve [`Backend::build_review`].
pub type Review<B> = (
    Parts<<B as Backend>::Model, <B as Backend>::Tool>,
    Arc<<B as Backend>::Sandbox>,
);

/// El adaptador de cada proveedor + tools nativas en el sandbox del SO.
#[derive(Debug, Default)]
pub struct NativeBackend;

impl Backend for NativeBackend {
    type Model = AnyModel;
    type Tool = BuiltinTool<NativeSandbox, SqliteStore>;
    type Sandbox = NativeSandbox;
    type Issues = GitHub;
    type Tree = GitTree<NativeSandbox>;
    type Host = GitHub;

    fn default_model(&self) -> String {
        std::env::var("MERLIN_MODEL")
            .ok()
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| DEFAULT_MODEL.to_owned())
    }

    fn build(
        &self,
        workspace: &Path,
        store: &Arc<SqliteStore>,
        model: &str,
    ) -> Result<Parts<Self::Model, Self::Tool>, String> {
        // La key se lee en cada sesión: si el usuario la cambia, no hace
        // falta reiniciar el daemon.
        let model = AnyModel::for_spec(model)?;
        let sandbox = Arc::new(sandbox(workspace, false)?);
        let policy = merlin_core::repo_policy(workspace).map_err(|e| e.to_string())?;
        Ok(Parts {
            model,
            tools: builtin_tools(sandbox, Arc::clone(store)),
            policy,
        })
    }

    fn model(&self, spec: &str) -> Result<AnyModel, String> {
        AnyModel::for_spec(spec)
    }

    async fn catalog(&self, store: &Arc<SqliteStore>, refresh: bool) -> merlin_models::Listing {
        use merlin_ports::Clock;
        let now = merlin_core::SystemClock.now().0;
        merlin_models::refresh(&**store, now, refresh).await
    }

    fn available(&self, provider: &str) -> Result<(), String> {
        AnyModel::for_provider(provider).map(|_| ())
    }

    fn build_review(
        &self,
        workspace: &Path,
        store: &Arc<SqliteStore>,
        model: &str,
    ) -> Result<Review<Self>, String> {
        let model = AnyModel::for_spec(model)?;
        let sandbox = Arc::new(sandbox(workspace, true)?);
        // Solo lectura: la política del repo no aplica (no hay nada que
        // aprobar) y la por defecto deja leer sin preguntar.
        Ok((
            Parts {
                model,
                tools: builtin_tools(Arc::clone(&sandbox), Arc::clone(store)),
                policy: PermissionPolicy::default(),
            },
            sandbox,
        ))
    }

    fn issue_source(
        &self,
        workspace: &Path,
    ) -> impl Future<Output = Result<IssueSource<Self::Issues, Self::Tree>, String>> + Send {
        Self::github_source(workspace)
    }

    fn tree(&self, workspace: &Path) -> Result<Self::Tree, String> {
        Ok(GitTree::new(Arc::new(sandbox(workspace, false)?)))
    }

    fn remote(&self) -> Result<Remote<GitHub>, String> {
        let (token, _) = Token::load().map_err(|e| e.to_string())?;
        Ok(Remote {
            auth: token.git_auth(),
            host: GitHub::new(merlin_github::http::UreqHttp::new(token)),
        })
    }
}

impl NativeBackend {
    async fn github_source(
        workspace: &Path,
    ) -> Result<IssueSource<GitHub, GitTree<NativeSandbox>>, String> {
        let gh = GitHub::connect().map_err(|e| {
            format!("{e}. Conecta tu cuenta con `merlin github connect` o en la TUI con ⌃O y g")
        })?;
        let user = gh
            .account()
            .await
            .map_err(|e| format!("GitHub no aceptó el token: {e}"))?
            .login;
        let home = std::env::home_dir();
        let profile =
            merlin_core::git_profile(workspace, home.as_deref()).map_err(|e| e.to_string())?;
        Ok(IssueSource {
            issues: gh,
            tree: GitTree::new(Arc::new(sandbox(workspace, false)?)),
            user,
            profile,
        })
    }
}

fn sandbox(workspace: &Path, read_only: bool) -> Result<NativeSandbox, String> {
    let home = std::env::home_dir();
    let mut config = SandboxConfig::new(workspace, home.as_deref());
    config.read_only = read_only;
    NativeSandbox::new(config, home).map_err(|e| format!("sandbox: {e}"))
}
