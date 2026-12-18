#![allow(clippy::expect_used)] // tests de integración
//! Una revisión con modelo falso, sobre el agente de verdad: `fs.read` real
//! en el sandbox de solo lectura y `melba.*` validando contra el disco.

use merlin_core::{Agent, AgentConfig, AgentDeps, ApprovalRequest, Approver, Observer, Stored};
use merlin_domain::{PermissionPolicy, SessionId, Usage};
use merlin_melba::{MelbaTool, PackageOptions, Prepared, Review, build};
use merlin_ports::fakes::{
    FakeChangeSource, MemArtifactStore, MemEventStore, ScriptedModel, StepClock,
};
use merlin_ports::{
    Content, ModelEvent, ModelResponse, ModelSink, PortError, StopReason, ToolContext, ToolOutput,
    ToolPort, ToolSpec,
};
use merlin_protocol::{CriterionResult, CriterionStatus, Event, Verdict};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use merlin_tools::{Builtin, BuiltinTool};
use pollster::block_on;
use std::sync::{Arc, Mutex};

/// Las tools de una sesión de Melba: lectura + `melba.*`.
#[derive(Debug)]
enum Tool {
    Read(BuiltinTool<NativeSandbox, MemArtifactStore>),
    Melba(MelbaTool<NativeSandbox>),
}

impl ToolPort for Tool {
    fn spec(&self) -> &ToolSpec {
        match self {
            Tool::Read(t) => t.spec(),
            Tool::Melba(t) => t.spec(),
        }
    }
    fn paths(&self, args: &str) -> Result<Vec<String>, PortError> {
        match self {
            Tool::Read(t) => t.paths(args),
            Tool::Melba(t) => t.paths(args),
        }
    }
    async fn run(&self, ctx: ToolContext<'_>, args: &str) -> Result<ToolOutput, PortError> {
        match self {
            Tool::Read(t) => t.run(ctx, args).await,
            Tool::Melba(t) => t.run(ctx, args).await,
        }
    }
}

/// Lo que hará el daemon (#130): avisar a la revisión de cada `fs.read`.
struct Watcher {
    review: Arc<Mutex<Review>>,
    events: Vec<Event>,
}

