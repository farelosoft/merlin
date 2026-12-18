//! Tools del flujo issue → PR que ejecuta el harness (ADR-0021 §3). El
//! modelo aporta el juicio (el resumen del commit, el cuerpo del PR); lo
//! determinista (qué archivos entran, la plantilla, git) lo hace merlin.
//!
//! - `git.commit` (write, permitida por defecto): agrega los archivos de la
//!   sesión y hace el commit con el título armado y validado con la
//!   plantilla del proyecto (ADR-0015).
//! - `pr.open` (write; pregunta la primera vez): valida, corre el `pre-push`
//!   sin red ni token, empuja sin forzar y abre el PR o usa el que hay.
//!
//! El estado de la sesión vive en un [`Flow`] compartido: el perfil git, el
//! issue, lo que estaba sucio al empezar, lo que escribieron `fs.write` y
//! `fs.edit` y los eventos que el observador guarda en la sesión
//! (`take_events`, como la revisión de Melba).

pub mod ci;
mod commit;
pub mod criteria;
mod pr;

use merlin_domain::PermissionClass;
use merlin_domain::git_template::GitProfile;
use merlin_ports::{
    CiProvider, CodeHost, GitAuth, PortError, ToolContext, ToolOutput, ToolPort, ToolSpec,
    WorkingTree,
};
use merlin_protocol::Event;
use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

pub const COMMIT: &str = "git.commit";
pub const PR_OPEN: &str = "pr.open";
pub const CI_STATUS: &str = "ci.status";
pub const CI_RERUN: &str = "ci.rerun";

/// Tools que escriben archivos: sus rutas entran al próximo commit.
const WRITERS: &[&str] = &["fs.write", "fs.edit"];

/// Estado del flujo de una sesión.
#[derive(Debug)]
pub struct Flow {
    pub profile: GitProfile,
    /// `{user}` de la plantilla, si se conoce.
    pub user: Option<String>,
    /// El issue de la sesión, si empezó desde uno: va en los títulos.
    pub issue: Option<u64>,
    /// Lo que ya estaba sucio al empezar: no es de esta sesión.
    baseline: BTreeSet<String>,
    /// Lo que escribieron las tools de la sesión.
    touched: BTreeSet<String>,
    events: Vec<Event>,
    /// Ya hubo un `pr.open` en la sesión: la persona aceptó publicar.
    pub(crate) published: bool,
    /// Repo y sha del último push: el CI que mira `ci.status`.
    pub(crate) last_push: Option<(merlin_ports::RepoRef, String)>,
    /// Los criterios de aceptación de la sesión (ADR-0023).
    pub(crate) criteria: Vec<merlin_domain::criteria::Criterion>,
    /// Los criterios salen de un acuerdo (`CriteriaAgreed`): el issue ya
    /// no manda.
    agreed: bool,
    /// La última revisión de Melba que llegó: su huella y cómo quedó cada
    /// criterio. `pr.open` la usa si la huella es la del cambio de ahora.
    pub(crate) review: Option<(Option<String>, Vec<merlin_protocol::CriterionResult>)>,
}

pub type SharedFlow = Arc<Mutex<Flow>>;

impl Flow {
    pub fn new(
        profile: GitProfile,
        user: Option<String>,
        issue: Option<u64>,
        baseline: Vec<String>,
    ) -> Self {
        Self {
            profile,
            user,
            issue,
            baseline: baseline.into_iter().collect(),
            touched: BTreeSet::new(),
            events: Vec::new(),
            published: false,
            last_push: None,
            criteria: Vec::new(),
            agreed: false,
            review: None,
        }
    }

    /// Lo que un evento de la sesión dice de sus criterios (las reglas de
    /// [`merlin_protocol::criteria_of`]): el último acuerdo manda sobre el
    /// cuerpo del issue.
    pub fn observe(&mut self, ev: &Event) {
        match ev {
            Event::CriteriaAgreed { .. } => {
                self.criteria = merlin_protocol::criteria_of([ev]);
                self.agreed = true;
            }
            Event::IssueLoaded { body: Some(_), .. } if !self.agreed => {
                self.criteria = merlin_protocol::criteria_of([ev]);
            }
            _ => {}
        }
    }

