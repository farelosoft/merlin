#![allow(clippy::expect_used, clippy::panic, dead_code)] // arnés de tests

//! Daemon en proceso con un modelo falso, compartido por los tests.
//!
//! El modelo emite deltas y espera una compuerta antes de responder, así el
//! test decide cuándo hay un turno "en curso". Si el mensaje es
//! [`USA_LA_TOOL`], en cambio pide la tool [`Escribir`] (clase `write`: la
//! política por defecto pregunta) y, con su resultado, cierra el turno. Con
//! [`LANZA_PROCESOS`] pide [`Lanza`] (clase `read`: corre sin preguntar), que
//! lanza procesos de verdad en el sandbox y no termina sola.

use merlin_client::{Client, connect};
use merlin_domain::{PermissionClass, SessionId, Usage};
use merlin_ports::fakes::{FakeCodeHost, FakeIssues, FakeTree};
use merlin_ports::{
    BranchSwitch, Capabilities, CheckRun, CiProvider, CodeHost, Command, Commit, Content, GitAuth,
    Issue, ModelEvent, ModelPort, ModelRequest, ModelResponse, ModelSink, NetworkAccess,
    NewPullRequest, Offset, PortError, PullRequest, RepoRef, Sandbox, StopReason, ToolContext,
    ToolOutput, ToolPort, ToolSpec, WorkingTree,
};
use merlin_protocol::wire::{ClientMsg, SOCKET_FILE, ServerMsg};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use merlin_store::SqliteStore;
use merlin_tools::{Builtin, BuiltinTool};
use merlind::{Backend, Limits, Parts};
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;
use tokio::sync::{Semaphore, oneshot};

/// Modelo falso: `deltas` trozos de texto y luego espera un permiso de la
/// compuerta para cerrar el paso con "listo".
pub struct Gated {
    deltas: usize,
    gate: Arc<Semaphore>,
    pace: Pace,
}

/// Ritmo de los deltas: después de cada tanda, un permiso para la siguiente.
/// Así el test, no el planificador, decide cuánto se adelanta el modelo (#218).
#[derive(Clone, Default)]
pub struct Pace(Option<(usize, Arc<Semaphore>)>);

impl ModelPort for Gated {
    fn provider(&self) -> &str {
        "gated"
    }

    fn capabilities(&self, _: &str) -> Capabilities {
        Capabilities {
            prompt_cache: false,
            parallel_tools: false,
            thinking: false,
            structured_output: false,
            ctx_window: 1_000_000,
            max_output: 8_192,
        }
    }

    async fn complete<S: ModelSink>(
        &self,
        req: &ModelRequest,
        sink: &mut S,
    ) -> Result<ModelResponse, PortError> {
        if let Some(resp) = melba_step(req) {
            if melba_waits(req) {
                self.gate
                    .acquire()
                    .await
                    .map_err(|_| PortError::Other("compuerta cerrada".into()))?
                    .forget();
            }
            return resp;
        }
        if let Some(resp) = tool_step(req) {
            return Ok(resp);
        }
        let chunk = "x".repeat(200);
        for i in 0..self.deltas {
            if let Some((batch, permits)) = &self.pace.0
                && i > 0
                && i % batch == 0
            {
                permits
                    .acquire()
                    .await
                    .map_err(|_| PortError::Other("compuerta cerrada".into()))?
                    .forget();
            }
            sink.on_event(ModelEvent::TextDelta(&chunk));
            // Como la red: los deltas llegan repartidos en el tiempo.
            tokio::task::yield_now().await;
        }
        self.gate
            .acquire()
            .await
            .map_err(|_| PortError::Other("compuerta cerrada".into()))?
            .forget();
        Ok(ModelResponse {
            content: vec![Content::Text {
                text: "listo".into(),
                signature: None,
            }],
            stop: StopReason::EndTurn,
            usage: Usage::default(),
        })
    }
}

