//! [`WorkingTree`] con `git` dentro del sandbox: el harness comprueba que la
//! carpeta esté limpia y crea la rama de un issue (ADR-0021 §7).
//!
//! A diferencia de [`crate::GitChangeSource`], este escribe (`.git/HEAD`,
//! `refs/heads`, el índice), así que necesita el sandbox normal, con el
//! workspace escribible. Los hooks del repo no corren (`core.hooksPath`
//! vacío en [`crate::run_git`]): un `post-checkout` no se ejecuta por crear
//! una rama.

use crate::sign;
use crate::{GitOpts, exec_git, failure, first_line, run_git, split_z};
use merlin_ports::{
    Access, BranchSwitch, Commit, GitAuth, PortError, RepoRef, Sandbox, WorkingTree,
};
use std::sync::Arc;

const SMALL: usize = 64 * 1024;
/// La lista de archivos sucios puede ser larga en un repo grande.
const STATUS_MAX: usize = 8 * 1024 * 1024;

/// La carpeta de trabajo de un repo git.
#[derive(Debug)]
pub struct GitTree<S> {
    sandbox: Arc<S>,
}

impl<S> GitTree<S> {
    pub fn new(sandbox: Arc<S>) -> Self {
        Self { sandbox }
    }
}

impl<S: Sandbox> GitTree<S> {
    /// `commit.gpgsign` en la configuración de git (global o del repo).
    async fn wants_signature(&self) -> Result<bool, PortError> {
        let out = run_git(
            &*self.sandbox,
            &["config", "--bool", "--get", "commit.gpgsign"],
            SMALL,
        )
        .await?;
        Ok(out.exit_code == Some(0) && first_line(&out.stdout) == "true")
    }

    /// Rehace `unsigned` (el `HEAD` recién creado) firmado, fuera del
    /// sandbox, y mueve `HEAD` al firmado. Si no puede firmar, deshace el
    /// commit: los cambios quedan preparados y el error dice qué pasó.
    async fn sign_head(&self, unsigned: &str) -> Result<String, PortError> {
        let raw = self
            .git_ok(&["cat-file", "commit", unsigned], SMALL)
            .await?;
        let commit = sign::parse_commit(&raw).ok_or_else(|| {
            PortError::Other(format!("no pude leer el commit {unsigned} para firmarlo"))
        })?;
        let parent = commit.parents.first().cloned();
        let cwd = self.sandbox.resolve(".", Access::Read)?;
        match sign::sign(cwd, commit).await {
            Ok(signed) => {
                self.git_ok(
                    &[
                        "update-ref",
                        "-m",
                        "merlin: commit firmado",
                        "HEAD",
                        &signed,
                        unsigned,
                    ],
                    SMALL,
                )
                .await?;
                Ok(signed)
            }
            Err(why) => {
                let undo: Vec<&str> = match parent.as_deref() {
                    Some(p) => vec![
                        "update-ref",
                        "-m",
                        "merlin: firma fallida",
                        "HEAD",
                        p,
                        unsigned,
                    ],
                    None => vec!["update-ref", "-d", "HEAD", unsigned],
                };
                self.git_ok(&undo, SMALL).await?;
                Err(PortError::Invalid(format!(
                    "git commit no se hizo: la configuración pide firmar (commit.gpgsign) y la firma falló:\n{why}\n\
                     Deshice el commit; los cambios siguen preparados. merlin firma fuera del sandbox con tu \
                     configuración de git: revisa que la clave esté disponible (p. ej. `echo x | gpg --clearsign` \
                     en una terminal, o user.signingkey) y vuelve a llamar a git.commit. No desactives la firma: \
                     eso lo decide la persona."
                )))
            }
        }
    }

    async fn git_ok(&self, args: &[&str], max: usize) -> Result<Vec<u8>, PortError> {
        let out = run_git(&*self.sandbox, args, max).await?;
        if out.exit_code != Some(0) {
            return Err(failure(args, &out));
        }
        Ok(out.stdout)
    }

    /// Existe la ref (`refs/heads/x`, `refs/remotes/origin/x`).
    async fn has_ref(&self, full: &str) -> Result<bool, PortError> {
        let args = ["rev-parse", "--verify", "--quiet", full];
        let out = run_git(&*self.sandbox, &args, SMALL).await?;
        match out.exit_code {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(failure(&args, &out)),
        }
    }
}

/// Un nombre de rama que git acepta y que no se lee como opción.
fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("//")
        && !name.contains("@{")
        && name
            .bytes()
            .all(|b| b > b' ' && b != 0x7f && !b"~^:?*[\\".contains(&b))
}

