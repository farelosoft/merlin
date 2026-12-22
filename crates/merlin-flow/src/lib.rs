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

pub mod batch;
pub mod ci;
mod commit;
pub mod criteria;
mod define;
mod pr;
pub mod refine;

use merlin_domain::PermissionClass;
use merlin_domain::git_template::GitProfile;
use merlin_ports::{
    CiProvider, CodeHost, GitAuth, IssueTracker, PortError, ToolContext, ToolOutput, ToolPort,
    ToolSpec, WorkingTree,
};
use merlin_protocol::Event;
use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

pub const COMMIT: &str = "git.commit";
pub const PR_OPEN: &str = "pr.open";
pub const CI_STATUS: &str = "ci.status";
pub const CI_RERUN: &str = "ci.rerun";
pub const PROPOSE: &str = "criteria.propose";
/// Lo que recibe el modelo si intenta algo que no es de lectura en Definir.
pub const IN_DEFINE: &str = "primero acordemos los criterios (fase Definir): lee, pregunta y propón con criteria.propose; escribir y publicar se habilitan cuando la persona los apruebe";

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
    /// Fase Definir (ADR-0023 §0): solo tools de lectura y `criteria.propose`
    /// hasta que la persona apruebe o salte.
    defining: bool,
    /// Sesión de refinamiento por lote (#249): siempre en Definir; `issue`
    /// es la HU de turno.
    batch: Option<batch::Batch>,
    /// La última revisión de Melba que llegó. `pr.open` la usa si su huella
    /// es la del cambio de ahora.
    pub(crate) review: Option<LastReview>,
    /// `pr.open` no encontró una revisión al día (#261): la huella que pide
    /// revisar. El daemon la toma al terminar el turno y lanza a Melba.
    asked: Option<String>,
    /// Hay una revisión de Melba de esta sesión en curso.
    reviewing: bool,
    /// Al terminar la revisión en curso, el daemon le cuenta el resultado
    /// al agente para que siga (lo pidió `pr.open`).
    resume: bool,
    /// Huella que Melba no puede revisar (solo binarios, lockfiles o
    /// generados): `pr.open` la deja pasar.
    waived: Option<String>,
}

