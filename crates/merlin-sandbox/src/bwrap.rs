//! Argumentos de bubblewrap (Linux).
//!
//! Raíz de solo lectura, `/tmp` privado, workspace escribible y espacios de
//! nombres propios (PID, IPC, UTS y, sin red, también NET). `--die-with-parent`
//! y el namespace de PID garantizan que matar a bwrap mata a todo lo que lanzó.

use std::path::{Path, PathBuf};

/// Qué hay en una ruta a ocultar o proteger; bwrap solo monta sobre rutas que existen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Dir,
    File,
}

/// Argumentos de `bwrap` previos al programa (terminan en `--`).
pub(crate) fn args(
    workspace: &Path,
    cwd: &Path,
    deny_read: &[(PathBuf, Kind)],
    protected: &[PathBuf],
    network: bool,
    read_only: bool,
) -> Vec<String> {
    let mut a: Vec<String> = [
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
        // /run guarda sockets de servicios (docker.sock, /run/user/<uid> con
        // gpg-agent…) que se alcanzan aunque no haya red. Solo vuelve el
        // resolver de systemd, del que depende /etc/resolv.conf en Ubuntu.
        "--tmpfs",
        "/run",
        "--ro-bind-try",
        "/run/systemd/resolve",
        "/run/systemd/resolve",
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-uts",
        "--unshare-cgroup-try",
        "--die-with-parent",
        "--new-session",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if !network {
        a.push("--unshare-net".into());
    }
    let ws = path(workspace);
    let bind = if read_only { "--ro-bind" } else { "--bind" };
    a.extend([bind.into(), ws.clone(), ws]);
    for p in protected {
        let p = path(p);
        a.extend(["--ro-bind".into(), p.clone(), p]);
    }
    // Los secretos se ocultan al final, por si alguno cae dentro de otro montaje.
    for (p, kind) in deny_read {
        let p = path(p);
        match kind {
            Kind::Dir => a.extend(["--tmpfs".into(), p]),
            Kind::File => a.extend(["--ro-bind".into(), "/dev/null".into(), p]),
        }
    }
    a.extend(["--chdir".into(), path(cwd), "--".into()]);
    a
}

fn path(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_escribible_secretos_ocultos_y_sin_red() {
        let a = args(
            Path::new("/ws"),
            Path::new("/ws/sub"),
            &[
                (PathBuf::from("/h/.ssh"), Kind::Dir),
                (PathBuf::from("/h/.netrc"), Kind::File),
            ],
            &[PathBuf::from("/ws/.git/hooks")],
            false,
            false,
        );
        let s = a.join(" ");
        assert!(s.starts_with("--ro-bind / / "));
        assert!(s.contains("--unshare-net"));
        assert!(s.contains("--tmpfs /run --ro-bind-try /run/systemd/resolve"));
        assert!(s.contains("--bind /ws /ws --ro-bind /ws/.git/hooks /ws/.git/hooks"));
        assert!(s.contains("--tmpfs /h/.ssh"));
        assert!(s.contains("--ro-bind /dev/null /h/.netrc"));
        assert!(s.ends_with("--chdir /ws/sub --"));
    }

    #[test]
    fn con_red_no_separa_el_namespace_de_red() {
        let a = args(Path::new("/ws"), Path::new("/ws"), &[], &[], true, false);
        assert!(!a.iter().any(|x| x == "--unshare-net"));
    }

    #[test]
    fn solo_lectura_monta_el_workspace_ro() {
        let a = args(Path::new("/ws"), Path::new("/ws"), &[], &[], false, true);
        assert!(a.join(" ").contains("--ro-bind /ws /ws"));
        assert!(!a.iter().any(|x| x == "--bind"));
    }
}
