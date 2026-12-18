//! Argumentos de la línea de comandos, sin dependencias (arranque < 50 ms).

use merlin_domain::SessionId;
use std::path::PathBuf;

pub const USAGE: &str = "uso:
  merlin [--model <id>]            abre la TUI con una sesión nueva en el directorio actual
  merlin --session <id>            abre la TUI en una sesión existente
  merlin run [opciones] <tarea…>   resuelve una tarea en el directorio actual, sin TUI
  merlin run --issue <n> [tarea…]  trabaja el issue <n> del repo en su propia rama
  merlin sessions                  lista las sesiones (levanta el daemon si no corre)
  merlin melba [opciones]          Melba revisa el cambio de la rama del directorio actual
  merlin refine #N #M …            sesión de refinamiento: acuerda los criterios de esas HU, de una
  merlin refine --parent #F        en una, y las deja refinadas (o las hijas sin refinar de #F);
                                   solo lectura, no construye nada (--model <id> para el modelo)
  merlin project add <ruta>        registra el repo git que contiene <ruta>
  merlin project list              lista los proyectos registrados
  merlin project rm <nombre>       quita un proyecto del registro (sus sesiones quedan)
  merlin usage [opciones]          consumo y costo por día, sesión, proyecto, modelo o rol
  merlin prices                    precios vigentes y modelos usados sin precio
  merlin prices set <proveedor> <modelo> --input <US$> --output <US$> [opciones]
                                   agrega una versión de precio (US$ por millón de tokens)
  merlin prices free <proveedor> <modelo>
                                   marca un modelo como gratis (precio 0)
  merlin github connect            conecta tu cuenta de GitHub (token en el llavero)
  merlin github status             dice con qué cuenta y en qué repo
  merlin github forget             borra el token del llavero
  merlin github refine <lote.json> [--dry-run]
                                   deja refinadas las HU del lote (ADR-0023): criterios,
                                   marca, etiqueta `refinada` y estado *Lista*
  merlin manolo [modo]             Manolo en tu terminal, sin modelo: cada tecla le manda una señal
                                   (modo: auto, graficos, bloques o apagado)
  merlin init [opciones]           elige la convención de ramas, commits y PR del repo
                                   (--preset <merlin|conventional|simple>, --describe \"<texto>\",
                                    --issue <n> para el ejemplo, --yes guarda sin preguntar)
  merlin model [--refresh]         lista los modelos de cada proveedor (el actual con *)
  merlin model <proveedor/modelo>  lo deja como el de las sesiones nuevas
  merlin config                    muestra la configuración global
  merlin config set <opción> <valor>  la cambia (se aplica sin reiniciar)
  merlin --version
  merlin --help

opciones de run:
  --model <id>        proveedor/modelo, p. ej. groq/openai/gpt-oss-120b
                      (por defecto, model.default, $MERLIN_MODEL o gemini/gemini-4-hydrogen)
  --workspace <dir>   directorio de trabajo (por defecto, el actual)
  --max-steps <n>     llamadas al modelo por turno (por defecto 40)
  --yes, -y           aprueba sin preguntar lo de clase write (editar, shell sin red);
                      lo destructive (shell.net) siempre pregunta
  --issue <n>         empieza desde el issue <n> de GitHub: exige la carpeta limpia,
                      crea la rama con la plantilla del proyecto y le pasa el issue
  --type <tipo>       tipo de la rama del issue (feat, fix, docs…; si no, se deduce)

opciones de github connect:
  --from-gh           importa el token de `gh auth token` sin preguntar
  --stdin             lee el token de la entrada estándar (scripts)

lote de github refine (JSON; el repo es el `origin` del directorio actual):
  {\"por\": \"fabio\", \"fecha\": \"AAAA-MM-DD\" (opcional, hoy),
   \"hu\": {\"244\": {\"criterios\": [\"…\"], \"decisiones\": [\"…\"], \"alcance\": \"…\"}}}
  --dry-run           muestra los cuerpos y no sube nada

opciones de melba:
  --base <ref>        compara contra <ref> (por defecto la rama base: main o master)
  --focus <texto>     qué debía lograr el cambio (si no, la tarea de --session)
  --session <id>      sesión de origen: recibe el veredicto
  --json              hallazgos en JSON
  sale con 0 sin hallazgos, 1 si rechaza, 2 con observaciones y 3 si no pudo revisar

opciones de usage:
  --today | --week | --month | --since <AAAA-MM-DD>   período (por defecto, 7 días)
  --by day|session|project|model|role                 agrupación (por defecto, day)
  --session <id>      detalle por paso de una sesión
  --rebuild           rehace el consumo desde los eventos
  --json              en JSON

opciones de prices set:
  --cache-read <US$>  --cache-write <US$>   (por defecto, 0 y el de entrada)
  --from <AAAA-MM-DD> vale desde esa fecha (por defecto, hoy; el primer precio
                      de un modelo vale también para lo ya usado)
  --above <tokens>    tramo: para entradas de al menos esos tokens
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Version,
    Help,
    Tui(TuiOpts),
    Run(RunOpts),
    Sessions,
    Project(ProjectCmd),
    Github(GithubCmd),
    Config(Option<(String, String)>),
    Melba(MelbaOpts),
    Refine(RefineOpts),
    Usage(UsageOpts),
    Prices(Option<PriceSet>),
    Model(crate::models::ModelOpts),
    Init(crate::init::InitOpts),
    /// `merlin manolo [modo]`: Manolo en la terminal, sin modelo.
    Manolo(merlin_domain::settings::ManoloMode),
}

