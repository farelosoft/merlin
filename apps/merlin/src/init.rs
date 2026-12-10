//! `merlin init`: la convención de ramas, commits y PR del repo sin editar
//! `merlin.toml` (ADR-0015, HU #63). Se elige una plantilla lista o se
//! describe con palabras y el modelo la propone; se ve un ejemplo con un
//! issue y nada se guarda sin confirmar.

use crate::config;
use anyhow::{Context, Result, anyhow, bail};
use merlin_core::GitSection;
use merlin_domain::git_template::{PRESETS, Preset};
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

/// `merlin init …`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InitOpts {
    pub preset: Option<String>,
    pub describe: Option<String>,
    /// Issue del repo para el ejemplo (si no, uno de muestra).
    pub issue: Option<u64>,
    /// Guardar sin preguntar.
    pub yes: bool,
}

pub fn parse<'a>(mut it: impl Iterator<Item = &'a String>) -> Result<InitOpts, String> {
    let mut o = InitOpts::default();
    let usage = "uso: merlin init [--preset <merlin|conventional|simple>] [--describe \"<texto>\"] [--issue <n>] [--yes]";
    while let Some(a) = it.next() {
        match a.as_str() {
            "--preset" => {
                let p = it.next().ok_or(usage)?;
                if Preset::by_id(p).is_none() {
                    let ids: Vec<&str> = PRESETS.iter().map(|p| p.id).collect();
                    return Err(format!(
                        "no hay plantilla {p:?}; las que hay: {}",
                        ids.join(", ")
                    ));
                }
                o.preset = Some(p.clone());
            }
            "--describe" => o.describe = Some(it.next().ok_or(usage)?.clone()),
            "--issue" => {
                o.issue = Some(
                    it.next()
                        .and_then(|n| n.trim_start_matches('#').parse().ok())
                        .ok_or(usage)?,
                );
            }
            "--yes" | "-y" => o.yes = true,
            _ => return Err(usage.into()),
        }
    }
    if o.preset.is_some() && o.describe.is_some() {
        return Err("elige --preset o --describe, no los dos".into());
    }
    Ok(o)
}

/// El issue del ejemplo: quién, número y título.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    pub user: String,
    pub issue: u64,
    pub title: String,
}

impl Sample {
    pub fn fallback() -> Self {
        Self {
            user: std::env::var("USER").unwrap_or_else(|_| "usuario".into()),
            issue: 42,
            title: "Exportar facturas a CSV".into(),
        }
    }
}

pub fn init(opts: InitOpts) -> Result<()> {
    let workspace = std::env::current_dir()
        .context("directorio actual")?
        .canonicalize()
        .context("directorio actual")?;
    let sample = match opts.issue {
        Some(n) => {
            let (user, issue, title) = crate::github::example_issue(&workspace, n)?;
            Sample { user, issue, title }
        }
        None => Sample::fallback(),
    };
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    let tty = stdin.is_terminal();
    let mut input = stdin.lock();
    let section = match (&opts.preset, &opts.describe) {
        (Some(id), _) => {
            let p = Preset::by_id(id).ok_or_else(|| anyhow!("no hay plantilla {id:?}"))?;
            GitSection::from_preset(p)
        }
        (None, Some(text)) => assist(&workspace, text).map_err(|e| anyhow!(e))?,
        (None, None) => {
            if !tty {
                bail!("sin terminal: usa --preset <id> o --describe \"<texto>\" con --yes");
            }
            match menu(&mut input, &mut out, &workspace, &sample, &|t| {
                assist(&workspace, t)
            })? {
                Some(s) => s,
                None => {
                    writeln!(out, "No se cambió nada.")?;
                    return Ok(());
                }
            }
        }
    };
    writeln!(out, "\n{}", show(&section, &workspace, &sample))?;
    let path = workspace.join(merlin_core::REPO_CONFIG);
    let confirmed = if opts.yes {
        true
    } else if tty {
        ask(
            &mut input,
            &mut out,
            &format!("¿Guardar en {}? [s/N] ", path.display()),
        )?
    } else {
        bail!("sin terminal: agrega --yes para guardar sin preguntar");
    };
    if !confirmed {
        writeln!(out, "No se cambió nada.")?;
        return Ok(());
    }
    let saved = merlin_core::save_git(&workspace, &section)?;
    writeln!(
        out,
        "Guardado en {}. merlin la usa desde la próxima rama.",
        saved.display()
    )?;
    Ok(())
}

