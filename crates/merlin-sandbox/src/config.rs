use std::path::{Path, PathBuf};

/// Secretos habituales bajo `$HOME` que ningún comando del agente puede leer.
const SECRETS_IN_HOME: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    ".password-store",
    ".config/gh",
    ".config/gcloud",
    ".config/op",
    ".azure",
    ".kube",
    ".docker",
    ".netrc",
    ".git-credentials",
    ".npmrc",
    ".pypirc",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".merlin",
    "Library/Keychains",
];

/// Rutas del workspace que `exec` monta como solo lectura y que
/// `resolve(…, Write)` rechaza.
const PROTECTED: &[&str] = &[".git/hooks", ".git/config", "merlin.toml"];

/// Variables que `exec` fija para que las herramientas no dependan de un
/// servidor de fuera del sandbox (#221): sccache como `rustc-wrapper` habla
/// por TCP local con su servidor, y sin red falla. Vacías apagan el wrapper
/// (también el de `~/.cargo/config.toml`); el comando las puede pisar.
///
/// `MERLIN_SANDBOX=1` avisa que ya se está dentro: macOS no deja abrir un
/// sandbox dentro de otro y no hay red local, así que los tests que
/// necesitan una de las dos se saltan (`dentro_del_sandbox` en cada uno).
const ENV: &[(&str, &str)] = &[
    ("RUSTC_WRAPPER", ""),
    ("CARGO_BUILD_RUSTC_WRAPPER", ""),
    ("MERLIN_SANDBOX", "1"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxConfig {
    /// Raíz escribible. Debe existir.
    pub workspace: PathBuf,
    /// Rutas absolutas que no se pueden leer desde `exec`.
    pub deny_read: Vec<PathBuf>,
    /// Rutas relativas al workspace de solo lectura.
    pub protected: Vec<String>,
    /// Workspace entero de solo lectura (revisiones de Melba, ADR-0018):
    /// `exec` no puede escribir en él y `resolve(…, Write)` lo rechaza.
    /// Solo el temporal privado sigue escribible.
    pub read_only: bool,
    /// Variables fijas de cada `exec`, antes de las del comando.
    pub env: Vec<(String, String)>,
}

impl SandboxConfig {
    /// Configuración por defecto: lista negra de secretos bajo `home` (si se
    /// conoce) y rutas protegidas estándar.
    pub fn new(workspace: impl Into<PathBuf>, home: Option<&Path>) -> Self {
        let deny_read = home
            .map(|h| SECRETS_IN_HOME.iter().map(|s| h.join(s)).collect())
            .unwrap_or_default();
        Self {
            workspace: workspace.into(),
            deny_read,
            protected: PROTECTED.iter().map(|s| (*s).to_owned()).collect(),
            read_only: false,
            env: ENV
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn por_defecto_niega_ssh_y_protege_hooks() {
        let c = SandboxConfig::new("/ws", Some(Path::new("/home/u")));
        assert!(c.deny_read.contains(&PathBuf::from("/home/u/.ssh")));
        assert!(c.deny_read.contains(&PathBuf::from("/home/u/.merlin")));
        assert!(c.protected.iter().any(|p| p == ".git/hooks"));
        assert!(SandboxConfig::new("/ws", None).deny_read.is_empty());
        assert!(!c.read_only, "por defecto el workspace es escribible");
        assert!(c.env.contains(&("RUSTC_WRAPPER".into(), String::new())));
    }
}
