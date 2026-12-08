//! Tools del flujo issue → PR que ejecuta el harness (ADR-0021 §3). El
//! modelo aporta el juicio (el resumen del commit, el cuerpo del PR); lo
//! determinista (qué archivos entran, la plantilla, git) lo hace merlin.
//!
//! - `git.commit` (write, permitida por defecto): agrega los archivos de la
//!   sesión y hace el commit con el título armado y validado con la
//!   plantilla del proyecto (ADR-0015).
//!
//! El estado de la sesión vive en un [`Flow`] compartido: el perfil git, el
//! issue, lo que estaba sucio al empezar, lo que escribieron `fs.write` y
//! `fs.edit` y los eventos que el observador guarda en la sesión
//! (`take_events`, como la revisión de Melba).

mod commit;

use merlin_domain::PermissionClass;
use merlin_domain::git_template::GitProfile;
use merlin_ports::{PortError, ToolContext, ToolOutput, ToolPort, ToolSpec, WorkingTree};
use merlin_protocol::Event;
use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

pub const COMMIT: &str = "git.commit";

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
        }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowKind {
    Commit,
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
        }
    }
}

/// Una tool del flujo sobre el estado compartido.
pub struct FlowTool<W> {
    kind: FlowKind,
    spec: ToolSpec,
    flow: SharedFlow,
    tree: Arc<W>,
}

impl<W> fmt::Debug for FlowTool<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FlowTool")
            .field("name", &self.spec.name)
            .finish_non_exhaustive()
    }
}

impl<W> FlowTool<W> {
    pub fn new(kind: FlowKind, flow: SharedFlow, tree: Arc<W>) -> Result<Self, PortError> {
        let spec = kind.spec(&lock(&flow)?.profile);
        Ok(Self {
            kind,
            spec,
            flow,
            tree,
        })
    }
}

impl<W: WorkingTree> ToolPort for FlowTool<W> {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn paths(&self, args_json: &str) -> Result<Vec<String>, PortError> {
        match self.kind {
            FlowKind::Commit => commit::parse(args_json).map(|_| Vec::new()),
        }
    }

    async fn run(&self, _: ToolContext<'_>, args_json: &str) -> Result<ToolOutput, PortError> {
        match self.kind {
            FlowKind::Commit => {
                commit::run(&self.flow, &*self.tree, commit::parse(args_json)?).await
            }
        }
    }
}

/// Las tools de una sesión con flujo: las de siempre (anotando lo que
/// escriben) más las del flujo.
pub enum Tracked<T, W> {
    Base(T, SharedFlow),
    Flow(FlowTool<W>),
    /// Sin flujo (una revisión, una carpeta que no es un repo).
    Plain(T),
}

impl<T: fmt::Debug, W> fmt::Debug for Tracked<T, W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Tracked::Base(t, _) | Tracked::Plain(t) => t.fmt(f),
            Tracked::Flow(t) => t.fmt(f),
        }
    }
}

/// `base` más las tools del flujo sobre `flow` y `tree`.
pub fn with_flow<T, W>(
    base: Vec<T>,
    flow: SharedFlow,
    tree: Arc<W>,
) -> Result<Vec<Tracked<T, W>>, PortError> {
    let mut out: Vec<Tracked<T, W>> = base
        .into_iter()
        .map(|t| Tracked::Base(t, Arc::clone(&flow)))
        .collect();
    out.push(Tracked::Flow(FlowTool::new(FlowKind::Commit, flow, tree)?));
    Ok(out)
}

impl<T: ToolPort, W: WorkingTree> ToolPort for Tracked<T, W> {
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
