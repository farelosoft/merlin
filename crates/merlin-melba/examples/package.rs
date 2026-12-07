//! Armar el paquete de revisión de un diff de 5.000 líneas contra `git diff`
//! a secas (la referencia). Presupuesto (#128): < 100 ms.
//!
//! Uso: cargo run --release -p merlin-melba --example package
#![allow(clippy::print_stdout, clippy::expect_used)]

use merlin_git::GitChangeSource;
use merlin_melba::{PackageOptions, Prepared, build, prepare};
use merlin_ports::fakes::MemArtifactStore;
use merlin_ports::{ChangeRequest, ChangeSource};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use pollster::block_on;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

const RUNS: u32 = 20;
const FILES: usize = 25;
const LINES_PER_FILE: usize = 200; // 25 × 200 = 5.000 líneas cambiadas

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args([
            "-c",
            "user.name=b",
            "-c",
            "user.email=b@b",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git")
        .status
        .success();
    assert!(ok, "git {args:?}");
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn time(mut f: impl FnMut()) -> Duration {
    median(
        (0..RUNS)
            .map(|_| {
                let t = Instant::now();
                f();
                t.elapsed()
            })
            .collect(),
    )
}

fn main() {
    let dir = tempfile::tempdir().expect("tmp");
    let p = dir.path();
    git(p, &["init", "-q", "-b", "main"]);
    for f in 0..FILES {
        let text: String = (0..LINES_PER_FILE)
            .map(|i| format!("fn f{i}() {{ {i} }}\n"))
            .collect();
        std::fs::write(p.join(format!("m{f}.rs")), text).expect("write");
    }
    git(p, &["add", "-A"]);
    git(p, &["commit", "-q", "-m", "base"]);
    git(p, &["checkout", "-q", "-b", "feat"]);
    for f in 0..FILES {
        let text: String = (0..LINES_PER_FILE)
            .map(|i| format!("fn f{i}() {{ {} }}\n", i + 1))
            .collect();
        std::fs::write(p.join(format!("m{f}.rs")), text).expect("write");
    }
    git(p, &["commit", "-q", "-am", "feat"]);

    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut config = SandboxConfig::new(p, home.as_deref());
    config.read_only = true;
    let src = GitChangeSource::new(Arc::new(NativeSandbox::new(config, home).expect("sandbox")));
    let arts = MemArtifactStore::default();
    let req = ChangeRequest::new(None, None);
    let opts = PackageOptions {
        window_tokens: 200_000,
    };

    let snap = block_on(src.snapshot(&req)).expect("foto");
    let Prepared::Ready(pkg) = build(&snap, opts) else {
        return println!("sin cambios: el bench no se armó bien");
    };
    println!(
        "diff: {} archivos, {} líneas cambiadas, {} KB",
        pkg.files.len(),
        pkg.lines_changed(),
        snap.diff.len() / 1024
    );

    let reference = time(|| {
        Command::new("git")
            .args(["diff", "main...HEAD"])
            .current_dir(p)
            .output()
            .expect("git diff");
    });
    let pure = time(|| {
        build(&snap, opts);
    });
    let full = time(|| {
        block_on(prepare(&src, &arts, &req, opts)).expect("prepare");
    });
    println!("git diff a secas (referencia):        {reference:>9.2?}");
    println!("armado puro (parseo + redactor + hash): {pure:>9.2?}");
    println!("prepare completo (git en sandbox + armado): {full:>9.2?}  (presupuesto 100 ms)");
}
