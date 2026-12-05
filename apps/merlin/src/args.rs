//! Argumentos de la línea de comandos, sin dependencias (arranque < 50 ms).

use std::path::PathBuf;

pub const USAGE: &str = "uso:
  merlin run [opciones] <tarea…>   resuelve una tarea en el directorio actual
  merlin sessions                  lista las sesiones (levanta el daemon si no corre)
  merlin --version
  merlin --help

opciones de run:
  --model <id>        modelo de Gemini (por defecto gemini-4-hydrogen o $MERLIN_MODEL)
  --workspace <dir>   directorio de trabajo (por defecto, el actual)
  --max-steps <n>     llamadas al modelo por turno (por defecto 40)
  --yes, -y           aprueba sin preguntar lo de clase write (editar, shell sin red);
                      lo destructive (shell.net) siempre pregunta
";

pub const DEFAULT_MODEL: &str = "gemini-4-hydrogen";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Version,
    Help,
    Run(RunOpts),
    Sessions,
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
        Some("--help" | "-h" | "help") | None => Ok(Command::Help),
        Some("run") => parse_run(it),
        Some("sessions") => match it.next() {
            None => Ok(Command::Sessions),
            Some(a) => Err(format!("sessions no lleva argumentos: {a}")),
        },
        Some(other) => Err(format!("comando desconocido: {other}")),
    }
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
        assert_eq!(p(&[]), Ok(Command::Help));
        assert!(p(&["nada"]).is_err());
        assert_eq!(p(&["sessions"]), Ok(Command::Sessions));
        assert!(p(&["sessions", "x"]).is_err());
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
    fn errores_de_uso() {
        assert!(p(&["run"]).is_err());
        assert!(p(&["run", "--model"]).is_err());
        assert!(p(&["run", "--max-steps", "0", "x"]).is_err());
        assert!(p(&["run", "--max-steps", "muchos", "x"]).is_err());
        assert!(p(&["run", "--rapido", "x"]).is_err());
    }
}