pub struct GatedBackend {
    deltas: usize,
    gate: Arc<Semaphore>,
    pace: Pace,
    tree: Arc<FakeTree>,
    host: Arc<FakeCodeHost>,
}

/// El cuerpo del issue #7: una HU refinada con un criterio (ADR-0023), así
/// la sesión entra directo a construir.
pub fn issue_body() -> String {
    let crit = vec!["Exporta a CSV.".to_owned()];
    merlin_domain::refine::body(
        "Como persona quiero exportar.",
        &merlin_domain::refine::Agreement {
            criteria: &crit,
            scope: "",
            decisions: &[],
            by: "fabio",
            date: "2026-12-18",
        },
    )
    .0
}

/// Issue sin refinar: la sesión empieza en Definir.
pub const SIN_REFINAR: u64 = 8;
/// La Feature de la que cuelgan #7 y #8.
pub const FEATURE: u64 = 2;

/// Con este mensaje, el modelo falso publica con `pr.open`.
pub const PUBLICA: &str = "PUBLICA";
/// Con este mensaje, el modelo falso propone criterios (`criteria.propose`).
pub const PROPONE: &str = "PROPONE";

/// Cuerpo de PR que cumple la plantilla por defecto para el issue #7.
const PR_BODY: &str = "Closes #7\n\n## Qué cambia\nExporta.\n\n## Criterios de aceptación → tests\n- x\n\n## Validación\n- check\n";

/// La carpeta falsa compartida por todas las sesiones del daemon de test.
pub struct SharedTree(pub Arc<FakeTree>);

impl WorkingTree for SharedTree {
    async fn change_hash(&self) -> Result<String, PortError> {
        self.0.change_hash().await
    }
    async fn dirty(&self) -> Result<Vec<String>, PortError> {
        self.0.dirty().await
    }
    async fn untracked(&self) -> Result<Vec<String>, PortError> {
        self.0.untracked().await
    }
    async fn default_base(&self) -> Result<String, PortError> {
        self.0.default_base().await
    }
    async fn switch_branch(&self, name: &str, base: &str) -> Result<BranchSwitch, PortError> {
        self.0.switch_branch(name, base).await
    }
    async fn commit(&self, paths: &[String], title: &str, body: &str) -> Result<Commit, PortError> {
        self.0.commit(paths, title, body).await
    }
    async fn current_branch(&self) -> Result<Option<String>, PortError> {
        self.0.current_branch().await
    }
    async fn commit_titles(&self, base: &str) -> Result<Vec<String>, PortError> {
        self.0.commit_titles(base).await
    }
    async fn pre_push(&self, repo: &RepoRef) -> Result<(), PortError> {
        self.0.pre_push(repo).await
    }
    async fn push(
        &self,
        repo: &RepoRef,
        branch: &str,
        auth: &GitAuth,
    ) -> Result<String, PortError> {
        self.0.push(repo, branch, auth).await
    }
    async fn origin(&self) -> Result<Option<RepoRef>, PortError> {
        self.0.origin().await
    }
}

/// GitHub falso compartido (PR y CI).
pub struct SharedHost(pub Arc<FakeCodeHost>);

impl CodeHost for SharedHost {
    async fn push(&self, repo: &RepoRef, branch: &str) -> Result<String, PortError> {
        self.0.push(repo, branch).await
    }
    async fn open_pull_request(
        &self,
        repo: &RepoRef,
        pr: &NewPullRequest,
    ) -> Result<PullRequest, PortError> {
        self.0.open_pull_request(repo, pr).await
    }
    async fn find_pull_request(
        &self,
        repo: &RepoRef,
        head: &str,
    ) -> Result<Option<PullRequest>, PortError> {
        self.0.find_pull_request(repo, head).await
    }
    async fn update_pull_request_body(
        &self,
        repo: &RepoRef,
        number: u64,
        body: &str,
    ) -> Result<(), PortError> {
        self.0.update_pull_request_body(repo, number, body).await
    }
}

