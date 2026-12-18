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
    if dentro_del_sandbox() {
        return;
    }
    let d = repo();
    let t = tree(d.path());
    assert!(block_on(t.dirty()).expect("dirty").is_empty());
    std::fs::write(d.path().join("a.txt"), "dos\n").expect("write");
    std::fs::write(d.path().join("nuevo.txt"), "x\n").expect("write");
    let mut dirty = block_on(t.dirty()).expect("dirty");
    dirty.sort();
    assert_eq!(dirty, ["a.txt", "nuevo.txt"]);
    assert_eq!(block_on(t.untracked()).expect("untracked"), ["nuevo.txt"]);
}

#[test]
fn crea_la_rama_desde_la_base_y_la_retoma() {
    if dentro_del_sandbox() {
        return;
    }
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
    if dentro_del_sandbox() {
        return;
    }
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
    if dentro_del_sandbox() {
        return;
    }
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

#[test]
fn rama_titulos_y_pre_push_sin_token() {
    if dentro_del_sandbox() {
        return;
    }
    let d = repo();
    let p = d.path();
    identity(p);
    let t = tree(p);
    let repo_ref = RepoRef {
        owner: "farelosoft".into(),
        name: "merlin".into(),
    };
    assert_eq!(
        block_on(t.current_branch()).expect("rama").as_deref(),
        Some("main")
    );
    block_on(t.switch_branch("yo/feat/1-x", "main")).expect("switch");
    for (f, title) in [("b.txt", "feat: uno (#1)"), ("c.txt", "fix: dos (#1)")] {
        std::fs::write(p.join(f), "x\n").expect("write");
        block_on(t.commit(&[f.into()], title, "")).expect("commit");
    }
    assert_eq!(
        block_on(t.commit_titles("main")).expect("titulos"),
        ["feat: uno (#1)", "fix: dos (#1)"]
    );
    // Sin hook, pasa.
    block_on(t.pre_push(&repo_ref)).expect("sin hook");
    // El hook ve su entorno: ni token ni configuración de git extra.
    std::fs::write(
        p.join(".git/hooks/pre-push"),
        "#!/bin/sh\nenv > hook-env.txt\ngit config -l >> hook-env.txt\necho 'tests rojos' >&2\nexit 1\n",
    )
    .expect("hook");
    Command::new("chmod")
        .args(["+x", ".git/hooks/pre-push"])
        .current_dir(p)
        .status()
        .expect("chmod");
    let e = block_on(t.pre_push(&repo_ref)).expect_err("rechaza");
    assert!(
        matches!(&e, PortError::Invalid(m) if m.contains("tests rojos")),
        "{e}"
    );
    let env = std::fs::read_to_string(p.join("hook-env.txt")).expect("env");
    assert!(
        !env.contains("GIT_CONFIG_VALUE") && !env.to_lowercase().contains("extraheader"),
        "{env}"
    );
}

/// Un `gpg.program` falso, fuera del workspace: firma con un texto fijo o
/// falla como gpg sin clave.
fn fake_gpg(dir: &Path, works: bool) -> String {
    let script = dir.join(if works { "gpg-ok" } else { "gpg-mal" });
    let body = if works {
        "#!/bin/sh\ncat >/dev/null\nprintf '\\n[GNUPG:] SIG_CREATED D 1 8 00 0 FALSA\\n' >&2\nprintf -- '-----BEGIN PGP SIGNATURE-----\\n\\nZmFsc2E=\\n-----END PGP SIGNATURE-----\\n'\n"
    } else {
        "#!/bin/sh\ncat >/dev/null\necho 'gpg: signing failed: No secret key' >&2\nexit 2\n"
    };
    std::fs::write(&script, body).expect("gpg");
    Command::new("chmod")
        .arg("+x")
        .arg(&script)
        .status()
        .expect("chmod");
    script.to_string_lossy().into_owned()
}

#[test]
fn con_gpgsign_el_commit_sale_firmado_y_si_no_puede_lo_deshace() {
    if dentro_del_sandbox() {
        return;
    }
    let d = repo();
    let p = d.path();
    identity(p);
    git(p, &["config", "commit.gpgsign", "true"]);
    let bin = tempfile::tempdir().expect("tmp");
    let t = tree(p);
    let base = git(p, &["rev-parse", "HEAD"]);

    // gpg sin clave: el error lo dice y no queda commit sin firmar.
    git(p, &["config", "gpg.program", &fake_gpg(bin.path(), false)]);
    std::fs::write(p.join("b.txt"), "x\n").expect("write");
    let e = block_on(t.commit(&["b.txt".into()], "feat: b (#2)", "")).expect_err("sin firma");
    assert!(
        matches!(&e, PortError::Invalid(m) if m.contains("No secret key") && m.contains("No desactives la firma")),
        "{e}"
    );
    assert_eq!(git(p, &["rev-parse", "HEAD"]), base);
    assert_eq!(git(p, &["diff", "--cached", "--name-only"]), "b.txt");
    assert_eq!(git(p, &["config", "--local", "commit.gpgsign"]), "true");

    // Con la firma andando: mismo árbol, mismo mensaje, firmado.
    git(p, &["config", "gpg.program", &fake_gpg(bin.path(), true)]);
    let c = block_on(t.commit(&["b.txt".into()], "feat: b (#2)", "Cuerpo.")).expect("commit");
    assert_eq!(c.sha, git(p, &["rev-parse", "HEAD"]));
    assert_eq!(c.files, 1);
    assert_eq!(git(p, &["rev-parse", "HEAD~1"]), base);
    let raw = git(p, &["cat-file", "commit", "HEAD"]);
    assert!(
        raw.contains("\ngpgsig -----BEGIN PGP SIGNATURE-----"),
        "{raw}"
    );
    assert!(raw.ends_with("feat: b (#2)\n\nCuerpo."), "{raw}");
    assert!(block_on(t.dirty()).expect("dirty").is_empty());

    // Primer commit de un repo, sin padre: también se deshace bien.
    let v = tempfile::tempdir().expect("tmp");
    let q = v.path();
    git(q, &["init", "-q", "-b", "main"]);
    identity(q);
    git(q, &["config", "commit.gpgsign", "true"]);
    git(q, &["config", "gpg.program", &fake_gpg(bin.path(), false)]);
    std::fs::write(q.join("a.txt"), "x\n").expect("write");
    let e = block_on(tree(q).commit(&["a.txt".into()], "feat: a", "")).expect_err("sin firma");
    assert!(matches!(e, PortError::Invalid(_)), "{e}");
    let out = Command::new("git")
        .args(["rev-parse", "--verify", "-q", "HEAD"])
        .current_dir(q)
        .output()
        .expect("git");
    assert!(!out.status.success(), "quedó un commit sin firmar");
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

#[test]
fn titulos_con_la_base_local_atrasada() {
    if dentro_del_sandbox() {
        return;
    }
    // #226: `main` local quedó atrás de `origin/main`; el rango del PR no
    // debe incluir los commits ajenos que ya están en el remoto.
    let d = repo();
    let p = d.path();
    identity(p);
    std::fs::write(p.join("z.txt"), "z\n").expect("write");
    git(p, &["add", "-A"]);
    git(p, &["commit", "-q", "-m", "fix: ajeno (#224)"]);
    git(p, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(p, &["reset", "-q", "--hard", "HEAD~1"]);
    git(p, &["switch", "-q", "-c", "yo/feat/204-x", "origin/main"]);
    let t = tree(p);
    std::fs::write(p.join("b.txt"), "x\n").expect("write");
    block_on(t.commit(&["b.txt".into()], "feat: propio (#204)", "")).expect("commit");
    assert_eq!(
        block_on(t.commit_titles("main")).expect("titulos"),
        ["feat: propio (#204)"]
    );
    // Y al revés: `origin/main` sin traer y la local al día.
    git(
        p,
        &["update-ref", "refs/heads/main", "refs/remotes/origin/main"],
    );
    git(p, &["update-ref", "refs/remotes/origin/main", "HEAD~2"]);
    assert_eq!(
        block_on(t.commit_titles("main")).expect("titulos"),
        ["feat: propio (#204)"]
    );
}

#[test]
fn la_huella_es_del_contenido_y_un_commit_no_la_cambia() {
    if dentro_del_sandbox() {
        return;
    }
    // #247: la revisión de Melba de antes del commit vale para `pr.open`
    // si el contenido es el mismo.
    let d = repo();
    let p = d.path();
    identity(p);
    let t = tree(p);
    git(p, &["checkout", "-q", "-b", "feat"]);
    std::fs::write(p.join("a.txt"), "dos\n").expect("write");
    std::fs::write(p.join("nuevo.txt"), "x\n").expect("write");
    let before = block_on(t.change_hash()).expect("huella");
    // La misma que mide Melba con `GitChangeSource`.
    let snap = block_on(merlin_ports::ChangeSource::snapshot(
        &merlin_git::GitChangeSource::new(Arc::new(
            NativeSandbox::new(SandboxConfig::new(p, None), None).expect("sandbox"),
        )),
        &merlin_ports::ChangeRequest::new(None, None),
    ))
    .expect("snapshot");
    assert_eq!(before, snap.diff_hash());
    block_on(t.commit(&["a.txt".into(), "nuevo.txt".into()], "feat: dos (#1)", ""))
        .expect("commit");
    assert_eq!(block_on(t.change_hash()).expect("huella"), before);
    std::fs::write(p.join("a.txt"), "tres\n").expect("write");
    assert_ne!(block_on(t.change_hash()).expect("huella"), before);
}