/// `merlin usage …`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageOpts {
    /// Días hacia atrás desde hoy (0 = hoy); `None` con `since`.
    pub days: Option<u32>,
    pub since: Option<String>,
    pub by: String,
    pub session: Option<SessionId>,
    pub rebuild: bool,
    pub json: bool,
}

/// `merlin prices set …`: los montos tal como se escribieron.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PriceSet {
    pub provider: String,
    pub model: String,
    pub input: String,
    pub output: String,
    pub cache_read: Option<String>,
    pub cache_write: Option<String>,
    pub from: Option<String>,
    pub above: Option<u64>,
}

/// `merlin refine …` (ADR-0023 §0, #249).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RefineOpts {
    pub issues: Vec<u64>,
    pub parent: Option<u64>,
    pub model: Option<String>,
}

/// `merlin melba …`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MelbaOpts {
    pub base: Option<String>,
    pub focus: Option<String>,
    pub session: Option<SessionId>,
    pub json: bool,
}

/// `merlin github …` (ADR-0021).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GithubCmd {
    Connect {
        from_gh: bool,
        stdin: bool,
    },
    Status,
    Forget,
    /// Dejar refinadas las HU de un lote (ADR-0023 §0).
    Refine {
        lote: PathBuf,
        dry_run: bool,
    },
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
    /// Empezar desde este issue (ADR-0021 §7); la tarea, si hay, se suma.
    pub issue: Option<u64>,
    /// `{type}` de la rama del issue.
    pub kind: Option<String>,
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
        Some("github") => parse_github(it).map(Command::Github),
        Some("melba") => parse_melba(it).map(Command::Melba),
        Some("refine") => parse_refine(it).map(Command::Refine),
        Some("usage") => parse_usage(it).map(Command::Usage),
        Some("prices") => parse_prices(it).map(Command::Prices),
        Some("manolo") => {
            use merlin_domain::settings::ManoloMode;
            let rest: Vec<&String> = it.collect();
            match rest.as_slice() {
                [] => Ok(Command::Manolo(ManoloMode::Auto)),
                [m] => ManoloMode::parse(m).map(Command::Manolo).ok_or_else(|| {
                    format!("merlin manolo [auto|graficos|bloques|apagado], no {m:?}")
                }),
                _ => Err("uso: merlin manolo [auto|graficos|bloques|apagado]".into()),
            }
        }
        Some("init") => crate::init::parse(it).map(Command::Init),
        Some("model") => {
            let mut opts = crate::models::ModelOpts::default();
            for a in it {
                match a.as_str() {
                    "--refresh" => opts.refresh = true,
                    s if !s.starts_with('-') && opts.set.is_none() => opts.set = Some(s.to_owned()),
                    other => {
                        return Err(format!(
                            "uso: merlin model [--refresh]  o  merlin model <proveedor/modelo>; no entiendo {other:?}"
                        ));
                    }
                }
            }
            Ok(Command::Model(opts))
        }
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

fn parse_usage<'a>(mut it: impl Iterator<Item = &'a String>) -> Result<UsageOpts, String> {
    let mut o = UsageOpts {
        days: Some(6),
        by: "day".into(),
        ..UsageOpts::default()
    };
    while let Some(a) = it.next() {
        let mut value = |flag: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{flag} necesita un valor"))
        };
        match a.as_str() {
            "--today" => o.days = Some(0),
            "--week" => o.days = Some(6),
            "--month" => o.days = Some(29),
            "--since" => {
                o.since = Some(value("--since")?);
                o.days = None;
            }
            "--by" => {
                let by = value("--by")?;
                if !["day", "session", "project", "model", "role"].contains(&by.as_str()) {
                    return Err(format!(
                        "--by {by}: se espera day, session, project, model o role"
                    ));
                }
                o.by = by;
            }
            "--session" => {
                let id = value("--session")?;
                o.session = Some(
                    id.parse()
                        .map_err(|_| format!("id de sesión inválido: {id}"))?,
                );
            }
            "--rebuild" => o.rebuild = true,
            "--json" => o.json = true,
            other => return Err(format!("usage: opción desconocida: {other}")),
        }
    }
    Ok(o)
}