/// Lo que la TUI pide fuera del hilo de la pantalla.
pub fn tui_op(op: crate::tui::profile::Op) -> crate::tui::profile::Outcome {
    use crate::tui::profile::{Op, Outcome};
    match op {
        Op::Propose { workspace, text } => Outcome::Proposed(assist(&workspace, &text)),
        Op::Save { workspace, section } => {
            Outcome::Saved(merlin_core::save_git(&workspace, &section).map_err(|e| e.to_string()))
        }
    }
}

/// Pide la sección al modelo por defecto (el de `merlin model`).
fn assist(workspace: &Path, text: &str) -> Result<GitSection, String> {
    let db = config::merlin_dir()
        .map_err(|e| e.to_string())?
        .join("merlin.db");
    let store = merlin_store::SqliteStore::open(&db).map_err(|e| e.to_string())?;
    let model = crate::run::default_model(&store);
    let port = merlin_models::AnyModel::for_spec(&model)?;
    let _ = writeln!(std::io::stderr().lock(), "Pidiendo la propuesta a {model}…");
    pollster::block_on(merlin_core::propose_git_section(
        &port,
        merlin_models::bare(&model),
        text,
        workspace,
    ))
}

/// Rama, commit y PR para el issue de muestra; o por qué no vale.
pub fn show(section: &GitSection, workspace: &Path, s: &Sample) -> String {
    let example = section
        .profile(workspace)
        .map_err(|e| format!("no vale: {e}"))
        .and_then(|p| {
            p.example_for(&s.user, s.issue, &s.title, "modulo")
                .map_err(|e| format!("no vale: {e}"))
        });
    let mut out = format!("Con el issue #{} «{}»:\n", s.issue, s.title);
    match example {
        Ok(e) => out.push_str(&format!(
            "  rama    {}\n  commit  {}\n  PR      {}\n",
            e.branch, e.commit_title, e.pr_title
        )),
        Err(e) => out.push_str(&format!("  {e}\n")),
    }
    out.push('\n');
    out.push_str(&section.to_toml());
    out
}

/// El menú: un número elige una plantilla; `d`, describirla; `q`, salir.
fn menu<R: BufRead, W: Write>(
    input: &mut R,
    out: &mut W,
    workspace: &Path,
    sample: &Sample,
    assist: &dyn Fn(&str) -> Result<GitSection, String>,
) -> Result<Option<GitSection>> {
    writeln!(
        out,
        "Convención de ramas, commits y PR para {}\n",
        workspace.display()
    )?;
    for (i, p) in PRESETS.iter().enumerate() {
        let s = GitSection::from_preset(p);
        let ex = s.profile(workspace).ok().and_then(|prof| {
            prof.example_for(&sample.user, sample.issue, &sample.title, "modulo")
                .ok()
        });
        writeln!(out, "{}) {}\n   {}", i + 1, p.name, p.about)?;
        if let Some(e) = ex {
            writeln!(out, "   rama {}  ·  PR {}", e.branch, e.pr_title)?;
        }
        writeln!(out)?;
    }
    writeln!(out, "d) descríbela con tus palabras y el modelo la propone")?;
    writeln!(out, "q) salir sin cambiar nada")?;
    loop {
        let choice = prompt(input, out, "> ")?;
        match choice.as_str() {
            "q" | "" => return Ok(None),
            "d" => {
                let text = prompt(
                    input,
                    out,
                    "Describe tu convención (p. ej. «las ramas llevan PROJ-<issue> y el tipo»): ",
                )?;
                if text.is_empty() {
                    continue;
                }
                match assist(&text) {
                    Ok(s) => return Ok(Some(s)),
                    Err(e) => writeln!(
                        out,
                        "{e}\nPrueba describirla de otra forma, o elige un número."
                    )?,
                }
            }
            n => match n
                .parse::<usize>()
                .ok()
                .and_then(|i| PRESETS.get(i.wrapping_sub(1)))
            {
                Some(p) => return Ok(Some(GitSection::from_preset(p))),
                None => writeln!(out, "Elige un número de la lista, d o q.")?,
            },
        }
    }
}

