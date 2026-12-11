//! Adaptador de git de merlin: [`ChangeSource`] ejecutando `git` dentro del
//! sandbox (ADR-0018).
//!
//! Para que leer el estado no cambie nada ni ejecute código del repo:
//! - el sandbox debería tener el workspace en **solo lectura**
//!   (`SandboxConfig::read_only`); el adaptador no escribe de todos modos;
//! - `GIT_OPTIONAL_LOCKS=0`: `git diff` no refresca el índice;
//! - `core.fsmonitor=false`, `--no-ext-diff` y `--no-textconv`: ni el
//!   monitor ni los drivers de diff configurados en el repo se ejecutan;
//! - prefijos `a/`/`b/` y `core.quotePath=false` fijos, mande lo que mande la
//!   configuración del usuario.
//!
//! Los pasos independientes corren a la vez: cada proceso en el sandbox
//! cuesta ~15 ms en macOS, y en serie no entraban en el presupuesto.

use futures_util::future::{join3, try_join4};
use merlin_ports::{
    Access, ChangeBase, ChangeRequest, ChangeSnapshot, ChangeSource, Command, EmptyTreeReason,
    ExecOutput, NetworkAccess, PortError, RepoRef, Sandbox, UntrackedFile,
};
use std::sync::Arc;

mod sign;
mod tree;
pub use tree::GitTree;

/// Tope del diff completo. Más grande, se pide otra base.
const MAX_DIFF_BYTES: usize = 64 * 1024 * 1024;
/// Tope de lectura de cada archivo sin rastrear.
const MAX_UNTRACKED_BYTES: u64 = 1024 * 1024;
const TIMEOUT_MS: u64 = 30_000;
/// Rutas por llamada a `git check-attr`.
const ATTR_CHUNK: usize = 500;

/// `ChangeSource` sobre el CLI de git, confinado por el sandbox.
#[derive(Debug)]
pub struct GitChangeSource<S> {
    sandbox: Arc<S>,
    max_untracked_bytes: u64,
}

impl<S> GitChangeSource<S> {
    pub fn new(sandbox: Arc<S>) -> Self {
        Self {
            sandbox,
            max_untracked_bytes: MAX_UNTRACKED_BYTES,
        }
    }

    /// Cambia el tope de lectura de los archivos sin rastrear.
    pub fn with_max_untracked_bytes(mut self, bytes: u64) -> Self {
        self.max_untracked_bytes = bytes;
        self
    }
}

/// `git` en el sandbox, sin red, con la configuración que no se deja al repo.
pub(crate) async fn run_git<S: Sandbox>(
    sandbox: &S,
    args: &[&str],
    max_output: usize,
) -> Result<ExecOutput, PortError> {
    exec_git(sandbox, args, max_output, GitOpts::default()).await
}

/// Lo que cambia entre llamadas a git del harness.
#[derive(Debug, Default)]
pub(crate) struct GitOpts {
    /// Corren los hooks del repo (el commit, el `pre-push`).
    pub hooks: bool,
    /// Red completa (solo el push; ver ADR-0021 §3).
    pub network: bool,
    /// Variables extra (el token del push, por `GIT_CONFIG_*`).
    pub env: Vec<(String, String)>,
    pub timeout_ms: Option<u64>,
}

/// Como [`run_git`], pero `hooks` deja correr los del repo (el commit:
/// ADR-0021 §3). Igual sin red y con el entorno limpio: sin token.
pub(crate) async fn exec_git<S: Sandbox>(
    sandbox: &S,
    args: &[&str],
    max_output: usize,
    opts: GitOpts,
) -> Result<ExecOutput, PortError> {
    let mut all = vec![
        "-c",
        "core.quotePath=false",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.untrackedCache=false",
    ];
    if !opts.hooks {
        // Ningún hook del repo corre por el harness (ADR-0021 §3).
        all.extend_from_slice(&["-c", "core.hooksPath=/dev/null"]);
    }
    all.extend_from_slice(args);
    sandbox
        .exec(&Command {
            program: "git".into(),
            args: all.into_iter().map(str::to_owned).collect(),
            cwd: ".".into(),
            env: [
                ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
                ("GIT_TERMINAL_PROMPT".into(), "0".into()),
                ("LC_ALL".into(), "C".into()),
            ]
            .into_iter()
            .chain(opts.env)
            .collect(),
            network: if opts.network {
                NetworkAccess::Full
            } else {
                NetworkAccess::None
            },
            timeout_ms: opts.timeout_ms.unwrap_or(TIMEOUT_MS),
            max_output_bytes: max_output,
        })
        .await
}

impl<S: Sandbox> GitChangeSource<S> {
    async fn git(&self, args: &[&str], max_output: usize) -> Result<ExecOutput, PortError> {
        run_git(&*self.sandbox, args, max_output).await
    }