fn parse_prices<'a>(mut it: impl Iterator<Item = &'a String>) -> Result<Option<PriceSet>, String> {
    match it.next().map(String::as_str) {
        None => return Ok(None),
        Some("set") => {}
        Some("free") => {
            let (Some(provider), Some(model), None) = (it.next(), it.next(), it.next()) else {
                return Err("uso: merlin prices free <proveedor> <modelo>".into());
            };
            return Ok(Some(PriceSet {
                provider: provider.clone(),
                model: model.clone(),
                input: "0".into(),
                output: "0".into(),
                ..PriceSet::default()
            }));
        }
        Some(other) => return Err(format!("prices: subcomando desconocido: {other}")),
    }
    let (Some(provider), Some(model)) = (it.next(), it.next()) else {
        return Err(
            "uso: merlin prices set <proveedor> <modelo> --input <US$> --output <US$>".into(),
        );
    };
    let mut p = PriceSet {
        provider: provider.clone(),
        model: model.clone(),
        ..PriceSet::default()
    };
    while let Some(a) = it.next() {
        let v = it
            .next()
            .cloned()
            .ok_or_else(|| format!("{a} necesita un valor"))?;
        match a.as_str() {
            "--input" => p.input = v,
            "--output" => p.output = v,
            "--cache-read" => p.cache_read = Some(v),
            "--cache-write" => p.cache_write = Some(v),
            "--from" => p.from = Some(v),
            "--above" => {
                p.above = Some(
                    v.parse()
                        .map_err(|_| format!("--above {v}: se espera un número de tokens"))?,
                )
            }
            other => return Err(format!("prices set: opción desconocida: {other}")),
        }
    }
    if p.input.is_empty() || p.output.is_empty() {
        return Err("prices set necesita --input y --output (US$ por millón de tokens)".into());
    }
    Ok(Some(p))
}

fn parse_refine<'a>(mut it: impl Iterator<Item = &'a String>) -> Result<RefineOpts, String> {
    let number = |s: &str| -> Result<u64, String> {
        s.trim_start_matches('#')
            .parse()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("refine: «{s}» no es un número de issue"))
    };
    let mut o = RefineOpts::default();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--parent" => {
                let v = it.next().ok_or("refine: --parent necesita un issue")?;
                o.parent = Some(number(v)?);
            }
            "--model" => o.model = Some(it.next().ok_or("refine: --model necesita un id")?.clone()),
            s if s.starts_with("--") => return Err(format!("refine: opción desconocida: {s}")),
            s => o.issues.push(number(s)?),
        }
    }
    if o.issues.is_empty() && o.parent.is_none() {
        return Err("refine necesita HU (#N #M …) o --parent #F".into());
    }
    Ok(o)
}