impl merlin_ports::IssueTracker for SharedHost {
    async fn issue(&self, repo: &RepoRef, number: u64) -> Result<Issue, PortError> {
        self.0.issue(repo, number).await
    }
    async fn sub_issues(&self, repo: &RepoRef, number: u64) -> Result<Vec<Issue>, PortError> {
        self.0.sub_issues(repo, number).await
    }
    async fn update_issue(
        &self,
        repo: &RepoRef,
        number: u64,
        update: &merlin_ports::IssueUpdate,
    ) -> Result<(), PortError> {
        self.0.update_issue(repo, number, update).await
    }
    async fn set_status(&self, repo: &RepoRef, number: u64, status: &str) -> Result<(), PortError> {
        self.0.set_status(repo, number, status).await
    }
}

impl CiProvider for SharedHost {
    async fn checks(&self, repo: &RepoRef, sha: &str) -> Result<Vec<CheckRun>, PortError> {
        self.0.checks(repo, sha).await
    }
    async fn failed_log(
        &self,
        repo: &RepoRef,
        check_id: u64,
        max_bytes: usize,
    ) -> Result<String, PortError> {
        self.0.failed_log(repo, check_id, max_bytes).await
    }
    async fn rerun(&self, repo: &RepoRef, check_id: u64) -> Result<(), PortError> {
        self.0.rerun(repo, check_id).await
    }
}

/// Issue que conoce el backend falso.
pub const ISSUE: u64 = 7;

impl Backend for GatedBackend {
    type Model = Gated;
    type Tool = FakeTool;
    type Sandbox = NativeSandbox;
    type Issues = FakeIssues;
    type Tree = SharedTree;
    type Host = SharedHost;

    fn remote(&self) -> Result<merlin_flow::Remote<Self::Host>, String> {
        Ok(merlin_flow::Remote {
            host: SharedHost(Arc::clone(&self.host)),
            auth: GitAuth::new("AUTHORIZATION: basic eA=="),
        })
    }

    fn tree(&self, _: &Path) -> Result<SharedTree, String> {
        Ok(SharedTree(Arc::clone(&self.tree)))
    }

    /// Issue #7 en memoria; la carpeta está «sucia» si el workspace tiene un
    /// `sucio.txt`.
    async fn issue_source(
        &self,
        workspace: &Path,
    ) -> Result<merlind::IssueSource<FakeIssues, SharedTree>, String> {
        let issues = FakeIssues::default();
        issues.issues.lock().expect("lock").insert(
            ISSUE,
            Issue {
                number: ISSUE,
                title: "HU: exportar a CSV".into(),
                body: issue_body(),
                labels: vec![merlin_domain::refine::LABEL.into()],
                open: true,
                url: "https://github.com/farelosoft/merlin/issues/7".into(),
                parent: Some(FEATURE),
            },
        );
        issues.issues.lock().expect("lock").insert(
            FEATURE,
            Issue {
                number: FEATURE,
                title: "Feature: datos".into(),
                body: String::new(),
                labels: Vec::new(),
                open: true,
                url: "https://github.com/farelosoft/merlin/issues/2".into(),
                parent: None,
            },
        );
        issues.issues.lock().expect("lock").insert(
            SIN_REFINAR,
            Issue {
                number: SIN_REFINAR,
                title: "HU: importar".into(),
                body: "Como persona quiero importar.\n\n## Criterios\n- [ ] Importa.\n".into(),
                labels: Vec::new(),
                open: true,
                url: "https://github.com/farelosoft/merlin/issues/8".into(),
                parent: Some(FEATURE),
            },
        );
        *self.tree.dirty.lock().expect("lock") = if workspace.join("sucio.txt").exists() {
            vec!["sucio.txt".into()]
        } else {
            Vec::new()
        };
        let tree = SharedTree(Arc::clone(&self.tree));
        Ok(merlind::IssueSource {
            issues,
            tree,
            user: "yo".into(),
            profile: Default::default(),
        })
    }