    /// Los criterios acordados de la sesión; reemplaza los anteriores.
    pub fn set_criteria(&mut self, criteria: Vec<merlin_domain::criteria::Criterion>) {
        self.criteria = criteria;
    }

    /// Guarda la revisión que terminó; reemplaza a la anterior.
    pub fn note_review(
        &mut self,
        diff_hash: Option<String>,
        criteria: Vec<merlin_protocol::CriterionResult>,
    ) {
        self.review = Some((diff_hash, criteria));
    }

    pub fn shared(self) -> SharedFlow {
        Arc::new(Mutex::new(self))
    }

    pub fn touch(&mut self, paths: impl IntoIterator<Item = String>) {
        self.touched.extend(paths);
    }

    /// Eventos para guardar en la sesión, en orden.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    pub(crate) fn emit(&mut self, ev: Event) {
        self.events.push(ev);
    }

    /// De lo sucio ahora, lo que es de esta sesión: lo que no estaba sucio
    /// al empezar, más lo que la sesión escribió aunque ya lo estuviera.
    pub(crate) fn to_stage(&self, dirty_now: Vec<String>) -> Vec<String> {
        dirty_now
            .into_iter()
            .filter(|d| !self.baseline.contains(d) || self.touched.contains(d))
            .collect()
    }
}

pub(crate) fn lock(flow: &Mutex<Flow>) -> Result<MutexGuard<'_, Flow>, PortError> {
    flow.lock()
        .map_err(|_| PortError::Other("estado del flujo envenenado".into()))
}

pub(crate) fn output(text: String, is_error: bool) -> ToolOutput {
    ToolOutput {
        total_bytes: text.len() as u64,
        head: text,
        artifact: None,
        is_error,
    }
}

/// Dónde se publica: el host (PR) y la auth del push. Se arma al abrir la
/// sesión; si no se pudo (sin token), `pr.open` dice cómo conectarlo.
pub struct Remote<H> {
    pub host: H,
    pub auth: GitAuth,
}

impl<H> fmt::Debug for Remote<H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Remote").finish_non_exhaustive()
    }
}

/// El remoto o por qué no hay.
pub type RemoteSlot<H> = Result<Arc<Remote<H>>, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowKind {
    Commit,
    PrOpen,
    CiStatus,
    CiRerun,
}

impl FlowKind {
    pub fn spec(self, profile: &GitProfile) -> ToolSpec {
        match self {
            FlowKind::Commit => ToolSpec {
                name: COMMIT.into(),
                description: format!(
                    "Hace un commit con los archivos que cambiaste en esta sesión. Tú das el tipo ({}), el módulo tocado (scope, opcional), un resumen de una línea y, si hace falta, un cuerpo; merlin arma el título con la plantilla del proyecto (`{}`), lo valida y te dice qué no cumple. Úsalo en vez de `git commit` por shell.",
                    profile.types.join(", "),
                    profile.commit_title
                ),
                input_schema_json: r#"{"type":"object","properties":{"type":{"type":"string"},"scope":{"type":"string"},"summary":{"type":"string","description":"Qué cambia, en una línea"},"body":{"type":"string"}},"required":["type","summary"],"additionalProperties":false}"#.into(),
                class: PermissionClass::Write,
            },
            FlowKind::PrOpen => ToolSpec {
                name: PR_OPEN.into(),
                description: format!(
                    "Publica la rama y abre su PR (o suma el push al PR que ya existe; nunca lo duplica). Haz antes los commits con git.commit. Tú das el tipo, el scope (opcional), el resumen y el cuerpo del PR siguiendo esta plantilla:\n{}\nmerlin arma el título (`{}`), valida rama, commits, título y cuerpo, corre el pre-push del repo y empuja sin forzar. No empuja a la rama base.",
                    profile.pr_body, profile.pr_title
                ),
                input_schema_json: r#"{"type":"object","properties":{"type":{"type":"string"},"scope":{"type":"string"},"summary":{"type":"string","description":"Qué cambia, en una línea"},"body":{"type":"string","description":"Cuerpo del PR según la plantilla"},"draft":{"type":"boolean"}},"required":["type","summary","body"],"additionalProperties":false}"#.into(),
                class: PermissionClass::Write,
            },
            FlowKind::CiStatus => ToolSpec {
                name: CI_STATUS.into(),
                description: "Estado de los checks del último push de la sesión y, si alguno falló, la cola de su log (o la del check_id que pidas). No hace falta esperar el CI llamándola: el daemon lo consulta solo y avisa.".into(),
                input_schema_json: r#"{"type":"object","properties":{"check_id":{"type":"integer","minimum":1}},"additionalProperties":false}"#.into(),
                class: PermissionClass::Read,
            },
            FlowKind::CiRerun => ToolSpec {
                name: CI_RERUN.into(),
                description: "Vuelve a correr un check del último push (por su id, de ci.status). Pide aprobación: gasta recursos compartidos.".into(),
                input_schema_json: r#"{"type":"object","properties":{"check_id":{"type":"integer","minimum":1}},"required":["check_id"],"additionalProperties":false}"#.into(),
                class: PermissionClass::Write,
            },
        }
    }
}