/// Una revisión de Melba terminada, como la usa `pr.open`.
#[derive(Debug, Clone)]
pub(crate) struct LastReview {
    pub(crate) hash: Option<String>,
    pub(crate) criteria: Vec<merlin_protocol::CriterionResult>,
    /// Por qué no deja publicar (rechazó el cambio), con los hallazgos.
    pub(crate) blocked: Option<String>,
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
            defining: false,
            batch: None,
            review: None,
            asked: None,
            reviewing: false,
            resume: false,
            waived: None,
        }
    }

    /// Sesión de refinamiento: recorre el lote en solo lectura.
    pub fn start_batch(&mut self, b: batch::Batch) {
        self.issue = b.current().map(|h| h.number);
        self.batch = Some(b);
        self.defining = true;
    }

    pub fn batch(&self) -> Option<&batch::Batch> {
        self.batch.as_ref()
    }

    /// Cierra la HU de turno del lote y pasa a la siguiente; devuelve qué
    /// decirle al agente. `None` fuera de un lote.
    pub(crate) fn close_current(&mut self, outcome: batch::Outcome) -> Option<String> {
        let b = self.batch.as_mut()?;
        let text = b.finish(outcome);
        self.issue = b.current().map(|h| h.number);
        Some(text)
    }

    /// Empieza en Definir: la HU no está refinada.
    pub fn define(&mut self) {
        self.defining = true;
    }

    pub fn defining(&self) -> bool {
        self.defining
    }

    /// La persona aprobó los criterios: queda `CriteriaAgreed` y se habilita
    /// construir.
    pub fn agree(
        &mut self,
        criteria: Vec<String>,
        scope: String,
        decisions: Vec<String>,
        approved_by: String,
        at: u64,
    ) {
        let ev = Event::CriteriaAgreed {
            criteria,
            scope,
            decisions,
            issue: self.issue,
            approved_by,
            at,
        };
        self.observe(&ev);
        self.emit(ev);
        // Un lote no construye: sigue en solo lectura.
        self.defining = self.batch.is_some();
    }

    /// La persona saltó el refinamiento: valen los criterios del issue (en
    /// un lote, la HU queda como estaba y sigue la próxima). Devuelve qué
    /// decirle al agente.
    pub fn skip(&mut self, reason: String) -> String {
        self.emit(Event::CriteriaSkipped {
            reason: reason.clone(),
            issue: self.issue,
        });
        if let Some(next) = self.close_current(batch::Outcome::Skipped(reason.clone())) {
            return format!("la persona saltó esta HU ({reason}): queda como estaba.\n\n{next}");
        }
        self.defining = false;
        format!(
            "la persona saltó el refinamiento ({reason}): valen los criterios del issue tal como están y ya puedes construir"
        )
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

    /// La persona olvidó la tarea (`/clear todo`): ni issue ni criterios, y
    /// sin HU que refinar no hay fase Definir. La rama y la revisión de
    /// Melba siguen.
    pub fn forget_issue(&mut self) {
        self.issue = None;
        self.criteria.clear();
        self.agreed = false;
        self.defining = false;
    }

    /// Los criterios acordados de la sesión; reemplaza los anteriores.
    pub fn set_criteria(&mut self, criteria: Vec<merlin_domain::criteria::Criterion>) {
        self.criteria = criteria;
    }

    /// Guarda la revisión que terminó; reemplaza a la anterior. `blocked`:
    /// por qué no deja publicar, si rechazó el cambio. Devuelve si `pr.open`
    /// la esperaba: entonces hay que contarle el resultado al agente.
    pub fn note_review(
        &mut self,
        diff_hash: Option<String>,
        criteria: Vec<merlin_protocol::CriterionResult>,
        blocked: Option<String>,
    ) -> bool {
        self.review = Some(LastReview {
            hash: diff_hash,
            criteria,
            blocked,
        });
        self.reviewing = false;
        std::mem::take(&mut self.resume)
    }

    /// La huella que `pr.open` pidió revisar en el turno que terminó, si
    /// la pidió. Quien la toma lanza la revisión o, si ya hay una en curso,
    /// la espera: en los dos casos el resultado vuelve al agente.
    pub fn take_asked(&mut self) -> Option<String> {
        let h = self.asked.take()?;
        self.resume = true;
        Some(h)
    }

    /// Se lanzó una revisión de Melba de esta sesión.
    pub fn reviewing(&mut self) {
        self.reviewing = true;
    }

    /// Hay una revisión de esta sesión en curso.
    pub fn is_reviewing(&self) -> bool {
        self.reviewing
    }

    /// La revisión no se pudo lanzar: no se espera nada.
    pub fn review_failed(&mut self) {
        self.reviewing = false;
        self.resume = false;
    }

    /// Melba no tiene nada que revisar en el cambio de huella `hash`:
    /// `pr.open` lo publica sin revisión.
    pub fn waive_review(&mut self, hash: String) {
        self.waived = Some(hash);
        self.resume = false;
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
    /// `criteria.propose`, solo en una sesión desde un issue.
    Propose,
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
                    "Publica la rama y abre su PR (o suma el push al PR que ya existe; nunca lo duplica). Haz antes los commits con git.commit. Tú das el tipo, el scope (opcional), el resumen y el cuerpo del PR siguiendo esta plantilla:\n{}\nmerlin arma el título (`{}`), valida rama, commits, título y cuerpo, corre el pre-push del repo y empuja sin forzar. No empuja a la rama base. Solo publica un cambio que Melba revisó sin rechazar: si falta la revisión, merlin la lanza al terminar tu turno y te cuenta el resultado.",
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
            FlowKind::Propose => ToolSpec {
                name: PROPOSE.into(),
                description: "Propone a la persona los criterios de aceptación de la HU (fase Definir). Cada criterio, medible y verificable con evidencia en el cambio; el alcance, en una frase; las decisiones que acordaron; y tus preguntas, si quedan. La persona aprueba, corrige (te llega su texto: ajusta y vuelve a proponer) o salta. Al aprobar, merlin escribe el issue y se habilitan escribir y publicar. No mandes el cuerpo del issue: solo esto.".into(),
                input_schema_json: r#"{"type":"object","properties":{"criteria":{"type":"array","items":{"type":"string"},"minItems":1},"scope":{"type":"string","description":"Qué entra y qué no, en una frase"},"decisions":{"type":"array","items":{"type":"string"}},"questions":{"type":"array","items":{"type":"string"}}},"required":["criteria","scope"],"additionalProperties":false}"#.into(),
                class: PermissionClass::Write,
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

impl<W: WorkingTree, H: CodeHost + CiProvider + IssueTracker> ToolPort for FlowTool<W, H> {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn paths(&self, args_json: &str) -> Result<Vec<String>, PortError> {
        match self.kind {
            FlowKind::Commit => commit::parse(args_json).map(|_| Vec::new()),
            FlowKind::PrOpen => pr::parse(args_json).map(|_| Vec::new()),
            FlowKind::CiStatus => ci::parse_status(args_json).map(|_| Vec::new()),
            FlowKind::CiRerun => ci::parse_rerun(args_json).map(|_| Vec::new()),
            FlowKind::Propose => define::parse(args_json).map(|_| Vec::new()),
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
            FlowKind::Propose => {
                define::run(
                    &self.flow,
                    &*self.tree,
                    &self.remote,
                    define::parse(args_json)?,
                )
                .await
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
    let mut kinds = vec![FlowKind::PrOpen, FlowKind::CiStatus, FlowKind::CiRerun];
    if lock(&flow)?.issue.is_some() {
        kinds.push(FlowKind::Propose);
    }
    for kind in kinds {
        out.push(Tracked::Flow(FlowTool::new(
            kind,
            Arc::clone(&flow),
            Arc::clone(&tree),
            remote.clone(),
        )?));
    }
    Ok(out)
}

impl<T, W, H> Tracked<T, W, H> {
    /// En Definir, lo que no es de lectura ni `criteria.propose` se niega
    /// antes de preguntar nada.
    fn gate(&self, class: PermissionClass, name: &str) -> Result<(), PortError> {
        let flow = match self {
            Tracked::Base(_, f) => f,
            Tracked::Flow(t) => &t.flow,
            Tracked::Plain(_) => return Ok(()),
        };
        if class != PermissionClass::Read && name != PROPOSE && lock(flow)?.defining {
            return Err(PortError::Invalid(IN_DEFINE.into()));
        }
        Ok(())
    }
}

impl<T: ToolPort, W: WorkingTree, H: CodeHost + CiProvider + IssueTracker> ToolPort
    for Tracked<T, W, H>
{
    fn spec(&self) -> &ToolSpec {
        match self {
            Tracked::Base(t, _) | Tracked::Plain(t) => t.spec(),
            Tracked::Flow(t) => t.spec(),
        }
    }

    fn paths(&self, args_json: &str) -> Result<Vec<String>, PortError> {
        let spec = self.spec();
        self.gate(spec.class, &spec.name)?;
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
        let spec = self.spec();
        if let Err(e) = self.gate(spec.class, &spec.name) {
            return Ok(output(e.to_string(), true));
        }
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

impl IssueTracker for NoHost {
    async fn issue(
        &self,
        _: &merlin_ports::RepoRef,
        _: u64,
    ) -> Result<merlin_ports::Issue, PortError> {
        Err(PortError::Invalid("sin conector de GitHub".into()))
    }

    async fn sub_issues(
        &self,
        _: &merlin_ports::RepoRef,
        _: u64,
    ) -> Result<Vec<merlin_ports::Issue>, PortError> {
        Err(PortError::Invalid("sin conector de GitHub".into()))
    }

    async fn update_issue(
        &self,
        _: &merlin_ports::RepoRef,
        _: u64,
        _: &merlin_ports::IssueUpdate,
    ) -> Result<(), PortError> {
        Err(PortError::Invalid("sin conector de GitHub".into()))
    }

    async fn set_status(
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
