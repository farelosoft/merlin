//! Argumentos de la línea de comandos, sin dependencias (arranque < 50 ms).

use merlin_domain::SessionId;
use std::path::PathBuf;

pub const USAGE: &str = "uso:
  merlin [--model <id>]            abre la TUI con una sesión nueva en el directorio actual
  merlin --session <id>            abre la TUI en una sesión existente
  merlin run [opciones] <tarea…>   resuelve una tarea en el directorio actual, sin TUI
  merlin sessions                  lista las sesiones (levanta el daemon si no corre)
  merlin melba [opciones]          Melba revisa el cambio de la rama del directorio actual
  merlin project add <ruta>        registra el repo git que contiene <ruta>
  merlin project list              lista los proyectos registrados
  merlin project rm <nombre>       quita un proyecto del registro (sus sesiones quedan)
  merlin config                    muestra la configuración global
  merlin config set <opción> <valor>  la cambia (se aplica sin reiniciar)
  merlin --version
  merlin --help

opciones de run:
  --model <id>        modelo de Gemini (por defecto gemini-4-hydrogen o $MERLIN_MODEL)
  --workspace <dir>   directorio de trabajo (por defecto, el actual)
  --max-steps <n>     llamadas al modelo por turno (por defecto 40)
  --yes, -y           aprueba sin preguntar lo de clase write (editar, shell sin red);
                      lo destructive (shell.net) siempre pregunta

opciones de melba:
  --base <ref>        compara contra <ref> (por defecto la rama base: main o master)
  --focus <texto>     qué debía lograr el cambio (si no, la tarea de --session)
  --session <id>      sesión de origen: recibe el veredicto
  --json              hallazgos en JSON
  sale con 0 sin hallazgos, 1 si rechaza, 2 con observaciones y 3 si no pudo revisar
";

pub const DEFAULT_MODEL: &str = "gemini-4-hydrogen";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Version,
    Help,
    Tui(TuiOpts),
    Run(RunOpts),
    Sessions,
    Project(ProjectCmd),
    Config(Option<(String, String)>),
    Melba(MelbaOpts),
}

/// `merlin melba …`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MelbaOpts {
    pub base: Option<String>,
    pub focus: Option<String>,
    pub session: Option<SessionId>,
    pub json: bool,
}

/// `merlin project …`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectCmd {
    Add(PathBuf),
    List,
    Rm(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TuiOpts {
    pub session: Option<SessionId>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOpts {
    pub prompt: String,
    pub model: Option<String>,
    pub workspace: Option<PathBuf>,
    pub max_steps: Option<u32>,
    pub yes: bool,
}

pub fn parse(argv: &[String]) -> Result<Command, String> {
    let mut it = argv.iter();
    match it.next().map(String::as_str) {
        Some("--version" | "-V") => Ok(Command::Version),
        Some("--help" | "-h" | "help") => Ok(Command::Help),
        None => Ok(Command::Tui(TuiOpts::default())),
        Some("--session" | "--model") => parse_tui(argv.iter()),
        Some("run") => parse_run(it),
        Some("sessions") => match it.next() {
            None => Ok(Command::Sessions),
            Some(a) => Err(format!("sessions no lleva argumentos: {a}")),
        },
        Some("project") => parse_project(it).map(Command::Project),
        Some("melba") => parse_melba(it).map(Command::Melba),
        Some("config") => {
            let rest: Vec<&String> = it.collect();
            match rest.as_slice() {
                [] => Ok(Command::Config(None)),
                [set, key, value] if set.as_str() == "set" => {
                    Ok(Command::Config(Some(((*key).clone(), (*value).clone()))))
                }
                _ => Err("uso: merlin config  o  merlin config set <opción> <valor>".into()),
            }
        }
        Some(other) => Err(format!("comando desconocido: {other}")),
    }
}

fn parse_project<'a>(mut it: impl Iterator<Item = &'a String>) -> Result<ProjectCmd, String> {
    let cmd = match (it.next().map(String::as_str), it.next()) {
        (Some("add"), Some(path)) => ProjectCmd::Add(PathBuf::from(path)),
        (Some("add"), None) => return Err("falta la ruta: merlin project add <ruta>".into()),
        (Some("list" | "ls"), None) => ProjectCmd::List,
        (Some("rm"), Some(name)) => ProjectCmd::Rm(name.clone()),
        (Some("rm"), None) => return Err("falta el nombre: merlin project rm <nombre>".into()),
        (None, _) => return Err("project necesita un subcomando: add, list o rm".into()),
        (Some(sub @ ("list" | "ls")), Some(extra)) => {
            return Err(format!("project {sub}: argumento de más: {extra}"));
        }
        (Some(other), _) => return Err(format!("project: subcomando desconocido: {other}")),
    };
    match it.next() {
        Some(extra) => Err(format!("argumento de más: {extra}")),
        None => Ok(cmd),
    }
}

fn parse_melba<'a>(mut it: impl Iterator<Item = &'a String>) -> Result<MelbaOpts, String> {
    let mut opts = MelbaOpts::default();
    while let Some(a) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} necesita un valor"))
        };
        match a.as_str() {
            "--base" => opts.base = Some(value("--base")?),
            "--focus" => opts.focus = Some(value("--focus")?),
            "--json" => opts.json = true,
            "--session" => {
                let v = value("--session")?;
                let id = v
                    .parse()
                    .map_err(|_| format!("--session espera un id de sesión, no {v:?}"))?;
                opts.session = Some(id);
            }
            other => return Err(format!("melba: opción desconocida: {other}")),
        }
    }
    Ok(opts)
}

