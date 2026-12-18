//! Fakes en memoria de los puertos, para tests del núcleo sin red ni disco.

use crate::*;
use merlin_domain::SessionId;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

fn lock<T>(m: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, PortError> {
    m.lock()
        .map_err(|_| PortError::Other("mutex envenenado".into()))
}

/// Reloj que avanza `step` ms en cada lectura. `sleep` no espera: adelanta
/// el reloj y anota cuánto se pidió.
#[derive(Debug)]
pub struct StepClock {
    now: AtomicU64,
    step: u64,
    slept: Mutex<Vec<u64>>,
}

impl StepClock {
    pub fn new(start: u64, step: u64) -> Self {
        Self {
            now: AtomicU64::new(start),
            step,
            slept: Mutex::new(Vec::new()),
        }
    }

    /// Esperas pedidas, en orden.
    pub fn slept(&self) -> Vec<u64> {
        lock(&self.slept).map(|s| s.clone()).unwrap_or_default()
    }
}

impl Clock for StepClock {
    fn now(&self) -> UnixMillis {
        UnixMillis(self.now.fetch_add(self.step, Ordering::Relaxed))
    }

    async fn sleep(&self, ms: u64) {
        self.now.fetch_add(ms, Ordering::Relaxed);
        if let Ok(mut s) = lock(&self.slept) {
            s.push(ms);
        }
    }
}

/// Ids de sesión secuenciales: 1, 2, 3…
#[derive(Debug, Default)]
pub struct SeqIdGen(AtomicU64);

impl IdGen for SeqIdGen {
    fn session_id(&self) -> SessionId {
        SessionId::from_u128(u128::from(self.0.fetch_add(1, Ordering::Relaxed) + 1))
    }
}

/// Modelo con respuestas guionizadas. Emite un `TextDelta` por bloque de texto y un
/// `ToolUseStarted` por tool use, y guarda las peticiones recibidas.
#[derive(Debug, Default)]
pub struct ScriptedModel {
    script: Mutex<VecDeque<Result<ModelResponse, PortError>>>,
    requests: Mutex<Vec<ModelRequest>>,
    pub caps: Option<Capabilities>,
    /// Las primeras `hang` llamadas no responden nunca (un proveedor
    /// trabado): sirven para probar el corte por falta de respuesta.
    pub hang: std::sync::atomic::AtomicU32,
}

impl ScriptedModel {
    pub fn new(script: impl IntoIterator<Item = Result<ModelResponse, PortError>>) -> Self {
        Self {
            script: Mutex::new(script.into_iter().collect()),
            ..Self::default()
        }
    }

    pub fn requests(&self) -> Vec<ModelRequest> {
        lock(&self.requests).map(|r| r.clone()).unwrap_or_default()
    }
}

impl ModelPort for ScriptedModel {
    fn provider(&self) -> &str {
        "scripted"
    }

    fn capabilities(&self, _model: &str) -> Capabilities {
        self.caps.unwrap_or(Capabilities {
            prompt_cache: true,
            parallel_tools: true,
            thinking: false,
            structured_output: false,
            ctx_window: 200_000,
            max_output: 8_192,
        })
    }

    async fn complete<S: ModelSink>(
        &self,
        req: &ModelRequest,
        sink: &mut S,
    ) -> Result<ModelResponse, PortError> {
        lock(&self.requests)?.push(req.clone());
        let hung = self
            .hang
            .try_update(
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
                |n| n.checked_sub(1),
            )
            .is_ok();
        if hung {
            std::future::pending::<()>().await;
        }
        let next = lock(&self.script)?
            .pop_front()
            .ok_or_else(|| PortError::Other("guion agotado".into()))?;
        let resp = next?;
        for c in &resp.content {
            match c {
                Content::Text { text, .. } => sink.on_event(ModelEvent::TextDelta(text)),
                Content::Thinking { text, .. } => sink.on_event(ModelEvent::ThinkingDelta(text)),
                Content::ToolUse { id, name, .. } => {
                    sink.on_event(ModelEvent::ToolUseStarted { id, name })
                }
                Content::ToolResult { .. } => {}
            }
        }
        Ok(resp)
    }
}

/// Event store en memoria.
#[derive(Debug, Default)]
pub struct MemEventStore {
    inner: Mutex<MemInner>,
}

#[derive(Debug, Default)]
struct MemInner {
    by_session: HashMap<SessionId, Vec<StoredEvent>>,
    /// Orden de última escritura (la más reciente al final).
    recency: Vec<SessionId>,
}

impl EventStore for MemEventStore {
    async fn append(
        &self,
        session: SessionId,
        ts: UnixMillis,
        events: &[(&str, &[u8])],
    ) -> Result<Offset, PortError> {
        let mut g = lock(&self.inner)?;
        let log = g.by_session.entry(session).or_default();
        let mut last = log.last().map_or(0, |e| e.offset.0);
        for (kind, payload) in events {
            last += 1;
            log.push(StoredEvent {
                offset: Offset(last),
                ts,
                kind: (*kind).to_owned(),
                payload: payload.to_vec(),
            });
        }
        if !events.is_empty() {
            g.recency.retain(|s| *s != session);
            g.recency.push(session);
        }
        Ok(Offset(last))
    }

    async fn read(
        &self,
        session: SessionId,
        from: Offset,
        limit: usize,
    ) -> Result<Vec<StoredEvent>, PortError> {
        let g = lock(&self.inner)?;
        Ok(g.by_session
            .get(&session)
            .map(|log| {
                log.iter()
                    .filter(|e| e.offset >= from)
                    .take(limit)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn last_offset(&self, session: SessionId) -> Result<Offset, PortError> {
        let g = lock(&self.inner)?;
        Ok(Offset(
            g.by_session
                .get(&session)
                .and_then(|l| l.last())
                .map_or(0, |e| e.offset.0),
        ))
    }

    async fn sessions(&self) -> Result<Vec<SessionId>, PortError> {
        let g = lock(&self.inner)?;
        Ok(g.recency.iter().rev().copied().collect())
    }
}

/// CodeHost en memoria: registra pushes y PRs.
#[derive(Debug, Default)]
pub struct FakeCodeHost {
    pushes: Mutex<Vec<String>>,
    prs: Mutex<Vec<PullRequest>>,
    /// Los PR abiertos, como se pidieron.
    opened: Mutex<Vec<NewPullRequest>>,
    /// El CI del mismo host (GitHub es los dos).
    pub ci: FakeCi,
    /// Los issues del mismo host (GitHub es los tres).
    pub issues: FakeIssues,
}

impl FakeCodeHost {
    pub fn pushes(&self) -> Vec<String> {
        lock(&self.pushes).map(|p| p.clone()).unwrap_or_default()
    }

    /// Los PR que se abrieron, con su título y cuerpo.
    pub fn opened(&self) -> Vec<NewPullRequest> {
        lock(&self.opened).map(|p| p.clone()).unwrap_or_default()
    }
}

impl CodeHost for FakeCodeHost {
    async fn push(&self, _repo: &RepoRef, branch: &str) -> Result<String, PortError> {
        let mut p = lock(&self.pushes)?;
        p.push(branch.to_owned());
        Ok(format!("{:040x}", p.len()))
    }

    async fn open_pull_request(
        &self,
        repo: &RepoRef,
        pr: &NewPullRequest,
    ) -> Result<PullRequest, PortError> {
        let mut prs = lock(&self.prs)?;
        if prs.iter().any(|p| p.open && p.head == pr.head) {
            return Err(PortError::Invalid(format!(
                "ya hay un PR abierto para {}",
                pr.head
            )));
        }
        let number = prs.len() as u64 + 1;
        let created = PullRequest {
            number,
            url: format!(
                "https://example.invalid/{}/{}/pull/{number}",
                repo.owner, repo.name
            ),
            head: pr.head.clone(),
            head_sha: String::new(),
            open: true,
            body: pr.body.clone(),
        };
        prs.push(created.clone());
        lock(&self.opened)?.push(pr.clone());
        Ok(created)
    }

    async fn find_pull_request(
        &self,
        _repo: &RepoRef,
        head: &str,
    ) -> Result<Option<PullRequest>, PortError> {
        Ok(lock(&self.prs)?
            .iter()
            .find(|p| p.open && p.head == head)
            .cloned())
    }

    async fn update_pull_request_body(
        &self,
        _repo: &RepoRef,
        number: u64,
        body: &str,
    ) -> Result<(), PortError> {
        let mut prs = lock(&self.prs)?;
        let pr = prs
            .iter_mut()
            .find(|p| p.number == number)
            .ok_or_else(|| PortError::NotFound(format!("PR #{number}")))?;
        pr.body = body.to_owned();
        Ok(())
    }
}

impl FakeCodeHost {
    /// El cuerpo actual del PR `number` (después de las ediciones).
    pub fn body_of(&self, number: u64) -> Option<String> {
        lock(&self.prs)
            .ok()?
            .iter()
            .find(|p| p.number == number)
            .map(|p| p.body.clone())
    }
}

impl IssueTracker for FakeCodeHost {
    async fn issue(&self, repo: &RepoRef, number: u64) -> Result<Issue, PortError> {
        self.issues.issue(repo, number).await
    }

    async fn sub_issues(&self, repo: &RepoRef, number: u64) -> Result<Vec<Issue>, PortError> {
        self.issues.sub_issues(repo, number).await
    }

    async fn update_issue(
        &self,
        repo: &RepoRef,
        number: u64,
        update: &IssueUpdate,
    ) -> Result<(), PortError> {
        self.issues.update_issue(repo, number, update).await
    }

    async fn set_status(&self, repo: &RepoRef, number: u64, status: &str) -> Result<(), PortError> {
        self.issues.set_status(repo, number, status).await
    }
}

impl CiProvider for FakeCodeHost {
    async fn checks(&self, repo: &RepoRef, sha: &str) -> Result<Vec<CheckRun>, PortError> {
        self.ci.checks(repo, sha).await
    }

    async fn failed_log(
        &self,
        repo: &RepoRef,
        check_id: u64,
        max_bytes: usize,
    ) -> Result<String, PortError> {
        self.ci.failed_log(repo, check_id, max_bytes).await
    }

    async fn rerun(&self, repo: &RepoRef, check_id: u64) -> Result<(), PortError> {
        self.ci.rerun(repo, check_id).await
    }
}

/// CI en memoria: checks por sha y logs por check.
#[derive(Debug, Default)]
pub struct FakeCi {
    pub checks: Mutex<HashMap<String, Vec<CheckRun>>>,
    pub logs: Mutex<HashMap<u64, String>>,
    reruns: Mutex<Vec<u64>>,
}

impl FakeCi {
    pub fn reruns(&self) -> Vec<u64> {
        lock(&self.reruns).map(|r| r.clone()).unwrap_or_default()
    }
}

impl CiProvider for FakeCi {
    async fn checks(&self, _repo: &RepoRef, sha: &str) -> Result<Vec<CheckRun>, PortError> {
        Ok(lock(&self.checks)?.get(sha).cloned().unwrap_or_default())
    }

    async fn failed_log(
        &self,
        _repo: &RepoRef,
        check_id: u64,
        max_bytes: usize,
    ) -> Result<String, PortError> {
        let logs = lock(&self.logs)?;
        let log = logs
            .get(&check_id)
            .ok_or_else(|| PortError::NotFound(format!("check {check_id}")))?;
        // Cola del log sin cortar un carácter UTF-8 por la mitad.
        let mut start = log.len().saturating_sub(max_bytes);
        while !log.is_char_boundary(start) {
            start += 1;
        }
        Ok(log[start..].to_owned())
    }

    async fn rerun(&self, _repo: &RepoRef, check_id: u64) -> Result<(), PortError> {
        lock(&self.reruns)?.push(check_id);
        Ok(())
    }
}

/// Issues en memoria; los números de `prs` son PR, no issues.
#[derive(Debug, Default)]
pub struct FakeIssues {
    pub issues: Mutex<HashMap<u64, Issue>>,
    pub prs: Mutex<Vec<u64>>,
    /// El estado en el tablero de los issues que están en uno.
    pub board: Mutex<HashMap<u64, String>>,
    /// Si hay, `update_issue` falla con esto (sin permiso, sin red…).
    pub update_error: Mutex<Option<PortError>>,
    /// Si hay, `set_status` falla con esto.
    pub status_error: Mutex<Option<PortError>>,
}

impl IssueTracker for FakeIssues {
    async fn issue(&self, _repo: &RepoRef, number: u64) -> Result<Issue, PortError> {
        if lock(&self.prs)?.contains(&number) {
            return Err(PortError::Invalid(format!(
                "#{number} es un PR, no un issue"
            )));
        }
        lock(&self.issues)?
            .get(&number)
            .cloned()
            .ok_or_else(|| PortError::NotFound(format!("issue #{number}")))
    }

    async fn sub_issues(&self, _repo: &RepoRef, number: u64) -> Result<Vec<Issue>, PortError> {
        let issues = lock(&self.issues)?;
        if !issues.contains_key(&number) {
            return Err(PortError::NotFound(format!("issue #{number}")));
        }
        let mut out: Vec<Issue> = issues
            .values()
            .filter(|i| i.parent == Some(number))
            .cloned()
            .collect();
        out.sort_by_key(|i| i.number);
        Ok(out)
    }

    async fn update_issue(
        &self,
        _repo: &RepoRef,
        number: u64,
        update: &IssueUpdate,
    ) -> Result<(), PortError> {
        if let Some(e) = lock(&self.update_error)?.clone() {
            return Err(e);
        }
        let mut issues = lock(&self.issues)?;
        let issue = issues
            .get_mut(&number)
            .ok_or_else(|| PortError::NotFound(format!("issue #{number}")))?;
        if let Some(b) = &update.body {
            issue.body.clone_from(b);
        }
        for l in &update.add_labels {
            if !issue.labels.contains(l) {
                issue.labels.push(l.clone());
            }
        }
        Ok(())
    }

    async fn set_status(
        &self,
        _repo: &RepoRef,
        number: u64,
        status: &str,
    ) -> Result<(), PortError> {
        if let Some(e) = lock(&self.status_error)?.clone() {
            return Err(e);
        }
        let mut board = lock(&self.board)?;
        let slot = board.get_mut(&number).ok_or_else(|| {
            PortError::NotFound(format!("el issue #{number} no está en un tablero"))
        })?;
        status.clone_into(slot);
        Ok(())
    }
}

/// Carpeta de trabajo en memoria: `dirty` es lo que devuelve, `branches`
/// las que existen y `current` la rama en la que está.
#[derive(Debug)]
pub struct FakeTree {
    pub dirty: Mutex<Vec<String>>,
    /// Los de `dirty` que están sin rastrear.
    pub untracked: Mutex<Vec<String>>,
    pub base: String,
    pub branches: Mutex<Vec<String>>,
    pub current: Mutex<String>,
    pub origin: Option<RepoRef>,
    /// Commits hechos: `(archivos, título, cuerpo)`. Se limpian los sucios
    /// que entraron.
    pub commits: Mutex<Vec<(Vec<String>, String, String)>>,
    /// Si hay, el commit falla con este motivo (un hook que rechaza).
    pub reject: Mutex<Option<String>>,
    /// Si hay, el hook `pre-push` rechaza con este motivo.
    pub reject_push: Mutex<Option<String>>,
    /// Pushes hechos: `(repo, rama, cabecera de auth)`.
    pub pushes: Mutex<Vec<(String, String, String)>>,
    /// Lo que devuelve `change_hash`.
    pub change_hash: Mutex<String>,
}

impl Default for FakeTree {
    fn default() -> Self {
        Self {
            dirty: Mutex::default(),
            untracked: Mutex::default(),
            base: "main".into(),
            branches: Mutex::new(vec!["main".into()]),
            current: Mutex::new("main".into()),
            origin: Some(RepoRef {
                owner: "farelosoft".into(),
                name: "merlin".into(),
            }),
            commits: Mutex::default(),
            reject: Mutex::default(),
            reject_push: Mutex::default(),
            pushes: Mutex::default(),
            change_hash: Mutex::new("h0".into()),
        }
    }
}

impl WorkingTree for FakeTree {
    async fn change_hash(&self) -> Result<String, PortError> {
        Ok(lock(&self.change_hash)?.clone())
    }

    async fn dirty(&self) -> Result<Vec<String>, PortError> {
        Ok(lock(&self.dirty)?.clone())
    }

    async fn untracked(&self) -> Result<Vec<String>, PortError> {
        Ok(lock(&self.untracked)?.clone())
    }

    async fn default_base(&self) -> Result<String, PortError> {
        Ok(self.base.clone())
    }

    async fn switch_branch(&self, name: &str, base: &str) -> Result<BranchSwitch, PortError> {
        let mut branches = lock(&self.branches)?;
        let existed = branches.iter().any(|b| b == name);
        if !existed {
            if !branches.iter().any(|b| b == base) {
                return Err(PortError::NotFound(format!("rama base {base}")));
            }
            branches.push(name.to_owned());
        }
        *lock(&self.current)? = name.to_owned();
        Ok(BranchSwitch {
            name: name.to_owned(),
            base: base.to_owned(),
            existed,
        })
    }

    async fn commit(&self, paths: &[String], title: &str, body: &str) -> Result<Commit, PortError> {
        if let Some(why) = lock(&self.reject)?.clone() {
            return Err(PortError::Invalid(why));
        }
        let mut dirty = lock(&self.dirty)?;
        if !paths.iter().any(|p| dirty.contains(p)) {
            return Err(PortError::Invalid("nada que agregar al commit".into()));
        }
        dirty.retain(|d| !paths.contains(d));
        let mut commits = lock(&self.commits)?;
        commits.push((paths.to_vec(), title.to_owned(), body.to_owned()));
        Ok(Commit {
            sha: format!("{:040x}", commits.len()),
            files: paths.len(),
        })
    }

    async fn current_branch(&self) -> Result<Option<String>, PortError> {
        Ok(Some(lock(&self.current)?.clone()))
    }

    /// Los títulos de todos los commits hechos (la base no tiene ninguno).
    async fn commit_titles(&self, _base: &str) -> Result<Vec<String>, PortError> {
        Ok(lock(&self.commits)?.iter().map(|c| c.1.clone()).collect())
    }

    async fn pre_push(&self, _repo: &RepoRef) -> Result<(), PortError> {
        match lock(&self.reject_push)?.clone() {
            Some(why) => Err(PortError::Invalid(why)),
            None => Ok(()),
        }
    }

    async fn push(
        &self,
        repo: &RepoRef,
        branch: &str,
        auth: &GitAuth,
    ) -> Result<String, PortError> {
        let mut p = lock(&self.pushes)?;
        p.push((
            repo.to_string(),
            branch.to_owned(),
            auth.header().to_owned(),
        ));
        Ok(format!("{:040x}", lock(&self.commits)?.len()))
    }

    async fn origin(&self) -> Result<Option<RepoRef>, PortError> {
        Ok(self.origin.clone())
    }
}

/// Artifact store en memoria. Los handles son `mem-<n>`.
#[derive(Debug, Default)]
pub struct MemArtifactStore {
    items: Mutex<Vec<Vec<u8>>>,
}

impl ArtifactStore for MemArtifactStore {
    async fn put(&self, _kind: &str, bytes: Vec<u8>) -> Result<ArtifactId, PortError> {
        let mut items = lock(&self.items)?;
        items.push(bytes);
        Ok(ArtifactId(format!("mem-{}", items.len())))
    }

    async fn get(
        &self,
        id: &ArtifactId,
        offset: u64,
        len: usize,
    ) -> Result<ArtifactChunk, PortError> {
        let items = lock(&self.items)?;
        let item =
            id.0.strip_prefix("mem-")
                .and_then(|n| n.parse::<usize>().ok())
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| items.get(i))
                .ok_or_else(|| PortError::NotFound(format!("artifact {}", id.0)))?;
        let start = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(item.len());
        let end = start.saturating_add(len).min(item.len());
        Ok(ArtifactChunk {
            bytes: item.get(start..end).unwrap_or_default().to_vec(),
            total_bytes: item.len() as u64,
        })
    }
}

/// Registro de proyectos en memoria.
#[derive(Debug, Default)]
pub struct MemProjectStore {
    projects: Mutex<Vec<merlin_domain::Project>>,
}

impl ProjectStore for MemProjectStore {
    async fn add_project(&self, root: &str) -> Result<(merlin_domain::Project, bool), PortError> {
        let mut g = lock(&self.projects)?;
        if let Some(p) = g.iter().find(|p| p.root == root) {
            return Ok((p.clone(), false));
        }
        let name = merlin_domain::project_name(root, |n| g.iter().any(|p| p.name == n));
        let p = merlin_domain::Project {
            name,
            root: root.to_owned(),
        };
        g.push(p.clone());
        g.sort_by(|a, b| a.name.cmp(&b.name));
        Ok((p, true))
    }

    async fn remove_project(&self, name: &str) -> Result<bool, PortError> {
        let mut g = lock(&self.projects)?;
        let before = g.len();
        g.retain(|p| p.name != name);
        Ok(g.len() < before)
    }

    async fn projects(&self) -> Result<Vec<merlin_domain::Project>, PortError> {
        Ok(lock(&self.projects)?.clone())
    }
}

/// Configuración global en memoria.
#[derive(Debug, Default)]
pub struct MemConfigStore {
    pairs: Mutex<std::collections::BTreeMap<String, String>>,
}

impl ConfigStore for MemConfigStore {
    async fn set_config(&self, key: &str, value: &str) -> Result<(), PortError> {
        lock(&self.pairs)?.insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    async fn config(&self) -> Result<Vec<(String, String)>, PortError> {
        Ok(lock(&self.pairs)?
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect())
    }
}

/// `ChangeSource` en memoria: devuelve una foto fija si la base pedida (o
/// alguna candidata) está entre las ramas que conoce.
#[derive(Debug, Clone)]
pub struct FakeChangeSource {
    pub snapshot: ChangeSnapshot,
    /// Ramas que existen.
    pub branches: Vec<String>,
    /// Si está, `snapshot` falla con este error (p. ej. «no es un repo git»).
    pub error: Option<PortError>,
}

impl FakeChangeSource {
    /// Foto con este diff, sin archivos sin rastrear, y una rama `main`.
    pub fn with_diff(diff: &str) -> Self {
        Self {
            snapshot: ChangeSnapshot {
                head: Some(format!("{:040x}", 1)),
                base: ChangeBase::MergeBase {
                    with: "main".into(),
                    sha: format!("{:040x}", 0),
                },
                diff: diff.to_owned(),
                untracked: Vec::new(),
                generated: Vec::new(),
            },
            branches: vec!["main".into()],
            error: None,
        }
    }
}

impl ChangeSource for FakeChangeSource {
    async fn snapshot(&self, req: &ChangeRequest) -> Result<ChangeSnapshot, PortError> {
        if let Some(e) = &self.error {
            return Err(e.clone());
        }
        let wanted: Vec<&String> = match &req.base {
            Some(b) => vec![b],
            None => req.candidates.iter().collect(),
        };
        let Some(with) = wanted.into_iter().find(|b| self.branches.contains(b)) else {
            return Err(PortError::NotFound(
                "no existe la rama base; pasa otra con --base <ref>".into(),
            ));
        };
        let mut snap = self.snapshot.clone();
        if let ChangeBase::MergeBase { with: w, .. } = &mut snap.base {
            w.clone_from(with);
        }
        Ok(snap)
    }
}
