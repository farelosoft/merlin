//! El token de GitHub: vive en el llavero del sistema (servicio
//! [`KEYCHAIN_SERVICE`]) y solo lo lee el harness (ADR-0021). Nunca se
//! imprime, nunca va a la DB y el redactor de `merlin-domain` lo reconoce.
//!
//! - macOS: `security` (llavero de inicio de sesión). Al guardarlo, el token
//!   viaja por la entrada estándar de `security -i`, no por argumentos, que
//!   se verían en `ps`.
//! - Linux: `secret-tool` (libsecret), que también lo lee de la entrada.
//! - `GITHUB_TOKEN` manda sobre el llavero (CI y pruebas).

use merlin_ports::PortError;
use std::fmt;
use std::io::Write;
use std::process::{Command, Stdio};

/// Servicio del llavero.
pub const KEYCHAIN_SERVICE: &str = "merlin-github";
/// Variable de entorno que manda sobre el llavero.
pub const ENV: &str = "GITHUB_TOKEN";

/// Cómo conectar GitHub, para los mensajes de error.
pub const HOW_TO_CONNECT: &str =
    "conecta GitHub con `merlin github connect` o en la TUI con ⌃O y g (o define GITHUB_TOKEN)";

#[derive(Clone)]
pub struct Token(String);

/// De dónde salió el token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Env,
    Keychain,
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(***)")
    }
}

impl Token {
    /// Valida la forma: sin espacios ni caracteres de control, y con un
    /// prefijo conocido de GitHub o al menos 20 caracteres.
    pub fn new(raw: impl Into<String>) -> Result<Self, PortError> {
        let t = raw.into().trim().to_owned();
        let charset = t
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if t.len() < 20 || !charset {
            return Err(PortError::Invalid(
                "eso no parece un token de GitHub (ghp_…, github_pat_…, gho_…)".into(),
            ));
        }
        Ok(Self(t))
    }

    pub(crate) fn secret(&self) -> &str {
        &self.0
    }

    /// La cabecera para `git push` por HTTPS (la que usa GitHub Actions):
    /// `basic` con `x-access-token:<token>` en base64.
    pub fn git_auth(&self) -> merlin_ports::GitAuth {
        let pair = format!("x-access-token:{}", self.0);
        merlin_ports::GitAuth::new(format!("AUTHORIZATION: basic {}", base64(pair.as_bytes())))
    }

    /// `GITHUB_TOKEN` o el llavero. `Unauthorized` con la forma de
    /// conectarlo si no hay ninguno.
    pub fn load() -> Result<(Self, Source), PortError> {
        if let Some(t) = std::env::var_os(ENV).and_then(|v| v.into_string().ok())
            && !t.trim().is_empty()
        {
            return Ok((Self::new(t)?, Source::Env));
        }
        match keychain_read()? {
            Some(t) => Ok((Self::new(t)?, Source::Keychain)),
            None => Err(PortError::Unauthorized(format!(
                "no hay token de GitHub: {HOW_TO_CONNECT}"
            ))),
        }
    }

    /// Guarda el token en el llavero (reemplaza el anterior).
    pub fn store(&self) -> Result<(), PortError> {
        keychain_write(&self.0)
    }

    /// Lo que imprime `gh auth token`, si `gh` está instalado y con sesión.
    pub fn from_gh() -> Result<Self, PortError> {
        let out = Command::new("gh")
            .args(["auth", "token", "--hostname", "github.com"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|_| PortError::NotFound("no se encontró `gh` en el PATH".into()))?;
        if !out.status.success() {
            return Err(PortError::Unauthorized(
                "`gh` no tiene sesión en github.com (gh auth login)".into(),
            ));
        }
        let raw = String::from_utf8(out.stdout)
            .map_err(|_| PortError::Invalid("`gh auth token` no devolvió texto".into()))?;
        Self::new(raw)
    }
}

/// Borra el token del llavero. `Ok(false)` si no había.
pub fn forget() -> Result<bool, PortError> {
    if cfg!(target_os = "macos") {
        let st = Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", KEYCHAIN_SERVICE])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| PortError::Unavailable(format!("llavero: {e}")))?;
        Ok(st.success())
    } else {
        let st = Command::new("secret-tool")
            .args(["clear", "service", KEYCHAIN_SERVICE])
            .stderr(Stdio::null())
            .status()
            .map_err(|_| PortError::Unavailable(no_secret_tool()))?;
        Ok(st.success())
    }
}

fn no_secret_tool() -> String {
    "no se encontró `secret-tool` (paquete libsecret-tools); usa GITHUB_TOKEN".into()
}

fn keychain_read() -> Result<Option<String>, PortError> {
    let out = if cfg!(target_os = "macos") {
        Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", KEYCHAIN_SERVICE, "-w"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
    } else {
        Command::new("secret-tool")
            .args(["lookup", "service", KEYCHAIN_SERVICE])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
    };
    match out {
        Ok(o) if o.status.success() => Ok(String::from_utf8(o.stdout)
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())),
        Ok(_) => Ok(None),
        // Sin `secret-tool` no hay llavero: es lo mismo que no tener token.
        Err(_) => Ok(None),
    }
}

