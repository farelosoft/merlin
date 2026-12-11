#![allow(clippy::expect_used)] // tests de integración
//! Paquete de revisión de punta a punta: git real en el sandbox de solo lectura.

use merlin_git::GitChangeSource;
use merlin_melba::{OmitReason, Omitted, PackageOptions, Prepared, ReviewPackage, prepare};
use merlin_ports::ChangeRequest;
use merlin_ports::fakes::MemArtifactStore;
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use pollster::block_on;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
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
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("git")
        .status
        .success();
    assert!(ok, "git {args:?}");
}

fn run(dir: &Path) -> Prepared {
    let mut config = SandboxConfig::new(dir, None);
    config.read_only = true;
    let src = GitChangeSource::new(Arc::new(NativeSandbox::new(config, None).expect("sandbox")));
    block_on(prepare(
        &src,
        &MemArtifactStore::default(),
        &ChangeRequest::new(None, None),
        PackageOptions {
            window_tokens: 200_000,
        },
    ))
    .expect("prepare")
}

fn ready(p: Prepared) -> ReviewPackage {
    match p {
        Prepared::Ready(r) => Some(r),
        Prepared::NoChanges { .. } => None,
    }
    .expect("había cambios")
}

fn no_changes(p: Prepared) -> Vec<Omitted> {
    match p {
        Prepared::NoChanges { omitted } => Some(omitted),
        Prepared::Ready(_) => None,
    }
    .expect("no había cambios revisables")
}

fn repo() -> tempfile::TempDir {
    let d = tempfile::tempdir().expect("tmp");
    let p = d.path();
    git(p, &["init", "-q", "-b", "main"]);
    std::fs::write(p.join("app.py"), "def f():\n    return 1\n").expect("w");
    std::fs::write(p.join("uv.lock"), "v1\n").expect("w");
    git(p, &["add", "-A"]);
    git(p, &["commit", "-q", "-m", "base"]);
    git(p, &["checkout", "-q", "-b", "feat"]);
    d
}

#[test]
fn sin_cambios_y_solo_lockfile_no_llaman_al_modelo() {
    if dentro_del_sandbox() {
        return;
    }
    let d = repo();
    assert!(no_changes(run(d.path())).is_empty());
    std::fs::write(d.path().join("uv.lock"), "v2\n").expect("w");
    let omitted = no_changes(run(d.path()));
    assert_eq!(omitted.len(), 1);
    assert_eq!(omitted[0].reason, OmitReason::Lockfile);
}

#[test]
fn cambio_con_secreto_llega_redactado_con_su_hunk() {
    if dentro_del_sandbox() {
        return;
    }
    let d = repo();
    std::fs::write(
        d.path().join("app.py"),
        "def f():\n    token = \"ghp_0123456789abcdefghijABCDEFGHIJ0123\"\n    return 1\n",
    )
    .expect("w");
    let p = ready(run(d.path()));
    assert!(!p.diff.contains("ghp_"), "{}", p.diff);
    let f = p.file("app.py").expect("app.py");
    assert_eq!(f.hunks.len(), 1);
    assert_eq!((f.added, f.removed), (1, 0));
    assert!(p.fingerprint.head.is_some());
    assert!(!p.large && p.artifact.is_none());
}

/// Dentro del sandbox de merlin (`MERLIN_SANDBOX=1`) no se puede abrir otro
/// sandbox ni hay red local: este test se salta y lo dice. En el CI y en una
/// terminal corre completo.
#[allow(clippy::print_stderr)] // avisa que el test se salta
fn dentro_del_sandbox() -> bool {
    let dentro = std::env::var_os("MERLIN_SANDBOX").is_some_and(|v| v == "1");
    if dentro {
        eprintln!("se salta: dentro del sandbox de merlin");
    }
    dentro
}
