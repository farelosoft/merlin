//! El modo simple (ADR-0016): cada tool contada con una frase en español,
//! escrita por merlin y sin modelo de por medio. Son presentación: viven en
//! la TUI, y el daemon y el protocolo no cambian por ellas.
//!
//! Cada tool nueva trae su frase; un test falla si una del registro no la
//! tiene. Una tool sin frase (de un conector futuro) muestra su nombre.

use super::transcript::ToolCard;

/// En qué momento se cuenta la tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// Terminó: «Leyó src/main.rs».
    Done,
    /// Corre ahora: «Está leyendo src/main.rs».
    Running,
    /// Lo que quiere hacer, para pedir permiso: «leer src/main.rs».
    Want,
}

/// Las tres formas de una tool conocida.
struct Forms {
    done: String,
    running: String,
    want: String,
}

/// La frase de la tool de `c` en la forma pedida; `None` si la tool no
/// tiene frase.
pub fn phrase(c: &ToolCard, form: Form) -> Option<String> {
    let f = forms(&c.tool, &c.args_json, &c.paths)?;
    Some(match form {
        Form::Done => f.done,
        Form::Running => f.running,
        Form::Want => f.want,
    })
}

/// La tool tiene frase.
#[cfg(test)]
pub fn known(tool: &str) -> bool {
    forms(tool, "{}", &[]).is_some()
}

/// Las lecturas se agrupan: «Leyó 4 archivos».
pub fn groupable(tool: &str) -> bool {
    tool == "fs.read"
}

pub fn group(n: usize, running: bool) -> String {
    if running {
        format!("Está leyendo {n} archivos")
    } else {
        format!("Leyó {n} archivos")
    }
}

fn forms(tool: &str, args_json: &str, paths: &[String]) -> Option<Forms> {
    let args: serde_json::Value = serde_json::from_str(args_json).unwrap_or_default();
    let field = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or_default();
    let path = paths
        .first()
        .map_or_else(|| field("path").to_owned(), Clone::clone);
    let lines = |s: &str| s.lines().count();
    let three = |done: String, running: String, want: String| Forms {
        done,
        running,
        want,
    };
    Some(match tool {
        "fs.read" => three(
            format!("Leyó {path}"),
            format!("Está leyendo {path}"),
            format!("leer {path}"),
        ),
        "code.outline" => three(
            format!("Miró el esqueleto de {path}"),
            format!("Está mirando el esqueleto de {path}"),
            format!("ver el esqueleto de {path}"),
        ),
        "git.commit" => three(
            format!("Hizo un commit: {}", field("summary")),
            "Está haciendo un commit".into(),
            format!("hacer un commit: {}", field("summary")),
        ),
        "pr.open" => three(
            format!("Publicó la rama y el PR: {}", field("summary")),
            "Está publicando la rama".into(),
            format!("publicar la rama y abrir el PR: {}", field("summary")),
        ),
        "fs.write" => {
            let n = lines(field("content"));
            three(
                format!("Creó {path} (+{n} {})", plural(n, "línea", "líneas")),
                format!("Está escribiendo {path}"),
                format!("escribir {path} (+{n} {})", plural(n, "línea", "líneas")),
            )
        }
        "fs.edit" => {
            let (add, del) = (lines(field("new_string")), lines(field("old_string")));
            three(
                format!("Editó {path} (+{add} −{del})"),
                format!("Está editando {path}"),
                format!("editar {path} (+{add} −{del})"),
            )
        }
        "grep" => {
            let p = clip(field("pattern"));
            three(
                format!("Buscó «{p}»"),
                format!("Está buscando «{p}»"),
                format!("buscar «{p}»"),
            )
        }
        "glob" => {
            let p = clip(field("pattern"));
            three(
                format!("Listó los archivos «{p}»"),
                format!("Está listando los archivos «{p}»"),
                format!("listar los archivos «{p}»"),
            )
        }
        "shell" => {
            let cmd = clip(field("command"));
            three(
                format!("Corrió: {cmd}"),
                format!("Está corriendo: {cmd}"),
                format!("correr: {cmd}"),
            )
        }
        "shell.net" => {
            let cmd = clip(field("command"));
            three(
                format!("Corrió con internet: {cmd}"),
                format!("Está corriendo con internet: {cmd}"),
                format!("correr con internet: {cmd}"),
            )
        }
        "artifact.read" => three(
            "Leyó una salida guardada".into(),
            "Está leyendo una salida guardada".into(),
            "leer una salida guardada".into(),
        ),
        _ => return None,
    })
}

fn plural<'a>(n: usize, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 { one } else { many }
}

/// Una línea, corta.
fn clip(s: &str) -> String {
    const MAX: usize = 60;
    let one = s.replace('\n', " ⏎ ");
    if one.chars().count() <= MAX {
        return one;
    }
    let cut: String = one.chars().take(MAX).collect();
    format!("{cut}…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_tools::Builtin;

    #[test]
    fn cada_tool_del_registro_tiene_su_frase() {
        for b in Builtin::ALL {
            assert!(
                known(b.name()),
                "{} no tiene frase en el modo simple",
                b.name()
            );
        }
        assert!(
            !known("jira.crear"),
            "una tool desconocida no inventa frase"
        );
    }

    #[test]
    fn frases_en_espanol_simple() {
        let f = |tool: &str, args: &str, path: &str| {
            forms(tool, args, &[path.to_owned()]).map(|f| (f.done, f.running, f.want))
        };
        let w = f("fs.write", r#"{"content":"a\nb\nc"}"#, "src/auth.rs").expect("frase");
        assert_eq!(w.0, "Creó src/auth.rs (+3 líneas)");
        let s = f("shell", r#"{"command":"cargo test"}"#, "").expect("frase");
        assert_eq!(s.1, "Está corriendo: cargo test");
        assert_eq!(s.2, "correr: cargo test");
        let e = f(
            "fs.edit",
            r#"{"old_string":"x","new_string":"y\nz"}"#,
            "a.rs",
        )
        .expect("frase");
        assert_eq!(e.0, "Editó a.rs (+2 −1)");
        assert_eq!(group(4, false), "Leyó 4 archivos");
    }
}
