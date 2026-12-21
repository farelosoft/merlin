//! Tiempo propio del harness en `pr.open`, sin red (#167): validación,
//! armado del título, eventos y salida, con git y GitHub falsos.
//! Uso: cargo run --release -p merlin-flow --example pr_open
#![allow(clippy::print_stdout, clippy::expect_used)]

use merlin_domain::git_template::GitProfile;
use merlin_flow::{Flow, FlowKind, FlowTool, Remote};
use merlin_ports::fakes::{FakeCodeHost, FakeTree};
use merlin_ports::{GitAuth, ToolContext, ToolPort};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

fn main() {
    let tree = Arc::new(FakeTree::default());
    *tree.current.lock().expect("lock") = "yo/feat/167-pr-open".into();
    for i in 0..20 {
        tree.commits.lock().expect("lock").push((
            vec![format!("f{i}.rs")],
            format!("feat(flow): paso {i} (#167)"),
            String::new(),
        ));
    }
    let remote = Arc::new(Remote {
        host: FakeCodeHost::default(),
        auth: GitAuth::new("AUTHORIZATION: basic eA=="),
    });
    let mut flow = Flow::new(
        GitProfile::default(),
        Some("yo".into()),
        Some(167),
        Vec::new(),
    );
    // Con la revisión de Melba al día (#261): la huella del árbol falso.
    flow.note_review(Some("h0".into()), Vec::new(), None);
    let flow = flow.shared();
    let tool = FlowTool::new(FlowKind::PrOpen, Arc::clone(&flow), tree, Ok(remote)).expect("tool");
    let body = "Closes #167\n\n## Qué cambia\nAlgo.\n\n## Criterios de aceptación → tests\n- x\n\n## Validación\n- check.sh\n";
    let args = serde_json::json!({"type":"feat","scope":"flow","summary":"pr.open","body":body})
        .to_string();
    let ctx = ToolContext {
        workspace: Path::new("/ws"),
        head_bytes: 16 * 1024,
        timeout_ms: 1000,
    };
    let runs = 1000;
    let t = Instant::now();
    for _ in 0..runs {
        let o = pollster::block_on(tool.run(ctx, &args)).expect("run");
        assert!(!o.is_error, "{}", o.head);
        flow.lock().expect("lock").take_events();
    }
    let ms = t.elapsed().as_secs_f64() * 1000.0 / f64::from(runs);
    println!("pr.open sin red (20 commits): {ms:.3} ms por llamada (presupuesto < 5 ms)");
}
