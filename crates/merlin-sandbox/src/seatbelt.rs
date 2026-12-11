//! Perfil de Seatbelt para `sandbox-exec` (macOS).
//!
//! Las rutas entran como parámetros (`-D NOMBRE=valor`) y no interpoladas en el
//! perfil: una ruta con comillas o paréntesis no puede inyectar reglas.
//! En SBPL la última regla que coincide gana, por eso las negaciones van al final.

use std::path::{Path, PathBuf};

const BASE: &str = r#"(version 1)
(deny default)
(allow process-exec process-fork)
(allow signal (target same-sandbox))
(allow process-info* (target same-sandbox))
(allow sysctl-read)
(allow user-preference-read)
(allow pseudo-tty)
(allow ipc-posix-sem)
(allow file-read*)
(allow file-ioctl (literal "/dev/null") (literal "/dev/tty"))
(allow mach-lookup
  (global-name "com.apple.system.opendirectoryd.libinfo")
  (global-name "com.apple.system.logger")
  (global-name "com.apple.system.notification_center")
  ; confstr(DARWIN_USER_TEMP_DIR): sin esto el shim /usr/bin/git de Xcode
  ; relanza xcodebuild en cada llamada (~1,5 s).
  (global-name "com.apple.bsd.dirhelper")
  ; Pertenencia a grupos (solo lectura). Sin esto, clang no puede crear el
  ; temporal al preprocesar ensamblador (`.S`) y `ring` no compila (#220).
  (global-name "com.apple.system.opendirectoryd.membership"))
(allow file-write*
  (subpath (param "WORKSPACE"))
  (subpath (param "TMPDIR"))
  (literal "/dev/null")
  (literal "/dev/zero")
  (literal "/dev/tty")
  (regex #"^/dev/fd/[0-9]+$"))
; Sockets unix propios, solo en el workspace y el temporal privado: los
; tests que levantan un servidor local (#223). Los de fuera (ssh-agent,
; docker) siguen negados. Una regla por ruta: dos filtros dentro del mismo
; `unix-socket` no se suman.
(allow system-socket (socket-domain AF_UNIX))
(allow network-bind network-inbound (local unix-socket (subpath (param "WORKSPACE"))))
(allow network-bind network-inbound (local unix-socket (subpath (param "TMPDIR"))))
(allow network-outbound (remote unix-socket (subpath (param "WORKSPACE"))))
(allow network-outbound (remote unix-socket (subpath (param "TMPDIR"))))
"#;

// Solo IP: un `network-outbound` sin filtro deja conectar a sockets unix
// locales, como el de ssh-agent, y usar las claves del usuario.
const NETWORK: &str = r#"(allow network-outbound (remote ip))
(allow network-outbound (literal "/private/var/run/mDNSResponder"))
(allow network-inbound (local ip))
(allow system-socket)
(allow mach-lookup
  (global-name "com.apple.dnssd.service")
  (global-name "com.apple.trustd")
  (global-name "com.apple.trustd.agent")
  (global-name "com.apple.SecurityServer")
  (global-name "com.apple.networkd"))
"#;

/// Argumentos de `sandbox-exec` previos al programa: `-p <perfil> -D …`.
pub(crate) fn args(
    workspace: &Path,
    tmpdir: &Path,
    deny_read: &[PathBuf],
    protected: &[PathBuf],
    network: bool,
    read_only: bool,
) -> Vec<String> {
    let mut profile = String::from(BASE);
    let mut params = vec![
        ("WORKSPACE".to_owned(), workspace),
        ("TMPDIR".to_owned(), tmpdir),
    ];
    if network {
        profile.push_str(NETWORK);
    }
    deny(
        &mut profile,
        &mut params,
        "file-read*",
        "DENY_READ",
        deny_read,
    );
    deny(
        &mut profile,
        &mut params,
        "file-write*",
        "PROTECTED",
        protected,
    );
    if read_only {
        // Al final: la última regla que coincide gana.
        profile.push_str("(deny file-write* (subpath (param \"WORKSPACE\")))\n");
    }

    let mut out = vec!["-p".to_owned(), profile];
    for (name, path) in params {
        out.push("-D".to_owned());
        out.push(format!("{name}={}", path.display()));
    }
    out
}

fn deny<'a>(
    profile: &mut String,
    params: &mut Vec<(String, &'a Path)>,
    op: &str,
    prefix: &str,
    paths: &'a [PathBuf],
) {
    if paths.is_empty() {
        return;
    }
    profile.push_str(&format!("(deny {op}"));
    for (i, p) in paths.iter().enumerate() {
        let name = format!("{prefix}_{i}");
        profile.push_str(&format!(" (subpath (param \"{name}\"))"));
        params.push((name, p));
    }
    profile.push_str(")\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rutas_como_parametros_y_negaciones_al_final() {
        let a = args(
            Path::new("/ws \"raro\")"),
            Path::new("/tmp/x"),
            &[PathBuf::from("/h/.ssh")],
            &[PathBuf::from("/ws/.git/hooks")],
            false,
            false,
        );
        let profile = &a[1];
        assert!(!profile.contains("raro"), "la ruta no se interpola");
        // Sin red: solo sockets unix propios, nada de IP.
        assert!(!profile.contains("remote ip"));
        assert!(profile.contains("(remote unix-socket (subpath (param \"TMPDIR\")))"));
        assert!(profile.contains("com.apple.bsd.dirhelper"));
        let read = profile.find("(allow file-read*)").expect("lectura");
        let deny = profile
            .find("(deny file-read* (subpath (param \"DENY_READ_0\")))")
            .expect("deny");
        assert!(deny > read);
        assert!(profile.contains("(deny file-write* (subpath (param \"PROTECTED_0\")))"));
        assert!(a.contains(&"WORKSPACE=/ws \"raro\")".to_owned()));
        assert!(a.contains(&"DENY_READ_0=/h/.ssh".to_owned()));
        assert!(!profile.contains("(deny file-write* (subpath (param \"WORKSPACE\")))"));
    }

    #[test]
    fn solo_lectura_niega_escribir_el_workspace_al_final() {
        let a = args(Path::new("/ws"), Path::new("/t"), &[], &[], false, true);
        let deny = a[1]
            .find("(deny file-write* (subpath (param \"WORKSPACE\")))")
            .expect("deny");
        let allow = a[1].find("(allow file-write*").expect("allow");
        assert!(deny > allow);
    }

    #[test]
    fn red_completa_solo_si_se_pide() {
        let a = args(Path::new("/ws"), Path::new("/t"), &[], &[], true, false);
        assert!(a[1].contains("(allow network-outbound (remote ip))"));
        assert!(
            !a[1].contains("(allow network-outbound)\n"),
            "sin unix sockets"
        );
    }
}
