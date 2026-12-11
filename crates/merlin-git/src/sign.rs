//! Firma de commits fuera del sandbox (#206).
//!
//! Con `commit.gpgsign` activo, `git commit` dentro del sandbox no puede
//! firmar: la clave (`~/.gnupg`, `~/.ssh`) está en la lista negra y abrirla
//! a ese proceso la dejaría al alcance de los hooks, que corren scripts del
//! workspace. Por eso el commit se hace en el sandbox **sin firma** (con sus
//! hooks) y el harness lo rehace firmado fuera, con `git commit-tree -S`: el
//! mismo árbol, los mismos padres, el mismo mensaje y la misma identidad y
//! fechas. `commit-tree` no corre hooks, y la configuración que usa (el
//! `gpg.program`, la clave) es la de la persona: `.git/config` está protegido
//! contra escritura en el sandbox.
//!
//! Si la firma falla, el commit sin firma se deshace (los cambios quedan
//! preparados en el índice): merlin nunca deja un commit sin firmar cuando
//! la configuración pide firma.

use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// Firmar puede esperar a que la persona escriba la frase de paso
/// (pinentry).
pub(crate) const SIGN_TIMEOUT: Duration = Duration::from_secs(120);

/// Lo que hace falta de un commit para rehacerlo idéntico.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RawCommit {
    pub tree: String,
    pub parents: Vec<String>,
    pub author: Ident,
    pub committer: Ident,
    pub message: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Ident {
    pub name: String,
    pub email: String,
    /// En el formato interno de git: `@<segundos> <zona>`.
    pub date: String,
}

/// Lee la salida de `git cat-file commit <sha>`.
pub(crate) fn parse_commit(raw: &[u8]) -> Option<RawCommit> {
    let split = raw.windows(2).position(|w| w == b"\n\n")?;
    let header = std::str::from_utf8(raw.get(..split)?).ok()?;
    let message = raw.get(split + 2..)?.to_vec();
    let (mut tree, mut parents, mut author, mut committer) = (None, Vec::new(), None, None);
    for line in header.lines() {
        if let Some(t) = line.strip_prefix("tree ") {
            tree = Some(t.to_owned());
        } else if let Some(p) = line.strip_prefix("parent ") {
            parents.push(p.to_owned());
        } else if let Some(a) = line.strip_prefix("author ") {
            author = parse_ident(a);
        } else if let Some(c) = line.strip_prefix("committer ") {
            committer = parse_ident(c);
        }
    }
    Some(RawCommit {
        tree: tree?,
        parents,
        author: author?,
        committer: committer?,
        message,
    })
}

/// `Nombre <correo> 1700000000 -0300`.
fn parse_ident(s: &str) -> Option<Ident> {
    let open = s.find('<')?;
    let close = s.rfind('>')?;
    Some(Ident {
        name: s.get(..open)?.trim().to_owned(),
        email: s.get(open + 1..close)?.to_owned(),
        date: format!("@{}", s.get(close + 1..)?.trim()),
    })
}

/// `git commit-tree -S` fuera del sandbox, en `cwd`. Devuelve el sha del
/// commit firmado o, si falla, el motivo (lo que dijo gpg).
pub(crate) async fn sign(cwd: PathBuf, c: RawCommit) -> Result<String, String> {
    let (tx, rx) = futures_channel::oneshot::channel();
    thread::Builder::new()
        .name("merlin-git-sign".into())
        .spawn(move || {
            let _ = tx.send(sign_blocking(&cwd, &c, SIGN_TIMEOUT));
        })
        .map_err(|e| format!("no se pudo lanzar el hilo de la firma: {e}"))?;
    rx.await
        .map_err(|_| "el hilo de la firma terminó sin respuesta".to_owned())?
}

fn sign_blocking(
    cwd: &std::path::Path,
    c: &RawCommit,
    timeout: Duration,
) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd)
        .args(["-c", "core.hooksPath=/dev/null", "commit-tree", "-S"])
        .arg(&c.tree);
    for p in &c.parents {
        cmd.args(["-p", p]);
    }
    // El entorno de la persona (GNUPGHOME, GPG_TTY, SSH_AUTH_SOCK) hace
    // falta para firmar; la identidad y las fechas, las del commit original.
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .env("GIT_AUTHOR_NAME", &c.author.name)
        .env("GIT_AUTHOR_EMAIL", &c.author.email)
        .env("GIT_AUTHOR_DATE", &c.author.date)
        .env("GIT_COMMITTER_NAME", &c.committer.name)
        .env("GIT_COMMITTER_EMAIL", &c.committer.email)
        .env("GIT_COMMITTER_DATE", &c.committer.date)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("no se pudo lanzar git: {e}"))?;
    let pid = child.id();
    if let Some(mut stdin) = child.stdin.take() {
        // Un error de escritura (git ya terminó) se ve en su salida.
        let _ = stdin.write_all(&c.message);
    }
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let out = match rx.recv_timeout(timeout) {
        Ok(out) => out.map_err(|e| format!("error esperando a git: {e}"))?,
        Err(_) => {
            if let Some(pid) = i32::try_from(pid)
                .ok()
                .and_then(rustix::process::Pid::from_raw)
            {
                let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
            }
            return Err(format!(
                "la firma tardó más de {} s (¿gpg espera la frase de paso?)",
                timeout.as_secs()
            ));
        }
    };
    if out.status.success() {
        let sha = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if !sha.is_empty() {
            return Ok(sha);
        }
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let lines: Vec<&str> = err.lines().filter(|l| !l.trim().is_empty()).collect();
    Err(lines[lines.len().saturating_sub(6)..].join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_el_commit_crudo() {
        let raw = b"tree abc\nparent p1\nparent p2\nauthor Ana Paz <ana@x> 1700000000 -0300\ncommitter Bo <bo@x> 1700000001 +0000\n\nfeat: x\n\nCuerpo.\n";
        let c = parse_commit(raw).expect("commit");
        assert_eq!(c.tree, "abc");
        assert_eq!(c.parents, ["p1", "p2"]);
        assert_eq!(
            c.author,
            Ident {
                name: "Ana Paz".into(),
                email: "ana@x".into(),
                date: "@1700000000 -0300".into()
            }
        );
        assert_eq!(c.committer.date, "@1700000001 +0000");
        assert_eq!(c.message, b"feat: x\n\nCuerpo.\n");
        assert!(parse_commit(b"tree abc\n").is_none());
    }
}
