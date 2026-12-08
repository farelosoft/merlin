#![allow(clippy::expect_used)] // tests de integración
//! `GitTree` contra repos reales, con el sandbox nativo (workspace escribible).

use merlin_git::GitTree;
use merlin_ports::{PortError, RepoRef, WorkingTree};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use pollster::block_on;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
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
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn tree(dir: &Path) -> GitTree<NativeSandbox> {
    let config = SandboxConfig::new(dir, None);
    GitTree::new(Arc::new(NativeSandbox::new(config, None).expect("sandbox")))
}

fn repo() -> tempfile::TempDir {
    let d = tempfile::tempdir().expect("tmp");
    let p = d.path();
    git(p, &["init", "-q", "-b", "main"]);
    std::fs::write(p.join("a.txt"), "uno\n").expect("write");
    git(p, &["add", "-A"]);
    git(p, &["commit", "-q", "-m", "base"]);
    d
}

#[test]
fn limpio_sucio_y_sin_rastrear() {
    let d = repo();
    let t = tree(d.path());
    assert!(block_on(t.dirty()).expect("dirty").is_empty());
    std::fs::write(d.path().join("a.txt"), "dos\n").expect("write");
    std::fs::write(d.path().join("nuevo.txt"), "x\n").expect("write");
    let mut dirty = block_on(t.dirty()).expect("dirty");
    dirty.sort();
    assert_eq!(dirty, ["a.txt", "nuevo.txt"]);
}

#[test]
fn crea_la_rama_desde_la_base_y_la_retoma() {
    let d = repo();
    let p = d.path();
    let t = tree(p);
    assert_eq!(block_on(t.default_base()).expect("base"), "main");
    // Un hook que dejaría rastro si corriera.
    std::fs::write(
        p.join(".git/hooks/post-checkout"),
        "#!/bin/sh\ntouch hook-corrio\n",
    )
    .expect("hook");
    Command::new("chmod")
        .args(["+x", ".git/hooks/post-checkout"])
        .current_dir(p)
        .status()
        .expect("chmod");
    let b = block_on(t.switch_branch("yo/feat/7-algo", "main")).expect("switch");
    assert!(!b.existed);
    assert_eq!(git(p, &["branch", "--show-current"]), "yo/feat/7-algo");
    assert!(!p.join("hook-corrio").exists(), "los hooks no corren");
    git(p, &["switch", "-q", "main"]);
    let b = block_on(t.switch_branch("yo/feat/7-algo", "main")).expect("switch");
    assert!(b.existed, "la segunda vez la retoma");
    assert_eq!(git(p, &["branch", "--show-current"]), "yo/feat/7-algo");
}

#[test]
fn base_del_remoto_y_errores() {
    let d = repo();
    let p = d.path();
    let t = tree(p);
    assert!(matches!(
        block_on(t.switch_branch("x", "no-existe")),
        Err(PortError::NotFound(_))
    ));
    assert!(matches!(
        block_on(t.switch_branch("-f", "main")),
        Err(PortError::Invalid(_))
    ));
    assert_eq!(block_on(t.origin()).expect("origin"), None);
    git(
        p,
        &[
            "remote",
            "add",
            "origin",
            "git@github.com:farelosoft/merlin.git",
        ],
    );
    assert_eq!(
        block_on(t.origin()).expect("origin"),
        Some(RepoRef {
            owner: "farelosoft".into(),
            name: "merlin".into()
        })
    );
    // origin/HEAD manda sobre main.
    git(p, &["update-ref", "refs/remotes/origin/trunk", "HEAD"]);
    git(
        p,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/trunk",
        ],
    );
    assert_eq!(block_on(t.default_base()).expect("base"), "trunk");
    // Sin rama local `trunk`, sale de la del remoto.
    let b = block_on(t.switch_branch("yo/fix/8-x", "trunk")).expect("switch");
    assert!(!b.existed);
}

fn identity(p: &Path) {
    git(p, &["config", "user.name", "t"]);
    git(p, &["config", "user.email", "t@t"]);
    git(p, &["config", "commit.gpgsign", "false"]);
}

#[test]
fn commit_agrega_cambios_y_borrados_y_corren_los_hooks() {
    let d = repo();
    let p = d.path();
    identity(p);
    let t = tree(p);
    std::fs::write(p.join("nuevo.txt"), "x\n").expect("write");
    std::fs::remove_file(p.join("a.txt")).expect("rm");
    std::fs::write(p.join("fuera.txt"), "no entra\n").expect("write");
    let c = block_on(t.commit(
        &["nuevo.txt".into(), "a.txt".into()],
        "feat: agrega nuevo (#1)",
        "Cuerpo.",
    ))
    .expect("commit");
    assert_eq!(c.files, 2);
    assert_eq!(c.sha, git(p, &["rev-parse", "HEAD"]));
    assert_eq!(
        git(p, &["log", "-1", "--format=%s%n%b"]),
        "feat: agrega nuevo (#1)\nCuerpo."
    );
    // Lo que no se pidió queda sin commit.
    assert_eq!(block_on(t.dirty()).expect("dirty"), ["fuera.txt"]);
    // Un hook commit-msg que rechaza: el motivo vuelve.
    std::fs::write(
        p.join(".git/hooks/commit-msg"),
        "#!/bin/sh\necho 'falta el issue en el título' >&2\nexit 1\n",
    )
    .expect("hook");
    Command::new("chmod")
        .args(["+x", ".git/hooks/commit-msg"])
        .current_dir(p)
        .status()
        .expect("chmod");
    let e = block_on(t.commit(&["fuera.txt".into()], "x", "")).expect_err("hook");
    assert!(
        matches!(&e, PortError::Invalid(m) if m.contains("falta el issue")),
        "{e}"
    );
    assert!(matches!(
        block_on(t.commit(&[], "x", "")),
        Err(PortError::Invalid(_))
    ));
}