fn keychain_write(token: &str) -> Result<(), PortError> {
    let user = std::env::var("USER").unwrap_or_else(|_| "merlin".into());
    let (mut child, input) = if cfg!(target_os = "macos") {
        // `security -i` lee comandos de la entrada: el token no aparece en
        // la lista de procesos. `Token::new` ya garantizó que no lleva
        // espacios ni comillas.
        let user: String = user
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .collect();
        let child = Command::new("/usr/bin/security")
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| PortError::Unavailable(format!("llavero: {e}")))?;
        let cmd = format!(
            "add-generic-password -U -s {KEYCHAIN_SERVICE} -a {user} -l merlin-github -w {token}\n"
        );
        (child, cmd)
    } else {
        let child = Command::new("secret-tool")
            .args([
                "store",
                "--label=merlin: token de GitHub",
                "service",
                KEYCHAIN_SERVICE,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| PortError::Unavailable(no_secret_tool()))?;
        (child, token.to_owned())
    };
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.as_bytes())
            .map_err(|e| PortError::Unavailable(format!("llavero: {e}")))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| PortError::Unavailable(format!("llavero: {e}")))?;
    // `security -i` sale con 0 aunque falle un comando: se confirma leyendo.
    let stored = keychain_read()?.is_some_and(|t| t == token);
    if out.status.success() && stored {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(PortError::Unavailable(format!(
            "no se pudo guardar el token en el llavero: {}",
            merlin_domain::redact(err.trim())
        )))
    }
}

/// Base64 estándar con relleno (RFC 4648), sin dependencias.
fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18u32, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(A[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_token_no_se_imprime() {
        let t = Token::new("ghp_0123456789abcdefghijABCDEFGHIJ0123").ok();
        assert_eq!(format!("{t:?}"), "Some(Token(***))");
    }

    #[test]
    fn forma_del_token() {
        assert!(Token::new("  github_pat_11ABCDEFG0123456789_abcdefghijk\n").is_ok());
        assert!(Token::new("corto").is_err());
        assert!(Token::new("ghp_0123456789abcdefghij ABCDEFGHIJ").is_err());
        assert!(Token::new("ghp_0123456789abcdefghij\"; rm -rf /").is_err());
    }

    #[test]
    fn el_redactor_reconoce_los_tokens_de_github() {
        for t in [
            "ghp_0123456789abcdefghijABCDEFGHIJ0123",
            "gho_0123456789abcdefghijABCDEFGHIJ0123",
            "github_pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuvwxyz",
        ] {
            let line = format!("Authorization: Bearer {t}");
            assert!(!merlin_domain::redact(&line).contains(t), "{t}");
        }
    }

    #[test]
    fn base64_y_cabecera_de_git() {
        for (raw, enc) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("x-access-token:abc", "eC1hY2Nlc3MtdG9rZW46YWJj"),
        ] {
            assert_eq!(base64(raw.as_bytes()), enc, "{raw}");
        }
        let t = Token::new("ghp_aaaaaaaaaaaaaaaaaaaaaaaa").expect("token");
        let a = t.git_auth();
        assert!(a.header().starts_with("AUTHORIZATION: basic "));
        assert!(!format!("{a:?}").contains("ghp_"));
    }
}
