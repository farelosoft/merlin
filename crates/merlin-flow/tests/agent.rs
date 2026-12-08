#![allow(clippy::expect_used, clippy::panic)] // tests de integración
//! El agente real con un modelo guionizado pide `git.commit`: el commit se
//! hace sin pedir permiso y `Committed` queda en la sesión, justo después del
//! resultado de la tool (HU #166).

use merlin_core::{Agent, AgentConfig, AgentDeps, ApprovalRequest, Approver, Observer, Stored};
use merlin_domain::git_template::GitProfile;
use merlin_domain::{PermissionPolicy, SessionId, TurnState, Usage};
use merlin_flow::{Flow, SharedFlow, Tracked, with_flow};
use merlin_ports::fakes::{FakeCodeHost, FakeTree, MemEventStore, ScriptedModel, StepClock};
use merlin_ports::{
    Content, ModelEvent, ModelResponse, ModelSink, PortError, StopReason, ToolContext, ToolOutput,
    ToolPort, ToolSpec,
};
use merlin_protocol::Event;
use pollster::block_on;
use std::sync::Arc;

/// Guarda lo que ve y, como el daemon, entrega los eventos del flujo.
struct Recorder {
    flow: SharedFlow,
    kinds: Vec<&'static str>,
}

impl ModelSink for Recorder {
    fn on_event(&mut self, _: ModelEvent) {}
}

impl Observer for Recorder {
    fn on_stored(&mut self, ev: &Event, _: Stored<'_>) {
        self.kinds.push(ev.kind());
    }

    fn take_extra(&mut self) -> Vec<Event> {
        self.flow.lock().expect("lock").take_events()
    }
}

/// Si pregunta, falla el test: `git.commit` es permitido por defecto.
struct NoAsk;

impl Approver for NoAsk {
    async fn approve(&mut self, req: &ApprovalRequest<'_>) -> bool {
        panic!("no debía preguntar por {}", req.tool)
    }
}

fn respond(content: Content, stop: StopReason) -> ModelResponse {
    ModelResponse {
        content: vec![content],
        stop,
        usage: Usage {
            input: 10,
            output: 5,
            ..Usage::default()
        },
    }
}

/// Sin tools base: solo las del flujo.
#[derive(Debug)]
struct NoTool;

impl ToolPort for NoTool {
    fn spec(&self) -> &ToolSpec {
        unimplemented!()
    }
    fn paths(&self, _: &str) -> Result<Vec<String>, PortError> {
        Ok(Vec::new())
    }
    async fn run(&self, _: ToolContext<'_>, _: &str) -> Result<ToolOutput, PortError> {
        Err(PortError::Other("sin uso".into()))
    }
}

#[test]
fn el_commit_queda_en_la_sesion() {
    let tree = Arc::new(FakeTree::default());
    *tree.dirty.lock().expect("lock") = vec!["src/a.rs".into()];
    let flow = Flow::new(GitProfile::default(), None, Some(166), Vec::new()).shared();
    let tools: Vec<Tracked<NoTool, FakeTree, FakeCodeHost>> = with_flow(
        Vec::new(),
        Arc::clone(&flow),
        Arc::clone(&tree),
        Err("sin remoto".into()),
    )
    .expect("tools");
    assert_eq!(tools[0].spec().name, "git.commit");
    let model = ScriptedModel::new([
        Ok(respond(
            Content::ToolUse {
                id: "c1".into(),
                name: "git.commit".into(),
                input_json: r#"{"type":"feat","scope":"git","summary":"commit desde el harness"}"#
                    .into(),
                signature: None,
            },
            StopReason::ToolUse,
        )),
        Ok(respond(
            Content::Text {
                text: "listo".into(),
                signature: None,
            },
            StopReason::EndTurn,
        )),
    ]);
    let mut obs = Recorder {
        flow,
        kinds: Vec::new(),
    };
    let mut agent = block_on(Agent::start(
        AgentDeps {
            model,
            tools,
            store: Arc::new(MemEventStore::default()),
            clock: StepClock::new(0, 1),
        },
        SessionId::from_u128(1),
        "/ws".into(),
        PermissionPolicy::default(),
        AgentConfig::default(),
        &mut obs,
    ))
    .expect("start");
    let out = block_on(agent.run_turn("haz el commit", &mut NoAsk, &mut obs)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    let at = obs
        .kinds
        .iter()
        .position(|k| *k == "Committed")
        .expect("Committed guardado");
    assert_eq!(obs.kinds[at - 1], "ToolCallFinished");
    let commits = tree.commits.lock().expect("lock");
    assert_eq!(commits[0].1, "feat(git): commit desde el harness (#166)");
}