/// Rutas de `git status --porcelain=v1 -z`: `XY ruta`; en un renombre o una
/// copia, la entrada siguiente es la ruta de origen.
fn status_paths(stdout: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut entries = split_z(stdout).into_iter();
    while let Some(e) = entries.next() {
        let Some(path) = e.get(3..) else { continue };
        out.push(path.to_owned());
        if e.starts_with(['R', 'C']) {
            entries.next();
        }
    }
    out
}

impl<S: Sandbox> WorkingTree for GitTree<S> {
    async fn change_hash(&self) -> Result<String, PortError> {
        use merlin_ports::{ChangeRequest, ChangeSource};
        // La misma foto y la misma base que toma Melba (`merlind::review`).
        let snap = crate::GitChangeSource::new(Arc::clone(&self.sandbox))
            .snapshot(&ChangeRequest::new(None, None))
            .await?;
        Ok(snap.diff_hash())
    }

    async fn dirty(&self) -> Result<Vec<String>, PortError> {
        let out = self
            .git_ok(
                &["status", "--porcelain=v1", "-z", "--untracked-files=normal"],
                STATUS_MAX,
            )
            .await?;
        Ok(status_paths(&out))
    }

    async fn untracked(&self) -> Result<Vec<String>, PortError> {
        let out = self
            .git_ok(
                &["status", "--porcelain=v1", "-z", "--untracked-files=normal"],
                STATUS_MAX,
            )
            .await?;
        Ok(split_z(&out)
            .into_iter()
            .filter_map(|e| e.strip_prefix("?? ").map(str::to_owned))
            .collect())
    }

    async fn default_base(&self) -> Result<String, PortError> {
        let args = [
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ];
        let out = run_git(&*self.sandbox, &args, SMALL).await?;
        if out.exit_code == Some(0) {
            let r = first_line(&out.stdout);
            if let Some(b) = r.strip_prefix("origin/").filter(|b| !b.is_empty()) {
                return Ok(b.to_owned());
            }
        }
        for b in ["main", "master"] {
            if self.has_ref(&format!("refs/heads/{b}")).await? {
                return Ok(b.to_owned());
            }
        }
        Err(PortError::NotFound(
            "no sé de qué rama salir: el repo no tiene origin/HEAD, main ni master".into(),
        ))
    }

    async fn switch_branch(&self, name: &str, base: &str) -> Result<BranchSwitch, PortError> {
        for b in [name, base] {
            if !valid_branch(b) {
                return Err(PortError::Invalid(format!(
                    "nombre de rama inválido: {b:?}"
                )));
            }
        }
        let existed = self.has_ref(&format!("refs/heads/{name}")).await?;
        if existed {
            self.git_ok(&["switch", "--no-guess", name], SMALL).await?;
        } else {
            // Desde la base local; si no está, desde la del remoto.
            let local = format!("refs/heads/{base}");
            let remote = format!("refs/remotes/origin/{base}");
            let start = if self.has_ref(&local).await? {
                local
            } else if self.has_ref(&remote).await? {
                remote
            } else {
                return Err(PortError::NotFound(format!(
                    "la rama base {base} no existe ni en local ni en origin"
                )));
            };
            self.git_ok(&["switch", "--no-track", "-c", name, &start], SMALL)
                .await?;
        }
        Ok(BranchSwitch {
            name: name.to_owned(),
            base: base.to_owned(),
            existed,
        })
    }

