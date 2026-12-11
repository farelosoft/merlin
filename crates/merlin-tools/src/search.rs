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

/// Coincidencias que se muestran por defecto, en total y por archivo; el
/// resto queda en un artifact.
const DEFAULT_MAX_RESULTS: usize = 100;
const DEFAULT_PER_FILE: usize = 10;
/// Más allá de esto se deja de buscar: ni el artifact tiene sentido.
const HARD_CAP: usize = 10_000;
const MAX_GLOB_RESULTS: usize = 1000;
/// Una línea larga (minificados) se recorta en el resultado.
const MAX_LINE_BYTES: usize = 200;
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
    let build = |literal: bool| {
        RegexMatcherBuilder::new()
            .case_insensitive(args.case_insensitive)
            .fixed_strings(literal)
            .size_limit(1 << 20)
            .line_terminator(Some(b'\n'))
            .build(&args.pattern)
    };
    // #210: un patrón que no es un regex válido (`from_http(`) casi siempre
    // es texto que el modelo quiso buscar tal cual: se busca literal y se
    // avisa en una línea, en vez de un error que el modelo repite.
    let (matcher, as_text) = match build(args.literal) {
        Ok(m) => (m, false),
        Err(_) if !args.literal => (
            build(true).map_err(|e| PortError::Invalid(format!("patrón inválido: {e}")))?,
            true,
        ),
        Err(e) => return Err(PortError::Invalid(format!("patrón inválido: {e}"))),
    };
    let note = if as_text {
        format!(
            "[«{}» no es un regex válido: se buscó como texto literal]\n",
            args.pattern
        )
    } else {
        String::new()
    };
    let filter = args.glob.as_deref().map(glob_matcher).transpose()?;
    let limits = Limits {
        total: args.max_results.unwrap_or(DEFAULT_MAX_RESULTS).max(1),
        per_file: args.max_per_file.unwrap_or(DEFAULT_PER_FILE).max(1),
    };
    if !root.exists() {
        return Ok(tool_error(format!(
            "{} no existe",
            args.path.as_deref().unwrap_or(".")
        )));
    }
    let files_only = args.files_only;
    let found = blocking(move || grep_files(&root, &workspace, &matcher, filter.as_ref())).await?;
    if found.files.is_empty() {
        return finish(
            artifacts,
            "grep",
            ctx.head_bytes,
            format!("{note}sin coincidencias"),
            false,
        )
        .await;
    }
    let view = if files_only {
        files_view(&found)
    } else {
        compact(&found, limits)
    };
    let mut text = note;
    text.push_str(&view.text);
    if view.hidden > 0 {
        // Lo que no se muestra queda entero en un artifact, con el formato de
        // siempre (`ruta:línea:texto`).
        let id = artifacts
            .put("grep", full_listing(&found).into_bytes())
            .await?;
        text.push_str(&format!(
            "[… {} coincidencias más en {} archivos. Todas: artifact.read id={}",
            view.hidden, view.hidden_files, id.0
        ));
        if found.capped {
            text.push_str(&format!("; se cortó en {HARD_CAP}: acota con path o glob"));
        }
        text.push(']');
    } else if found.capped {
        text.push_str(&format!(
            "[… se cortó en {HARD_CAP} coincidencias: acota con path o glob]"
        ));
    }
    finish(artifacts, "grep", ctx.head_bytes, text, false).await
}

/// Cuántas coincidencias muestra `grep` en total y por archivo.
#[derive(Debug, Clone, Copy)]
struct Limits {
    total: usize,
    per_file: usize,
}

/// Coincidencias de un archivo: ruta relativa y `(línea, texto)`.
type FileHits = (String, Vec<(u64, String)>);

/// Lo que encontró el recorrido, ordenado por ruta.
#[derive(Debug, Default)]
struct Found {
    files: Vec<FileHits>,
    total: usize,
    /// Se llegó a [`HARD_CAP`]: puede haber más.
    capped: bool,
}

/// La vista para el modelo y lo que quedó fuera de ella.
struct View {
    text: String,
    hidden: usize,
    hidden_files: usize,
}

