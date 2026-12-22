#![allow(clippy::expect_used, clippy::panic)] // tests de integración
//! El loop del agente con modelo guionizado, store en memoria y tools falsas.

use merlin_core::{Agent, AgentConfig, AgentDeps, ApprovalRequest, Approver, Observer, PauseOffer};
use merlin_domain::{
    Decision, PathPattern, PermissionClass, PermissionPolicy, Rule, SessionId, TurnFailure, TurnId,
    TurnState, Usage,
};
use merlin_ports::fakes::{MemEventStore, ScriptedModel, StepClock};
use merlin_ports::{
    Content, EventStore, ModelEvent, ModelResponse, ModelSink, Offset, PortError, StopReason,
    ToolContext, ToolOutput, ToolPort, ToolSpec,
};
use merlin_protocol::Event;
use pollster::block_on;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Tool falsa: devuelve `"<nombre>:<args>"`. Con `rendezvous`, cada llamada
/// espera (en su propio hilo) a que llegue otra: solo termina si corren a la vez.
#[derive(Debug)]
struct FakeTool {
    spec: ToolSpec,
    runs: Arc<Mutex<Vec<String>>>,
    rendezvous: Option<Arc<AtomicUsize>>,
    /// Con `hang`, la llamada no termina nunca: avisa que arrancó y que la
    /// soltaron.
    hang: Option<Arc<Probe>>,
}

/// Lo que se ve desde fuera de una tool que cuelga.
#[derive(Debug, Default)]
struct Probe {
    started: AtomicBool,
    dropped: AtomicBool,
}

struct OnDrop(Arc<Probe>);
impl Drop for OnDrop {
    fn drop(&mut self) {
        self.0.dropped.store(true, Ordering::SeqCst);
    }
}

/// Futuro que termina cuando `flag` se enciende (sondeo: basta para tests).
fn when(flag: impl Fn() -> bool) -> impl std::future::Future<Output = ()> {
    std::future::poll_fn(move |cx| {
        if flag() {
            return std::task::Poll::Ready(());
        }
        cx.waker().wake_by_ref();
        std::task::Poll::Pending
    })
}

fn tool(name: &str, class: PermissionClass, runs: &Arc<Mutex<Vec<String>>>) -> FakeTool {
    FakeTool {
        spec: ToolSpec {
            name: name.into(),
            description: "falsa".into(),
            input_schema_json: "{}".into(),
            class,
        },
        runs: Arc::clone(runs),
        rendezvous: None,
        hang: None,
    }
}

impl ToolPort for FakeTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn paths(&self, args_json: &str) -> Result<Vec<String>, PortError> {
        if args_json == "inválido" {
            return Err(PortError::Invalid("argumentos inválidos".into()));
        }
        Ok(vec!["src/a.rs".into()])
    }

    async fn run(&self, _ctx: ToolContext<'_>, args_json: &str) -> Result<ToolOutput, PortError> {
        self.runs
            .lock()
            .expect("lock")
            .push(format!("{}:{args_json}", self.spec.name));
        if let Some(probe) = &self.hang {
            let _guard = OnDrop(Arc::clone(probe));
            probe.started.store(true, Ordering::SeqCst);
            std::future::pending::<()>().await;
        }
        if let Some(count) = &self.rendezvous {
            let count = Arc::clone(count);
            let (tx, rx) = futures_channel::oneshot::channel();
            std::thread::spawn(move || {
                count.fetch_add(1, Ordering::SeqCst);
                let start = std::time::Instant::now();
                while count.load(Ordering::SeqCst) < 2 && start.elapsed() < Duration::from_secs(3) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let _ = tx.send(count.load(Ordering::SeqCst) >= 2);
            });
            let together = rx.await.unwrap_or(false);
            assert!(together, "las tools no corrieron en paralelo");
        }
        let head = format!("{}:{args_json}", self.spec.name);
        Ok(ToolOutput {
            total_bytes: head.len() as u64,
            head,
            artifact: None,
            is_error: false,
        })
    }
}

#[derive(Debug, Default)]
struct Recorder {
    deltas: Vec<String>,
    events: Vec<Event>,
}

impl ModelSink for Recorder {
    fn on_event(&mut self, ev: ModelEvent<'_>) {
        if let ModelEvent::TextDelta(t) = ev {
            self.deltas.push(t.to_owned());
        }
    }
}

impl Observer for Recorder {
    fn on_stored(&mut self, ev: &Event, _: merlin_core::Stored<'_>) {
        self.events.push(ev.clone());
    }
}

/// Responde siempre lo mismo y anota lo que le preguntaron.
#[derive(Debug)]
struct FixedApprover {
    answer: bool,
    asked: Vec<String>,
    note: Option<String>,
}

impl Approver for FixedApprover {
    async fn approve(&mut self, req: &ApprovalRequest<'_>) -> bool {
        self.asked
            .push(format!("{}:{}", req.tool, req.paths.join(",")));
        self.answer
    }

    fn note(&mut self) -> Option<String> {
        self.note.take()
    }
}

fn approver(answer: bool) -> FixedApprover {
    FixedApprover {
        answer,
        asked: Vec::new(),
        note: None,
    }
}

fn text(t: &str) -> ModelResponse {
    ModelResponse {
        content: vec![Content::Text {
            text: t.into(),
            signature: None,
        }],
        stop: StopReason::EndTurn,
        usage: Usage {
            input: 10,
            output: 5,
            ..Usage::default()
        },
    }
}

fn uses(calls: &[(&str, &str, &str)]) -> ModelResponse {
    ModelResponse {
        content: calls
            .iter()
            .enumerate()
            .map(|(i, (id, name, args))| Content::ToolUse {
                id: (*id).into(),
                name: (*name).into(),
                input_json: (*args).into(),
                // Solo la primera lleva firma, como Gemini con llamadas paralelas.
                signature: (i == 0).then(|| "FIRMA".into()),
            })
            .collect(),
        stop: StopReason::ToolUse,
        usage: Usage {
            input: 10,
            output: 5,
            ..Usage::default()
        },
    }
}

struct Harness {
    model: Arc<ScriptedModel>,
    store: Arc<MemEventStore>,
    clock: Arc<StepClock>,
    runs: Arc<Mutex<Vec<String>>>,
}

/// Envoltorios para compartir los fakes entre el agente y el test.
#[derive(Debug)]
struct SharedModel(Arc<ScriptedModel>);
impl merlin_ports::ModelPort for SharedModel {
    fn provider(&self) -> &str {
        self.0.provider()
    }
    fn capabilities(&self, model: &str) -> merlin_ports::Capabilities {
        self.0.capabilities(model)
    }
    async fn complete<S: ModelSink>(
        &self,
        req: &merlin_ports::ModelRequest,
        sink: &mut S,
    ) -> Result<ModelResponse, PortError> {
        self.0.complete(req, sink).await
    }
}

#[derive(Debug)]
struct SharedClock(Arc<StepClock>);
impl merlin_ports::Clock for SharedClock {
    fn now(&self) -> merlin_ports::UnixMillis {
        self.0.now()
    }
    async fn sleep(&self, ms: u64) {
        self.0.sleep(ms).await;
    }
}

type TestAgent = Agent<SharedModel, FakeTool, MemEventStore, SharedClock>;

