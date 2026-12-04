//! Mide las tools sobre un directorio grande, tal como las usa el agente.
//! Uso: cargo run --release -p merlin-tools --example bench -- <dir>
#![allow(clippy::print_stdout, clippy::expect_used)]

use merlin_ports::fakes::MemArtifactStore;
use merlin_ports::{ToolContext, ToolPort};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use merlin_tools::{Builtin, BuiltinTool};
use std::sync::Arc;
use std::time::Instant;

fn main() {
    let dir = std::env::args().nth(1).expect("dir");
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
    // Archivo grande sintético (~80 MB) para fs.read y fs.edit.
    let big = std::env::temp_dir().join("merlin-bench");
    std::fs::create_dir_all(&big).expect("tmp");
    let line = "    let valor = calcular(entrada, &configuracion).map_err(Error::from)?;\n";
    let content: String = line.repeat(1_100_000);
    std::fs::write(big.join("big.rs"), &content).expect("big");
    std::fs::write(big.join("edit.rs"), line.repeat(20_000) + "fn unica() {}\n").expect("edit");
    let bsb = Arc::new(NativeSandbox::new(SandboxConfig::new(&big, None), None).expect("sandbox"));
    let bws = big.canonicalize().expect("canon");
    let bctx = ToolContext {
        workspace: &bws,
        head_bytes: 16 * 1024,
        timeout_ms: 60_000,
    };
    for (kind, args) in [
        (Builtin::FsRead, r#"{"path":"big.rs","limit":200}"#),
        (
            Builtin::FsRead,
            r#"{"path":"big.rs","offset":1099900,"limit":100}"#,
        ),
        (
            Builtin::FsEdit,
            r#"{"path":"edit.rs","old_string":"fn unica() {}","new_string":"fn unica() { }"}"#,
        ),
        (
            Builtin::FsEdit,
            r#"{"path":"edit.rs","old_string":"fn unica() { }","new_string":"fn unica() {}"}"#,
        ),
    ] {
        let tool = BuiltinTool::new(kind, Arc::clone(&bsb), Arc::clone(&art));
        let t = Instant::now();
        let out = pollster::block_on(tool.run(bctx, args)).expect("run");
        println!(
            "{:<9} {:<60} {:>8.1} ms  (error: {})",
            kind.name(),
            args,
            t.elapsed().as_secs_f64() * 1000.0,
            out.is_error
        );
    }
    let _ = std::fs::remove_dir_all(&big);

    let cases: &[(Builtin, &str)] = &[
        (
            Builtin::Grep,
            r#"{"pattern":"fn spawn_blocking","max_results":1000000}"#,
        ),
        (
            Builtin::Grep,
            r#"{"pattern":"unsafe","max_results":1000000}"#,
        ),
        (
            Builtin::Grep,
            r#"{"pattern":"impl\\s+\\w+\\s+for\\s+Vec","max_results":1000000}"#,
        ),
        (Builtin::Grep, r#"{"pattern":"unsafe"}"#),
        (Builtin::Glob, r#"{"pattern":"**/*.rs"}"#),
        (Builtin::Shell, r#"{"command":"true"}"#),
    ];
    for (kind, args) in cases {
        let tool = BuiltinTool::new(*kind, Arc::clone(&sb), Arc::clone(&art));
        let mut best = f64::MAX;
        let mut lines = 0;
        for _ in 0..3 {
            let t = Instant::now();
            let out = pollster::block_on(tool.run(ctx, args)).expect("run");
            best = best.min(t.elapsed().as_secs_f64() * 1000.0);
            lines = out.total_bytes;
        }
        println!(
            "{:<6} {:<60} {:>8.1} ms  ({} bytes de salida)",
            kind.name(),
            args,
            best,
            lines
        );
    }
}
