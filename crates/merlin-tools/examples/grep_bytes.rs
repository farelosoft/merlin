//! Bytes que ve el modelo con `grep` sobre búsquedas reales (#107).
//! Uso: cargo run --release -p merlin-tools --example grep_bytes -- <dir> <patrón>...
#![allow(clippy::print_stdout, clippy::expect_used)]

use merlin_ports::fakes::MemArtifactStore;
use merlin_ports::{ToolContext, ToolPort};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use merlin_tools::{Builtin, BuiltinTool};
use std::sync::Arc;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("dir");
    let ws = std::path::PathBuf::from(&dir)
        .canonicalize()
        .expect("canon");
    let sb = Arc::new(NativeSandbox::new(SandboxConfig::new(&ws, None), None).expect("sandbox"));
    let art = Arc::new(MemArtifactStore::default());
    let ctx = ToolContext {
        workspace: &ws,
        head_bytes: 16 * 1024,
        timeout_ms: 60_000,
    };
    let tool = BuiltinTool::new(Builtin::Grep, sb, art);
    for p in args {
        let json = serde_json::json!({ "pattern": p }).to_string();
        let out = pollster::block_on(tool.run(ctx, &json)).expect("grep");
        let files_only = serde_json::json!({ "pattern": p, "files_only": true }).to_string();
        let fo = pollster::block_on(tool.run(ctx, &files_only)).expect("grep");
        println!(
            "{p:<12} compacto {:>6} B · solo rutas {:>5} B",
            out.head.len(),
            fo.head.len()
        );
    }
}