    /// URL del remoto `name` (`origin` normalmente). `None` si no existe.
    pub async fn remote_url(&self, name: &str) -> Result<Option<String>, PortError> {
        let valid = !name.is_empty()
            && !name.starts_with('-')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if !valid {
            return Err(PortError::Invalid(format!("remoto inválido: {name:?}")));
        }
        let out = self.git(&["remote", "get-url", name], 4096).await?;
        match out.exit_code {
            Some(0) => Ok(Some(first_line(&out.stdout)).filter(|u| !u.is_empty())),
            // 2: no existe el remoto.
            Some(2) => Ok(None),
            _ => Err(failure(&["remote"], &out)),
        }
    }

    /// El repo de GitHub de `origin`, si lo es (ADR-0021).
    pub async fn github_repo(&self) -> Result<Option<RepoRef>, PortError> {
        Ok(self
            .remote_url("origin")
            .await?
            .and_then(|u| RepoRef::from_remote_url(&u)))
    }

    /// Como [`Self::git`], pero exige salir con 0.
    async fn git_ok(&self, args: &[&str], max_output: usize) -> Result<ExecOutput, PortError> {
        let out = self.git(args, max_output).await?;
        if out.exit_code != Some(0) {
            return Err(failure(args, &out));
        }
        if out.truncated {
            return Err(PortError::Invalid(format!(
                "la salida de `git {}` pasa de {} MiB; prueba con otra --base",
                args.first().copied().unwrap_or_default(),
                max_output / (1024 * 1024)
            )));
        }
        Ok(out)
    }

    /// Base de la comparación. `first` es el `merge-base` con la primera ref
    /// a probar, que ya se pidió en paralelo con el resto de la ronda 1.
    async fn base(
        &self,
        req: &ChangeRequest,
        detached: bool,
        first: Result<Option<ChangeBase>, PortError>,
    ) -> Result<ChangeBase, PortError> {
        if let Some(base) = &req.base {
            return first?.ok_or_else(|| missing_base(std::slice::from_ref(base)));
        }
        if detached {
            return Ok(ChangeBase::EmptyTree {
                reason: EmptyTreeReason::DetachedHead,
            });
        }
        if let Some(b) = first? {
            return Ok(b);
        }
        for cand in req.candidates.iter().skip(1) {
            if let Some(b) = self.merge_base(cand).await? {
                return Ok(b);
            }
        }
        Err(missing_base(&req.candidates))
    }

    /// `None` si `with` no existe.
    async fn merge_base(&self, with: &str) -> Result<Option<ChangeBase>, PortError> {
        // `--end-of-options`: una ref que empieza con `-` no es una opción.
        let out = self
            .git(&["merge-base", "--end-of-options", "HEAD", with], 4096)
            .await?;
        match out.exit_code {
            Some(0) => Ok(Some(ChangeBase::MergeBase {
                with: with.to_owned(),
                sha: first_line(&out.stdout),
            })),
            // Sin ancestro común: las refs existen pero no comparten historia.
            Some(1) => Err(PortError::Invalid(format!(
                "`{with}` no comparte historia con HEAD; pasa otra base con --base <ref>"
            ))),
            _ => Ok(None),
        }
    }

    async fn untracked(&self) -> Result<Vec<UntrackedFile>, PortError> {
        let out = self
            .git_ok(
                &["ls-files", "-z", "--others", "--exclude-standard"],
                MAX_DIFF_BYTES,
            )
            .await?;
        let mut files = Vec::new();
        for path in split_z(&out.stdout) {
            let real = self.sandbox.resolve(&path, Access::Read)?;
            let Ok(meta) = std::fs::metadata(&real) else {
                continue; // Desapareció entre medio.
            };
            if !meta.is_file() {
                continue;
            }
            let bytes = if meta.len() <= self.max_untracked_bytes {
                std::fs::read(&real).ok()
            } else {
                None
            };
            files.push(UntrackedFile {
                path,
                size: meta.len(),
                bytes,
            });
        }
        Ok(files)
    }

    /// Si hay algún `.gitattributes` (rastreado o no) o `info/attributes`.
    /// Sin ellos, `check-attr` no puede marcar nada y se ahorra el proceso.
    async fn has_attributes(&self) -> Result<bool, PortError> {
        let out = self
            .git_ok(
                &[
                    "ls-files",
                    "-z",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                    "--",
                    ":(glob)**/.gitattributes",
                ],
                MAX_DIFF_BYTES,
            )
            .await?;
        if !out.stdout.is_empty() {
            return Ok(true);
        }
        let info = self
            .git_ok(&["rev-parse", "--git-path", "info/attributes"], 4096)
            .await?;
        let path = first_line(&info.stdout);
        // Relativa al workspace en un repo normal; absoluta en un worktree.
        Ok(if std::path::Path::new(&path).is_absolute() {
            std::path::Path::new(&path).exists()
        } else {
            self.sandbox
                .resolve(&path, Access::Read)
                .is_ok_and(|p| p.exists())
        })
    }

