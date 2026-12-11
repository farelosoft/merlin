//! `fs.read`, `fs.write` y `fs.edit`.

use crate::args::{EditArgs, ReadArgs, WriteArgs};
use crate::output::{blocking, finish, tool_error};
use merlin_ports::{Access, ArtifactStore, PortError, Sandbox, ToolContext, ToolOutput};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

/// Líneas por defecto de `fs.read` sin `limit`.
const DEFAULT_LINES: usize = 2000;
/// Más allá de esto `fs.read` se niega: ni contar las líneas vale la pena.
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// Buffer de lectura de `fs.read`.
const READ_BUF: usize = 256 * 1024;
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

/// Lee solo lo necesario: avanza línea a línea hasta `offset + limit` y
/// después cuenta el resto en bloques (sin guardarlo) para informar el total.
fn read_lines(path: &Path, rel: &str, offset: usize, limit: usize) -> Result<String, String> {
    let io = |e: std::io::Error| format!("{rel}: {e}");
    let meta = std::fs::metadata(path).map_err(io)?;
    if meta.is_dir() {
        return Err(format!("{rel} es un directorio; usa glob para listarlo"));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "{rel} pesa {} bytes; usa grep o shell (head, sed -n) para leer una parte",
            meta.len()
        ));
    }
    let mut r = BufReader::with_capacity(READ_BUF, File::open(path).map_err(io)?);
    let head = r.fill_buf().map_err(io)?;
    if head.is_empty() {
        return Ok(format!("({rel} está vacío)"));
    }
    if is_binary(head) {
        return Err(format!("{rel} parece binario; no se muestra"));
    }

    let last = (offset - 1).saturating_add(limit);
    let mut out = String::new();
    let mut line = Vec::new();
    // Las líneas anteriores a `offset` se saltan por bloques, sin copiarlas.
    let mut n = skip_lines(&mut r, offset - 1).map_err(io)?;
    let mut more = false;
    loop {
        line.clear();
        if r.read_until(b'\n', &mut line).map_err(io)? == 0 {
            break;
        }
        n += 1;
        if n > last {
            more = true;
            break;
        }
        if n >= offset {
            let text = String::from_utf8_lossy(&line);
            let text = text.trim_end_matches(['\n', '\r']);
            out.push_str(&format!("{n:>6}\t{text}\n"));
        }
    }
    let total = if more {
        n + count_lines(&mut r).map_err(io)?
    } else {
        n
    };
    if offset > total {
        out.push_str(&format!(
            "[{rel} tiene {total} líneas; offset {offset} está fuera]"
        ));
    } else if more {
        out.push_str(&format!(
            "[… líneas {}-{total} sin mostrar; sigue con offset={}]",
            last + 1,
            last + 1
        ));
    }
    Ok(out)
}

/// Avanza el lector `k` líneas (o hasta el final). Devuelve cuántas saltó.
fn skip_lines(r: &mut impl BufRead, k: usize) -> std::io::Result<usize> {
    let mut skipped = 0;
    let mut ends_with_newline = true;
    while skipped < k {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            // Una última línea sin salto final también es una línea.
            skipped += usize::from(!ends_with_newline);
            break;
        }
        ends_with_newline = buf.last() == Some(&b'\n');
        let want = k - skipped;
        let in_buf = memchr::memchr_iter(b'\n', buf).count();
        if in_buf < want {
            skipped += in_buf;
            let len = buf.len();
            r.consume(len);
            continue;
        }
        // La línea buscada termina en este bloque: solo aquí se ubica.
        let pos = memchr::memchr_iter(b'\n', buf)
            .nth(want - 1)
            .unwrap_or(buf.len().saturating_sub(1));
        r.consume(pos + 1);
        skipped = k;
    }
    Ok(skipped)
}

/// Líneas que quedan en el lector (una última sin salto también cuenta).
fn count_lines(r: &mut impl BufRead) -> std::io::Result<usize> {
    let mut count = 0;
    let mut ends_with_newline = true;
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            break;
        }
        count += memchr::memchr_iter(b'\n', buf).count();
        ends_with_newline = buf.last() == Some(&b'\n');
        let len = buf.len();
        r.consume(len);
    }
    Ok(count + usize::from(!ends_with_newline))
}