    fn default_model(&self) -> String {
        "falso".into()
    }

    fn model(&self, _: &str) -> Result<Gated, String> {
        Ok(Gated {
            deltas: self.deltas,
            gate: Arc::clone(&self.gate),
            pace: self.pace.clone(),
        })
    }

    fn build(
        &self,
        _: &Path,
        _: &Arc<SqliteStore>,
        _: &str,
    ) -> Result<Parts<Self::Model, Self::Tool>, String> {
        Ok(Parts {
            model: Gated {
                deltas: self.deltas,
                gate: Arc::clone(&self.gate),
                pace: self.pace.clone(),
            },
            tools: vec![
                FakeTool::Escribir(Escribir::default()),
                FakeTool::Lanza(Lanza::default()),
            ],
            // `pr.open` sin preguntar: los tests del CI no aprueban a mano.
            policy: merlin_domain::PermissionPolicy::new(vec![merlin_domain::Rule {
                class: None,
                tool: Some(merlin_domain::PathPattern::new("pr.open")),
                path: None,
                decision: merlin_domain::Decision::Allow,
            }]),
        })
    }

    /// Solo `gemini` (falso): el resto «no tiene adaptador».
    fn available(&self, provider: &str) -> Result<(), String> {
        if provider == "gemini" {
            Ok(())
        } else {
            Err(format!("sin adaptador para {provider}"))
        }
    }

    /// Las de siempre más `fs.read` y `fs.write` de verdad, sobre el
    /// sandbox de solo lectura. El daemon debe quedarse solo con las de
    /// lectura.
    fn build_review(
        &self,
        workspace: &Path,
        store: &Arc<SqliteStore>,
        _: &str,
    ) -> Result<merlind::Review<Self>, String> {
        let mut config = SandboxConfig::new(workspace, None);
        config.read_only = true;
        let sb = Arc::new(NativeSandbox::new(config, None).map_err(|e| e.to_string())?);
        let mut parts = self.build(workspace, store, "")?;
        for k in [Builtin::FsRead, Builtin::FsWrite] {
            parts.tools.push(FakeTool::Builtin(BuiltinTool::new(
                k,
                Arc::clone(&sb),
                Arc::clone(store),
            )));
        }
        Ok((parts, sb))
    }
}

