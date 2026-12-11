#![allow(clippy::expect_used)] // tests de integración
//! `GitChangeSource` contra repos reales, con el sandbox nativo en solo lectura.

use merlin_git::GitChangeSource;
use merlin_ports::{ChangeBase, ChangeRequest, ChangeSource, EmptyTreeReason, PortError, contract};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use pollster::block_on;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

fn git(dir: &Path, args: &[&str]) {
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
}

fn write(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).expect("dir");
    }
    std::fs::write(p, text).expect("write");
}

fn source(dir: &Path) -> GitChangeSource<NativeSandbox> {
    let mut config = SandboxConfig::new(dir, None);
    config.read_only = true;
    GitChangeSource::new(Arc::new(NativeSandbox::new(config, None).expect("sandbox")))
}

/// Repo con `main` (un commit) y la rama `feat` encima con un commit.
fn repo() -> tempfile::TempDir {
    let d = tempfile::tempdir().expect("tmp");
    let p = d.path();
    git(p, &["init", "-q", "-b", "main"]);
    write(p, "cambiado.txt", "uno\ndos\n");
    write(p, "quieto.txt", "igual\n");
    write(p, ".gitignore", "ignorado.txt\n");
    git(p, &["add", "-A"]);
    git(p, &["commit", "-q", "-m", "base"]);
    git(p, &["checkout", "-q", "-b", "feat"]);
    write(p, "cambiado.txt", "uno\ndos\ntres\n");
    git(p, &["commit", "-q", "-am", "feat"]);
    write(p, "nuevo.txt", "hola\n");
    write(p, "ignorado.txt", "no\n");
    d
}

#[test]
fn cumple_el_contrato() {
    if dentro_del_sandbox() {
        return;
    }
    let d = repo();
    block_on(contract::change_source(&source(d.path()))).expect("contrato de ChangeSource");
}

#[test]
fn incluye_commits_staged_unstaged_y_sin_rastrear_pero_no_ignorados() {
    if dentro_del_sandbox() {
        return;
    }
    let d = repo();
    let p = d.path();
    write(p, "quieto.txt", "igual\nstaged\n");
    git(p, &["add", "quieto.txt"]);
    write(p, "quieto.txt", "igual\nstaged\nunstaged\n");
    let snap = block_on(source(p).snapshot(&ChangeRequest::new(None, None))).expect("foto");
    assert!(snap.diff.contains("+tres"), "commit de la rama");
    assert!(snap.diff.contains("+staged") && snap.diff.contains("+unstaged"));
    let untracked: Vec<_> = snap.untracked.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(untracked, ["nuevo.txt"]);
    assert_eq!(snap.untracked[0].bytes.as_deref(), Some(&b"hola\n"[..]));
}

#[test]
fn no_toca_el_repo() {
    if dentro_del_sandbox() {
        return;
    }
    let d = repo();
    let p = d.path();
    write(p, "quieto.txt", "otro\n");
    let index = p.join(".git/index");
    let before = std::fs::read(&index).expect("index");
    block_on(source(p).snapshot(&ChangeRequest::new(None, None))).expect("foto");
    assert_eq!(
        std::fs::read(&index).expect("index"),
        before,
        "el índice no cambia"
    );
    assert!(!p.join(".git/index.lock").exists());
}

#[test]
fn base_explicita_y_generados() {
    if dentro_del_sandbox() {
        return;
    }
    let d = repo();
    let p = d.path();
    write(p, ".gitattributes", "gen/** linguist-generated\n");
    write(p, "gen/api.rs", "// generado\n");
    write(p, "src/a.rs", "fn a() {}\n");
    let snap = block_on(source(p).snapshot(&ChangeRequest::new(None, None))).expect("foto");
    assert_eq!(snap.generated, ["gen/api.rs"]);

    let tag_req = ChangeRequest::new(Some("HEAD~1".into()), None);
    let snap = block_on(source(p).snapshot(&tag_req)).expect("foto");
    assert!(matches!(snap.base, ChangeBase::MergeBase { ref with, .. } if with == "HEAD~1"));
}