/// Una tool del flujo sobre el estado compartido.
pub struct FlowTool<W, H> {
    kind: FlowKind,
    spec: ToolSpec,
    flow: SharedFlow,
    tree: Arc<W>,
    remote: RemoteSlot<H>,
}

impl<W, H> fmt::Debug for FlowTool<W, H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FlowTool")
            .field("name", &self.spec.name)
            .finish_non_exhaustive()
    }
}

impl<W, H> FlowTool<W, H> {
    pub fn new(
        kind: FlowKind,
        flow: SharedFlow,
        tree: Arc<W>,
        remote: RemoteSlot<H>,
    ) -> Result<Self, PortError> {
        let spec = kind.spec(&lock(&flow)?.profile);
        Ok(Self {
            kind,
            spec,
            flow,
            tree,
            remote,
        })
    }
}

impl<W: WorkingTree, H: CodeHost + CiProvider> ToolPort for FlowTool<W, H> {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn paths(&self, args_json: &str) -> Result<Vec<String>, PortError> {
        match self.kind {
            FlowKind::Commit => commit::parse(args_json).map(|_| Vec::new()),
            FlowKind::PrOpen => pr::parse(args_json).map(|_| Vec::new()),
            FlowKind::CiStatus => ci::parse_status(args_json).map(|_| Vec::new()),
            FlowKind::CiRerun => ci::parse_rerun(args_json).map(|_| Vec::new()),
        }
    }

    async fn run(&self, _: ToolContext<'_>, args_json: &str) -> Result<ToolOutput, PortError> {
        match self.kind {
            FlowKind::Commit => {
                commit::run(&self.flow, &*self.tree, commit::parse(args_json)?).await
            }
            FlowKind::PrOpen => {
                pr::run(&self.flow, &*self.tree, &self.remote, pr::parse(args_json)?).await
            }
            FlowKind::CiStatus => {
                ci::status(&self.flow, &self.remote, ci::parse_status(args_json)?).await
            }
            FlowKind::CiRerun => {
                ci::rerun(&self.flow, &self.remote, ci::parse_rerun(args_json)?).await
            }
        }
    }

    /// Después del primer `pr.open` aprobado de la sesión, los siguientes
    /// (más commits al mismo PR) no preguntan (ADR-0021 §5).
    fn granted(&self, _: &str) -> bool {
        self.kind == FlowKind::PrOpen && self.flow.lock().is_ok_and(|f| f.published)
    }
}

/// Las tools de una sesión con flujo: las de siempre (anotando lo que
/// escriben) más las del flujo.
pub enum Tracked<T, W, H> {
    Base(T, SharedFlow),
    Flow(FlowTool<W, H>),
    /// Sin flujo (una revisión, una carpeta que no es un repo).
    Plain(T),
}

impl<T: fmt::Debug, W, H> fmt::Debug for Tracked<T, W, H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Tracked::Base(t, _) | Tracked::Plain(t) => t.fmt(f),
            Tracked::Flow(t) => t.fmt(f),
        }
    }
}