/// Escritura atómica: temporal en el mismo directorio + rename. Si el proceso
/// muere a mitad, el archivo original queda intacto. Conserva los permisos
/// (un script ejecutable sigue siéndolo). Sin fsync: el rename protege de un
/// crash del proceso, que es el riesgo real; git protege del resto.
pub(crate) fn atomic_write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("ruta sin directorio padre"))?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".merlin-")
        .tempfile_in(dir)?;
    tmp.write_all(data)?;
    if let Ok(meta) = std::fs::metadata(path) {
        tmp.as_file().set_permissions(meta.permissions())?;
    }
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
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
        atomic_write(&path, content.as_bytes()).map_err(|e| format!("{rel}: {e}"))?;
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
        // Una sola pasada en el caso normal; la limpieza solo si no aparece.
        let (old, new, count) = match text.matches(&args.old_string).count() {
            0 => match without_line_numbers(&text, &args.old_string, &args.new_string) {
                Some((old, new)) => {
                    let n = text.matches(&old).count();
                    (old, new, n)
                }
                None => return Err(not_found(&text, &args.old_string, &rel)),
            },
            n => (args.old_string, args.new_string, n),
        };
        match count {
            1 => {}
            n if !args.replace_all => {
                return Err(format!(
                    "old_string aparece {n} veces en {rel}; agrega contexto para que sea único o usa replace_all"
                ));
            }
            _ => {}
        }
        let new = text.replace(&old, &new);
        atomic_write(&path, new.as_bytes()).map_err(|e| format!("{rel}: {e}"))?;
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

/// Las dos formas en que un modelo copia la numeración de `fs.read`
/// (`{n:>6}\t{línea}`): con el tab, o con el tab perdido y la sangría
/// intacta detrás del número.
const NUMBERED: [fn(&str) -> Option<&str>; 2] = [
    |l| {
        let rest = l.trim_start_matches(' ');
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        (digits > 0)
            .then(|| rest[digits..].strip_prefix('\t'))
            .flatten()
    },
    |l| {
        let rest = l.trim_start_matches(' ');
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        (digits > 0 && rest[digits..].starts_with(' ')).then(|| &rest[digits + 1..])
    },
];

/// #209: si `old` no aparece pero cada línea trae un número de `fs.read`,
/// se quita y se prueba de nuevo. `new` se limpia igual solo si todas sus
/// líneas lo traen. Nada cambia si el texto limpio tampoco aparece.
fn without_line_numbers(text: &str, old: &str, new: &str) -> Option<(String, String)> {
    NUMBERED.iter().find_map(|strip| {
        let clean = strip_all(old, *strip)?;
        if clean.is_empty() || !text.contains(&clean) {
            return None;
        }
        // Solo si `new` arranca en la misma línea: «    404 => x» es código,
        // no la línea 404.
        let new = match strip_all(new, *strip) {
            Some(n) if first_number(new) == first_number(old) => n,
            _ => new.to_owned(),
        };
        Some((clean, new))
    })
}

fn first_number(s: &str) -> Option<&str> {
    let rest = s.trim_start_matches(' ');
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    (digits > 0).then(|| &rest[..digits])
}

/// Aplica `strip` a cada línea; `None` si alguna no tiene el prefijo.
fn strip_all(s: &str, strip: fn(&str) -> Option<&str>) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    for (i, line) in s.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        // La última línea vacía (un `\n` final) no lleva número.
        if line.is_empty() && i > 0 {
            continue;
        }
        out.push_str(strip(line)?);
    }
    Some(out)
}

/// «No aparece», con la línea del archivo más parecida a la primera del
/// fragmento: casi siempre la diferencia está en la sangría o en un número
/// de línea copiado.
fn not_found(text: &str, old: &str, rel: &str) -> String {
    let first = old.lines().map(str::trim).find(|l| !l.is_empty());
    let hint = first.and_then(|want| {
        let bare = NUMBERED
            .iter()
            .find_map(|f| f(want))
            .map_or(want, str::trim);
        // La de prefijo común más largo, si comparten al menos 8 bytes.
        text.lines()
            .enumerate()
            .map(|(i, l)| (common_prefix(l.trim(), bare), i, l.trim()))
            .filter(|(n, _, _)| *n >= 8)
            .max_by_key(|(n, i, _)| (*n, std::cmp::Reverse(*i)))
            .map(|(_, i, l)| format!("; la línea {} se parece: {}", i + 1, clip(l, 120)))
    });
    match hint {
        Some(h) => format!(
            "old_string no aparece en {rel}{h}. Copia el texto exacto, con su sangría y sin los números de línea de fs.read"
        ),
        None => format!(
            "old_string no aparece en {rel}. Copia el texto exacto, con su sangría y sin los números de línea de fs.read"
        ),
    }
}

fn common_prefix(a: &str, b: &str) -> usize {
    a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count()
}

fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut cut = max;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    &s[..cut]
}

fn ok(head: String) -> ToolOutput {
    ToolOutput {
        total_bytes: head.len() as u64,
        head,
        artifact: None,
        is_error: false,
    }
}
