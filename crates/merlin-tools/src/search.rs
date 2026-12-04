//! `grep` y `glob` sobre el motor de ripgrep: recorrido en paralelo
//! (`ignore`), búsqueda por buffer con detección de binarios
//! (`grep-searcher` + `grep-regex`). Respetan `.gitignore` y no siguen
//! symlinks: un symlink hacia fuera nunca se lee.
//!
//! Los resultados se ordenan por ruta y línea para que el modelo vea siempre
//! lo mismo ante la misma búsqueda (salvo cuando se corta por límite: entonces
//! el subconjunto depende de qué hilo llegó antes, como en ripgrep).

use crate::args::{GlobArgs, GrepArgs};
use crate::output::{blocking, finish, floor_char_boundary, tool_error};
use globset::{GlobBuilder, GlobMatcher};
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::sinks::Lossy;
use grep_searcher::{BinaryDetection, SearcherBuilder};
use ignore::{WalkBuilder, WalkState};
use merlin_ports::{Access, ArtifactStore, PortError, Sandbox, ToolContext, ToolOutput};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

const DEFAULT_MAX_RESULTS: usize = 200;
const MAX_GLOB_RESULTS: usize = 1000;
/// Una línea larga (minificados) se recorta en el resultado.
const MAX_LINE_BYTES: usize = 300;
/// Archivos más grandes se saltan en grep (logs, dumps, datos).
const MAX_GREP_FILE_BYTES: u64 = 10 * 1024 * 1024;

fn glob_matcher(pattern: &str) -> Result<GlobMatcher, PortError> {
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map(|g| g.compile_matcher())
        .map_err(|e| PortError::Invalid(format!("glob inválido `{pattern}`: {e}")))
}

fn walker(root: &Path) -> WalkBuilder {
    let mut w = WalkBuilder::new(root);
    w.follow_links(false)
        // .gitignore vale aunque el workspace no sea (todavía) un repo git.
        .require_git(false);
    w
}

fn rel_of(path: &Path, base: &Path) -> String {
    path.strip_prefix(base)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

pub(crate) async fn grep<S: Sandbox, A: ArtifactStore>(
    sb: &S,
    artifacts: &A,
    ctx: ToolContext<'_>,
    args: GrepArgs,
) -> Result<ToolOutput, PortError> {
    let workspace = sb.resolve(".", Access::Read)?;
    let root = sb.resolve(args.path.as_deref().unwrap_or("."), Access::Read)?;
    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(args.case_insensitive)
        .size_limit(1 << 20)
        .line_terminator(Some(b'\n'))
        .build(&args.pattern)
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
        blocking(move || grep_files(&root, &workspace, &matcher, filter.as_ref(), max)).await?;
    finish(artifacts, "grep", ctx.head_bytes, text, false).await
}

type FileHits = (String, Vec<(u64, String)>);

fn grep_files(
    root: &Path,
    workspace: &Path,
    matcher: &RegexMatcher,
    filter: Option<&GlobMatcher>,
    max: usize,
) -> String {
    // Cada coincidencia aceptada incrementa `hits`; si llega a pasar de `max`
    // es que hubo más de las que se muestran.
    let hits = AtomicUsize::new(0);
    let found: Mutex<Vec<FileHits>> = Mutex::new(Vec::new());
    walker(root).build_parallel().run(|| {
        let mut searcher = SearcherBuilder::new()
            .binary_detection(BinaryDetection::quit(0))
            .line_number(true)
            .build();
        let (hits, found) = (&hits, &found);
        Box::new(move |entry| {
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                return WalkState::Continue;
            }
            let rel = rel_of(entry.path(), workspace);
            if filter.is_some_and(|g| !g.is_match(&rel)) {
                return WalkState::Continue;
            }
            if entry
                .metadata()
                .is_ok_and(|m| m.len() > MAX_GREP_FILE_BYTES)
            {
                return WalkState::Continue;
            }
            let mut local = Vec::new();
            let _ = searcher.search_path(
                matcher,
                entry.path(),
                Lossy(|line_no, line| {
                    if hits.fetch_add(1, Ordering::Relaxed) >= max {
                        return Ok(false);
                    }
                    let line = line.trim_end_matches(['\n', '\r']);
                    let cut = floor_char_boundary(line, MAX_LINE_BYTES);
                    let more = if cut < line.len() { " […]" } else { "" };
                    local.push((line_no, format!("{}{more}", &line[..cut])));
                    Ok(true)
                }),
            );
            if !local.is_empty()
                && let Ok(mut f) = found.lock()
            {
                f.push((rel, local));
            }
            if hits.load(Ordering::Relaxed) > max {
                WalkState::Quit
            } else {
                WalkState::Continue
            }
        })
    });

    let mut found = found.into_inner().unwrap_or_default();
    if found.is_empty() {
        return "sin coincidencias".into();
    }
    found.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut out = String::new();
    for (rel, lines) in &found {
        for (n, line) in lines {
            out.push_str(&format!("{rel}:{n}:{line}\n"));
        }
    }
    if hits.load(Ordering::Relaxed) > max {
        out.push_str(&format!(
            "[… se cortó en {max} coincidencias; acota con path, glob o max_results]"
        ));
    }
    out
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
    let text = blocking(move || glob_files(&root, &workspace, &matcher)).await?;
    finish(artifacts, "glob", ctx.head_bytes, text, false).await
}

fn glob_files(root: &Path, workspace: &Path, matcher: &GlobMatcher) -> String {
    let found: Mutex<Vec<String>> = Mutex::new(Vec::new());
    walker(root).build_parallel().run(|| {
        let found = &found;
        Box::new(move |entry| {
            if let Ok(entry) = entry
                && entry.file_type().is_some_and(|t| t.is_file())
                && matcher.is_match(rel_of(entry.path(), root))
                && let Ok(mut f) = found.lock()
            {
                f.push(rel_of(entry.path(), workspace));
            }
            WalkState::Continue
        })
    });
    let mut found = found.into_inner().unwrap_or_default();
    if found.is_empty() {
        return "sin coincidencias".into();
    }
    found.sort_unstable();
    let total = found.len();
    found.truncate(MAX_GLOB_RESULTS);
    let mut out = found.join("\n");
    if total > MAX_GLOB_RESULTS {
        out.push_str(&format!(
            "\n[… {} archivos más; acota el patrón]",
            total - MAX_GLOB_RESULTS
        ));
    }
    out
}
