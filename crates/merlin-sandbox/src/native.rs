use crate::config::SandboxConfig;
use crate::exec;
use crate::paths;
use merlin_ports::{Access, Command, ExecOutput, NetworkAccess, PortError, Sandbox};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(target_os = "macos")]
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";
const DEFAULT_PATH: &str = "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";

#[derive(Debug)]
enum Backend {
    /// macOS. Con un temporal privado escribible (el `/tmp` del sistema no lo es).
    #[cfg(target_os = "macos")]
    /// `_tmp` mantiene vivo el directorio; `tmp_real` es la ruta canónica: Seatbelt compara rutas reales y el
    /// temporal de macOS vive bajo `/var`, que es un symlink a `/private/var`.
    Seatbelt {
        _tmp: tempfile::TempDir,
        tmp_real: PathBuf,
    },
    /// Linux. `/tmp` es un tmpfs privado.
    #[cfg(target_os = "linux")]
    Bubblewrap { exe: PathBuf },
}

/// Sandbox del sistema operativo. Ver la documentación del crate.
#[derive(Debug)]
pub struct NativeSandbox {
    workspace: PathBuf,
    home: Option<PathBuf>,
    deny_read: Vec<PathBuf>,
    protected: Vec<String>,
    read_only: bool,
    env: Vec<(String, String)>,
    backend: Backend,
}

impl NativeSandbox {
    /// Valida el workspace y detecta el backend de la plataforma.
    /// Falla con `Invalid` si el workspace no es un directorio o si falta el
    /// backend (`sandbox-exec` o `bwrap`).
    pub fn new(config: SandboxConfig, home: Option<PathBuf>) -> Result<Self, PortError> {
        let workspace = config.workspace.canonicalize().map_err(|e| {
            PortError::Invalid(format!(
                "workspace inválido {}: {e}",
                config.workspace.display()
            ))
        })?;
        if !workspace.is_dir() {
            return Err(PortError::Invalid(format!(
                "el workspace no es un directorio: {}",
                workspace.display()
            )));
        }
        // Seatbelt compara rutas reales (/private/tmp, no /tmp).
        let deny_read = config
            .deny_read
            .into_iter()
            .map(|p| p.canonicalize().unwrap_or(p))
            .collect();
        Ok(Self {
            workspace,
            home,
            deny_read,
            protected: config.protected,
            read_only: config.read_only,
            env: config.env,
            backend: detect()?,
        })
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    fn wrap(&self, cmd: &Command, cwd: &Path) -> Result<std::process::Command, PortError> {
        let network = match &cmd.network {
            NetworkAccess::None => false,
            NetworkAccess::Full => true,
            NetworkAccess::Hosts(_) => {
                return Err(PortError::Invalid(
                    "red por lista de hosts aún no soportada: usa None o Full".into(),
                ));
            }
        };
        let protected: Vec<PathBuf> = self
            .protected
            .iter()
            .map(|p| self.workspace.join(p))
            .collect();
        let (mut out, tmpdir) = match &self.backend {
            #[cfg(target_os = "macos")]
            Backend::Seatbelt { tmp_real, .. } => {
                let mut c = std::process::Command::new(SANDBOX_EXEC);
                c.args(crate::seatbelt::args(
                    &self.workspace,
                    tmp_real,
                    &self.deny_read,
                    &protected,
                    network,
                    self.read_only,
                ));
                c.arg(&cmd.program);
                (c, tmp_real.clone())
            }
            #[cfg(target_os = "linux")]
            Backend::Bubblewrap { exe } => {
                let deny: Vec<_> = self
                    .deny_read
                    .iter()
                    .filter_map(|p| existing(p).map(|k| (p.clone(), k)))
                    .collect();
                let protected: Vec<_> = protected.into_iter().filter(|p| p.exists()).collect();
                let mut c = std::process::Command::new(exe);
                c.args(crate::bwrap::args(
                    &self.workspace,
                    cwd,
                    &deny,
                    &protected,
                    network,
                    self.read_only,
                ));
                c.arg(&cmd.program);
                (c, PathBuf::from("/tmp"))
            }
        };
        out.args(&cmd.args).current_dir(cwd).env_clear();
        out.env(
            "PATH",
            std::env::var_os("PATH").unwrap_or_else(|| OsString::from(DEFAULT_PATH)),
        );
        for var in ["LANG", "LC_ALL", "LC_CTYPE", "USER", "LOGNAME", "SHELL"] {
            if let Some(v) = std::env::var_os(var) {
                out.env(var, v);
            }
        }
        if let Some(home) = &self.home {
            out.env("HOME", home);
        }
        out.env("TERM", "dumb").env("TMPDIR", tmpdir);
        out.envs(self.env.iter().map(|(k, v)| (k, v)));
        out.envs(cmd.env.iter().map(|(k, v)| (k, v)));
        Ok(out)
    }
}

impl Sandbox for NativeSandbox {
    fn resolve(&self, rel: &str, access: Access) -> Result<PathBuf, PortError> {
        let path = paths::resolve(&self.workspace, rel, access, &self.protected)?;
        if self.read_only && access == Access::Write {
            return Err(PortError::Denied(format!(
                "`{rel}`: el workspace es de solo lectura"
            )));
        }
        Ok(path)
    }

    async fn exec(&self, cmd: &Command) -> Result<ExecOutput, PortError> {
        if cmd.timeout_ms == 0 {
            return Err(PortError::Invalid("timeout_ms debe ser mayor que 0".into()));
        }
        let cwd = self.resolve(&cmd.cwd, Access::Read)?;
        if !cwd.is_dir() {
            return Err(PortError::Invalid(format!(
                "`{}` no es un directorio",
                cmd.cwd
            )));
        }
        let process = self.wrap(cmd, &cwd)?;
        exec::run(
            process,
            Duration::from_millis(cmd.timeout_ms),
            cmd.max_output_bytes,
        )
        .await
    }
}

#[cfg(target_os = "linux")]
fn existing(p: &Path) -> Option<crate::bwrap::Kind> {
    let meta = p.metadata().ok()?;
    Some(if meta.is_dir() {
        crate::bwrap::Kind::Dir
    } else {
        crate::bwrap::Kind::File
    })
}

#[cfg(target_os = "macos")]
fn detect() -> Result<Backend, PortError> {
    if !Path::new(SANDBOX_EXEC).exists() {
        return Err(PortError::Invalid(format!("no se encontró {SANDBOX_EXEC}")));
    }
    let tmp = tempfile::Builder::new()
        .prefix("merlin-sandbox-")
        .tempdir()
        .map_err(|e| PortError::Other(format!("no se pudo crear el temporal: {e}")))?;
    let tmp_real = tmp
        .path()
        .canonicalize()
        .map_err(|e| PortError::Other(format!("temporal inválido: {e}")))?;
    Ok(Backend::Seatbelt {
        _tmp: tmp,
        tmp_real,
    })
}

#[cfg(target_os = "linux")]
fn detect() -> Result<Backend, PortError> {
    let path = std::env::var_os("PATH").unwrap_or_else(|| OsString::from(DEFAULT_PATH));
    std::env::split_paths(&path)
        .map(|d| d.join("bwrap"))
        .find(|p| p.is_file())
        .map(|exe| Backend::Bubblewrap { exe })
        .ok_or_else(|| {
            PortError::Invalid(
                "bubblewrap (bwrap) no está instalado; es obligatorio en Linux".into(),
            )
        })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn detect() -> Result<Backend, PortError> {
    Err(PortError::Invalid(
        "no hay sandbox nativo para esta plataforma".into(),
    ))
}