fn parse_github<'a>(mut it: impl Iterator<Item = &'a String>) -> Result<GithubCmd, String> {
    let cmd = match it.next().map(String::as_str) {
        Some("connect") => {
            let (mut from_gh, mut stdin) = (false, false);
            for a in it.by_ref() {
                match a.as_str() {
                    "--from-gh" => from_gh = true,
                    "--stdin" => stdin = true,
                    other => return Err(format!("github connect: opción desconocida: {other}")),
                }
            }
            if from_gh && stdin {
                return Err("github connect: --from-gh o --stdin, no los dos".into());
            }
            GithubCmd::Connect { from_gh, stdin }
        }
        Some("status") => GithubCmd::Status,
        Some("forget") => GithubCmd::Forget,
        Some("refine") => {
            let (mut lote, mut dry_run) = (None, false);
            for a in it.by_ref() {
                match a.as_str() {
                    "--dry-run" => dry_run = true,
                    o if o.starts_with('-') => {
                        return Err(format!("github refine: opción desconocida: {o}"));
                    }
                    path if lote.is_none() => lote = Some(PathBuf::from(path)),
                    extra => return Err(format!("argumento de más: {extra}")),
                }
            }
            let lote =
                lote.ok_or("github refine necesita el lote: merlin github refine <lote.json>")?;
            GithubCmd::Refine { lote, dry_run }
        }
        None => {
            return Err("github necesita un subcomando: connect, status, forget o refine".into());
        }
        Some(other) => return Err(format!("github: subcomando desconocido: {other}")),
    };
    match it.next() {
        Some(extra) => Err(format!("argumento de más: {extra}")),
        None => Ok(cmd),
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
        issue: None,
        kind: None,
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
            "--issue" => {
                let v = value("--issue")?;
                let n: u64 = v
                    .trim_start_matches('#')
                    .parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| format!("--issue espera un número, no {v:?}"))?;
                opts.issue = Some(n);
            }
            "--type" => opts.kind = Some(value("--type")?),
            flag if flag.starts_with('-') && flag.len() > 1 => {
                return Err(format!("opción desconocida: {flag}"));
            }
            word => words.push(word),
        }
    }
    opts.prompt = words.join(" ").trim().to_owned();
    if opts.kind.is_some() && opts.issue.is_none() {
        return Err("--type solo vale con --issue".into());
    }
    if opts.prompt.is_empty() && opts.issue.is_none() {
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
        assert_eq!(
            p(&["manolo"]),
            Ok(Command::Manolo(merlin_domain::settings::ManoloMode::Auto))
        );
        assert_eq!(
            p(&["manolo", "bloques"]),
            Ok(Command::Manolo(merlin_domain::settings::ManoloMode::Blocks))
        );
        assert!(p(&["manolo", "sixel"]).is_err());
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
    #[test]
    fn usage_y_prices() {
        let p = |a: &[&str]| parse(&a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        assert_eq!(
            p(&["usage"]),
            Ok(Command::Usage(UsageOpts {
                days: Some(6),
                by: "day".into(),
                ..UsageOpts::default()
            }))
        );
        assert!(matches!(
            p(&["usage", "--month", "--by", "role", "--json"]),
            Ok(Command::Usage(UsageOpts { days: Some(29), json: true, ref by, .. })) if by == "role"
        ));
        assert!(matches!(
            p(&["usage", "--since", "2026-12-01"]),
            Ok(Command::Usage(UsageOpts {
                days: None,
                since: Some(_),
                ..
            }))
        ));
        assert!(p(&["usage", "--by", "hora"]).is_err());
        assert_eq!(p(&["prices"]), Ok(Command::Prices(None)));
        assert!(matches!(
            p(&[
                "prices", "set", "gemini", "m", "--input", "1,5", "--output", "7,5", "--above",
                "200000"
            ]),
            Ok(Command::Prices(Some(PriceSet {
                above: Some(200_000),
                ..
            })))
        ));
        assert!(p(&["prices", "set", "gemini", "m", "--input", "1"]).is_err());
        // #213: un modelo gratis en una línea.
        assert!(matches!(
            p(&["prices", "free", "groq", "openai/gpt-oss-120b"]),
            Ok(Command::Prices(Some(PriceSet { ref input, ref output, .. })))
                if input == "0" && output == "0"
        ));
        assert!(p(&["prices", "free", "groq"]).is_err());
    }

    #[test]
    fn subcomandos_de_github() {
        let v = |a: &[&str]| parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            v(&["github", "connect"]),
            Ok(Command::Github(GithubCmd::Connect {
                from_gh: false,
                stdin: false
            }))
        );
        assert_eq!(
            v(&["github", "connect", "--from-gh"]),
            Ok(Command::Github(GithubCmd::Connect {
                from_gh: true,
                stdin: false
            }))
        );
        assert_eq!(
            v(&["github", "status"]),
            Ok(Command::Github(GithubCmd::Status))
        );
        assert_eq!(
            v(&["github", "forget"]),
            Ok(Command::Github(GithubCmd::Forget))
        );
        assert_eq!(
            p(&["github", "refine", "lote.json", "--dry-run"]),
            Ok(Command::Github(GithubCmd::Refine {
                lote: "lote.json".into(),
                dry_run: true
            }))
        );
        assert!(p(&["github", "refine"]).is_err());
        assert_eq!(
            p(&["refine", "#243", "244", "--parent", "#242"]),
            Ok(Command::Refine(RefineOpts {
                issues: vec![243, 244],
                parent: Some(242),
                model: None
            }))
        );
        assert!(p(&["refine"]).is_err());
        assert!(p(&["refine", "#0"]).is_err());
        assert!(p(&["github", "refine", "a.json", "b.json"]).is_err());
        assert!(v(&["github"]).is_err());
        assert!(v(&["github", "connect", "--from-gh", "--stdin"]).is_err());
        assert!(v(&["github", "status", "x"]).is_err());
    }

    #[test]
    fn run_desde_un_issue() {
        let o = run_opts(&["run", "--issue", "#165"]);
        assert_eq!((o.issue, o.prompt.as_str(), o.kind), (Some(165), "", None));
        let o = run_opts(&[
            "run", "--issue", "7", "--type", "fix", "y", "agrega", "tests",
        ]);
        assert_eq!(o.issue, Some(7));
        assert_eq!(o.kind.as_deref(), Some("fix"));
        assert_eq!(o.prompt, "y agrega tests");
        assert!(p(&["run", "--issue", "x"]).is_err());
        assert!(p(&["run", "--issue", "0"]).is_err());
        assert!(
            p(&["run", "--type", "fix", "algo"]).is_err(),
            "--type sin --issue"
        );
        assert!(p(&["run"]).is_err(), "sin tarea ni issue");
    }
}
