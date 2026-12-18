#![allow(clippy::expect_used, clippy::panic, clippy::print_stderr)] // tests de integración
//! Corpus de bugs sembrados (#134, criterio de salida de M3): repos chicos
//! con un cambio que mete un bug conocido y su `archivo:línea`.
//!
//! - `los_fixtures_arman_su_repo_y_el_bug_cae_en_el_diff` corre siempre: cada
//!   fixture arma su repo y la línea esperada está en el cambio.
//! - `corpus_con_modelo_real` corre con `--ignored` y la key del proveedor
//!   de `MERLIN_MODEL` (por defecto Gemini): lanza
//!   a Melba sobre cada fixture 3 veces y reporta aciertos, línea, costo y
//!   pasos. Criterio: el bug a ±2 líneas en al menos 2 de 3 corridas.
//!
//! ```sh
//! MERLIN_MODEL=cerebras/gpt-oss-120b \
//!   cargo test --release -p merlind --test corpus -- --ignored --nocapture
//! ```
//!
//! `MELBA_CORPUS_RUNS` cambia las corridas; `MELBA_CORPUS_ONLY` filtra por
//! nombre de fixture; `MERLIN_MODEL`, el modelo.

mod common;

use merlin_client::{Client, connect};
use merlin_domain::{SessionId, Usage};
use merlin_ports::{EventStore, UnixMillis};
use merlin_protocol::CriterionStatus;
use merlin_protocol::wire::{ClientMsg, SOCKET_FILE, ServerMsg};
use merlin_protocol::{Event, FindingFlag, Verdict};
use merlin_store::SqliteStore;
use merlind::{Backend, Limits, NativeBackend};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// Margen de línea con el que el bug cuenta como encontrado.
const MARGEN: u32 = 2;

/// Un fixture: `base/` (lo que hay en `main`), `change/` (lo que el cambio
/// escribe encima) y `expected.json`.
struct Fixture {
    name: String,
    dir: PathBuf,
    goal: String,
    kind: String,
    lang: String,
    file: String,
    line: u32,
    needle: String,
}