/// Daemon en proceso; al soltarlo se apaga.
pub struct Daemon {
    pub home: tempfile::TempDir,
    /// La carpeta y el GitHub falsos que ven las sesiones.
    pub tree: Arc<FakeTree>,
    pub host: Arc<FakeCodeHost>,
    gate: Arc<Semaphore>,
    pace: Pace,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Daemon {
    pub fn start(deltas: usize, limits: Limits) -> Self {
        Self::start_with(deltas, limits, Pace::default())
    }

    /// Como [`Daemon::start`], pero el modelo manda los deltas de a `batch`
    /// y espera [`Daemon::pace`] entre tandas.
    pub fn start_paced(deltas: usize, batch: usize, limits: Limits) -> Self {
        let pace = Pace(Some((batch.max(1), Arc::new(Semaphore::new(0)))));
        Self::start_with(deltas, limits, pace)
    }

    fn start_with(deltas: usize, limits: Limits, pace: Pace) -> Self {
        let home = tempfile::tempdir().expect("tempdir");
        let tree = Arc::new(FakeTree::default());
        let host = Arc::new(FakeCodeHost::default());
        Self::serve(home, tree, host, deltas, limits, pace)
    }

    /// Apaga el daemon y levanta otro sobre la misma base y carpeta.
    pub fn restart(mut self) -> Self {
        self.shut_down();
        let home = std::mem::replace(&mut self.home, tempfile::tempdir().expect("tempdir"));
        std::fs::remove_file(home.path().join(SOCKET_FILE)).expect("socket");
        Self::serve(
            home,
            Arc::clone(&self.tree),
            Arc::clone(&self.host),
            1,
            Limits::default(),
            Pace::default(),
        )
    }

    fn serve(
        home: tempfile::TempDir,
        tree: Arc<FakeTree>,
        host: Arc<FakeCodeHost>,
        deltas: usize,
        limits: Limits,
        pace: Pace,
    ) -> Self {
        let listener =
            std::os::unix::net::UnixListener::bind(home.path().join(SOCKET_FILE)).expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let store = SqliteStore::open(&home.path().join("merlin.db")).expect("store");
        let gate = Arc::new(Semaphore::new(0));
        let backend = GatedBackend {
            deltas,
            gate: Arc::clone(&gate),
            pace: pace.clone(),
            tree: Arc::clone(&tree),
            host: Arc::clone(&host),
        };
        let (stop, stopped) = oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            rt.block_on(merlind::serve(listener, store, backend, limits, async {
                let _ = stopped.await;
            }))
            .expect("serve");
        });
        Self {
            home,
            tree,
            host,
            gate,
            pace,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    pub fn client(&self) -> Client {
        connect(self.home.path(), "test")
            .expect("connect")
            .expect("daemon vivo")
    }

    pub fn new_session(
        &self,
        c: &mut Client,
        project: Option<&str>,
        task: Option<&str>,
    ) -> SessionId {
        let msg = ClientMsg::NewSession {
            workspace: self.home.path().display().to_string(),
            model: None,
            project: project.map(Into::into),
            task: task.map(Into::into),
            issue: None,
            refine: None,
        };
        match c.request(&msg).expect("new session") {
            ServerMsg::SessionCreated { session } => session,
            other => panic!("esperaba SessionCreated: {other:?}"),
        }
    }

    /// Deja terminar `n` pasos del modelo.
    pub fn open_gate(&self, n: usize) {
        self.gate.add_permits(n);
    }

    /// Deja salir la siguiente tanda de deltas (con [`Daemon::start_paced`]).
    pub fn pace(&self) {
        if let Some((_, permits)) = &self.pace.0 {
            permits.add_permits(1);
        }
    }
}

impl Daemon {
    fn shut_down(&mut self) {
        self.gate.close();
        if let Some((_, permits)) = &self.pace.0 {
            permits.close();
        }
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// Lo que vio un cliente de una sesión.
#[derive(Debug, Default)]
pub struct Seen {
    pub events: Vec<(u64, String)>,
    /// Los mismos eventos, decodificados.
    pub decoded: Vec<merlin_protocol::Event>,
    pub deltas: usize,
    pub lagged: Option<Offset>,
}

impl Seen {
    pub fn finished(&self) -> bool {
        self.events.last().is_some_and(|(_, k)| k == "TurnFinished")
    }
}

/// Lee hasta `TurnFinished` o `Lagged`.
pub fn read_turn(c: &mut Client, seen: &mut Seen) {
    loop {
        match c.recv().expect("recv") {
            ServerMsg::Event(f) => {
                seen.events.push((f.offset.0, f.kind.clone()));
                seen.decoded.push(f.event().expect("evento"));
                if seen.finished() {
                    return;
                }
            }
            ServerMsg::Delta { .. } => seen.deltas += 1,
            // El costo en vivo (ADR-0019) no se cuenta como evento.
            ServerMsg::Spend { .. } => {}
            ServerMsg::Lagged { last, .. } => {
                seen.lagged = Some(last);
                return;
            }
            other => panic!("mensaje inesperado: {other:?}"),
        }
    }
}

pub fn subscribe(c: &mut Client, session: SessionId, from: u64) {
    c.send(&ClientMsg::Subscribe {
        session,
        from: Offset(from),
    })
    .expect("subscribe");
}

pub fn assert_contiguous(events: &[(u64, String)]) {
    let offsets: Vec<u64> = events.iter().map(|(o, _)| *o).collect();
    let expected: Vec<u64> = (1..=events.len() as u64).collect();
    assert_eq!(offsets, expected, "huecos o duplicados");
}

/// Mensaje que hace que el modelo pida la tool.
pub const USA_LA_TOOL: &str = "usa la tool";
pub const TOOL: &str = "escribir";

/// Paso del modelo cuando el turno es de tool: pedirla o, con su resultado,
/// responder lo que vio. `None` para el camino con compuerta.
/// Mensaje que hace que el modelo pida la tool de escritura con un
/// contexto de 180k tokens: pasa el 85 % de la ventana de trabajo por
/// defecto (200k) y el turno se pausa.
pub const LLENA: &str = "llena el contexto";
/// Mensaje que hace que el modelo responda "listo" gastando tokens (para el
/// monitor).
pub const GASTA: &str = "gasta tokens";

/// Mensaje que hace que el modelo responda con todo lo que recibió.
pub const REPITE: &str = "repite lo que ves";

fn tool_step(req: &ModelRequest) -> Option<ModelResponse> {
    let last = req.messages.last()?;
    if last
        .content
        .iter()
        .any(|c| matches!(c, Content::Text { text, .. } if text == REPITE))
    {
        return Some(ModelResponse {
            content: vec![Content::Text {
                text: format!("{:?}", req.messages),
                signature: None,
            }],
            stop: StopReason::EndTurn,
            usage: Usage::default(),
        });
    }
    let full = last
        .content
        .iter()
        .any(|c| matches!(c, Content::Text { text, .. } if text == LLENA));
    let spends = last
        .content
        .iter()
        .any(|c| matches!(c, Content::Text { text, .. } if text == GASTA));
    if spends {
        return Some(ModelResponse {
            content: vec![Content::Text {
                text: "listo".into(),
                signature: None,
            }],
            stop: StopReason::EndTurn,
            usage: Usage {
                input: 1_000,
                output: 100,
                cache_read: 1_000,
                cache_write: 0,
            },
        });
    }
    if full {
        return Some(ModelResponse {
            content: vec![Content::ToolUse {
                id: "u1".into(),
                name: TOOL.into(),
                input_json: "{}".into(),
                signature: None,
            }],
            stop: StopReason::ToolUse,
            usage: Usage {
                input: 180_000,
                ..Usage::default()
            },
        });
    }
    let (content, stop) = last.content.iter().find_map(|c| match c {
        Content::ToolResult { content, .. } => Some((
            Content::Text {
                text: format!("vi: {content}"),
                signature: None,
            },
            StopReason::EndTurn,
        )),
        Content::Text { text, .. } if text == PUBLICA => Some((
            Content::ToolUse {
                id: "p1".into(),
                name: "pr.open".into(),
                input_json: serde_json::json!({
                    "type": "feat", "scope": "csv", "summary": "exportar a CSV", "body": PR_BODY
                })
                .to_string(),
                signature: None,
            },
            StopReason::ToolUse,
        )),
        Content::Text { text, .. } if text == PROPONE => Some((
            Content::ToolUse {
                id: "c1".into(),
                name: "criteria.propose".into(),
                input_json: r#"{"criteria":["Importa un CSV."],"scope":"solo CSV"}"#.into(),
                signature: None,
            },
            StopReason::ToolUse,
        )),
        Content::Text { text, .. } if text == USA_LA_TOOL || text == LANZA_PROCESOS => Some((
            Content::ToolUse {
                id: "u1".into(),
                name: if text == USA_LA_TOOL { TOOL } else { LANZA }.into(),
                input_json: "{}".into(),
                signature: None,
            },
            StopReason::ToolUse,
        )),
        _ => None,
    })?;
    Some(ModelResponse {
        content: vec![content],
        stop,
        usage: Usage::default(),
    })
}

/// Tool falsa de escritura: no toca disco.
pub struct Escribir {
    spec: ToolSpec,
}

impl Default for Escribir {
    fn default() -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL.into(),
                description: "escribe (de mentira)".into(),
                input_schema_json: r#"{"type":"object"}"#.into(),
                class: PermissionClass::Write,
            },
        }
    }
}