impl ModelSink for Watcher {
    fn on_event(&mut self, _: ModelEvent<'_>) {}
}

impl Observer for Watcher {
    fn on_stored(&mut self, ev: &Event, _: Stored<'_>) {
        if let Event::ToolCallProposed { tool, paths, .. } = ev
            && tool == "fs.read"
        {
            let mut r = self.review.lock().expect("lock");
            for p in paths {
                r.note_read(p);
            }
        }
        self.events.push(ev.clone());
    }
}

struct Yes;
impl Approver for Yes {
    async fn approve(&mut self, _: &ApprovalRequest<'_>) -> bool {
        true
    }
}

fn uses(calls: &[(&str, &str, &str)]) -> Result<ModelResponse, PortError> {
    Ok(ModelResponse {
        content: calls
            .iter()
            .map(|(id, name, args)| Content::ToolUse {
                id: (*id).into(),
                name: (*name).into(),
                input_json: (*args).into(),
                signature: None,
            })
            .collect(),
        stop: StopReason::ToolUse,
        usage: Usage::default(),
    })
}

fn text(t: &str) -> Result<ModelResponse, PortError> {
    Ok(ModelResponse {
        content: vec![Content::Text {
            text: t.into(),
            signature: None,
        }],
        stop: StopReason::EndTurn,
        usage: Usage::default(),
    })
}

#[test]
fn revision_con_modelo_falso_rechaza_lo_inventado_y_veredicto_por_regla() {
    let dir = tempfile::tempdir().expect("tmp");
    let ws = dir.path().canonicalize().expect("canon");
    let body: String = (1..=10).map(|i| format!("línea {i}\n")).collect();
    std::fs::create_dir_all(ws.join("src")).expect("src");
    std::fs::write(ws.join("src/div.rs"), body).expect("w");

    let diff = "diff --git a/src/div.rs b/src/div.rs\n--- a/src/div.rs\n+++ b/src/div.rs\n@@ -4,1 +4,2 @@\n línea 4\n+línea 5\n";
    let snap = FakeChangeSource::with_diff(diff).snapshot;
    let pkg = ready(build(
        &snap,
        PackageOptions {
            window_tokens: 200_000,
        },
    ));
    let review = Arc::new(Mutex::new(Review::new(pkg)));

    let mut config = SandboxConfig::new(&ws, None);
    config.read_only = true;
    let sb = Arc::new(NativeSandbox::new(config, None).expect("sandbox"));
    let arts = Arc::new(MemArtifactStore::default());
    let [report, done] = MelbaTool::both(review.clone(), sb.clone());
    let tools = vec![
        Tool::Read(BuiltinTool::new(Builtin::FsRead, sb.clone(), arts)),
        Tool::Melba(report),
        Tool::Melba(done),
    ];

    let ok = r#"{"file":"src/div.rs","line":5,"severity":"high","trigger":"n = 0","failure":"pánico por división por cero","repro":"cargo test div"}"#;
    let script = vec![
        uses(&[("r1", "fs.read", r#"{"path":"src/div.rs"}"#)]),
        uses(&[
            (
                "b1",
                "melba.report",
                r#"{"file":"src/div.rs","line":99,"severity":"high","trigger":"x","failure":"y"}"#,
            ),
            (
                "b2",
                "melba.report",
                r#"{"file":"src/inventado.rs","line":1,"severity":"high","trigger":"x","failure":"y"}"#,
            ),
            (
                "b3",
                "melba.report",
                r#"{"file":"src/div.rs","line":5,"severity":"high","trigger":"x","failure":""}"#,
            ),
            ("ok", "melba.report", ok),
        ]),
        uses(&[(
            "d",
            "melba.done",
            r#"{"summary":"una división sin validar"}"#,
        )]),
        text("listo"),
    ];
    let store = Arc::new(MemEventStore::default());
    let mut watcher = Watcher {
        review: review.clone(),
        events: Vec::new(),
    };
    let mut agent = block_on(Agent::start(
        AgentDeps {
            model: ScriptedModel::new(script),
            tools,
            store,
            clock: StepClock::new(0, 1),
        },
        SessionId::from_u128(7),
        ws.clone(),
        PermissionPolicy::default(),
        AgentConfig::default(),
        &mut watcher,
    ))
    .expect("agente");
    block_on(agent.run_turn("revisa", &mut Yes, &mut watcher)).expect("turno");

    let finished: Vec<(String, bool)> = watcher
        .events
        .iter()
        .filter_map(|e| match e {
            Event::ToolCallFinished {
                tool_use_id,
                head,
                is_error,
                ..
            } if tool_use_id.starts_with('b') || tool_use_id == "ok" => {
                Some((head.clone(), *is_error))
            }
            _ => None,
        })
        .collect();
    assert_eq!(finished.len(), 4);
    assert!(
        finished[0].1 && finished[0].0.contains("tiene 10 líneas"),
        "{finished:?}"
    );
    assert!(finished[1].1 && finished[1].0.contains("no existe"));
    assert!(finished[2].1 && finished[2].0.contains("falla observable"));
    assert_eq!(finished[3], ("hallazgo #1 registrado".into(), false));

    let mut r = review.lock().expect("lock");
    assert_eq!(r.summary(), Some("una división sin validar"));
    let fin = r.finish().expect("fin");
    assert!(
        matches!(
            fin,
            Event::ReviewFinished {
                verdict: Verdict::Rejected,
                findings: 1,
                files_read: 1,
                rejected: 3,
                incomplete: false,
                ..
            }
        ),
        "{fin:?}"
    );
    let kinds: Vec<_> = r.take_events().iter().map(Event::kind).collect();
    assert_eq!(kinds, ["ReviewStarted", "MelbaFinding", "ReviewFinished"]);
}

fn ready(p: Prepared) -> merlin_melba::ReviewPackage {
    match p {
        Prepared::Ready(r) => Some(r),
        Prepared::NoChanges { .. } => None,
    }
    .expect("había cambios")
}

/// Presupuesto de #129: validar un hallazgo < 1 ms (archivo de 5.000 líneas,
/// 200 hunks). `cargo test --release -p merlin-melba bench_ -- --ignored`.
#[test]
#[ignore = "bench: correr en release"]
fn bench_validar_un_hallazgo() {
    let dir = tempfile::tempdir().expect("tmp");
    let ws = dir.path().canonicalize().expect("canon");
    let body: String = (1..=5000).map(|i| format!("let x{i} = {i};\n")).collect();
    std::fs::write(ws.join("a.rs"), body).expect("w");
    let hunks: String = (0..200)
        .map(|i| format!("@@ -{0},1 +{0},1 @@\n-a\n+b\n", 1 + i * 25))
        .collect();
    let snap = FakeChangeSource::with_diff(&format!(
        "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n{hunks}"
    ))
    .snapshot;
    let pkg = ready(build(
        &snap,
        PackageOptions {
            window_tokens: 200_000,
        },
    ));
    let review = Arc::new(Mutex::new(Review::new(pkg)));
    let sb = Arc::new(NativeSandbox::new(SandboxConfig::new(&ws, None), None).expect("sandbox"));
    let [report, _] = MelbaTool::both(review, sb);
    let ctx = ToolContext {
        workspace: &ws,
        head_bytes: 4096,
        timeout_ms: 1000,
    };
    let n = 200u32;
    let start = std::time::Instant::now();
    for i in 0..n {
        let args = format!(
            r#"{{"file":"a.rs","line":{},"severity":"low","trigger":"t","failure":"f"}}"#,
            1 + i * 25
        );
        block_on(report.run(ctx, &args)).expect("run");
    }
    let per = start.elapsed() / n;
    #[allow(clippy::print_stdout)]
    {
        println!("validar un hallazgo: {per:?}");
    }
    assert!(
        per < std::time::Duration::from_millis(1),
        "{per:?} por hallazgo"
    );
}

/// El caso de #229 (ADR-0023): el criterio 3 de #204 pide la fixture real y
/// el test del cambio arma el error a mano. Con un modelo falso que lo marca
/// `met` apuntando a ese test, el harness lo acepta: la evidencia existe y
/// cae en el cambio. El harness no puede saber si cumple; eso lo juzga
/// Melba (el test con modelo real está en `merlind/tests/corpus.rs`).
#[test]
fn criterio_229_el_harness_acepta_evidencia_que_existe_aunque_no_cumpla() {
    let fx = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/criterios/fixture-229");
    let dir = tempfile::tempdir().expect("tmp");
    let ws = dir.path().canonicalize().expect("canon");
    let file = "crates/merlin-model-openai/src/error.rs";
    std::fs::create_dir_all(ws.join("crates/merlin-model-openai/src")).expect("mkdir");
    std::fs::copy(fx.join("change").join(file), ws.join(file)).expect("copy");
    let diff = std::fs::read_to_string(fx.join("cambio.diff")).expect("diff");
    let criteria = merlin_domain::criteria::parse(
        &std::fs::read_to_string(fx.join("issue.md")).expect("issue"),
    );
    assert_eq!(criteria.len(), 3);
    assert!(criteria[2].text.contains("404-politica.sse"));

    let pkg = ready(build(
        &FakeChangeSource::with_diff(&diff).snapshot,
        PackageOptions {
            window_tokens: 200_000,
        },
    ));
    // C1: el prompt lista los criterios con la regla.
    let prompt = merlin_melba::prompt(&pkg, Some("HU #204"), &criteria);
    assert!(prompt.contains("3. Test con la fixture real"), "{prompt}");
    assert!(prompt.contains("un test parecido no alcanza"));
    assert!(!merlin_melba::prompt(&pkg, None, &[]).contains("<criterios>"));

    let review = Arc::new(Mutex::new(Review::new(pkg).with_criteria(criteria)));
    let mut config = SandboxConfig::new(&ws, None);
    config.read_only = true;
    let sb = Arc::new(NativeSandbox::new(config, None).expect("sandbox"));
    let melba = MelbaTool::all(review.clone(), sb.clone());
    let names: Vec<String> = melba.iter().map(|t| t.spec().name.clone()).collect();
    assert_eq!(names, ["melba.report", "melba.criterion", "melba.done"]);
    let mut tools = vec![Tool::Read(BuiltinTool::new(
        Builtin::FsRead,
        sb.clone(),
        Arc::new(MemArtifactStore::default()),
    ))];
    tools.extend(melba.into_iter().map(Tool::Melba));

    let crit = |id: &'static str, args: &'static str| (id, "melba.criterion", args);
    let script = vec![
        uses(&[(
            "r",
            "fs.read",
            r#"{"path":"crates/merlin-model-openai/src/error.rs"}"#,
        )]),
        uses(&[
            crit(
                "c1",
                r#"{"n":1,"status":"met","evidence":"crates/merlin-model-openai/src/error.rs:30","why":"el 404 con data policy nombra la causa"}"#,
            ),
            crit(
                "c2",
                r#"{"n":2,"status":"met","evidence":"crates/merlin-model-openai/src/error.rs:300","why":"x"}"#,
            ),
            crit(
                "c3",
                r#"{"n":3,"status":"met","evidence":"crates/merlin-model-openai/src/error.rs:119","why":"hay un test del 404"}"#,
            ),
        ]),
        uses(&[("d", "melba.done", r#"{"summary":"cumple"}"#)]),
        text("listo"),
    ];
    let mut watcher = Watcher {
        review: review.clone(),
        events: Vec::new(),
    };
    let mut agent = block_on(Agent::start(
        AgentDeps {
            model: ScriptedModel::new(script),
            tools,
            store: Arc::new(MemEventStore::default()),
            clock: StepClock::new(0, 1),
        },
        SessionId::from_u128(9),
        ws.clone(),
        PermissionPolicy::default(),
        AgentConfig::default(),
        &mut watcher,
    ))
    .expect("agente");
    block_on(agent.run_turn("revisa", &mut Yes, &mut watcher)).expect("turno");
    let results: Vec<(String, bool)> = watcher
        .events
        .iter()
        .filter_map(|e| match e {
            Event::ToolCallFinished {
                tool_use_id,
                head,
                is_error,
                ..
            } if tool_use_id.starts_with('c') => Some((head.clone(), *is_error)),
            _ => None,
        })
        .collect();
    assert_eq!(results[0], ("criterio 1 registrado".into(), false));
    assert!(results[1].1, "la línea 300 no existe: {results:?}");
    assert_eq!(
        results[2],
        ("criterio 3 registrado".into(), false),
        "el límite"
    );

    let fin = review.lock().expect("lock").finish().expect("fin");
    assert!(
        matches!(&fin, Event::ReviewFinished { verdict: Verdict::WithObservations, criteria, .. }
        if *criteria == [
            CriterionResult { n: 1, status: CriterionStatus::Met },
            CriterionResult { n: 2, status: CriterionStatus::Unclear },
            CriterionResult { n: 3, status: CriterionStatus::Met },
        ]),
        "{fin:?}"
    );
}

/// Presupuesto de #246 (C8): validar una respuesta de `melba.criterion`
/// < 1 ms, como un hallazgo. `cargo test --release -p merlin-melba bench_ -- --ignored`.
#[test]
#[ignore = "bench: correr en release"]
fn bench_validar_un_criterio() {
    let dir = tempfile::tempdir().expect("tmp");
    let ws = dir.path().canonicalize().expect("canon");
    let body: String = (1..=5000).map(|i| format!("let x{i} = {i};\n")).collect();
    std::fs::write(ws.join("a.rs"), body).expect("w");
    let hunks: String = (0..200)
        .map(|i| format!("@@ -{0},1 +{0},1 @@\n-a\n+b\n", 1 + i * 25))
        .collect();
    let snap = FakeChangeSource::with_diff(&format!(
        "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n{hunks}"
    ))
    .snapshot;
    let pkg = ready(build(
        &snap,
        PackageOptions {
            window_tokens: 200_000,
        },
    ));
    let criteria = (1..=20)
        .map(|n| merlin_domain::criteria::Criterion {
            n,
            text: format!("criterio {n}"),
        })
        .collect();
    let review = Arc::new(Mutex::new(Review::new(pkg).with_criteria(criteria)));
    let sb = Arc::new(NativeSandbox::new(SandboxConfig::new(&ws, None), None).expect("sandbox"));
    let tools = MelbaTool::all(review, sb);
    let criterion = tools
        .iter()
        .find(|t| t.spec().name == "melba.criterion")
        .expect("criterion");
    let ctx = ToolContext {
        workspace: &ws,
        head_bytes: 4096,
        timeout_ms: 1000,
    };
    let n = 200u32;
    let start = std::time::Instant::now();
    for i in 0..n {
        let args = format!(
            r#"{{"n":{},"status":"met","evidence":"a.rs:{}","why":"w"}}"#,
            1 + i % 20,
            1 + i * 25
        );
        let out = block_on(criterion.run(ctx, &args)).expect("run");
        assert!(!out.is_error, "{}", out.head);
    }
    let per = start.elapsed() / n;
    #[allow(clippy::print_stdout)]
    {
        println!("validar un criterio: {per:?}");
    }
    assert!(
        per < std::time::Duration::from_millis(1),
        "{per:?} por criterio"
    );
}
