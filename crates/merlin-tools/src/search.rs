//! `grep` y `glob`: recorren el workspace respetando `.gitignore` y sin seguir
//! symlinks (un symlink hacia fuera nunca se lee).

use crate::args::{GlobArgs, GrepArgs};
use crate::fs::is_binary;
use crate::output::{blocking, finish, floor_char_boundary, tool_error};
use globset::{GlobBuilder, GlobMatcher};
use merlin_ports::{Access, ArtifactStore, PortError, Sandbox, ToolContext, ToolOutput};
use regex::{Regex, RegexBuilder};
use std::path::{Path, PathBuf};

const DEFAULT_MAX_RESULTS: usize = 200;
const MAX_GLOB_RESULTS: usize = 1000;
/// Una línea larga (minificados) se recorta en el resultado.
const MAX_LINE_BYTES: usize = 300;
/// Archivos más grandes se saltan en grep.
const MAX_GREP_FILE_BYTES: u64 = 10 * 1024 * 1024;

fn glob_matcher(pattern: &str) -> Result<GlobMatcher, PortError> {
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map(|g| g.compile_matcher())
        .map_err(|e| PortError::Invalid(format!("glob inválido `{pattern}`: {e}")))
}

/// Archivos regulares bajo `root` (no symlinks), con su ruta relativa a `base`.
fn walk(root: &Path, base: &Path) -> impl Iterator<Item = (PathBuf, String)> {
    let base = base.to_path_buf();
    ignore::WalkBuilder::new(root)
        .follow_links(false)
        // .gitignore vale aunque el workspace no sea (todavía) un repo git.
        .require_git(false)
        .build()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .map(move |e| {
            let rel = e
                .path()
                .strip_prefix(&base)
                .unwrap_or(e.path())
                .to_string_lossy()
                .into_owned();
            (e.path().to_path_buf(), rel)
        })
}

pub(crate) async fn grep<S: Sandbox, A: ArtifactStore>(
    sb: &S,
    artifacts: &A,
    ctx: ToolContext<'_>,
    args: GrepArgs,
) -> Result<ToolOutput, PortError> {
    let workspace = sb.resolve(".", Access::Read)?;
    let root = sb.resolve(args.path.as_deref().unwrap_or("."), Access::Read)?;
    let regex = RegexBuilder::new(&args.pattern)
        .case_insensitive(args.case_insensitive)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| PortError::Invalid(format!("regex inválida: {e}")))?;
    let filter = args.glob.as_deref().map(glob_matcher).transpose()?;
    let max = args.max_results.unwrap_or(DEFAULT_MAX_RESULTS).max(1);
    if !root.exists() {
        return Ok(tool_error(format!(
            "{} no existe",
            args.path.as_deref().unwrap_or(".")
        )));
    }
    let text =
        blocking(move || grep_files(&root, &workspace, &regex, filter.as_ref(), max)).await?;
    finish(artifacts, "grep", ctx.head_bytes, text, false).await
}

fn grep_files(
    root: &Path,
    workspace: &Path,
    regex: &Regex,
    filter: Option<&GlobMatcher>,
    max: usize,
) -> String {
    let mut out = String::new();
    let mut hits = 0usize;
    for (path, rel) in walk(root, workspace) {
        if filter.is_some_and(|g| !g.is_match(&rel)) {
            continue;
        }
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_GREP_FILE_BYTES) {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if is_binary(&bytes) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        for (i, line) in text.lines().enumerate() {
            if !regex.is_match(line) {
                continue;
            }
            if hits == max {
                out.push_str(&format!(
                    "[… se cortó en {max} coincidencias; acota con path, glob o max_results]"
                ));
                return out;
            }
            hits += 1;
            let cut = floor_char_boundary(line, MAX_LINE_BYTES);
            let more = if cut < line.len() { " […]" } else { "" };
            let shown = line.get(..cut).unwrap_or_default();
            out.push_str(&format!("{rel}:{}:{shown}{more}\n", i + 1));
        }
    }
    if hits == 0 {
        "sin coincidencias".into()
    } else {
        out
    }
}

pub(crate) async fn glob<S: Sandbox, A: ArtifactStore>(
    sb: &S,
    artifacts: &A,
    ctx: ToolContext<'_>,
    args: GlobArgs,
) -> Result<ToolOutput, PortError> {
    let workspace = sb.resolve(".", Access::Read)?;
    let root = sb.resolve(args.path.as_deref().unwrap_or("."), Access::Read)?;
    let matcher = glob_matcher(&args.pattern)?;
    if !root.is_dir() {
        return Ok(tool_error(format!(
            "{} no es un directorio",
            args.path.as_deref().unwrap_or(".")
        )));
    }
    let text = blocking(move || {
        let mut found: Vec<String> = walk(&root, &root)
            .filter(|(_, rel)| matcher.is_match(rel))
            .map(|(path, _)| {
                path.strip_prefix(&workspace)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        found.sort();
        let total = found.len();
        found.truncate(MAX_GLOB_RESULTS);
        let mut out = found.join("\n");
        if total == 0 {
            out = "sin coincidencias".into();
        } else if total > MAX_GLOB_RESULTS {
            out.push_str(&format!(
                "\n[… {} archivos más; acota el patrón]",
                total - MAX_GLOB_RESULTS
            ));
        }
        out
    })
    .await?;
    finish(artifacts, "glob", ctx.head_bytes, text, false).await
}
