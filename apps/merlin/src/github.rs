//! `merlin github connect|status|forget` (HU #163, ADR-0021): conectar la
//! cuenta de GitHub una vez, sin editar archivos. El token queda en el
//! llavero; antes de guardarlo se comprueba con GitHub a quién pertenece.

use crate::args::GithubCmd;
use crate::config;
use anyhow::{Context, Result, anyhow, bail};
use merlin_git::GitChangeSource;
use merlin_github::http::UreqHttp;
use merlin_github::token::{self, KEYCHAIN_SERVICE, Source};
use merlin_github::{Account, GitHub, Token};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use std::io::{BufRead, IsTerminal, Write};
use std::sync::Arc;

pub fn github(cmd: GithubCmd) -> Result<()> {
    match cmd {
        GithubCmd::Connect { from_gh, stdin } => connect(from_gh, stdin),
        GithubCmd::Status => status(),
        GithubCmd::Forget => forget(),
        GithubCmd::Refine { lote, dry_run } => refine(&lote, dry_run),
    }
}

/// Un lote de `merlin github refine` (el mismo formato del script de Python al que reemplaza).
#[derive(Debug, serde::Deserialize)]
struct Lote {
    por: String,
    #[serde(default)]
    fecha: Option<String>,
    hu: std::collections::BTreeMap<String, Hu>,
}

#[derive(Debug, serde::Deserialize)]
struct Hu {
    criterios: Vec<String>,
    #[serde(default)]
    decisiones: Vec<String>,
    #[serde(default)]
    alcance: String,
}

/// Deja refinadas las HU del lote: el harness arma cada cuerpo, el modelo
/// no lo toca (ADR-0023 §0). Una línea por HU; sale con error si alguna no
/// quedó del todo.
fn refine(lote: &std::path::Path, dry_run: bool) -> Result<()> {
    use merlin_ports::IssueTracker;
    let text = std::fs::read_to_string(lote).with_context(|| format!("leer {}", lote.display()))?;
    let lote: Lote =
        serde_json::from_str(&text).context("el lote no es el JSON esperado (merlin --help)")?;
    let fecha = lote.fecha.clone().unwrap_or_else(|| {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        merlin_domain::refine::date_of(ms)
    });
    let dir = std::env::current_dir().context("directorio actual")?;
    let home = config::home_dir();
    let sandbox = NativeSandbox::new(SandboxConfig::new(&dir, home.as_deref()), home.clone())
        .context("sandbox")?;
    let repo = pollster::block_on(GitChangeSource::new(Arc::new(sandbox)).github_repo())
        .map_err(|e| anyhow!("{e}"))?
        .ok_or_else(|| anyhow!("este directorio no tiene un `origin` en GitHub"))?;
    let gh = GitHub::connect()
        .map_err(|e| anyhow!("{e}. Conecta tu cuenta con `merlin github connect`"))?;
    let mut out = std::io::stdout().lock();
    let mut incomplete = 0;
    for (n, hu) in &lote.hu {
        let number: u64 = n
            .trim_start_matches('#')
            .parse()
            .with_context(|| format!("«{n}» no es un número de issue"))?;
        let a = merlin_domain::refine::Agreement {
            criteria: &hu.criterios,
            scope: &hu.alcance,
            decisions: &hu.decisiones,
            by: &lote.por,
            date: &fecha,
        };
        if dry_run {
            let issue = pollster::block_on(gh.issue(&repo, number))
                .map_err(|e| anyhow!("#{number}: {e}"))?;
            let (body, hash) = merlin_flow::refine::preview(&issue.body, &a);
            writeln!(out, "--- #{number} (hash {hash})\n{body}")?;
            continue;
        }
        let r = pollster::block_on(merlin_flow::refine::refine_issue(&gh, &repo, number, &a));
        writeln!(out, "{} (hash {})", r.summary(), r.hash)?;
        incomplete += usize::from(!r.pending.is_empty());
    }
    if incomplete > 0 {
        bail!("{incomplete} HU no quedaron del todo refinadas");
    }
    Ok(())
}

fn account(token: Token) -> Result<Account> {
    pollster::block_on(GitHub::new(UreqHttp::new(token)).account())
        .map_err(|e| anyhow!("GitHub no aceptó el token: {e}"))
}

