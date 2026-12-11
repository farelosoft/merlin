//! Argumentos de cada tool y rutas que tocaría una llamada.

use crate::spec::Builtin;
use merlin_ports::PortError;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::path::{Component, Path};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadArgs {
    pub path: String,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WriteArgs {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditArgs {
    pub path: String,
    pub old_string: String,
    pub new_string: String,
    #[serde(default)]
    pub replace_all: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GrepArgs {
    pub pattern: String,
    pub path: Option<String>,
    pub glob: Option<String>,
    #[serde(default)]
    pub case_insensitive: bool,
    pub max_results: Option<usize>,
    pub max_per_file: Option<usize>,
    /// Solo las rutas con su número de coincidencias.
    #[serde(default)]
    pub files_only: bool,
    /// El patrón es texto, no un regex (#210).
    #[serde(default)]
    pub literal: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GlobArgs {
    pub pattern: String,
    pub path: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ShellArgs {
    pub command: String,
    pub cwd: Option<String>,
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArtifactArgs {
    pub id: String,
    pub offset: Option<u64>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OutlineArgs {
    pub path: String,
}

pub(crate) fn parse<T: DeserializeOwned>(tool: Builtin, json: &str) -> Result<T, PortError> {
    serde_json::from_str(json)
        .map_err(|e| PortError::Invalid(format!("argumentos de {}: {e}", tool.name())))
}

/// Rutas relativas que tocaría la llamada, normalizadas para que la política
/// vea `src/a.rs` y no `./x/../src/a.rs`.
pub(crate) fn paths(tool: Builtin, json: &str) -> Result<Vec<String>, PortError> {
    let raw = match tool {
        Builtin::FsRead => parse::<ReadArgs>(tool, json)?.path,
        Builtin::FsWrite => parse::<WriteArgs>(tool, json)?.path,
        Builtin::FsEdit => parse::<EditArgs>(tool, json)?.path,
        Builtin::CodeOutline => parse::<OutlineArgs>(tool, json)?.path,
        Builtin::Grep => dir(parse::<GrepArgs>(tool, json)?.path),
        Builtin::Glob => dir(parse::<GlobArgs>(tool, json)?.path),
        Builtin::Shell | Builtin::ShellNet => dir(parse::<ShellArgs>(tool, json)?.cwd),
        Builtin::ArtifactRead => {
            parse::<ArtifactArgs>(tool, json)?;
            return Ok(Vec::new());
        }
    };
    Ok(vec![normalize(&raw)])
}

fn dir(p: Option<String>) -> String {
    p.unwrap_or_else(|| ".".into())
}

/// Normalización léxica (sin tocar el disco). Lo que escape de la raíz se deja
/// tal cual: `Sandbox::resolve` lo rechazará al ejecutar.
pub(crate) fn normalize(raw: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for c in Path::new(raw).components() {
        match c {
            Component::Normal(p) => match p.to_str() {
                Some(p) => parts.push(p),
                None => return raw.to_owned(),
            },
            Component::CurDir => {}
            Component::ParentDir => {
                if parts.pop().is_none() {
                    return raw.to_owned();
                }
            }
            Component::RootDir | Component::Prefix(_) => return raw.to_owned(),
        }
    }
    if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normaliza_para_la_politica() {
        assert_eq!(normalize("./x/../src//a.rs"), "src/a.rs");
        assert_eq!(normalize("."), ".");
        assert_eq!(normalize("../fuera"), "../fuera");
        assert_eq!(normalize("/etc/passwd"), "/etc/passwd");
    }

    #[test]
    fn paths_por_tool() {
        let p = |t, j| paths(t, j).expect("paths");
        assert_eq!(p(Builtin::FsRead, r#"{"path":"./a/b.txt"}"#), ["a/b.txt"]);
        assert_eq!(p(Builtin::Grep, r#"{"pattern":"x"}"#), ["."]);
        assert_eq!(
            p(Builtin::Shell, r#"{"command":"ls","cwd":"src"}"#),
            ["src"]
        );
        assert!(p(Builtin::ArtifactRead, r#"{"id":"art-1"}"#).is_empty());
        assert!(matches!(
            paths(Builtin::FsRead, r#"{"path":"a","extra":1}"#),
            Err(PortError::Invalid(_))
        ));
        assert!(matches!(
            paths(Builtin::FsWrite, "no es json"),
            Err(PortError::Invalid(_))
        ));
    }
}