fn parse_tui<'a>(mut it: impl Iterator<Item = &'a String>) -> Result<Command, String> {
    let mut opts = TuiOpts::default();
    while let Some(a) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} necesita un valor"))
        };
        match a.as_str() {
            "--model" => opts.model = Some(value("--model")?),
            "--session" => {
                let v = value("--session")?;
                let id = v
                    .parse()
                    .map_err(|_| format!("--session espera un id de sesión, no {v:?}"))?;
                opts.session = Some(id);
            }
            other => return Err(format!("opción desconocida: {other}")),
        }
    }
    if opts.session.is_some() && opts.model.is_some() {
        return Err("--model solo vale para una sesión nueva".into());
    }
    Ok(Command::Tui(opts))
}

fn parse_run<'a>(mut it: impl Iterator<Item = &'a String>) -> Result<Command, String> {
    let mut opts = RunOpts {
        prompt: String::new(),
        model: None,
        workspace: None,
        max_steps: None,
        yes: false,
    };
    let mut words: Vec<&str> = Vec::new();
    let mut rest_is_prompt = false;
    while let Some(a) = it.next() {
        if rest_is_prompt {
            words.push(a);
            continue;
        }
        let mut value = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} necesita un valor"))
        };
        match a.as_str() {
            "--" => rest_is_prompt = true,
            "--yes" | "-y" => opts.yes = true,
            "--model" => opts.model = Some(value("--model")?),
            "--workspace" => opts.workspace = Some(PathBuf::from(value("--workspace")?)),
            "--max-steps" => {
                let v = value("--max-steps")?;
                let n: u32 = v
                    .parse()
                    .map_err(|_| format!("--max-steps espera un número, no {v:?}"))?;
                if n == 0 {
                    return Err("--max-steps debe ser mayor que 0".into());
                }
                opts.max_steps = Some(n);
            }
            flag if flag.starts_with('-') && flag.len() > 1 => {
                return Err(format!("opción desconocida: {flag}"));
            }
            word => words.push(word),
        }
    }
    opts.prompt = words.join(" ").trim().to_owned();
    if opts.prompt.is_empty() {
        return Err("falta la tarea: merlin run \"…\"".into());
    }
    Ok(Command::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Command, String> {
        parse(&args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
    }

    fn run_opts(args: &[&str]) -> RunOpts {
        match p(args) {
            Ok(Command::Run(o)) => Some(o),
            _ => None,
        }
        .expect("debía ser run")
    }

    #[test]
    fn version_y_ayuda() {
        assert_eq!(p(&["--version"]), Ok(Command::Version));
        assert_eq!(p(&["--help"]), Ok(Command::Help));
        assert!(p(&["nada"]).is_err());
        assert_eq!(p(&["sessions"]), Ok(Command::Sessions));
        assert!(p(&["sessions", "x"]).is_err());
    }

    #[test]
    fn config_muestra_o_cambia() {
        assert_eq!(p(&["config"]), Ok(Command::Config(None)));
        assert_eq!(
            p(&["config", "set", "max-agents", "5"]),
            Ok(Command::Config(Some(("max-agents".into(), "5".into()))))
        );
        assert!(p(&["config", "set", "max-agents"]).is_err());
        assert!(p(&["config", "max-agents", "5"]).is_err());
    }

    #[test]
    fn subcomandos_de_project() {
        assert_eq!(
            p(&["project", "add", "../pagos"]),
            Ok(Command::Project(ProjectCmd::Add("../pagos".into())))
        );
        assert_eq!(
            p(&["project", "list"]),
            Ok(Command::Project(ProjectCmd::List))
        );
        assert_eq!(
            p(&["project", "rm", "pagos"]),
            Ok(Command::Project(ProjectCmd::Rm("pagos".into())))
        );
        for bad in [
            &["project"][..],
            &["project", "add"],
            &["project", "rm"],
            &["project", "list", "x"],
            &["project", "add", "a", "b"],
            &["project", "borra", "x"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn run_con_opciones_y_tarea_en_varias_palabras() {
        let o = run_opts(&[
            "run",
            "-y",
            "--model",
            "gemini-4-neon",
            "arregla",
            "el",
            "test",
        ]);
        assert_eq!(o.prompt, "arregla el test");
        assert_eq!(o.model.as_deref(), Some("gemini-4-neon"));
        assert!(o.yes);
    }

    #[test]
    fn doble_guion_deja_pasar_palabras_con_guion() {
        let o = run_opts(&["run", "--", "--explica", "-v"]);
        assert_eq!(o.prompt, "--explica -v");
    }

    #[test]
    fn sin_argumentos_abre_la_tui() {
        assert_eq!(p(&[]), Ok(Command::Tui(TuiOpts::default())));
        let id = "01JF0000000000000000000000";
        assert_eq!(
            p(&["--session", id]),
            Ok(Command::Tui(TuiOpts {
                session: Some(id.parse().expect("id")),
                model: None
            }))
        );
        assert_eq!(
            p(&["--model", "m"]),
            Ok(Command::Tui(TuiOpts {
                session: None,
                model: Some("m".into())
            }))
        );
        assert!(p(&["--session"]).is_err());
        assert!(p(&["--session", "no-es-un-id"]).is_err());
        assert!(p(&["--session", id, "--model", "m"]).is_err());
    }

    #[test]
    fn melba_con_y_sin_opciones() {
        assert_eq!(p(&["melba"]), Ok(Command::Melba(MelbaOpts::default())));
        let id = "01JF0000000000000000000000";
        assert_eq!(
            p(&[
                "melba",
                "--base",
                "dev",
                "--focus",
                "no cobrar dos veces",
                "--json",
                "--session",
                id
            ]),
            Ok(Command::Melba(MelbaOpts {
                base: Some("dev".into()),
                focus: Some("no cobrar dos veces".into()),
                session: Some(id.parse().expect("id")),
                json: true,
            }))
        );
        assert!(p(&["melba", "--base"]).is_err());
        assert!(p(&["melba", "--session", "x"]).is_err());
        assert!(p(&["melba", "algo"]).is_err());
    }

    #[test]
    fn errores_de_uso() {
        assert!(p(&["run"]).is_err());
        assert!(p(&["run", "--model"]).is_err());
        assert!(p(&["run", "--max-steps", "0", "x"]).is_err());
        assert!(p(&["run", "--max-steps", "muchos", "x"]).is_err());
        assert!(p(&["run", "--rapido", "x"]).is_err());
    }
}