fn grep_files(
    root: &Path,
    workspace: &Path,
    matcher: &RegexMatcher,
    filter: Option<&GlobMatcher>,
) -> Found {
    // Cada coincidencia aceptada incrementa `hits`; pasado `HARD_CAP` se
    // deja de buscar.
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
                    if hits.fetch_add(1, Ordering::Relaxed) >= HARD_CAP {
                        return Ok(false);
                    }
                    let line = line.trim_end_matches(['\n', '\r']);
                    let cut = floor_char_boundary(line, MAX_LINE_BYTES);
                    let more = if cut < line.len() { "…" } else { "" };
                    local.push((line_no, format!("{}{more}", &line[..cut])));
                    Ok(true)
                }),
            );
            if !local.is_empty()
                && let Ok(mut f) = found.lock()
            {
                f.push((rel, local));
            }
            if hits.load(Ordering::Relaxed) > HARD_CAP {
                WalkState::Quit
            } else {
                WalkState::Continue
            }
        })
    });
    let mut files = found.into_inner().unwrap_or_default();
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let total = files.iter().map(|(_, l)| l.len()).sum();
    Found {
        files,
        total,
        capped: hits.load(Ordering::Relaxed) > HARD_CAP,
    }
}

/// Agrupada por archivo: con una sola coincidencia, `ruta:línea:texto` (como
/// siempre); con varias, la ruta una vez y debajo ` línea:texto`. Así nunca
/// sale más larga que la lista plana.
fn compact(found: &Found, limits: Limits) -> View {
    let mut out = String::new();
    let mut shown = 0;
    let mut hidden_files = 0;
    for (rel, lines) in &found.files {
        let room = limits.total.saturating_sub(shown).min(limits.per_file);
        let take = lines.len().min(room);
        if take < lines.len() {
            hidden_files += 1;
        }
        if take == 0 {
            continue;
        }
        shown += take;
        if lines.len() == 1 {
            let (n, text) = &lines[0];
            out.push_str(&format!("{rel}:{n}:{text}\n"));
            continue;
        }
        out.push_str(rel);
        if take < lines.len() {
            out.push_str(&format!(" ({} de {})", take, lines.len()));
        }
        out.push('\n');
        for (n, text) in &lines[..take] {
            out.push_str(&format!(" {n}:{text}\n"));
        }
    }
    View {
        text: out,
        hidden: found.total - shown,
        hidden_files,
    }
}

/// Solo las rutas, con cuántas coincidencias tiene cada una.
fn files_view(found: &Found) -> View {
    let mut out = String::new();
    for (rel, lines) in found.files.iter().take(MAX_GLOB_RESULTS) {
        out.push_str(&format!("{rel} ({})\n", lines.len()));
    }
    let rest = &found.files[found.files.len().min(MAX_GLOB_RESULTS)..];
    View {
        text: out,
        hidden: rest.iter().map(|(_, l)| l.len()).sum(),
        hidden_files: rest.len(),
    }
}

/// Todas las coincidencias en el formato plano de siempre.
fn full_listing(found: &Found) -> String {
    let mut out = String::new();
    for (rel, lines) in &found.files {
        for (n, line) in lines {
            out.push_str(&format!("{rel}:{n}:{line}\n"));
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn found(files: &[(&str, usize)]) -> Found {
        let files: Vec<FileHits> = files
            .iter()
            .map(|(p, n)| {
                (
                    (*p).to_owned(),
                    (1..=*n as u64).map(|i| (i, format!("texto {i}"))).collect(),
                )
            })
            .collect();
        let total = files.iter().map(|(_, l)| l.len()).sum();
        Found {
            files,
            total,
            capped: false,
        }
    }

    #[test]
    fn nunca_mas_larga_que_la_lista_plana() {
        let big = Limits {
            total: usize::MAX,
            per_file: usize::MAX,
        };
        for files in [
            vec![("a.rs", 1)],
            vec![("a.rs", 2)],
            vec![("src/b.rs", 1), ("src/c.rs", 3)],
            vec![("x", 2), ("y", 1)],
        ] {
            let f = found(&files);
            let v = compact(&f, big);
            assert_eq!(v.hidden, 0);
            assert!(
                v.text.len() <= full_listing(&f).len(),
                "{files:?}:\n{}\n{}",
                v.text,
                full_listing(&f)
            );
        }
    }

    #[test]
    fn topes_total_y_por_archivo() {
        let f = found(&[("a.rs", 5), ("b.rs", 5), ("c.rs", 5)]);
        let v = compact(
            &f,
            Limits {
                total: 7,
                per_file: 3,
            },
        );
        assert_eq!(
            v.text,
            "a.rs (3 de 5)\n 1:texto 1\n 2:texto 2\n 3:texto 3\n\
             b.rs (3 de 5)\n 1:texto 1\n 2:texto 2\n 3:texto 3\n\
             c.rs (1 de 5)\n 1:texto 1\n"
        );
        assert_eq!((v.hidden, v.hidden_files), (8, 3));
    }
}