#[test]
fn generados_por_info_attributes_y_sin_atributos() {
    if dentro_del_sandbox() {
        return;
    }
    let d = repo();
    let p = d.path();
    let snap = block_on(source(p).snapshot(&ChangeRequest::new(None, None))).expect("foto");
    assert!(snap.generated.is_empty());
    write(
        p,
        ".git/info/attributes",
        "nuevo.txt linguist-generated=true\n",
    );
    let snap = block_on(source(p).snapshot(&ChangeRequest::new(None, None))).expect("foto");
    assert_eq!(snap.generated, ["nuevo.txt"]);
}

#[test]
fn sin_commits_y_head_desacoplado_comparan_contra_el_arbol_vacio() {
    if dentro_del_sandbox() {
        return;
    }
    let d = tempfile::tempdir().expect("tmp");
    let p = d.path();
    git(p, &["init", "-q", "-b", "main"]);
    write(p, "a.txt", "a\n");
    let snap = block_on(source(p).snapshot(&ChangeRequest::new(None, None))).expect("foto");
    assert_eq!(snap.head, None);
    assert_eq!(
        snap.base,
        ChangeBase::EmptyTree {
            reason: EmptyTreeReason::NoCommits
        }
    );
    assert_eq!(snap.untracked.len(), 1);

    let d = repo();
    git(d.path(), &["checkout", "-q", "--detach"]);
    let snap = block_on(source(d.path()).snapshot(&ChangeRequest::new(None, None))).expect("foto");
    assert_eq!(
        snap.base,
        ChangeBase::EmptyTree {
            reason: EmptyTreeReason::DetachedHead
        }
    );
    assert!(
        snap.diff.contains("b/quieto.txt"),
        "todo el repo como nuevo"
    );
}

#[test]
fn errores_claros() {
    if dentro_del_sandbox() {
        return;
    }
    let d = tempfile::tempdir().expect("tmp");
    let err = block_on(source(d.path()).snapshot(&ChangeRequest::new(None, None)));
    assert!(matches!(err, Err(PortError::Invalid(m)) if m.contains("no es un repo git")));

    let d = repo();
    git(d.path(), &["branch", "-q", "-m", "main", "trunk"]);
    let err = block_on(source(d.path()).snapshot(&ChangeRequest::new(None, None)));
    assert!(
        matches!(&err, Err(PortError::NotFound(m)) if m.contains("--base")),
        "{err:?}"
    );

    let err =
        block_on(source(d.path()).snapshot(&ChangeRequest::new(Some("--output=x".into()), None)));
    assert!(
        matches!(err, Err(PortError::NotFound(_))),
        "una ref con guion no es opción"
    );
}

#[test]
fn archivo_sin_rastrear_grande_va_sin_contenido() {
    if dentro_del_sandbox() {
        return;
    }
    let d = repo();
    write(d.path(), "grande.txt", &"x".repeat(2000));
    let src = source(d.path()).with_max_untracked_bytes(1000);
    let snap = block_on(src.snapshot(&ChangeRequest::new(None, None))).expect("foto");
    let big = snap
        .untracked
        .iter()
        .find(|f| f.path == "grande.txt")
        .expect("grande");
    assert_eq!((big.size, big.bytes.is_none()), (2000, true));
}

#[test]
fn remoto_de_github_desde_origin() {
    if dentro_del_sandbox() {
        return;
    }
    let d = repo();
    let src = source(d.path());
    assert_eq!(block_on(src.github_repo()).expect("sin origin"), None);
    git(
        d.path(),
        &[
            "remote",
            "add",
            "origin",
            "git@github.com:farelosoft/merlin.git",
        ],
    );
    let r = block_on(src.github_repo())
        .expect("origin")
        .expect("es de GitHub");
    assert_eq!(
        (r.owner.as_str(), r.name.as_str()),
        ("farelosoft", "merlin")
    );
    git(
        d.path(),
        &["remote", "add", "otro", "https://gitlab.com/o/r.git"],
    );
    assert_eq!(
        block_on(src.remote_url("otro")).expect("otro").as_deref(),
        Some("https://gitlab.com/o/r.git")
    );
    assert!(matches!(
        block_on(src.remote_url("--upload-pack=x")),
        Err(PortError::Invalid(_))
    ));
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
