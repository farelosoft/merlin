//! Latencia de `exec` dentro del sandbox contra lanzar el mismo proceso sin
//! sandbox (la referencia).
//!
//! Uso: cargo run --release -p merlin-sandbox --example exec
#![allow(clippy::print_stdout, clippy::expect_used)]

use merlin_ports::{Command, NetworkAccess, Sandbox};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use std::path::PathBuf;
use std::time::Instant;

const RUNS: u32 = 30;

fn command(program: &str, args: &[&str]) -> Command {
    Command {
        program: program.into(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        cwd: ".".into(),
        env: Vec::new(),
        network: NetworkAccess::None,
        timeout_ms: 10_000,
        max_output_bytes: 4 << 20,
    }
}

fn main() {
    let dir = tempfile::tempdir().expect("tmp");
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let sandbox =
        NativeSandbox::new(SandboxConfig::new(dir.path(), home.as_deref()), home).expect("sandbox");
    for (program, args) in [
        ("/usr/bin/true", &[][..]),
        ("/bin/sh", &["-c", "echo hola"][..]),
        ("/usr/bin/git", &["--version"][..]),
    ] {
        let t = Instant::now();
        for _ in 0..RUNS {
            std::process::Command::new(program)
                .args(args)
                .output()
                .expect("directo");
        }
        let direct = t.elapsed().as_secs_f64() * 1e3 / f64::from(RUNS);
        let cmd = command(program, args);
        let t = Instant::now();
        for _ in 0..RUNS {
            pollster::block_on(sandbox.exec(&cmd)).expect("sandbox");
        }
        let boxed = t.elapsed().as_secs_f64() * 1e3 / f64::from(RUNS);
        println!(
            "{program}: directo {direct:.2} ms, sandbox {boxed:.2} ms (+{:.2})",
            boxed - direct
        );
    }
    let cmd = command("/bin/sh", &["-c", "head -c 50000000 /dev/zero"]);
    let t = Instant::now();
    pollster::block_on(sandbox.exec(&cmd)).expect("sandbox");
    println!(
        "50 MB de stdout (se guardan 4 MB): {:.1} ms",
        t.elapsed().as_secs_f64() * 1e3
    );
}