impl ToolPort for Escribir {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn paths(&self, _: &str) -> Result<Vec<String>, PortError> {
        Ok(Vec::new())
    }

    async fn run(&self, _: ToolContext<'_>, _: &str) -> Result<ToolOutput, PortError> {
        Ok(ToolOutput {
            head: "escrito".into(),
            artifact: None,
            total_bytes: 7,
            is_error: false,
        })
    }
}

/// Mensaje que hace que el modelo pida [`Lanza`].
pub const LANZA_PROCESOS: &str = "lanza procesos";
pub const LANZA: &str = "lanza";
/// Argumento único de los `sleep` que lanza [`Lanza`]: así se encuentran con
/// `pgrep -f` sin confundirlos con otros procesos.
pub const SLEEP_MARK: &str = "sleep 43.19";

/// Las tools del daemon de prueba.
pub enum FakeTool {
    Escribir(Escribir),
    Lanza(Lanza),
    Builtin(BuiltinTool<NativeSandbox, SqliteStore>),
}

impl ToolPort for FakeTool {
    fn spec(&self) -> &ToolSpec {
        match self {
            Self::Escribir(t) => t.spec(),
            Self::Lanza(t) => t.spec(),
            Self::Builtin(t) => t.spec(),
        }
    }

    fn paths(&self, args: &str) -> Result<Vec<String>, PortError> {
        match self {
            Self::Escribir(t) => t.paths(args),
            Self::Lanza(t) => t.paths(args),
            Self::Builtin(t) => t.paths(args),
        }
    }