    async fn commit(&self, paths: &[String], title: &str, body: &str) -> Result<Commit, PortError> {
        if paths.is_empty() {
            return Err(PortError::Invalid("nada que agregar al commit".into()));
        }
        // `-A` agrega también los borrados; las rutas son literales (sin
        // pathspecs mágicos) y van después de `--`.
        let mut add: Vec<&str> = vec!["--literal-pathspecs", "add", "-A", "--"];
        add.extend(paths.iter().map(String::as_str));
        let out = run_git(&*self.sandbox, &add, SMALL).await?;
        if out.exit_code != Some(0) {
            return Err(PortError::Invalid(tail(&out.stderr)));
        }
        // Con firma, el sandbox hace el commit sin firmar y el harness lo
        // firma fuera (ver `crate::sign`).
        let signed = self.wants_signature().await?;
        let mut commit = vec!["commit", "--quiet"];
        if signed {
            commit.push("--no-gpg-sign");
        }
        commit.extend(["-m", title]);
        if !body.trim().is_empty() {
            commit.extend(["-m", body]);
        }
        let hooks = GitOpts {
            hooks: true,
            ..GitOpts::default()
        };
        let out = exec_git(&*self.sandbox, &commit, SMALL, hooks).await?;
        if out.exit_code != Some(0) {
            // Un hook o la identidad de git: el modelo (o la persona) lo ve.
            let mut why = tail(&out.stderr);
            if why.is_empty() {
                why = tail(&out.stdout);
            }
            return Err(PortError::Invalid(format!("git commit no se hizo: {why}")));
        }
        let mut sha = first_line(&self.git_ok(&["rev-parse", "HEAD"], SMALL).await?);
        if signed {
            sha = self.sign_head(&sha).await?;
        }
        let files = self
            .git_ok(&["show", "--name-only", "--format=", "HEAD"], STATUS_MAX)
            .await?
            .split(|&b| b == b'\n')
            .filter(|l| !l.is_empty())
            .count();
        Ok(Commit { sha, files })
    }

    async fn current_branch(&self) -> Result<Option<String>, PortError> {
        let out = self.git_ok(&["branch", "--show-current"], SMALL).await?;
        Ok(Some(first_line(&out)).filter(|b| !b.is_empty()))
    }

    async fn commit_titles(&self, base: &str) -> Result<Vec<String>, PortError> {
        if !valid_branch(base) {
            return Err(PortError::Invalid(format!(
                "nombre de rama inválido: {base:?}"
            )));
        }
        // GitHub compara contra la base del remoto, pero `origin/<base>` puede
        // estar sin traer y la rama local, atrasada (#226). Se excluye lo que
        // ya está en cualquiera de las dos: quedan solo los commits propios.
        let mut args = vec![
            "log".to_owned(),
            "--reverse".to_owned(),
            "--format=%s".to_owned(),
            "HEAD".to_owned(),
        ];
        for r in [
            format!("refs/heads/{base}"),
            format!("refs/remotes/origin/{base}"),
        ] {
            if self.has_ref(&r).await? {
                args.push(format!("^{r}"));
            }
        }
        if args.len() == 4 {
            return Err(PortError::Invalid(format!(
                "no encuentro la rama base `{base}` ni en local ni en origin"
            )));
        }
        args.push("--".to_owned());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.git_ok(&args, STATUS_MAX).await?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .map(str::to_owned)
            .collect())
    }

    async fn pre_push(&self, repo: &RepoRef) -> Result<(), PortError> {
        let url = https_url(repo);
        let args = [
            "hook",
            "run",
            "--ignore-missing",
            "pre-push",
            "--",
            "origin",
            &url,
        ];
        let opts = GitOpts {
            hooks: true,
            timeout_ms: Some(PUSH_TIMEOUT_MS),
            ..GitOpts::default()
        };
        let out = exec_git(&*self.sandbox, &args, SMALL, opts).await?;
        if out.exit_code == Some(0) {
            return Ok(());
        }
        let mut why = tail(&out.stderr);
        if why.is_empty() {
            why = tail(&out.stdout);
        }
        Err(PortError::Invalid(format!(
            "el hook pre-push rechazó el push: {why}"
        )))
    }

    async fn push(
        &self,
        repo: &RepoRef,
        branch: &str,
        auth: &GitAuth,
    ) -> Result<String, PortError> {
        if !valid_branch(branch) {
            return Err(PortError::Invalid(format!(
                "nombre de rama inválido: {branch:?}"
            )));
        }
        let url = https_url(repo);
        let spec = format!("refs/heads/{branch}:refs/heads/{branch}");
        // Comando fijo: sin --force, sin flags del modelo, a la URL HTTPS
        // del repo (no a `origin`, que podría ser SSH o tener otra
        // configuración). El token solo en el entorno de este proceso.
        let args = ["push", "--no-verify", "--porcelain", &url, &spec];
        let opts = GitOpts {
            network: true,
            env: push_env(auth),
            timeout_ms: Some(PUSH_TIMEOUT_MS),
            ..GitOpts::default()
        };
        let out = exec_git(&*self.sandbox, &args, SMALL, opts).await?;
        if out.exit_code != Some(0) {
            let why = merlin_domain::redact(&tail(&out.stderr)).into_owned();
            return Err(PortError::Invalid(format!("git push falló: {why}")));
        }
        let sha = self
            .git_ok(&["rev-parse", &format!("refs/heads/{branch}")], SMALL)
            .await?;
        Ok(first_line(&sha))
    }

    async fn origin(&self) -> Result<Option<RepoRef>, PortError> {
        let out = run_git(&*self.sandbox, &["remote", "get-url", "origin"], SMALL).await?;
        Ok(match out.exit_code {
            Some(0) => RepoRef::from_remote_url(&first_line(&out.stdout)),
            _ => None,
        })
    }
}