/// `base` más las tools del flujo sobre `flow`, `tree` y `remote`.
pub fn with_flow<T, W, H>(
    base: Vec<T>,
    flow: SharedFlow,
    tree: Arc<W>,
    remote: RemoteSlot<H>,
) -> Result<Vec<Tracked<T, W, H>>, PortError> {
    let mut out: Vec<Tracked<T, W, H>> = base
        .into_iter()
        .map(|t| Tracked::Base(t, Arc::clone(&flow)))
        .collect();
    out.push(Tracked::Flow(FlowTool::new(
        FlowKind::Commit,
        Arc::clone(&flow),
        Arc::clone(&tree),
        remote.clone(),
    )?));
    for kind in [FlowKind::PrOpen, FlowKind::CiStatus, FlowKind::CiRerun] {
        out.push(Tracked::Flow(FlowTool::new(
            kind,
            Arc::clone(&flow),
            Arc::clone(&tree),
            remote.clone(),
        )?));
    }
    Ok(out)
}

impl<T: ToolPort, W: WorkingTree, H: CodeHost + CiProvider> ToolPort for Tracked<T, W, H> {
    fn spec(&self) -> &ToolSpec {
        match self {
            Tracked::Base(t, _) | Tracked::Plain(t) => t.spec(),
            Tracked::Flow(t) => t.spec(),
        }
    }

    fn paths(&self, args_json: &str) -> Result<Vec<String>, PortError> {
        match self {
            Tracked::Base(t, _) | Tracked::Plain(t) => t.paths(args_json),
            Tracked::Flow(t) => t.paths(args_json),
        }
    }

    fn granted(&self, args_json: &str) -> bool {
        match self {
            Tracked::Base(t, _) | Tracked::Plain(t) => t.granted(args_json),
            Tracked::Flow(t) => t.granted(args_json),
        }
    }

    async fn run(&self, ctx: ToolContext<'_>, args_json: &str) -> Result<ToolOutput, PortError> {
        match self {
            Tracked::Base(t, flow) => {
                let out = t.run(ctx, args_json).await?;
                if !out.is_error && WRITERS.contains(&t.spec().name.as_str()) {
                    let paths = t.paths(args_json)?;
                    lock(flow)?.touch(paths);
                }
                Ok(out)
            }
            Tracked::Flow(t) => t.run(ctx, args_json).await,
            Tracked::Plain(t) => t.run(ctx, args_json).await,
        }
    }
}

/// Host para un merlin sin conector de GitHub: nunca se llega a usar, porque
/// el [`RemoteSlot`] ya dice por qué no hay remoto.
#[derive(Debug, Default)]
pub struct NoHost;

impl CodeHost for NoHost {
    async fn push(&self, _: &merlin_ports::RepoRef, _: &str) -> Result<String, PortError> {
        Err(PortError::Invalid("sin conector de GitHub".into()))
    }

    async fn open_pull_request(
        &self,
        _: &merlin_ports::RepoRef,
        _: &merlin_ports::NewPullRequest,
    ) -> Result<merlin_ports::PullRequest, PortError> {
        Err(PortError::Invalid("sin conector de GitHub".into()))
    }

    async fn find_pull_request(
        &self,
        _: &merlin_ports::RepoRef,
        _: &str,
    ) -> Result<Option<merlin_ports::PullRequest>, PortError> {
        Err(PortError::Invalid("sin conector de GitHub".into()))
    }

    async fn update_pull_request_body(
        &self,
        _: &merlin_ports::RepoRef,
        _: u64,
        _: &str,
    ) -> Result<(), PortError> {
        Err(PortError::Invalid("sin conector de GitHub".into()))
    }
}

impl CiProvider for NoHost {
    async fn checks(
        &self,
        _: &merlin_ports::RepoRef,
        _: &str,
    ) -> Result<Vec<merlin_ports::CheckRun>, PortError> {
        Err(PortError::Invalid("sin conector de GitHub".into()))
    }

    async fn failed_log(
        &self,
        _: &merlin_ports::RepoRef,
        _: u64,
        _: usize,
    ) -> Result<String, PortError> {
        Err(PortError::Invalid("sin conector de GitHub".into()))
    }

    async fn rerun(&self, _: &merlin_ports::RepoRef, _: u64) -> Result<(), PortError> {
        Err(PortError::Invalid("sin conector de GitHub".into()))
    }
}