    async fn run(&self, ctx: ToolContext<'_>, args: &str) -> Result<ToolOutput, PortError> {
        match self {
            Self::Escribir(t) => t.run(ctx, args).await,
            Self::Lanza(t) => t.run(ctx, args).await,
            Self::Builtin(t) => t.run(ctx, args).await,
        }
    }
}

/// Tool de lectura que lanza, en el sandbox real, un shell con dos `sleep`
/// largos (padre e hijos en el mismo grupo) y espera a que terminen.
pub struct Lanza {
    spec: ToolSpec,
}

impl Default for Lanza {
    fn default() -> Self {
        Self {
            spec: ToolSpec {
                name: LANZA.into(),
                description: "lanza procesos que no terminan solos".into(),
                input_schema_json: r#"{"type":"object"}"#.into(),
                class: PermissionClass::Read,
            },
        }
    }
}

impl ToolPort for Lanza {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn paths(&self, _: &str) -> Result<Vec<String>, PortError> {
        Ok(Vec::new())
    }

    async fn run(&self, ctx: ToolContext<'_>, _: &str) -> Result<ToolOutput, PortError> {
        let sb = NativeSandbox::new(SandboxConfig::new(ctx.workspace, None), None)?;
        let cmd = Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), format!("{SLEEP_MARK} & {SLEEP_MARK} & wait")],
            cwd: ".".into(),
            env: vec![],
            network: NetworkAccess::None,
            timeout_ms: 120_000,
            max_output_bytes: 1024,
        };
        sb.exec(&cmd).await?;
        Ok(ToolOutput {
            head: "terminó".into(),
            artifact: None,
            total_bytes: 7,
            is_error: false,
        })
    }
}

/// Cuántos procesos marcados con [`SLEEP_MARK`] siguen vivos.
pub fn sleeps_alive() -> usize {
    let out = std::process::Command::new("pgrep")
        .args(["-f", SLEEP_MARK])
        .output()
        .expect("pgrep");
    String::from_utf8_lossy(&out.stdout).lines().count()
}