/// El push puede tardar (red, repos grandes).
const PUSH_TIMEOUT_MS: u64 = 5 * 60_000;

fn https_url(repo: &RepoRef) -> String {
    format!("https://github.com/{}/{}.git", repo.owner, repo.name)
}

/// La cabecera de auth como configuración de git solo para este proceso:
/// no queda en `.git/config` ni en los argumentos (que se ven en `ps`).
fn push_env(auth: &GitAuth) -> Vec<(String, String)> {
    vec![
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        (
            "GIT_CONFIG_KEY_0".into(),
            "http.https://github.com/.extraheader".into(),
        ),
        ("GIT_CONFIG_VALUE_0".into(), auth.header().to_owned()),
    ]
}

/// Las últimas líneas de una salida, para explicar un fallo.
fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(8)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nombres_de_rama() {
        for ok in ["victorfrl/feat/165-sesion", "main", "a.b-c_d"] {
            assert!(valid_branch(ok), "{ok}");
        }
        for bad in [
            "", "-x", "a..b", "a b", "a~1", "x.lock", "a//b", "/a", "a/", "@{u}", "a:b",
        ] {
            assert!(!valid_branch(bad), "{bad}");
        }
    }

    #[test]
    fn rutas_del_status() {
        let raw = b" M src/a.rs\0?? nuevo.txt\0R  b.rs\0viejo.rs\0A  c.rs\0";
        assert_eq!(status_paths(raw), ["src/a.rs", "nuevo.txt", "b.rs", "c.rs"]);
        assert!(status_paths(b"").is_empty());
    }

    /// Sandbox que anota cada comando y responde éxito.
    #[derive(Debug, Default)]
    struct Recorder(std::sync::Mutex<Vec<merlin_ports::Command>>);

    impl Sandbox for Recorder {
        fn resolve(
            &self,
            rel: &str,
            _: merlin_ports::Access,
        ) -> Result<std::path::PathBuf, PortError> {
            Ok(rel.into())
        }

        async fn exec(
            &self,
            cmd: &merlin_ports::Command,
        ) -> Result<merlin_ports::ExecOutput, PortError> {
            self.0.lock().expect("lock").push(cmd.clone());
            Ok(merlin_ports::ExecOutput {
                exit_code: Some(0),
                stdout: b"abc123\n".to_vec(),
                stderr: Vec::new(),
                truncated: false,
                timed_out: false,
            })
        }
    }

    #[test]
    fn el_push_es_fijo_y_el_token_solo_va_en_su_entorno() {
        let sb = Arc::new(Recorder::default());
        let t = GitTree::new(Arc::clone(&sb));
        let repo = RepoRef {
            owner: "farelosoft".into(),
            name: "merlin".into(),
        };
        let auth = GitAuth::new("AUTHORIZATION: basic c2VjcmV0bw==");
        let sha = pollster::block_on(t.push(&repo, "yo/feat/1-x", &auth)).expect("push");
        assert_eq!(sha, "abc123");
        let cmds = sb.0.lock().expect("lock");
        let push = &cmds[0];
        let args = push.args.join(" ");
        assert!(
            args.ends_with(
                "push --no-verify --porcelain https://github.com/farelosoft/merlin.git refs/heads/yo/feat/1-x:refs/heads/yo/feat/1-x"
            ),
            "{args}"
        );
        assert!(
            !args.contains("force") && !args.contains("c2VjcmV0bw"),
            "{args}"
        );
        assert!(
            push.env
                .iter()
                .any(|(k, v)| k == "GIT_CONFIG_VALUE_0" && v.contains("c2VjcmV0bw"))
        );
        assert_eq!(push.network, merlin_ports::NetworkAccess::Full);
        // Ningún otro comando ve el token ni la red.
        for c in &cmds[1..] {
            assert!(c.env.iter().all(|(_, v)| !v.contains("c2VjcmV0bw")));
            assert_eq!(c.network, merlin_ports::NetworkAccess::None);
        }
        assert!(matches!(
            pollster::block_on(t.push(&repo, "-f", &auth)),
            Err(PortError::Invalid(_))
        ));
    }
}