fn prompt<R: BufRead, W: Write>(input: &mut R, out: &mut W, q: &str) -> Result<String> {
    write!(out, "{q}")?;
    out.flush()?;
    let mut line = String::new();
    if input.read_line(&mut line)? == 0 {
        return Ok(String::new());
    }
    Ok(line.trim().to_owned())
}

fn ask<R: BufRead, W: Write>(input: &mut R, out: &mut W, q: &str) -> Result<bool> {
    let a = prompt(input, out, q)?.to_lowercase();
    Ok(a == "s" || a == "si" || a == "sí" || a == "y")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Sample {
        Sample {
            user: "fabio".into(),
            issue: 63,
            title: "HU: configurar el perfil".into(),
        }
    }

    fn run_menu(
        keys: &str,
        assist: &dyn Fn(&str) -> Result<GitSection, String>,
    ) -> (Option<GitSection>, String) {
        let dir = tempfile::tempdir().expect("tmp");
        let mut input = std::io::Cursor::new(keys.to_owned());
        let mut out = Vec::new();
        let r = menu(&mut input, &mut out, dir.path(), &sample(), assist).expect("menú");
        (r, String::from_utf8(out).expect("utf8"))
    }

    #[test]
    fn el_menu_muestra_ejemplos_y_elige_por_numero() {
        let nunca = |_: &str| -> Result<GitSection, String> { Err("no".into()) };
        let (s, out) = run_menu("x\n2\n", &nunca);
        assert!(out.contains("1) usuario/tipo/issue"), "{out}");
        assert!(
            out.contains("rama fabio/feat/63-hu-configurar-el-perfil"),
            "{out}"
        );
        assert!(out.contains("Elige un número"), "{out}");
        assert_eq!(s, Some(GitSection::from_preset(&PRESETS[1])));
        assert_eq!(run_menu("q\n", &nunca).0, None);
    }

    #[test]
    fn describir_usa_el_asistente_y_si_falla_deja_reintentar() {
        let assist = |t: &str| -> Result<GitSection, String> {
            if t.contains("jira") {
                Err("el modelo no dio una propuesta válida".into())
            } else {
                GitSection::parse("branch = \"PROJ-{issue}-{slug}\"")
            }
        };
        let (s, out) = run_menu("d\ncon jira\nd\ncon PROJ\n", &assist);
        assert!(out.contains("Prueba describirla de otra forma"), "{out}");
        assert_eq!(s.map(|s| s.branch), Some("PROJ-{issue}-{slug}".into()));
    }

    #[test]
    fn muestra_ejemplo_y_toml_o_el_motivo() {
        let dir = tempfile::tempdir().expect("tmp");
        let ok = show(&GitSection::from_preset(&PRESETS[2]), dir.path(), &sample());
        assert!(ok.contains("rama    63-hu-configurar-el-perfil"), "{ok}");
        assert!(ok.contains("PR      configurar el perfil (#63)"), "{ok}");
        assert!(ok.contains("[profile.git]"), "{ok}");
        let bad = GitSection {
            branch: "{jira}".into(),
            ..GitSection::from_preset(&PRESETS[0])
        };
        assert!(show(&bad, dir.path(), &sample()).contains("no vale"));
    }

    #[test]
    fn opciones() {
        let a = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let o = parse(a(&["--preset", "simple", "--issue", "#63", "--yes"]).iter()).expect("ok");
        assert_eq!(
            (o.preset.as_deref(), o.issue, o.yes),
            (Some("simple"), Some(63), true)
        );
        assert!(parse(a(&["--preset", "nada"]).iter()).is_err_and(|e| e.contains("conventional")));
        assert!(parse(a(&["--preset", "simple", "--describe", "x"]).iter()).is_err());
    }
}