fn harness(
    script: Vec<Result<ModelResponse, PortError>>,
    policy: PermissionPolicy,
    config: AgentConfig,
    extra: impl FnOnce(&Arc<Mutex<Vec<String>>>) -> Vec<FakeTool>,
) -> (Harness, TestAgent, Recorder) {
    let h = Harness {
        model: Arc::new(ScriptedModel::new(script)),
        store: Arc::new(MemEventStore::default()),
        clock: Arc::new(StepClock::new(1_000, 1)),
        runs: Arc::new(Mutex::new(Vec::new())),
    };
    let mut tools = vec![
        tool("fs.read", PermissionClass::Read, &h.runs),
        tool("fs.write", PermissionClass::Write, &h.runs),
    ];
    tools.extend(extra(&h.runs));
    let mut rec = Recorder::default();
    let agent = block_on(Agent::start(
        AgentDeps {
            model: SharedModel(Arc::clone(&h.model)),
            tools,
            store: Arc::clone(&h.store),
            clock: SharedClock(Arc::clone(&h.clock)),
        },
        SessionId::from_u128(7),
        std::env::temp_dir(),
        policy,
        AgentConfig {
            model: "m".into(),
            ..config
        },
        &mut rec,
    ))
    .expect("start");
    (h, agent, rec)
}

fn kinds(rec: &Recorder) -> Vec<&'static str> {
    rec.events.iter().map(Event::kind).collect()
}

