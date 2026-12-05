//! Overhead del harness por paso (presupuesto: < 5 ms), sin red ni modelo.
//!
//! Un modelo nulo pide una tool por paso y una tool nula devuelve `--result-kb`
//! KB; el store es SQLite real. Mide cómo crece el costo con la conversación.
//!
//! Uso: cargo run --release -p merlin-core --example overhead -- [pasos] [result-kb]
#![allow(clippy::print_stdout, clippy::expect_used)]

use merlin_core::{
    Agent, AgentConfig, AgentDeps, ApprovalRequest, Approver, Observer, SystemClock,
};
use merlin_domain::{PermissionClass, SessionId, Usage};
use merlin_ports::{
    Capabilities, Content, ModelEvent, ModelPort, ModelRequest, ModelResponse, ModelSink,
    PortError, StopReason, ToolContext, ToolOutput, ToolPort, ToolSpec,
};
use merlin_protocol::Event;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

struct NullModel {
    steps: u32,
    calls: AtomicU32,
    /// Tiempo dentro de `complete` (no es overhead del harness).
    spent: std::sync::Mutex<Duration>,
}

impl ModelPort for NullModel {
    fn provider(&self) -> &str {
        "null"
    }
    fn capabilities(&self, _: &str) -> Capabilities {
        Capabilities {
            prompt_cache: true,
            parallel_tools: true,
            thinking: false,
            structured_output: false,
            ctx_window: u32::MAX,
            max_output: 8192,
        }
    }
    async fn complete<S: ModelSink>(
        &self,
        req: &ModelRequest,
        _sink: &mut S,
    ) -> Result<ModelResponse, PortError> {
        let t = Instant::now();
        let n = self.calls.fetch_add(1, Ordering::Relaxed);
        // Toca la conversación como lo haría un adaptador real (la recorre).
        let bytes: usize = req
            .messages
            .iter()
            .flat_map(|m| &m.content)
            .map(|c| match c {
                Content::ToolResult { content, .. } => content.len(),
                _ => 0,
            })
            .sum();
        std::hint::black_box(bytes);
        let content = if n + 1 < self.steps {
            vec![Content::ToolUse {
                id: format!("u{n}"),
                name: "null".into(),
                input_json: "{}".into(),
                signature: Some("x".repeat(400)),
            }]
        } else {
            vec![Content::Text {
                text: "fin".into(),
                signature: None,
            }]
        };
        *self.spent.lock().expect("lock") += t.elapsed();
        Ok(ModelResponse {
            stop: if n + 1 < self.steps {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            },
            content,
            usage: Usage {
                input: 1000,
                output: 10,
                ..Usage::default()
            },
        })
    }
}

struct NullTool {
    spec: ToolSpec,
    out: String,
}

impl ToolPort for NullTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }
    fn paths(&self, _: &str) -> Result<Vec<String>, PortError> {
        Ok(vec![])
    }
    async fn run(&self, _: ToolContext<'_>, _: &str) -> Result<ToolOutput, PortError> {
        Ok(ToolOutput {
            head: self.out.clone(),
            artifact: None,
            total_bytes: self.out.len() as u64,
            is_error: false,
        })
    }
}

struct Quiet;
impl ModelSink for Quiet {
    fn on_event(&mut self, _: ModelEvent<'_>) {}
}
impl Observer for Quiet {
    fn on_stored(&mut self, _: &Event, _: merlin_core::Stored<'_>) {}
}
struct Yes;
impl Approver for Yes {
    async fn approve(&mut self, _: &ApprovalRequest<'_>) -> bool {
        true
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let steps: u32 = args.next().map_or(100, |s| s.parse().expect("pasos"));
    let kb: usize = args.next().map_or(16, |s| s.parse().expect("kb"));
    let dir = tempfile::tempdir().expect("tmp");
    let store = Arc::new(merlin_store::SqliteStore::open(&dir.path().join("m.db")).expect("store"));
    let model = NullModel {
        steps,
        calls: AtomicU32::new(0),
        spent: std::sync::Mutex::new(Duration::ZERO),
    };
    let tool = NullTool {
        spec: ToolSpec {
            name: "null".into(),
            description: "n".into(),
            input_schema_json: "{}".into(),
            class: PermissionClass::Read,
        },
        out: "x".repeat(kb * 1024),
    };
    let mut q = Quiet;
    let mut agent = pollster::block_on(Agent::start(
        AgentDeps {
            model,
            tools: vec![tool],
            store,
            clock: SystemClock,
        },
        SessionId::from_u128(1),
        dir.path().to_path_buf(),
        Default::default(),
        AgentConfig {
            model: "null".into(),
            max_steps: steps + 1,
            head_bytes: kb * 1024 + 1,
            ..AgentConfig::default()
        },
        &mut q,
    ))
    .expect("start");
    let t = Instant::now();
    let out = pollster::block_on(agent.run_turn("x", &mut Yes, &mut q)).expect("turno");
    let total = t.elapsed();
    println!(
        "{} pasos, resultados de {kb} KB (conversación final ~{:.1} MB): {:.2} ms/paso de harness",
        out.steps,
        (f64::from(out.steps) * kb as f64) / 1024.0,
        total.as_secs_f64() * 1000.0 / f64::from(out.steps)
    );
}