fn connect(from_gh: bool, stdin: bool) -> Result<()> {
    let mut out = std::io::stdout().lock();
    let token = if from_gh {
        Token::from_gh()?
    } else if stdin {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        Token::new(line)?
    } else {
        if !std::io::stdin().is_terminal() {
            bail!("sin terminal: usa `merlin github connect --stdin` o `--from-gh`");
        }
        match Token::from_gh() {
            Ok(t)
                if ask(
                    &mut out,
                    "Encontré tu sesión de `gh`. ¿Importo su token? [S/n] ",
                )? =>
            {
                t
            }
            _ => {
                writeln!(
                    out,
                    "Crea un fine-grained token en https://github.com/settings/personal-access-tokens\n\
                     con acceso a tus repos y estos permisos: Contents, Pull requests, Issues\n\
                     y Actions (lectura y escritura), y Metadata (lectura). Para mover las HU\n\
                     en un Project, también Projects (lectura y escritura)."
                )?;
                Token::new(read_hidden(
                    &mut out,
                    "Pega el token (no se ve al escribir): ",
                )?)?
            }
        }
    };
    let who = save(&token)?;
    writeln!(
        out,
        "GitHub conectado como {} (llavero: {KEYCHAIN_SERVICE}).",
        who.login
    )?;
    if let Some(w) = scope_warning(&who) {
        writeln!(out, "{w}")?;
    }
    Ok(())
}

/// Comprueba el token con GitHub y, si lo acepta, lo guarda en el llavero.
fn save(token: &Token) -> Result<Account> {
    let who = account(token.clone())?;
    token.store()?;
    Ok(who)
}

fn scope_warning(who: &Account) -> Option<String> {
    let scopes = who.scopes.as_ref().filter(|s| !s.contains("repo"))?;
    Some(format!(
        "Ojo: el token no tiene el permiso `repo` (tiene: {scopes}); no podrá abrir PR."
    ))
}

fn source_name(source: Source) -> &'static str {
    match source {
        Source::Env => "GITHUB_TOKEN",
        Source::Keychain => "el llavero",
    }
}