#[test]
fn respuesta_sin_tools_cierra_el_turno_y_queda_en_el_store() {
    let (h, mut agent, mut rec) = harness(
        vec![Ok(text("hola"))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let out = block_on(agent.run_turn("saluda", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert_eq!(out.text, "hola");
    assert_eq!(out.steps, 1);
    assert_eq!(rec.deltas, ["hola"]);
    assert_eq!(
        kinds(&rec),
        [
            "SessionStarted",
            "TurnStarted",
            "ModelResponded",
            "TurnFinished"
        ]
    );
    // El store tiene exactamente lo que se mostró, en orden y decodificable.
    let stored = block_on(h.store.read(SessionId::from_u128(7), Offset(1), 100)).expect("read");
    let decoded: Vec<Event> = stored
        .iter()
        .map(|e| Event::decode(&e.payload).expect("decode"))
        .collect();
    assert_eq!(decoded, rec.events);
    assert!(stored.iter().zip(&decoded).all(|(s, d)| s.kind == d.kind()));
}

#[test]
fn project_y_task_quedan_en_session_started() {
    let (h, _agent, rec) = harness(
        vec![],
        PermissionPolicy::default(),
        AgentConfig {
            project: Some("pagos".into()),
            task: Some("HU-12".into()),
            ..AgentConfig::default()
        },
        |_| vec![],
    );
    let stored = block_on(h.store.read(SessionId::from_u128(7), Offset(1), 1)).expect("read");
    let first = Event::decode(&stored[0].payload).expect("decode");
    assert!(
        matches!(
            &first,
            Event::SessionStarted { project: Some(p), task: Some(t), .. } if p == "pagos" && t == "HU-12"
        ),
        "{first:?}"
    );
    assert_eq!(rec.events, [first]);
}

#[test]
fn tool_de_lectura_corre_sin_preguntar_y_el_resultado_vuelve_con_la_firma() {
    let (h, mut agent, mut rec) = harness(
        vec![Ok(uses(&[("u1", "fs.read", "{}")])), Ok(text("listo"))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let mut ap = approver(false);
    let out = block_on(agent.run_turn("lee", &mut ap, &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert!(ap.asked.is_empty(), "Read no pregunta");
    assert_eq!(*h.runs.lock().expect("lock"), ["fs.read:{}"]);
    let reqs = h.model.requests();
    assert_eq!(reqs.len(), 2);
    let second = &reqs[1].messages;
    assert!(
        matches!(&second[1].content[0], Content::ToolUse { signature: Some(s), .. } if s == "FIRMA")
    );
    assert_eq!(
        second[2].content,
        [Content::ToolResult {
            id: "u1".into(),
            content: "fs.read:{}".into(),
            is_error: false
        }]
    );
    assert_eq!(out.usage.input, 20, "suma el consumo de los dos pasos");
}

#[test]
fn al_negar_con_una_nota_el_modelo_la_recibe() {
    let (h, mut agent, mut rec) = harness(
        vec![Ok(uses(&[("u1", "fs.write", "{}")])), Ok(text("ok"))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let mut ap = approver(false);
    ap.note = Some("explica por qué antes de pedirlo otra vez".into());
    block_on(agent.run_turn("escribe", &mut ap, &mut rec)).expect("turno");
    assert!(rec.events.contains(&Event::ApprovalResolved {
        call: merlin_domain::ToolCallId::new(1),
        approved: false,
        note: Some("explica por qué antes de pedirlo otra vez".into()),
    }));
    let result = &h.model.requests()[1].messages[2].content[0];
    assert!(
        matches!(result, Content::ToolResult { is_error: true, content, .. }
            if content.contains("no aprobó") && content.contains("explica por qué antes")),
        "{result:?}"
    );
}

#[test]
fn escritura_pregunta_y_si_el_usuario_rechaza_no_corre() {
    let (h, mut agent, mut rec) = harness(
        vec![Ok(uses(&[("u1", "fs.write", "{}")])), Ok(text("ok"))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let mut ap = approver(false);
    block_on(agent.run_turn("escribe", &mut ap, &mut rec)).expect("turno");
    assert_eq!(ap.asked, ["fs.write:src/a.rs"]);
    assert!(h.runs.lock().expect("lock").is_empty(), "no corrió");
    assert!(rec.events.contains(&Event::ApprovalResolved {
        call: merlin_domain::ToolCallId::new(1),
        approved: false,
        note: None,
    }));
    let result = &h.model.requests()[1].messages[2].content[0];
    assert!(
        matches!(result, Content::ToolResult { is_error: true, content, .. } if content.contains("no aprobó"))
    );
}

/// Responde en orden lo que se le dio.
struct SeqApprover(std::collections::VecDeque<bool>);

impl Approver for SeqApprover {
    async fn approve(&mut self, _: &ApprovalRequest<'_>) -> bool {
        self.0.pop_front().unwrap_or(false)
    }

    fn note(&mut self) -> Option<String> {
        None
    }
}

#[test]
fn negar_dos_veces_seguidas_la_misma_tool_corta_el_turno() {
    let (h, mut agent, mut rec) = harness(
        vec![
            Ok(uses(&[("u1", "fs.write", "{}")])),
            Ok(uses(&[("u2", "fs.write", "{}")])),
            Ok(uses(&[("u3", "fs.write", "{}")])),
            Ok(text("ok")),
        ],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let mut ap = approver(false);
    let out = block_on(agent.run_turn("escribe", &mut ap, &mut rec)).expect("turno");
    // Preguntó dos veces y no le dio al modelo un tercer paso.
    assert_eq!(ap.asked.len(), 2);
    assert_eq!(h.model.requests().len(), 2);
    match out.state {
        TurnState::Failed(merlin_domain::TurnFailure::Error(why)) => {
            assert!(why.contains("fs.write") && why.contains("2 veces"), "{why}")
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn una_aprobacion_en_medio_reinicia_la_cuenta_de_negaciones() {
    let (h, mut agent, mut rec) = harness(
        vec![
            Ok(uses(&[("u1", "fs.write", "{}")])),
            Ok(uses(&[("u2", "fs.write", "{}")])),
            Ok(uses(&[("u3", "fs.write", "{}")])),
            Ok(text("ok")),
        ],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let mut ap = SeqApprover([false, true, false].into());
    let out = block_on(agent.run_turn("escribe", &mut ap, &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert_eq!(h.model.requests().len(), 4);
}

#[test]
fn escritura_aprobada_corre() {
    let (h, mut agent, mut rec) = harness(
        vec![Ok(uses(&[("u1", "fs.write", "{}")])), Ok(text("ok"))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    block_on(agent.run_turn("escribe", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(*h.runs.lock().expect("lock"), ["fs.write:{}"]);
}

#[test]
fn la_politica_deniega_sin_preguntar() {
    let policy = PermissionPolicy::new(vec![Rule {
        class: None,
        tool: None,
        path: Some(PathPattern::new("src/**")),
        decision: Decision::Deny,
    }]);
    let (h, mut agent, mut rec) = harness(
        vec![Ok(uses(&[("u1", "fs.read", "{}")])), Ok(text("ok"))],
        policy,
        AgentConfig::default(),
        |_| vec![],
    );
    let mut ap = approver(true);
    block_on(agent.run_turn("lee", &mut ap, &mut rec)).expect("turno");
    assert!(ap.asked.is_empty());
    assert!(h.runs.lock().expect("lock").is_empty());
    let result = &h.model.requests()[1].messages[2].content[0];
    assert!(
        matches!(result, Content::ToolResult { is_error: true, content, .. } if content.contains("merlin.toml"))
    );
}

#[test]
fn tools_en_paralelo_corren_a_la_vez_y_responden_en_orden() {
    let (h, mut agent, mut rec) = harness(
        vec![
            Ok(uses(&[("u1", "lenta", "1"), ("u2", "lenta", "2")])),
            Ok(text("ok")),
        ],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |runs| {
            let mut t = tool("lenta", PermissionClass::Read, runs);
            t.rendezvous = Some(Arc::new(AtomicUsize::new(0)));
            vec![t]
        },
    );
    let out = block_on(agent.run_turn("dos", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    let results: Vec<String> = h.model.requests()[1].messages[2]
        .content
        .iter()
        .map(|c| match c {
            Content::ToolResult { id, .. } => id.clone(),
            _ => String::new(),
        })
        .collect();
    assert_eq!(results, ["u1", "u2"]);
}

#[test]
fn tool_desconocida_o_args_invalidos_vuelven_como_error_al_modelo() {
    let (h, mut agent, mut rec) = harness(
        vec![
            Ok(uses(&[
                ("u1", "no.existe", "{}"),
                ("u2", "fs.read", "inválido"),
            ])),
            Ok(text("ok")),
        ],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let out = block_on(agent.run_turn("x", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert!(h.runs.lock().expect("lock").is_empty());
    let msgs = &h.model.requests()[1].messages[2].content;
    assert!(
        msgs.iter()
            .all(|c| matches!(c, Content::ToolResult { is_error: true, .. }))
    );
    assert!(!kinds(&rec).contains(&"ToolCallProposed"));
}

#[test]
fn reintenta_errores_transitorios_con_espera() {
    let (h, mut agent, mut rec) = harness(
        vec![
            Err(PortError::Unavailable("503".into())),
            Err(PortError::RateLimited {
                retry_after_ms: 7_000,
            }),
            Ok(text("por fin")),
        ],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let out = block_on(agent.run_turn("x", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert_eq!(h.clock.slept(), [1_000, 7_000]);
    assert_eq!(
        kinds(&rec).iter().filter(|k| **k == "ModelRetry").count(),
        2
    );
}

#[test]
fn error_definitivo_del_modelo_falla_el_turno_sin_romper_el_agente() {
    let (h, mut agent, mut rec) = harness(
        vec![
            Err(PortError::Unauthorized("key inválida".into())),
            Ok(text("segundo turno")),
        ],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let out = block_on(agent.run_turn("x", &mut approver(true), &mut rec)).expect("turno");
    assert!(
        matches!(out.state, TurnState::Failed(TurnFailure::Error(ref m)) if m.contains("key inválida"))
    );
    assert!(
        h.clock.slept().is_empty(),
        "no se reintenta lo no reintentable"
    );
    let out = block_on(agent.run_turn("otra vez", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
}

#[test]
fn se_agotan_los_reintentos() {
    let (_h, mut agent, mut rec) = harness(
        vec![
            Err(PortError::Unavailable("1".into())),
            Err(PortError::Unavailable("2".into())),
            Err(PortError::Unavailable("3".into())),
        ],
        PermissionPolicy::default(),
        AgentConfig {
            max_retries: 2,
            ..AgentConfig::default()
        },
        |_| vec![],
    );
    let out = block_on(agent.run_turn("x", &mut approver(true), &mut rec)).expect("turno");
    assert!(matches!(
        out.state,
        TurnState::Failed(TurnFailure::Error(_))
    ));
}

#[test]
fn limite_de_pasos() {
    let (_h, mut agent, mut rec) = harness(
        vec![
            Ok(uses(&[("u1", "fs.read", "{}")])),
            Ok(uses(&[("u2", "fs.read", "{}")])),
            Ok(uses(&[("u3", "fs.read", "{}")])),
        ],
        PermissionPolicy::default(),
        AgentConfig {
            max_steps: 2,
            ..AgentConfig::default()
        },
        |_| vec![],
    );
    let out = block_on(agent.run_turn("x", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Failed(TurnFailure::StepLimit));
    assert_eq!(out.steps, 2);
    assert_eq!(kinds(&rec).last(), Some(&"TurnFinished"));
}

/// Decide la pausa por la ventana de trabajo: amplía o no, y anota la
/// oferta.
struct Decides {
    extend: bool,
    offers: Vec<PauseOffer>,
}

impl Approver for Decides {
    async fn approve(&mut self, _: &ApprovalRequest<'_>) -> bool {
        true
    }

    async fn extend(&mut self, offer: &PauseOffer) -> bool {
        self.offers.push(*offer);
        self.extend
    }
}

fn pauses(rec: &Recorder) -> Vec<&Event> {
    rec.events
        .iter()
        .filter(|e| matches!(e, Event::TurnPaused { .. } | Event::PauseResolved { .. }))
        .collect()
}

#[test]
fn al_85_por_ciento_se_pausa_y_sin_humano_termina_sin_error() {
    // 60k de entrada: lejos del modelo (200k), pero pasa el 85 % de 64k.
    let mut big = uses(&[("u1", "fs.read", "{}")]);
    big.usage.input = 60_000;
    let (h, mut agent, mut rec) = harness(
        vec![Ok(big)],
        PermissionPolicy::default(),
        AgentConfig {
            work_window: 64_000,
            ..AgentConfig::default()
        },
        |_| vec![],
    );
    // `FixedApprover` no sabe de pausas: vale el "no amplía" por defecto.
    let out = block_on(agent.run_turn("x", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert!(h.runs.lock().expect("lock").is_empty(), "la tool no corrió");
    let t = TurnId::new(1);
    // En qué se fue la memoria: las partes suman lo usado.
    let parts = match pauses(&rec).first() {
        Some(Event::TurnPaused { parts: Some(p), .. }) => *p,
        other => panic!("sin desglose: {other:?}"),
    };
    assert_eq!(
        parts.files + parts.conversation + parts.commands + parts.instructions,
        60_000
    );
    assert!(parts.instructions > 0, "{parts:?}");
    assert_eq!(
        pauses(&rec),
        [
            &Event::TurnPaused {
                turn: t,
                used: 60_000,
                window: 64_000,
                extend_to: Some(128_000),
                parts: Some(parts),
            },
            &Event::PauseResolved {
                turn: t,
                extend_to: None,
            },
        ]
    );
    assert!(matches!(
        rec.events.first(),
        Some(Event::SessionStarted {
            work_window: Some(64_000),
            window_clamped_from: None,
            ..
        })
    ));
}

#[test]
fn ampliar_sube_la_ventana_y_el_turno_sigue_donde_estaba() {
    let mut big = uses(&[("u1", "fs.read", "{}")]);
    big.usage.input = 60_000;
    let mut after = text("listo");
    after.usage.input = 100_000; // 78 % de 128k: ya no pausa
    let (h, mut agent, mut rec) = harness(
        vec![Ok(big), Ok(after)],
        PermissionPolicy::default(),
        AgentConfig {
            work_window: 64_000,
            ..AgentConfig::default()
        },
        |_| vec![],
    );
    let mut d = Decides {
        extend: true,
        offers: Vec::new(),
    };
    let out = block_on(agent.run_turn("x", &mut d, &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert_eq!(d.offers.len(), 1);
    assert_eq!(
        *h.runs.lock().expect("lock"),
        ["fs.read:{}"],
        "la tool corrió"
    );
    assert!(matches!(
        pauses(&rec)[..],
        [
            _,
            Event::PauseResolved {
                extend_to: Some(128_000),
                ..
            }
        ]
    ));
}

#[test]
fn con_la_ventana_del_modelo_solo_queda_terminar() {
    // El modelo da 200k: ya no hay a dónde ampliar (red de seguridad).
    let mut big = uses(&[("u1", "fs.read", "{}")]);
    big.usage.input = 190_000;
    let (h, mut agent, mut rec) = harness(
        vec![Ok(big)],
        PermissionPolicy::default(),
        AgentConfig {
            work_window: 200_000,
            ..AgentConfig::default()
        },
        |_| vec![],
    );
    let mut d = Decides {
        extend: true,
        offers: Vec::new(),
    };
    let out = block_on(agent.run_turn("x", &mut d, &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert_eq!(d.offers[0].extend_to, None);
    assert!(h.runs.lock().expect("lock").is_empty());
}

/// No decide nunca: el turno queda en pausa.
struct Waits;

impl Approver for Waits {
    async fn approve(&mut self, _: &ApprovalRequest<'_>) -> bool {
        true
    }

    async fn extend(&mut self, _: &PauseOffer) -> bool {
        std::future::pending().await
    }
}

#[test]
fn cancelar_en_pausa_cancela_el_turno_y_el_siguiente_sigue() {
    let mut big = uses(&[("u1", "fs.read", "{}")]);
    big.usage.input = 60_000;
    let (_h, mut agent, mut rec) = harness(
        vec![Ok(big), Ok(text("ok"))],
        PermissionPolicy::default(),
        AgentConfig {
            work_window: 64_000,
            ..AgentConfig::default()
        },
        |_| vec![],
    );
    // La cancelación ya está pulsada: corta la espera de la decisión.
    let out = block_on(agent.run_turn_until("uno", &mut Waits, &mut rec, async {})).expect("turno");
    assert_eq!(out.state, TurnState::Cancelled);
    let out = block_on(agent.run_turn("dos", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
}

#[test]
fn una_ventana_mayor_que_la_del_modelo_se_recorta_y_se_dice() {
    let (_h, _agent, rec) = harness(
        vec![],
        PermissionPolicy::default(),
        AgentConfig {
            work_window: 1_000_000,
            ..AgentConfig::default()
        },
        |_| vec![],
    );
    assert!(matches!(
        rec.events.first(),
        Some(Event::SessionStarted {
            work_window: Some(200_000),
            window_clamped_from: Some(1_000_000),
            ..
        })
    ));
}

// ── Cancelación (HU #49) ────────────────────────────────────────────────

fn turn_finished(rec: &Recorder) -> &TurnState {
    match rec.events.last() {
        Some(Event::TurnFinished { state, .. }) => state,
        other => panic!("esperaba TurnFinished: {other:?}"),
    }
}

fn cancelled_calls(rec: &Recorder) -> usize {
    rec.events
        .iter()
        .filter(|e| {
            matches!(e, Event::ToolCallFinished { head, is_error: true, .. } if head == "cancelada por el usuario")
        })
        .count()
}

/// Aprobador que nunca responde: el turno queda detenido en la pregunta.
#[derive(Debug, Default)]
struct NeverApprover(Arc<AtomicBool>);

impl Approver for NeverApprover {
    async fn approve(&mut self, _: &ApprovalRequest<'_>) -> bool {
        self.0.store(true, Ordering::SeqCst);
        std::future::pending().await
    }
}

#[test]
fn cancelar_mientras_el_modelo_piensa_cierra_el_turno_y_el_siguiente_sigue() {
    let (h, mut agent, mut rec) = harness(
        vec![Ok(text("ok"))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let out = block_on(agent.run_turn_until(
        "uno",
        &mut approver(true),
        &mut rec,
        std::future::ready(()),
    ))
    .expect("turno");
    assert_eq!(out.state, TurnState::Cancelled);
    assert_eq!(
        kinds(&rec),
        ["SessionStarted", "TurnStarted", "TurnFinished"]
    );
    assert_eq!(*turn_finished(&rec), TurnState::Cancelled);
    assert!(
        h.model.requests().is_empty(),
        "el modelo no llegó a responder"
    );

    // La sesión acepta otro turno; los dos mensajes del usuario van juntos.
    let out = block_on(agent.run_turn("dos", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    let msgs = &h.model.requests()[0].messages;
    assert_eq!(msgs.len(), 1, "{msgs:?}");
    let texts: Vec<&str> = msgs[0]
        .content
        .iter()
        .filter_map(|c| match c {
            Content::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["uno", "dos"]);
}

#[test]
fn cancelar_con_una_tool_corriendo_la_suelta_y_cierra_su_llamada() {
    let probe = Arc::new(Probe::default());
    let p = Arc::clone(&probe);
    let (h, mut agent, mut rec) = harness(
        vec![Ok(uses(&[("u1", "cuelga", "{}")])), Ok(text("ok"))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        move |runs| {
            let mut t = tool("cuelga", PermissionClass::Read, runs);
            t.hang = Some(p);
            vec![t]
        },
    );
    let started = Arc::clone(&probe);
    let out = block_on(agent.run_turn_until(
        "corre",
        &mut approver(true),
        &mut rec,
        when(move || started.started.load(Ordering::SeqCst)),
    ))
    .expect("turno");
    assert_eq!(out.state, TurnState::Cancelled);
    assert!(probe.dropped.load(Ordering::SeqCst), "la tool se soltó");
    assert_eq!(cancelled_calls(&rec), 1);
    assert_eq!(*turn_finished(&rec), TurnState::Cancelled);
    let turn = &agent.session().turns()[0];
    assert!(
        turn.tool_calls().iter().all(|c| c.state().is_terminal()),
        "ninguna llamada queda abierta"
    );

    // El turno siguiente manda al modelo un resultado por cada tool use.
    block_on(agent.run_turn("sigue", &mut approver(true), &mut rec)).expect("turno");
    let msgs = &h.model.requests()[1].messages;
    assert_eq!(msgs.len(), 3, "{msgs:?}");
    assert_eq!(
        msgs[2].content[0],
        Content::ToolResult {
            id: "u1".into(),
            content: "cancelada por el usuario".into(),
            is_error: true
        }
    );
    assert!(matches!(&msgs[2].content[1], Content::Text { text, .. } if text == "sigue"));
}

#[test]
fn cancelar_esperando_una_aprobacion_cierra_la_pregunta_sin_correr_nada() {
    let (h, mut agent, mut rec) = harness(
        vec![Ok(uses(&[
            ("u1", "fs.read", "{}"),
            ("u2", "fs.write", "{}"),
            ("u3", "fs.write", "{}"),
        ]))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let mut ap = NeverApprover::default();
    let asked = Arc::clone(&ap.0);
    let out = block_on(agent.run_turn_until(
        "escribe",
        &mut ap,
        &mut rec,
        when(move || asked.load(Ordering::SeqCst)),
    ))
    .expect("turno");
    assert_eq!(out.state, TurnState::Cancelled);
    assert!(h.runs.lock().expect("lock").is_empty(), "nada corrió");
    assert!(
        !rec.events
            .iter()
            .any(|e| matches!(e, Event::ApprovalResolved { .. })),
        "nadie respondió"
    );
    // La lectura (aprobada, sin correr) y la pregunta abierta se cierran; la
    // tercera nunca se propuso.
    assert_eq!(cancelled_calls(&rec), 2);
    let proposed = rec
        .events
        .iter()
        .filter(|e| matches!(e, Event::ToolCallProposed { .. }))
        .count();
    assert_eq!(proposed, 2);
    assert_eq!(*turn_finished(&rec), TurnState::Cancelled);
}

// ── Respaldo entre proveedores (#150) ──────────────────────────────────────

fn quota(until_ms: Option<u64>) -> Result<ModelResponse, PortError> {
    Err(PortError::QuotaExhausted { until_ms })
}

/// Un modelo de respaldo con su guion, compartido con el test.
fn backup(script: Vec<Result<ModelResponse, PortError>>) -> (Arc<ScriptedModel>, SharedModel) {
    let m = Arc::new(ScriptedModel::new(script));
    (Arc::clone(&m), SharedModel(m))
}

fn switches(rec: &Recorder) -> Vec<(String, String)> {
    rec.events
        .iter()
        .filter_map(|e| match e {
            Event::ModelSwitched { from, to, .. } => Some((from.clone(), to.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn sin_cuota_sigue_con_el_respaldo_en_el_mismo_turno() {
    let (h, agent, mut rec) = harness(
        vec![quota(Some(9_000_000))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let (b, shared) = backup(vec![Ok(text("hecho"))]);
    let mut agent = agent.with_fallback(vec![("groq/gpt-oss".into(), shared)]);
    let out = block_on(agent.run_turn("hola", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert_eq!(out.text, "hecho");
    assert_eq!(
        switches(&rec),
        [("scripted/m".into(), "groq/gpt-oss".into())]
    );
    assert_eq!(agent.active_model(), "groq/gpt-oss");
    // El respaldo recibe la conversación con su propio id de modelo.
    assert_eq!(b.requests()[0].model, "gpt-oss");
    assert_eq!(h.model.requests().len(), 1);
    // Cada paso dice quién respondió, para separar el costo por proveedor.
    let responded = rec.events.iter().find_map(|e| match e {
        Event::ModelResponded {
            provider, model, ..
        } => Some((provider.clone(), model.clone())),
        _ => None,
    });
    assert_eq!(
        responded,
        Some((Some("scripted".into()), Some("gpt-oss".into())))
    );
    let until = rec.events.iter().find_map(|e| match e {
        Event::ModelSwitched { until, .. } => Some(*until),
        _ => None,
    });
    assert_eq!(until, Some(Some(9_000_000)));
}

#[test]
fn una_peticion_demasiado_grande_pasa_al_respaldo() {
    // #208: el 413 de Groq por tokens por minuto no cierra el turno.
    let (_h, agent, mut rec) = harness(
        vec![Err(PortError::TooLarge("groq: Request too large".into()))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let (_b, shared) = backup(vec![Ok(text("hecho"))]);
    let mut agent = agent.with_fallback(vec![("gemini/flash".into(), shared)]);
    let out = block_on(agent.run_turn("hola", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert_eq!(out.text, "hecho");
    assert_eq!(
        switches(&rec),
        [("scripted/m".into(), "gemini/flash".into())]
    );
    let reason = rec.events.iter().find_map(|e| match e {
        Event::ModelSwitched { reason, .. } => Some(reason.clone()),
        _ => None,
    });
    assert!(reason.is_some_and(|r| r.contains("tamaño")));
}

#[test]
fn demasiado_grande_sin_respaldo_dice_la_causa() {
    let (_h, mut agent, mut rec) = harness(
        vec![Err(PortError::TooLarge(
            "el contexto supera el límite de tokens por minuto de tu plan en groq".into(),
        ))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let out = block_on(agent.run_turn("hola", &mut approver(true), &mut rec)).expect("turno");
    assert!(
        matches!(&out.state, TurnState::Failed(TurnFailure::Error(m)) if m.contains("tokens por minuto")),
        "{:?}",
        out.state
    );
}

#[test]
fn sin_respaldo_la_cuota_dice_cuanto_falta() {
    // #228: no «hasta 1797062399 s (Unix)».
    let (_h, mut agent, mut rec) = harness(
        vec![quota(Some(1_000 + 2 * 3_600_000 + 12 * 60_000))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let out = block_on(agent.run_turn("hola", &mut approver(true), &mut rec)).expect("turno");
    assert!(
        matches!(&out.state, TurnState::Failed(TurnFailure::Error(m))
            if m.contains("agotó su cuota; vuelve en 2 h 12 min") && !m.contains("Unix")),
        "{:?}",
        out.state
    );
}

#[test]
fn el_cambio_no_pierde_las_tools_ya_corridas() {
    let (h, agent, mut rec) = harness(
        vec![Ok(uses(&[("t1", "fs.read", "a")])), quota(None)],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let (b, shared) = backup(vec![Ok(text("listo"))]);
    let mut agent = agent.with_fallback(vec![("cerebras/gpt-oss".into(), shared)]);
    let out = block_on(agent.run_turn("lee", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert_eq!(
        h.runs.lock().expect("lock").len(),
        1,
        "la tool corre una vez"
    );
    // El respaldo ve la llamada y su resultado: nada quedó pendiente.
    let msgs = &b.requests()[0].messages;
    let results = msgs
        .iter()
        .flat_map(|m| &m.content)
        .filter(|c| matches!(c, Content::ToolResult { .. }))
        .count();
    assert_eq!(results, 1);
}

#[test]
fn vuelve_al_preferido_cuando_pasa_su_hora() {
    let (h, agent, mut rec) = harness(
        vec![quota(Some(0)), Ok(text("de vuelta"))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let (_b, shared) = backup(vec![Ok(text("respaldo"))]);
    let mut agent = agent.with_fallback(vec![("groq/gpt-oss".into(), shared)]);
    block_on(agent.run_turn("uno", &mut approver(true), &mut rec)).expect("turno 1");
    let out = block_on(agent.run_turn("dos", &mut approver(true), &mut rec)).expect("turno 2");
    assert_eq!(out.text, "de vuelta");
    assert_eq!(agent.active_model(), "scripted/m");
    assert_eq!(
        switches(&rec),
        [
            ("scripted/m".into(), "groq/gpt-oss".into()),
            ("groq/gpt-oss".into(), "scripted/m".into()),
        ]
    );
    assert_eq!(
        h.model.requests().last().map(|r| r.model.clone()),
        Some("m".into())
    );
}

#[test]
fn sigue_con_el_respaldo_mientras_el_preferido_no_vuelve() {
    let (h, agent, mut rec) = harness(
        vec![quota(Some(u64::MAX / 2))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let (_b, shared) = backup(vec![Ok(text("uno")), Ok(text("dos"))]);
    let mut agent = agent.with_fallback(vec![("groq/gpt-oss".into(), shared)]);
    block_on(agent.run_turn("uno", &mut approver(true), &mut rec)).expect("turno 1");
    let out = block_on(agent.run_turn("dos", &mut approver(true), &mut rec)).expect("turno 2");
    assert_eq!(out.text, "dos");
    assert_eq!(switches(&rec).len(), 1);
    assert_eq!(h.model.requests().len(), 1);
}

#[test]
fn todos_agotados_falla_diciendo_cual_vuelve_primero() {
    let (_h, agent, mut rec) = harness(
        vec![quota(Some(1_000 + 2 * 3_600_000))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let (_b, shared) = backup(vec![quota(Some(1_000 + 600_000))]);
    let mut agent = agent.with_fallback(vec![("groq/gpt-oss".into(), shared)]);
    let out = block_on(agent.run_turn("hola", &mut approver(true), &mut rec)).expect("turno");
    let TurnState::Failed(TurnFailure::Error(reason)) = out.state else {
        panic!("{:?}", out.state);
    };
    assert!(reason.contains("groq/gpt-oss"), "{reason}");
    assert!(
        reason.contains("9 min") || reason.contains("10 min"),
        "{reason}"
    );
}

#[test]
fn sin_respaldo_la_cuota_falla_como_antes() {
    let (_h, mut agent, mut rec) = harness(
        vec![quota(None)],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let out = block_on(agent.run_turn("hola", &mut approver(true), &mut rec)).expect("turno");
    assert!(matches!(out.state, TurnState::Failed(_)));
    assert!(switches(&rec).is_empty());
}

// ── Límite de tasa largo (#201) ────────────────────────────────────────────

fn rate(ms: u64) -> Result<ModelResponse, PortError> {
    Err(PortError::RateLimited { retry_after_ms: ms })
}

#[test]
fn sin_respaldo_espera_lo_que_pide_el_proveedor_y_dice_la_causa() {
    let (h, mut agent, mut rec) = harness(
        vec![rate(58_000), Ok(text("listo"))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let out = block_on(agent.run_turn("x", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    // Antes se cortaba a 30 s y el reintento volvía a dar 429.
    assert_eq!(h.clock.slept(), [58_000]);
    let error = rec.events.iter().find_map(|e| match e {
        Event::ModelRetry { error, wait_ms, .. } => Some((error.clone(), *wait_ms)),
        _ => None,
    });
    assert_eq!(
        error,
        Some((
            "scripted/m: límite de peticiones del proveedor".into(),
            58_000
        ))
    );
}

#[test]
fn con_respaldo_una_espera_larga_pasa_al_siguiente_sin_esperar() {
    let (h, agent, mut rec) = harness(
        vec![rate(58_000)],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let (_b, shared) = backup(vec![Ok(text("hecho"))]);
    let mut agent = agent.with_fallback(vec![("groq/gpt-oss".into(), shared)]);
    let out = block_on(agent.run_turn("x", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert!(h.clock.slept().is_empty(), "{:?}", h.clock.slept());
    assert_eq!(
        switches(&rec),
        [("scripted/m".into(), "groq/gpt-oss".into())]
    );
    let reason = rec.events.iter().find_map(|e| match e {
        Event::ModelSwitched { reason, .. } => Some(reason.clone()),
        _ => None,
    });
    assert_eq!(
        reason.as_deref(),
        Some("scripted/m pidió esperar 58 s (límite de peticiones)")
    );
}

#[test]
fn con_respaldo_una_espera_corta_se_espera() {
    let (h, agent, mut rec) = harness(
        vec![rate(2_000), Ok(text("listo"))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let (b, shared) = backup(vec![]);
    let mut agent = agent.with_fallback(vec![("groq/gpt-oss".into(), shared)]);
    let out = block_on(agent.run_turn("x", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert_eq!(h.clock.slept(), [2_000]);
    assert!(switches(&rec).is_empty());
    assert!(b.requests().is_empty());
}

#[test]
fn tras_la_espera_el_turno_siguiente_vuelve_al_preferido() {
    let (h, agent, mut rec) = harness(
        vec![rate(58_000), Ok(text("de vuelta"))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let (_b, shared) = backup(vec![Ok(text("hecho"))]);
    let mut agent = agent.with_fallback(vec![("groq/gpt-oss".into(), shared)]);
    block_on(agent.run_turn("x", &mut approver(true), &mut rec)).expect("turno 1");
    assert_eq!(agent.active_model(), "groq/gpt-oss");
    block_on(merlin_ports::Clock::sleep(&*h.clock, 60_000));
    let out = block_on(agent.run_turn("y", &mut approver(true), &mut rec)).expect("turno 2");
    assert_eq!(out.text, "de vuelta");
    assert_eq!(agent.active_model(), "scripted/m");
}

// ── Listo con evidencia (#211) ─────────────────────────────────────────────

#[test]
fn un_cierre_que_afirma_sin_respaldo_queda_marcado_antes_del_fin() {
    let (_h, mut agent, mut rec) = harness(
        vec![Ok(text(
            "Listo: hice el commit y corrí cargo test, todo pasa.",
        ))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    block_on(agent.run_turn("x", &mut approver(true), &mut rec)).expect("turno");
    let k = kinds(&rec);
    let at = k
        .iter()
        .position(|k| *k == "ClaimsUnbacked")
        .expect("marcado");
    assert_eq!(k.get(at + 1), Some(&"TurnFinished"));
    let claims = rec.events.iter().find_map(|e| match e {
        Event::ClaimsUnbacked { claims, .. } => Some(claims.clone()),
        _ => None,
    });
    let claims = claims.expect("claims");
    assert_eq!(claims.len(), 2, "{claims:?}");
    assert!(claims[0].contains("commit"), "{claims:?}");
}

#[test]
fn un_cierre_respaldado_no_marca_nada() {
    let (_h, mut agent, mut rec) = harness(
        vec![
            Ok(uses(&[("t1", "fs.read", "a")])),
            Ok(text("Leí el archivo y te cuento qué tiene.")),
        ],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    block_on(agent.run_turn("x", &mut approver(true), &mut rec)).expect("turno");
    assert!(!kinds(&rec).contains(&"ClaimsUnbacked"));
}

// ── Fallos pasajeros del modelo (#258) ─────────────────────────────────

fn unavailable() -> Result<ModelResponse, PortError> {
    Err(PortError::Unavailable(
        "gemini: This model is currently experiencing high demand".into(),
    ))
}

fn retries(rec: &Recorder) -> Vec<String> {
    rec.events
        .iter()
        .filter_map(|e| match e {
            Event::ModelRetry { error, .. } => Some(error.clone()),
            _ => None,
        })
        .collect()
}

fn switch_reason(rec: &Recorder) -> Option<String> {
    rec.events.iter().find_map(|e| match e {
        Event::ModelSwitched { reason, .. } => Some(reason.clone()),
        _ => None,
    })
}

#[test]
fn un_503_que_se_repite_pasa_al_respaldo_en_el_mismo_turno() {
    let (h, agent, mut rec) = harness(
        vec![unavailable(), unavailable(), unavailable()],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let (_b, shared) = backup(vec![Ok(text("hecho"))]);
    let mut agent = agent.with_fallback(vec![("gemini/flash-b".into(), shared)]);
    let out = block_on(agent.run_turn("hola", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert_eq!(out.text, "hecho");
    // Dos reintentos y al tercer 503 cambia: no gasta los cuatro.
    assert_eq!(retries(&rec).len(), 2, "{:?}", retries(&rec));
    assert_eq!(h.model.requests().len(), 3);
    assert_eq!(
        switches(&rec),
        [("scripted/m".into(), "gemini/flash-b".into())]
    );
    let reason = switch_reason(&rec).unwrap_or_default();
    assert!(
        reason.contains("no responde") && reason.contains("high demand"),
        "{reason}"
    );
}

#[test]
fn sin_respaldo_el_503_usa_todos_los_reintentos() {
    let (_h, mut agent, mut rec) = harness(
        vec![
            unavailable(),
            unavailable(),
            unavailable(),
            unavailable(),
            unavailable(),
        ],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let out = block_on(agent.run_turn("hola", &mut approver(true), &mut rec)).expect("turno");
    assert!(matches!(out.state, TurnState::Failed(_)), "{:?}", out.state);
    assert_eq!(retries(&rec).len(), 4);
    assert!(switches(&rec).is_empty());
}

#[test]
fn una_llamada_sin_respuesta_se_corta_y_se_reintenta() {
    let (h, mut agent, mut rec) = harness(
        vec![Ok(text("ok"))],
        PermissionPolicy::default(),
        AgentConfig {
            stall_ms: 90_000,
            ..AgentConfig::default()
        },
        |_| vec![],
    );
    h.model.hang.store(1, Ordering::Relaxed);
    let out = block_on(agent.run_turn("hola", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    assert_eq!(out.text, "ok");
    assert_eq!(
        retries(&rec),
        ["scripted/m: sin respuesta del modelo en 90 s"]
    );
    assert!(h.clock.slept().contains(&90_000), "{:?}", h.clock.slept());
}

#[test]
fn un_modelo_trabado_pasa_al_respaldo_y_el_turno_siguiente_sigue_con_el() {
    let (h, agent, mut rec) = harness(
        vec![],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    h.model.hang.store(3, Ordering::Relaxed);
    let (b, shared) = backup(vec![Ok(text("hecho")), Ok(text("otra vez"))]);
    let mut agent = agent.with_fallback(vec![("gemini/flash-b".into(), shared)]);
    let out = block_on(agent.run_turn("hola", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    let reason = switch_reason(&rec).unwrap_or_default();
    assert!(
        reason.contains("sin respuesta del modelo en 90 s"),
        "{reason}"
    );
    // Reintentar en la misma sesión: el trabado queda de lado unos minutos.
    let out = block_on(agent.run_turn("sigue", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.text, "otra vez");
    assert_eq!(agent.active_model(), "gemini/flash-b");
    assert_eq!(b.requests().len(), 2);
}

/// Da un evento, se queda un rato sin terminar y después responde: un
/// modelo lento pero vivo.
struct Slow(AtomicUsize);

impl merlin_ports::ModelPort for Slow {
    fn provider(&self) -> &str {
        "lento"
    }
    fn capabilities(&self, _: &str) -> merlin_ports::Capabilities {
        ScriptedModel::default().capabilities("m")
    }
    async fn complete<S: ModelSink>(
        &self,
        _: &merlin_ports::ModelRequest,
        sink: &mut S,
    ) -> Result<ModelResponse, PortError> {
        self.0.fetch_add(1, Ordering::Relaxed);
        sink.on_event(merlin_ports::ModelEvent::ThinkingDelta("pensando"));
        // Varias vueltas pendientes: el corte ya tuvo ocasión de saltar.
        let mut polls = 0;
        std::future::poll_fn(|cx| {
            polls += 1;
            if polls > 5 {
                return std::task::Poll::Ready(());
            }
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        })
        .await;
        Ok(text("al fin"))
    }
}

#[test]
fn un_modelo_lento_que_ya_respondio_algo_no_se_corta() {
    let calls = Arc::new(Slow(AtomicUsize::new(0)));
    struct Shared(Arc<Slow>);
    impl merlin_ports::ModelPort for Shared {
        fn provider(&self) -> &str {
            self.0.provider()
        }
        fn capabilities(&self, m: &str) -> merlin_ports::Capabilities {
            self.0.capabilities(m)
        }
        async fn complete<S: ModelSink>(
            &self,
            req: &merlin_ports::ModelRequest,
            sink: &mut S,
        ) -> Result<ModelResponse, PortError> {
            self.0.complete(req, sink).await
        }
    }
    let mut rec = Recorder::default();
    let mut agent = block_on(Agent::start(
        AgentDeps {
            model: Shared(Arc::clone(&calls)),
            tools: Vec::<FakeTool>::new(),
            store: Arc::new(MemEventStore::default()),
            clock: SharedClock(Arc::new(StepClock::new(1_000, 1))),
        },
        SessionId::from_u128(9),
        std::env::temp_dir(),
        PermissionPolicy::default(),
        AgentConfig {
            model: "m".into(),
            ..AgentConfig::default()
        },
        &mut rec,
    ))
    .expect("start");
    let out = block_on(agent.run_turn("hola", &mut approver(true), &mut rec)).expect("turno");
    assert_eq!(out.text, "al fin");
    assert_eq!(calls.0.load(Ordering::Relaxed), 1);
    assert!(retries(&rec).is_empty());
}

// ── La persona elige el modelo de la sesión (#259) ─────────────────────────

#[test]
fn elegir_el_modelo_entre_turnos_sigue_la_conversacion_con_el_nuevo() {
    let (h, mut agent, mut rec) = harness(
        vec![Ok(text("uno"))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    block_on(agent.run_turn("hola", &mut approver(true), &mut rec)).expect("turno 1");
    let (b, shared) = backup(vec![Ok(text("dos"))]);
    block_on(agent.choose_model("groq/otro", shared, &mut rec)).expect("elegir");
    let chosen = rec.events.iter().find_map(|e| match e {
        Event::ModelSwitched {
            turn,
            from,
            to,
            reason,
            until,
        } => Some((turn.get(), from.clone(), to.clone(), reason.clone(), *until)),
        _ => None,
    });
    assert_eq!(
        chosen,
        Some((
            1,
            "scripted/m".into(),
            "groq/otro".into(),
            merlin_core::CHOSEN.into(),
            None
        ))
    );
    assert_eq!(agent.active_model(), "groq/otro");
    let out = block_on(agent.run_turn("sigue", &mut approver(true), &mut rec)).expect("turno 2");
    assert_eq!(out.text, "dos");
    assert_eq!(h.model.requests().len(), 1, "el de antes ya no responde");
    let req = &b.requests()[0];
    assert_eq!(req.model, "otro");
    // La misma conversación: el turno 1 entero y el mensaje nuevo.
    let said: Vec<String> = req
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .filter_map(|c| match c {
            Content::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(said, ["hola", "uno", "sigue"]);
}

#[test]
fn lo_elegido_es_el_preferido_y_el_respaldo_vuelve_a_el() {
    let (h, agent, mut rec) = harness(
        vec![],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let (_f, flash) = backup(vec![Ok(text("respaldo"))]);
    let mut agent = agent.with_fallback(vec![("gemini/flash".into(), flash)]);
    // Agota la cuota (vuelve enseguida) y después responde.
    let (_c, chosen) = backup(vec![quota(Some(1)), Ok(text("elegido"))]);
    block_on(agent.choose_model("groq/otro", chosen, &mut rec)).expect("elegir");
    let out = block_on(agent.run_turn("a", &mut approver(true), &mut rec)).expect("turno 1");
    assert_eq!(out.text, "respaldo");
    let out = block_on(agent.run_turn("b", &mut approver(true), &mut rec)).expect("turno 2");
    assert_eq!(out.text, "elegido", "vuelve a lo elegido, no al del inicio");
    assert_eq!(
        switches(&rec),
        [
            ("scripted/m".into(), "groq/otro".into()),
            ("groq/otro".into(), "gemini/flash".into()),
            ("gemini/flash".into(), "groq/otro".into()),
        ]
    );
    assert!(
        h.model.requests().is_empty(),
        "el del inicio salió de la cadena"
    );
}

#[test]
fn elegir_un_respaldo_lo_saca_de_atras_y_el_de_antes_no_queda() {
    let (h, agent, mut rec) = harness(
        vec![],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let (_f, flash) = backup(vec![]);
    let mut agent = agent.with_fallback(vec![("gemini/flash".into(), flash)]);
    // Lo elegido es el respaldo: se usa el adaptador nuevo.
    let (_c, chosen) = backup(vec![quota(None)]);
    block_on(agent.choose_model("gemini/flash", chosen, &mut rec)).expect("elegir");
    let out = block_on(agent.run_turn("a", &mut approver(true), &mut rec)).expect("turno");
    assert!(
        matches!(&out.state, TurnState::Failed(TurnFailure::Error(m)) if m.contains("cuota")),
        "sin nadie más en la cadena: {:?}",
        out.state
    );
    assert!(h.model.requests().is_empty());
}

#[test]
fn elegir_el_modelo_que_ya_usa_no_cambia_nada() {
    let (_h, mut agent, mut rec) = harness(
        vec![],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    let (_b, shared) = backup(vec![]);
    let err = block_on(agent.choose_model("scripted/m", shared, &mut rec)).expect_err("igual");
    assert_eq!(err.to_string(), "la sesión ya usa scripted/m");
    assert!(switches(&rec).is_empty());
    assert_eq!(agent.active_model(), "scripted/m");
}

/// En la pausa elige limpiar el contexto.
struct Clears(Option<String>);

impl Approver for Clears {
    async fn approve(&mut self, _: &ApprovalRequest<'_>) -> bool {
        true
    }

    async fn extend(&mut self, _: &PauseOffer) -> bool {
        false
    }

    fn cleared(&mut self) -> Option<String> {
        self.0.take()
    }
}

/// `(antes, después, conserva la tarea)` de cada `ContextCleared`.
fn cleared(rec: &Recorder) -> Vec<(u64, u64, bool)> {
    rec.events
        .iter()
        .filter_map(|e| match e {
            Event::ContextCleared {
                before,
                after,
                kept_task,
                ..
            } => Some((*before, *after, *kept_task)),
            _ => None,
        })
        .collect()
}

fn sent(req: &merlin_ports::ModelRequest) -> String {
    format!("{:?}", req.messages)
}

#[test]
fn limpiar_entre_turnos_deja_solo_el_resumen_y_el_mensaje_nuevo() {
    let mut first = text("respuesta vieja");
    first.usage.input = 84_000;
    let (h, mut agent, mut rec) = harness(
        vec![Ok(first), Ok(text("ok")), Ok(text("ok"))],
        PermissionPolicy::default(),
        AgentConfig::default(),
        |_| vec![],
    );
    // Sin conversación no hay nada que limpiar.
    assert!(block_on(agent.clear_context(None, true, &mut rec)).is_err());
    let long = "pedido viejo ".repeat(2_000);
    block_on(agent.run_turn(&long, &mut approver(true), &mut rec)).expect("turno");
    block_on(agent.clear_context(Some("TAREA".into()), true, &mut rec)).expect("limpia");
    let (before, after, kept) = cleared(&rec)[0];
    assert_eq!((before, kept), (84_000, true));
    assert!(after < before / 2, "{after}");
    block_on(agent.run_turn("sigue", &mut approver(true), &mut rec)).expect("turno");
    let reqs = h.model.requests();
    let (old, new) = (&reqs[0], &reqs[1]);
    assert_eq!(new.messages.len(), 1, "un solo mensaje de la persona");
    let s = sent(new);
    assert!(s.contains("TAREA") && s.contains("sigue"), "{s}");
    assert!(!s.contains("viejo") && !s.contains("vieja"), "{s}");
    // Instrucciones, tools y modelo, los mismos.
    assert_eq!((&new.system, &new.tools), (&old.system, &old.tools));
    assert_eq!(new.model, old.model);
    // Olvidar la tarea: solo el mensaje nuevo.
    block_on(agent.clear_context(None, false, &mut rec)).expect("limpia");
    block_on(agent.run_turn("otro tema", &mut approver(true), &mut rec)).expect("turno");
    let s = sent(&h.model.requests()[2]);
    assert!(s.contains("otro tema") && !s.contains("TAREA"), "{s}");
}

#[test]
fn limpiar_en_la_pausa_sigue_el_turno_sin_correr_lo_pedido() {
    let mut big = uses(&[("u1", "fs.read", "{}")]);
    big.usage.input = 60_000;
    big.content.insert(
        0,
        merlin_ports::Content::Text {
            text: "voy por el parser".into(),
            signature: None,
        },
    );
    let (h, mut agent, mut rec) = harness(
        vec![Ok(big), Ok(text("listo"))],
        PermissionPolicy::default(),
        AgentConfig {
            work_window: 64_000,
            ..AgentConfig::default()
        },
        |_| vec![],
    );
    let out = block_on(agent.run_turn(
        "arregla el parser",
        &mut Clears(Some("TAREA".into())),
        &mut rec,
    ))
    .expect("turno");
    assert_eq!(
        (out.state, out.text.as_str()),
        (TurnState::Finished, "listo")
    );
    assert!(h.runs.lock().expect("lock").is_empty(), "la tool no corrió");
    assert_eq!(cleared(&rec).len(), 1);
    let req = &h.model.requests()[1];
    assert_eq!(req.messages.len(), 1);
    let s = sent(req);
    for want in ["TAREA", "arregla el parser", "voy por el parser"] {
        assert!(s.contains(want), "{want}: {s}");
    }
    assert!(!s.contains("ToolUse"), "{s}");
}