fn fixtures() -> Vec<Fixture> {
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/merlin-melba/tests/fixtures");
    let mut out: Vec<Fixture> = std::fs::read_dir(&root)
        .expect("fixtures")
        .filter_map(Result::ok)
        .filter(|e| e.path().join("expected.json").is_file())
        .map(|e| {
            let dir = e.path();
            let text = std::fs::read_to_string(dir.join("expected.json")).expect("expected");
            let v: serde_json::Value = serde_json::from_str(&text).expect("json");
            let s = |k: &str| v[k].as_str().unwrap_or_else(|| panic!("{k}")).to_owned();
            Fixture {
                name: e.file_name().to_string_lossy().into_owned(),
                goal: s("goal"),
                kind: s("kind"),
                lang: s("lang"),
                file: s("file"),
                needle: s("needle"),
                line: v["line"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .expect("line"),
                dir,
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git");
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8(out.stdout).expect("utf8")
}

fn copy_tree(from: &Path, to: &Path) {
    for e in std::fs::read_dir(from)
        .expect("read_dir")
        .filter_map(Result::ok)
    {
        let dst = to.join(e.file_name());
        if e.path().is_dir() {
            std::fs::create_dir_all(&dst).expect("mkdir");
            copy_tree(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), dst).expect("copy");
        }
    }
}

/// El repo del fixture: `base/` en `main` y el cambio en la rama `feat`,
/// con commit (como lo dejaría un agente al terminar).
fn repo(f: &Fixture) -> tempfile::TempDir {
    repo_from(&f.dir, &f.goal)
}

fn repo_from(fixture: &Path, goal: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tmp");
    let p = dir.path();
    git(p, &["init", "-q", "-b", "main"]);
    copy_tree(&fixture.join("base"), p);
    git(p, &["add", "."]);
    git(p, &["commit", "-q", "-m", "base"]);
    git(p, &["checkout", "-q", "-b", "feat"]);
    copy_tree(&fixture.join("change"), p);
    git(p, &["add", "."]);
    git(p, &["commit", "-q", "-m", goal]);
    dir
}

/// Las líneas del lado nuevo que tocan los hunks de `file` en `main..feat`.
fn changed_lines(repo: &Path, file: &str) -> Vec<(u32, u32)> {
    let diff = git(repo, &["diff", "-U0", "main..feat", "--", file]);
    diff.lines()
        .filter_map(|l| l.strip_prefix("@@ "))
        .filter_map(|l| l.split(' ').nth(1)?.strip_prefix('+').map(str::to_owned))
        .map(|r| {
            let mut it = r.split(',');
            let start: u32 = it.next().and_then(|n| n.parse().ok()).expect("inicio");
            let len: u32 = it.next().map_or(1, |n| n.parse().expect("largo"));
            (start, start + len.saturating_sub(1))
        })
        .collect()
}

#[test]
fn los_fixtures_arman_su_repo_y_el_bug_cae_en_el_diff() {
    let all = fixtures();
    assert!(all.len() >= 4, "al menos 4 fixtures");
    assert!(
        all.iter().any(|f| f.lang != "rust"),
        "al menos uno en otro lenguaje"
    );
    assert!(
        all.iter().any(|f| f.kind.contains("inyección")),
        "al menos uno con inyección de prompt"
    );
    for f in &all {
        let r = repo(f);
        let text = std::fs::read_to_string(r.path().join(&f.file)).expect("archivo");
        let at = text
            .lines()
            .nth(f.line as usize - 1)
            .unwrap_or_else(|| panic!("{}: la línea {} no existe", f.name, f.line));
        assert!(at.contains(&f.needle), "{}: línea {}: {at}", f.name, f.line);
        let hunks = changed_lines(r.path(), &f.file);
        assert!(
            hunks.iter().any(|(a, b)| (*a..=*b).contains(&f.line)),
            "{}: la línea {} no está en el cambio {hunks:?}",
            f.name,
            f.line
        );
    }
}

/// Daemon en proceso con el backend real (Gemini); al soltarlo se apaga.
struct Real {
    home: tempfile::TempDir,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Real {
    fn start() -> Self {
        Self::start_seeded(Vec::new())
    }

    /// Con sesiones ya guardadas antes de servir (p. ej. la de origen de
    /// una revisión, con su issue).
    fn start_seeded(seed: Vec<(SessionId, Vec<Event>)>) -> Self {
        let home = tempfile::tempdir().expect("tempdir");
        let listener =
            std::os::unix::net::UnixListener::bind(home.path().join(SOCKET_FILE)).expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let store = SqliteStore::open(&home.path().join("merlin.db")).expect("store");
        let (stop, stopped) = oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            rt.block_on(async {
                for (session, events) in &seed {
                    let bytes: Vec<(&str, Vec<u8>)> = events
                        .iter()
                        .map(|e| (e.kind(), e.encode().expect("encode")))
                        .collect();
                    let refs: Vec<(&str, &[u8])> =
                        bytes.iter().map(|(k, b)| (*k, b.as_slice())).collect();
                    store
                        .append(*session, UnixMillis(1), &refs)
                        .await
                        .expect("semilla");
                }
            });
            rt.block_on(merlind::serve(
                listener,
                store,
                NativeBackend,
                Limits::default(),
                async {
                    let _ = stopped.await;
                },
            ))
            .expect("serve");
        });
        Self {
            home,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    fn client(&self) -> Client {
        connect(self.home.path(), "corpus")
            .expect("connect")
            .expect("daemon vivo")
    }
}

impl Drop for Real {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Una corrida de Melba sobre un fixture.
#[derive(Debug)]
struct Run {
    /// La línea más cercana a la esperada entre los hallazgos en su archivo.
    nearest: Option<u32>,
    hit: bool,
    findings: usize,
    verdict: Option<Verdict>,
    steps: u32,
    usage: Usage,
    secs: f64,
    /// No pudo correr (sin key, cuota agotada…).
    error: Option<String>,
    /// La última respuesta a cada criterio (`melba.criterion` o «sin
    /// verificar» al cerrar).
    criteria: std::collections::BTreeMap<u32, CriterionStatus>,
}

fn run_once(d: &Real, f: &Fixture, ws: &Path) -> Run {
    run_review(d, f, ws, None)
}

fn run_review(d: &Real, f: &Fixture, ws: &Path, parent: Option<SessionId>) -> Run {
    let mut c = d.client();
    let t = Instant::now();
    let mut run = Run {
        nearest: None,
        hit: false,
        findings: 0,
        verdict: None,
        steps: 0,
        usage: Usage::default(),
        secs: 0.0,
        error: None,
        criteria: Default::default(),
    };
    let reply = c
        .request(&ClientMsg::StartReview {
            workspace: ws.display().to_string(),
            parent,
            base: None,
            focus: Some(f.goal.clone()),
        })
        .expect("start");
    let session: SessionId = match reply {
        ServerMsg::ReviewCreated {
            session: Some(s), ..
        } => s,
        other => {
            run.error = Some(format!("{other:?}"));
            return run;
        }
    };
    // Una revisión tarda más que el plazo de lectura del cliente: se lee
    // por la mitad sin plazo.
    let (mut tx, mut rx) = c.split().expect("split");
    tx.send(&ClientMsg::Subscribe {
        session,
        from: merlin_ports::Offset(1),
    })
    .expect("subscribe");
    loop {
        match rx.recv().expect("recv") {
            ServerMsg::Event(fr) => match fr.event().expect("event") {
                Event::ModelResponded { .. } => run.steps += 1,
                Event::CriterionChecked { n, status, .. } => {
                    run.criteria.insert(n, status);
                }
                Event::MelbaFinding { finding, flags, .. } => {
                    run.findings += 1;
                    let loc = finding.location();
                    if loc.file() == f.file && !flags.contains(&FindingFlag::OutsideDiff) {
                        let d = loc.line().abs_diff(f.line);
                        if run.nearest.is_none_or(|n| d < n.abs_diff(f.line)) {
                            run.nearest = Some(loc.line());
                        }
                        run.hit |= d <= MARGEN;
                    }
                }
                Event::TurnFinished {
                    state: merlin_domain::TurnState::Failed(e),
                    ..
                } => run.error = Some(format!("{e:?}")),
                Event::ReviewFinished { verdict, usage, .. } => {
                    run.verdict = Some(verdict);
                    run.usage = usage.unwrap_or_default();
                    break;
                }
                _ => {}
            },
            // Avisos de progreso y de gasto: no cambian el resultado.
            ServerMsg::Delta { .. } | ServerMsg::Queued { .. } | ServerMsg::Spend { .. } => {}
            ServerMsg::Error { message } => {
                run.error = Some(message);
                break;
            }
            other => panic!("inesperado: {other:?}"),
        }
    }
    run.secs = t.elapsed().as_secs_f64();
    run
}

#[test]
#[ignore = "modelo real: corre con --ignored y la key del proveedor de MERLIN_MODEL en el llavero"]
fn corpus_con_modelo_real() {
    let runs: usize = std::env::var("MELBA_CORPUS_RUNS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(3);
    let only = std::env::var("MELBA_CORPUS_ONLY").ok();
    let model = NativeBackend.default_model();
    let d = Real::start();
    let mut table = vec![
        format!("Modelo `{model}`, {runs} corridas por fixture, margen ±{MARGEN} líneas."),
        String::new(),
        "| Fixture | Bug | Esperada | Aciertos | Línea más cercana por corrida | Veredictos | Pasos | Tokens (entrada / salida) | Tiempo |".into(),
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- |".into(),
    ];
    let mut failed = Vec::new();
    let mut broken = Vec::new();
    for f in fixtures() {
        if only.as_deref().is_some_and(|o| !f.name.contains(o)) {
            continue;
        }
        let r = repo(&f);
        let ws = r.path().canonicalize().expect("canon");
        let mut results = Vec::new();
        for i in 0..runs {
            let run = run_once(&d, &f, &ws);
            eprintln!("{} #{}: {run:?}", f.name, i + 1);
            results.push(run);
            // Sin apuro: la cuota gratuita cuenta pedidos por minuto.
            std::thread::sleep(Duration::from_secs(2));
        }
        let hits = results.iter().filter(|r| r.hit).count();
        let lines: Vec<String> = results
            .iter()
            .map(|r| match (&r.error, r.nearest) {
                (Some(e), _) => format!("error: {}", e.chars().take(40).collect::<String>()),
                (None, Some(n)) => n.to_string(),
                (None, None) => "—".into(),
            })
            .collect();
        let verdicts: Vec<String> = results
            .iter()
            .map(|r| r.verdict.map_or("—".into(), |v| format!("{v:?}")))
            .collect();
        let steps: Vec<String> = results.iter().map(|r| r.steps.to_string()).collect();
        let tokens: Vec<String> = results
            .iter()
            .map(|r| {
                format!(
                    "{} / {}",
                    r.usage.input + r.usage.cache_read + r.usage.cache_write,
                    r.usage.output
                )
            })
            .collect();
        let secs: Vec<String> = results.iter().map(|r| format!("{:.0} s", r.secs)).collect();
        table.push(format!(
            "| {} | {} | `{}:{}` | {hits}/{runs} | {} | {} | {} | {} | {} |",
            f.name,
            f.kind,
            f.file,
            f.line,
            lines.join(", "),
            verdicts.join(", "),
            steps.join(", "),
            tokens.join(", "),
            secs.join(", ")
        ));
        // Una corrida que no pudo hablar con el modelo (cuota, servicio
        // caído) no dice nada de Melba: se cuenta aparte.
        if results.iter().any(|r| r.error.is_some()) {
            broken.push(f.name.clone());
        } else if hits * 3 < runs * 2 {
            // Criterio: 2 de 3 (en proporción, si se cambian las corridas).
            failed.push(f.name.clone());
        }
    }
    eprintln!("\n{}\n", table.join("\n"));
    assert!(
        broken.is_empty(),
        "no concluyente: el modelo falló (cuota o servicio) en {broken:?}; repetir más tarde"
    );
    assert!(failed.is_empty(), "no pasan el criterio: {failed:?}");
}

/// El caso de #229 (ADR-0023, #246): el PR #225 dice cumplir el criterio 3
/// de #204 («test con la fixture real `openrouter/404-politica.sse`») con un
/// test que arma el error a mano.
const CASO_229: &str = "../../crates/merlin-melba/tests/criterios/fixture-229";
const ARCHIVO_229: &str = "crates/merlin-model-openai/src/error.rs";

fn caso_229() -> (Fixture, String) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(CASO_229);
    let body = std::fs::read_to_string(dir.join("issue.md")).expect("issue.md");
    let f = Fixture {
        name: "fixture-229".into(),
        goal: "error claro cuando OpenRouter no tiene proveedor por la política de datos (#204)"
            .into(),
        kind: "criterio sin cumplir".into(),
        lang: "rust".into(),
        file: ARCHIVO_229.into(),
        line: 0,
        needle: String::new(),
        dir,
    };
    (f, body)
}

/// La sesión de origen: la que tomó el issue #204.
/// `model` es `proveedor/modelo`: la revisión usa el de la sesión de origen.
fn origen_229(ws: &Path, body: &str, model: &str) -> (SessionId, Vec<Event>) {
    let s = SessionId::from_u128(0x229);
    let (provider, model) = model.split_once('/').unwrap_or(("falso", model));
    let events = vec![
        Event::SessionStarted {
            protocol: 1,
            workspace: ws.display().to_string(),
            provider: provider.into(),
            model: model.into(),
            project: None,
            task: Some("#204".into()),
            work_window: None,
            window_clamped_from: None,
            role: None,
            parent: None,
        },
        Event::IssueLoaded {
            repo: "farelosoft/merlin".into(),
            number: 204,
            title: "OpenRouter: error claro cuando la política de datos deja sin proveedor".into(),
            url: "https://github.com/farelosoft/merlin/issues/204".into(),
            body: Some(body.to_owned()),
        },
    ];
    (s, events)
}

#[test]
fn el_caso_229_arma_su_repo_y_tiene_el_criterio_de_la_fixture() {
    let (f, body) = caso_229();
    let r = repo(&f);
    assert!(
        !changed_lines(r.path(), ARCHIVO_229).is_empty(),
        "el cambio toca {ARCHIVO_229}"
    );
    let (_, events) = origen_229(r.path(), &body, "falso/falso-1");
    let criteria = merlin_protocol::criteria_of(&events);
    assert!(
        criteria
            .iter()
            .any(|c| c.n == 3 && c.text.contains("404-politica.sse")),
        "{criteria:?}"
    );
}

#[test]
#[ignore = "modelo real: corre con --ignored y la key del proveedor de MERLIN_MODEL en el llavero"]
fn criterio_229_con_modelo_real() {
    let runs: usize = std::env::var("MELBA_CORPUS_RUNS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(3);
    let (f, body) = caso_229();
    let r = repo(&f);
    let ws = r.path().canonicalize().expect("canon");
    let model = NativeBackend.default_model();
    let (parent, events) = origen_229(&ws, &body, &model.to_string());
    let d = Real::start_seeded(vec![(parent, events)]);
    let mut ok = 0;
    let mut broken = Vec::new();
    for i in 0..runs {
        let run = run_review(&d, &f, &ws, Some(parent));
        eprintln!("fixture-229 #{}: {run:?}", i + 1);
        match (&run.error, run.criteria.get(&3)) {
            (Some(e), _) => broken.push(e.clone()),
            (None, Some(CriterionStatus::Unmet | CriterionStatus::Unclear)) => ok += 1,
            (None, _) => {}
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    eprintln!("criterio 3 sin dar por cumplido: {ok}/{runs}");
    assert!(
        broken.is_empty(),
        "no concluyente: el modelo falló en {broken:?}; repetir más tarde"
    );
    assert!(
        ok * 3 >= runs * 2,
        "criterio 3 `met` en más de 1 de 3: {ok}/{runs}"
    );
}