/// Lo que pide el panel de GitHub de la TUI (`⌃O` → `g`); corre en un hilo
/// aparte porque habla con GitHub y con el llavero.
pub fn tui_op(op: crate::tui::github::Op) -> crate::tui::github::Outcome {
    use crate::tui::github::{Op, Outcome};
    let connected = |token: Result<Token>| match token.and_then(|t| save(&t)) {
        Ok(who) => Outcome::Connected {
            warning: scope_warning(&who),
            login: who.login,
        },
        Err(e) => Outcome::Failed(format!("{e:#}")),
    };
    match op {
        Op::ImportGh => connected(Token::from_gh().map_err(Into::into)),
        Op::Store(raw) => connected(Token::new(raw).map_err(Into::into)),
        Op::Status => {
            let gh = Token::from_gh().is_ok();
            let (account, problem) = match Token::load() {
                Ok((t, source)) => match account(t) {
                    Ok(a) => (Some(format!("{} ({})", a.login, source_name(source))), None),
                    Err(e) => (
                        None,
                        Some(format!("Hay token en {}, pero {e:#}", source_name(source))),
                    ),
                },
                // Sin token no hay nada más que decir: «Sin conectar».
                Err(merlin_ports::PortError::Unauthorized(_)) => (None, None),
                Err(e) => (None, Some(capitalized(&e.to_string()))),
            };
            Outcome::Status {
                account,
                problem,
                gh,
            }
        }
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

fn status() -> Result<()> {
    let mut out = std::io::stdout().lock();
    match Token::load() {
        Ok((t, source)) => {
            let from = source_name(source);
            match account(t) {
                Ok(a) => writeln!(out, "GitHub: conectado como {} (token de {from})", a.login)?,
                Err(e) => writeln!(out, "GitHub: hay token en {from}, pero {e:#}")?,
            }
        }
        Err(e) => writeln!(out, "GitHub: sin conectar. {e}")?,
    }
    let dir = std::env::current_dir().context("directorio actual")?;
    let mut sandbox = SandboxConfig::new(&dir, config::home_dir().as_deref());
    sandbox.read_only = true;
    let git = GitChangeSource::new(Arc::new(NativeSandbox::new(sandbox, config::home_dir())?));
    match pollster::block_on(git.github_repo()) {
        Ok(Some(repo)) => writeln!(out, "Repo de este directorio: {repo}")?,
        Ok(None) => writeln!(out, "Este directorio no tiene un `origin` de GitHub.")?,
        Err(_) => writeln!(out, "Este directorio no es un repo git.")?,
    }
    Ok(())
}

fn forget() -> Result<()> {
    let mut out = std::io::stdout().lock();
    if token::forget()? {
        writeln!(out, "Token de GitHub borrado del llavero.")?;
    } else {
        writeln!(out, "No había token de GitHub en el llavero.")?;
    }
    if std::env::var_os(token::ENV).is_some() {
        writeln!(out, "Ojo: GITHUB_TOKEN sigue definido en este entorno.")?;
    }
    Ok(())
}

fn ask(out: &mut impl Write, question: &str) -> Result<bool> {
    write!(out, "{question}")?;
    out.flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let a = line.trim().to_lowercase();
    Ok(a.is_empty() || a == "s" || a == "si" || a == "sí" || a == "y")
}

/// Lee una línea sin eco en la terminal; el eco vuelve aunque falle la lectura.
fn read_hidden(out: &mut impl Write, prompt: &str) -> Result<String> {
    use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};
    write!(out, "{prompt}")?;
    out.flush()?;
    let stdin = std::io::stdin();
    let before = tcgetattr(&stdin).context("leyendo la configuración de la terminal")?;
    let mut hidden = before.clone();
    hidden.local_modes.remove(LocalModes::ECHO);
    tcsetattr(&stdin, OptionalActions::Now, &hidden).context("ocultando lo que se escribe")?;
    let mut line = String::new();
    let read = stdin.lock().read_line(&mut line);
    let _ = tcsetattr(&stdin, OptionalActions::Now, &before);
    writeln!(out)?;
    read?;
    Ok(line)
}

/// Deja la carpeta lista para trabajar el issue `number` (ADR-0021 §7):
/// limpia, en la rama del issue, con el issue leído. `{user}` es la cuenta de
/// GitHub del token.
pub fn start_issue(
    workspace: &std::path::Path,
    number: u64,
    kind: Option<&str>,
) -> Result<merlin_core::IssueStart> {
    let home = config::home_dir();
    let sandbox = NativeSandbox::new(SandboxConfig::new(workspace, home.as_deref()), home.clone())
        .context("sandbox")?;
    let tree = merlin_git::GitTree::new(Arc::new(sandbox));
    let gh = GitHub::connect()
        .map_err(|e| anyhow!("{e}. Conecta tu cuenta con `merlin github connect`"))?;
    let user = pollster::block_on(gh.account())
        .map_err(|e| anyhow!("GitHub no aceptó el token: {e}"))?
        .login;
    let profile = merlin_core::git_profile(workspace, home.as_deref())?;
    pollster::block_on(merlin_core::start_from_issue(
        &tree, &gh, &profile, &user, kind, number,
    ))
    .map_err(|e| anyhow!("{e}"))
}

/// El usuario de GitHub y el issue `number` del repo de `origin` de
/// `workspace`, para el ejemplo de `merlin init`.
pub fn example_issue(workspace: &std::path::Path, number: u64) -> Result<(String, u64, String)> {
    let home = config::home_dir();
    let sandbox = NativeSandbox::new(SandboxConfig::new(workspace, home.as_deref()), home.clone())
        .context("sandbox")?;
    let repo = pollster::block_on(GitChangeSource::new(Arc::new(sandbox)).github_repo())
        .map_err(|e| anyhow!("{e}"))?
        .ok_or_else(|| anyhow!("este repo no tiene un `origin` en GitHub"))?;
    let gh = GitHub::connect()
        .map_err(|e| anyhow!("{e}. Conecta tu cuenta con `merlin github connect`"))?;
    let user = pollster::block_on(gh.account())
        .map_err(|e| anyhow!("GitHub no aceptó el token: {e}"))?
        .login;
    use merlin_ports::IssueTracker;
    let issue = pollster::block_on(gh.issue(&repo, number)).map_err(|e| anyhow!("{e}"))?;
    Ok((user, issue.number, issue.title))
}

/// El host y la auth para `pr.open`; el error dice cómo conectarlo.
/// El tracker del repo de `origin` de `workspace`, su repo y el usuario.
pub fn tracker(workspace: &std::path::Path) -> Result<(GitHub, merlin_ports::RepoRef, String)> {
    let home = config::home_dir();
    let sandbox = NativeSandbox::new(SandboxConfig::new(workspace, home.as_deref()), home.clone())
        .context("sandbox")?;
    let repo = pollster::block_on(GitChangeSource::new(Arc::new(sandbox)).github_repo())
        .map_err(|e| anyhow!("{e}"))?
        .ok_or_else(|| anyhow!("este directorio no tiene un `origin` en GitHub"))?;
    let gh = GitHub::connect()
        .map_err(|e| anyhow!("{e}. Conecta tu cuenta con `merlin github connect`"))?;
    let user = pollster::block_on(gh.account())
        .map_err(|e| anyhow!("GitHub no aceptó el token: {e}"))?
        .login;
    Ok((gh, repo, user))
}

pub fn remote() -> merlin_flow::RemoteSlot<GitHub> {
    let (token, _) = Token::load().map_err(|e| e.to_string())?;
    Ok(Arc::new(merlin_flow::Remote {
        auth: token.git_auth(),
        host: GitHub::new(UreqHttp::new(token)),
    }))
}
