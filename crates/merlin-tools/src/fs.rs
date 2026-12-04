//! `fs.read`, `fs.write` y `fs.edit`.

use crate::args::{EditArgs, ReadArgs, WriteArgs};
use crate::output::{blocking, finish, tool_error};
use merlin_ports::{Access, ArtifactStore, PortError, Sandbox, ToolContext, ToolOutput};
use std::path::Path;

/// Líneas por defecto de `fs.read` sin `limit`.
const DEFAULT_LINES: usize = 2000;
/// Archivos más grandes no se leen enteros a memoria.
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// Bytes que se miran para decidir si un archivo es binario.
const SNIFF_BYTES: usize = 8192;

pub(crate) fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(SNIFF_BYTES).any(|&b| b == 0)
}

pub(crate) async fn read<S: Sandbox, A: ArtifactStore>(
    sb: &S,
    artifacts: &A,
    ctx: ToolContext<'_>,
    args: ReadArgs,
) -> Result<ToolOutput, PortError> {
    let path = sb.resolve(&args.path, Access::Read)?;
    let offset = args.offset.unwrap_or(1).max(1);
    let limit = args.limit.unwrap_or(DEFAULT_LINES).max(1);
    let rel = args.path;
    match blocking(move || read_lines(&path, &rel, offset, limit)).await? {
        Ok(text) => finish(artifacts, "fs.read", ctx.head_bytes, text, false).await,
        Err(msg) => Ok(tool_error(msg)),
    }
}

fn read_lines(path: &Path, rel: &str, offset: usize, limit: usize) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{rel}: {e}"))?;
    if meta.is_dir() {
        return Err(format!("{rel} es un directorio; usa glob para listarlo"));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "{rel} pesa {} bytes; usa grep o shell (head, sed -n) para leer una parte",
            meta.len()
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{rel}: {e}"))?;
    if is_binary(&bytes) {
        return Err(format!("{rel} parece binario; no se muestra"));
    }
    let text = String::from_utf8_lossy(&bytes);
    if text.is_empty() {
        return Ok(format!("({rel} está vacío)"));
    }
    let total = text.lines().count();
    let mut out = String::new();
    for (i, line) in text.lines().enumerate().skip(offset - 1).take(limit) {
        out.push_str(&format!("{:>6}\t{line}\n", i + 1));
    }
    let shown_to = (offset - 1).saturating_add(limit);
    if offset > total {
        out.push_str(&format!(
            "[{rel} tiene {total} líneas; offset {offset} está fuera]"
        ));
    } else if shown_to < total {
        out.push_str(&format!(
            "[… líneas {}-{total} sin mostrar; sigue con offset={}]",
            shown_to + 1,
            shown_to + 1
        ));
    }
    Ok(out)
}

pub(crate) async fn write<S: Sandbox>(sb: &S, args: WriteArgs) -> Result<ToolOutput, PortError> {
    let path = sb.resolve(&args.path, Access::Write)?;
    let rel = args.path.clone();
    let len = args.content.len();
    let content = args.content;
    let res = blocking(move || -> Result<bool, String> {
        if path.is_dir() {
            return Err(format!("{rel} es un directorio"));
        }
        let existed = path.exists();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{rel}: {e}"))?;
        }
        std::fs::write(&path, content).map_err(|e| format!("{rel}: {e}"))?;
        Ok(existed)
    })
    .await?;
    Ok(match res {
        Ok(existed) => ok(format!(
            "{}: {} ({len} bytes)",
            args.path,
            if existed { "reemplazado" } else { "creado" },
        )),
        Err(msg) => tool_error(msg),
    })
}

pub(crate) async fn edit<S: Sandbox>(sb: &S, args: EditArgs) -> Result<ToolOutput, PortError> {
    let path = sb.resolve(&args.path, Access::Write)?;
    if args.old_string.is_empty() {
        return Ok(tool_error(
            "old_string no puede estar vacío; usa fs.write para crear",
        ));
    }
    if args.old_string == args.new_string {
        return Ok(tool_error("old_string y new_string son iguales"));
    }
    let rel = args.path.clone();
    let res = blocking(move || -> Result<usize, String> {
        let bytes = std::fs::read(&path).map_err(|e| format!("{rel}: {e}"))?;
        let text = String::from_utf8(bytes).map_err(|_| format!("{rel} no es UTF-8"))?;
        let count = text.matches(&args.old_string).count();
        match count {
            0 => return Err(format!("old_string no aparece en {rel}")),
            1 => {}
            n if !args.replace_all => {
                return Err(format!(
                    "old_string aparece {n} veces en {rel}; agrega contexto para que sea único o usa replace_all"
                ));
            }
            _ => {}
        }
        let new = text.replace(&args.old_string, &args.new_string);
        std::fs::write(&path, new).map_err(|e| format!("{rel}: {e}"))?;
        Ok(count)
    })
    .await?;
    Ok(match res {
        Ok(n) => ok(format!(
            "{}: {n} reemplazo{}",
            args.path,
            if n == 1 { "" } else { "s" }
        )),
        Err(msg) => tool_error(msg),
    })
}

fn ok(head: String) -> ToolOutput {
    ToolOutput {
        total_bytes: head.len() as u64,
        head,
        artifact: None,
        is_error: false,
    }
}