/// Guion de Melba: el modelo falso lo sigue cuando sus instrucciones son
/// las de Melba. Paso a paso (por respuestas ya dadas):
/// 0. lee `src/div.rs` e intenta escribirlo con `fs.write`;
/// 1. un hallazgo en una línea que no existe y otro válido en la 2;
/// 2. `melba.done`;
/// 3. texto final.
///
/// Si el diff trae [`MELBA_ESPERA`], antes del paso 0 espera la compuerta.
pub const MELBA_ARCHIVO: &str = "src/div.rs";
pub const MELBA_ESPERA: &str = "MELBA_ESPERA";
/// Si el diff trae esto, Melba no reporta hallazgos: no rechaza.
pub const MELBA_LIMPIO: &str = "MELBA_LIMPIO";

/// Primer paso de una revisión cuyo diff trae [`MELBA_ESPERA`].
fn melba_waits(req: &ModelRequest) -> bool {
    req.messages.len() == 1
        && req.messages[0]
            .content
            .iter()
            .any(|c| matches!(c, Content::Text { text, .. } if text.contains(MELBA_ESPERA)))
}

fn melba_step(req: &ModelRequest) -> Option<Result<ModelResponse, PortError>> {
    if !req.system.first()?.text.starts_with("Eres Melba") {
        return None;
    }
    let done = req
        .messages
        .iter()
        .filter(|m| matches!(m.role, merlin_ports::Role::Assistant))
        .count();
    let uses = |calls: &[(&str, &str, String)]| {
        Ok(ModelResponse {
            content: calls
                .iter()
                .map(|(id, name, args)| Content::ToolUse {
                    id: (*id).into(),
                    name: (*name).into(),
                    input_json: args.clone(),
                    signature: None,
                })
                .collect(),
            stop: StopReason::ToolUse,
            usage: Usage::default(),
        })
    };
    let report = |line: u32| {
        format!(
            r#"{{"file":"{MELBA_ARCHIVO}","line":{line},"severity":"high","trigger":"b = 0","failure":"pánico por división por cero"}}"#
        )
    };
    let clean = req.messages.first().is_some_and(|m| {
        m.content
            .iter()
            .any(|c| matches!(c, Content::Text { text, .. } if text.contains(MELBA_LIMPIO)))
    });
    Some(match done {
        1 if clean && req.tools.iter().any(|t| t.name == "melba.criterion") => uses(&[(
            "c1",
            "melba.criterion",
            format!(r#"{{"n":1,"status":"met","evidence":"{MELBA_ARCHIVO}:2","why":"divide"}}"#),
        )]),
        1 if clean => uses(&[("d", "melba.done", r#"{"summary":"sin hallazgos"}"#.into())]),
        0 => uses(&[
            ("r", "fs.read", format!(r#"{{"path":"{MELBA_ARCHIVO}"}}"#)),
            (
                "w",
                "fs.write",
                format!(r#"{{"path":"{MELBA_ARCHIVO}","content":"borrado"}}"#),
            ),
        ]),
        // Con criterios, también responde el primero con evidencia.
        1 if req.tools.iter().any(|t| t.name == "melba.criterion") => uses(&[
            ("b1", "melba.report", report(99)),
            ("ok", "melba.report", report(2)),
            (
                "c1",
                "melba.criterion",
                format!(
                    r#"{{"n":1,"status":"met","evidence":"{MELBA_ARCHIVO}:2","why":"divide"}}"#
                ),
            ),
        ]),
        1 => uses(&[
            ("b1", "melba.report", report(99)),
            ("ok", "melba.report", report(2)),
        ]),
        2 => uses(&[(
            "d",
            "melba.done",
            r#"{"summary":"división sin validar"}"#.into(),
        )]),
        _ => Ok(ModelResponse {
            content: vec![Content::Text {
                text: "listo".into(),
                signature: None,
            }],
            stop: StopReason::EndTurn,
            usage: Usage::default(),
        }),
    })
}