    async fn generated(&self, paths: &[String]) -> Result<Vec<String>, PortError> {
        let mut generated = Vec::new();
        for chunk in paths.chunks(ATTR_CHUNK) {
            let mut args = vec!["check-attr", "-z", "linguist-generated", "--"];
            args.extend(chunk.iter().map(String::as_str));
            let out = self.git_ok(&args, MAX_DIFF_BYTES).await?;
            let fields = split_z(&out.stdout);
            for rec in fields.as_chunks::<3>().0 {
                if matches!(rec[2].as_str(), "set" | "true") {
                    generated.push(rec[0].clone());
                }
            }
        }
        Ok(generated)
    }
}

impl<S: Sandbox> ChangeSource for GitChangeSource<S> {
    async fn snapshot(&self, req: &ChangeRequest) -> Result<ChangeSnapshot, PortError> {
        // Ronda 1, en paralelo: rama, HEAD y el merge-base con la primera ref.
        let first_ref = req.base.as_ref().or(req.candidates.first());
        let (sym, head_out, first) = join3(
            self.git(&["symbolic-ref", "-q", "HEAD"], 4096),
            self.git(&["rev-parse", "-q", "--verify", "HEAD^{commit}"], 4096),
            async {
                match first_ref {
                    Some(r) => self.merge_base(r).await,
                    None => Ok(None),
                }
            },
        )
        .await;
        let detached = match sym?.exit_code {
            Some(0) => false,
            Some(1) => true,
            _ => {
                return Err(PortError::Invalid("el workspace no es un repo git".into()));
            }
        };
        let head_out = head_out?;
        let head = (head_out.exit_code == Some(0)).then(|| first_line(&head_out.stdout));

        let base = match &head {
            None => ChangeBase::EmptyTree {
                reason: EmptyTreeReason::NoCommits,
            },
            Some(_) => self.base(req, detached, first).await?,
        };
        let rev = match &base {
            ChangeBase::MergeBase { sha, .. } => sha.clone(),
            ChangeBase::EmptyTree { .. } => {
                let out = self
                    .git_ok(&["hash-object", "-t", "tree", "/dev/null"], 4096)
                    .await?;
                first_line(&out.stdout)
            }
        };

        const DIFF: &[&str] = &[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--find-renames",
            "--relative",
            "--src-prefix=a/",
            "--dst-prefix=b/",
        ];
        let mut diff_args = DIFF.to_vec();
        diff_args.extend([rev.as_str(), "--"]);
        let names_args = [
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--relative",
            "--diff-filter=d",
            rev.as_str(),
            "--",
        ];
        let (diff, names, untracked, attrs) = try_join4(
            self.git_ok(&diff_args, MAX_DIFF_BYTES),
            self.git_ok(&names_args, MAX_DIFF_BYTES),
            self.untracked(),
            self.has_attributes(),
        )
        .await?;

        let generated = if attrs {
            let mut paths = split_z(&names.stdout);
            paths.extend(untracked.iter().map(|f| f.path.clone()));
            self.generated(&paths).await?
        } else {
            Vec::new()
        };

        Ok(ChangeSnapshot {
            head,
            base,
            diff: String::from_utf8_lossy(&diff.stdout).into_owned(),
            untracked,
            generated,
        })
    }
}

fn missing_base(tried: &[String]) -> PortError {
    PortError::NotFound(format!(
        "no existe la rama base (probé: {}); pasa la base con --base <ref>",
        tried.join(", ")
    ))
}

pub(crate) fn failure(args: &[&str], out: &ExecOutput) -> PortError {
    let err = String::from_utf8_lossy(&out.stderr);
    let msg = err.lines().next().unwrap_or("").trim();
    if out.timed_out {
        return PortError::Timeout(TIMEOUT_MS);
    }
    PortError::Other(format!(
        "`git {}` falló ({:?}): {msg}",
        args.first().copied().unwrap_or_default(),
        out.exit_code
    ))
}

pub(crate) fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_owned()
}

pub(crate) fn split_z(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separa_por_nul() {
        assert_eq!(split_z(b"a\0b c\0\0"), ["a", "b c"]);
        assert!(split_z(b"").is_empty());
    }

    #[test]
    fn primera_linea_sin_espacios() {
        assert_eq!(first_line(b"abc123\n"), "abc123");
        assert_eq!(first_line(b""), "");
    }
}
