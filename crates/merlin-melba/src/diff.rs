//! Lectura de un diff unificado de git, por archivo.
//!
//! Solo lo que Melba necesita: ruta, estado, si es binario, los rangos de
//! líneas nuevas de cada hunk (para la relevancia de los hallazgos) y el texto
//! de la sección.

use serde::{Deserialize, Serialize};

/// Qué le pasó al archivo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum FileStatus {
    Added,
    Modified,
    /// No admite hallazgos: no existe en el snapshot.
    Deleted,
    Renamed {
        from: String,
    },
}

/// Líneas del lado nuevo que toca un hunk: `[start, start + lines)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hunk {
    pub start: u32,
    pub lines: u32,
}

/// Sección de un archivo dentro del diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Section<'a> {
    pub path: String,
    pub status: FileStatus,
    pub binary: bool,
    pub hunks: Vec<Hunk>,
    pub added: u32,
    pub removed: u32,
    pub text: &'a str,
}

/// Parte `diff` en secciones por archivo, en orden.
pub(crate) fn parse(diff: &str) -> Vec<Section<'_>> {
    let mut starts: Vec<usize> = Vec::new();
    let mut pos = 0;
    for line in diff.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            starts.push(pos);
        }
        pos += line.len();
    }
    let mut out = Vec::with_capacity(starts.len());
    for (i, &s) in starts.iter().enumerate() {
        let e = starts.get(i + 1).copied().unwrap_or(diff.len());
        if let Some(sec) = section(&diff[s..e]) {
            out.push(sec);
        }
    }
    out
}

fn section(text: &str) -> Option<Section<'_>> {
    let mut lines = text.split_inclusive('\n');
    let header = lines.next()?.trim_end_matches(['\n', '\r']);
    let mut new_path: Option<String> = None;
    let mut old_path: Option<String> = None;
    let mut rename_from: Option<String> = None;
    let mut rename_to: Option<String> = None;
    let mut added_file = false;
    let mut deleted_file = false;
    let mut binary = false;
    let mut hunks = Vec::new();
    let mut added = 0u32;
    let mut removed = 0u32;
    let mut in_hunk = false;
    for raw in lines {
        let line = raw.trim_end_matches(['\n', '\r']);
        if in_hunk {
            match line.as_bytes().first() {
                Some(b'+') => added += 1,
                Some(b'-') => removed += 1,
                Some(b'@') if line.starts_with("@@ ") => {
                    if let Some(h) = hunk(line) {
                        hunks.push(h);
                    }
                }
                _ => {}
            }
            continue;
        }
        if line.starts_with("@@ ") {
            in_hunk = true;
            if let Some(h) = hunk(line) {
                hunks.push(h);
            }
        } else if let Some(p) = line.strip_prefix("+++ ") {
            new_path = strip_side(p, "b/");
        } else if let Some(p) = line.strip_prefix("--- ") {
            old_path = strip_side(p, "a/");
        } else if let Some(p) = line.strip_prefix("rename from ") {
            rename_from = Some(unquote(p));
        } else if let Some(p) = line.strip_prefix("rename to ") {
            rename_to = Some(unquote(p));
        } else if line.starts_with("new file mode") {
            added_file = true;
        } else if line.starts_with("deleted file mode") {
            deleted_file = true;
        } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
            binary = true;
        }
    }
    let path = new_path
        .or(rename_to)
        .or_else(|| deleted_file.then(|| old_path.clone()).flatten())
        .or_else(|| header_path(header))?;
    let status = if added_file {
        FileStatus::Added
    } else if deleted_file {
        FileStatus::Deleted
    } else if let Some(from) = rename_from {
        FileStatus::Renamed { from }
    } else {
        FileStatus::Modified
    };
    Some(Section {
        path,
        status,
        binary,
        hunks,
        added,
        removed,
        text,
    })
}

/// `b/ruta` → `ruta`; `/dev/null` → `None`. Acepta rutas entre comillas.
fn strip_side(p: &str, prefix: &str) -> Option<String> {
    let p = unquote(p.trim_end_matches('\t'));
    if p == "/dev/null" {
        return None;
    }
    p.strip_prefix(prefix).map(str::to_owned)
}

/// Ruta del encabezado `diff --git a/X b/X` cuando no hay `+++` (binarios o
/// cambios de modo). Sin rename, las dos mitades son iguales.
fn header_path(header: &str) -> Option<String> {
    let s = header.strip_prefix("diff --git ")?;
    if let Some(rest) = s.strip_prefix('"') {
        // `"a/x y" "b/x y"`: la segunda comilla abre la ruta nueva.
        let second = rest.find("\" \"").map(|i| i + 3)?;
        return unquote(&s[second..]).strip_prefix("b/").map(str::to_owned);
    }
    let n = s.len().checked_sub(5)? / 2;
    let (a, b) = (s.get(2..2 + n)?, s.get(s.len() - n..)?);
    (a == b && s.get(2 + n..s.len() - n)? == " b/").then(|| b.to_owned())
}

/// `@@ -a,b +c,d @@` → `Hunk { start: c, lines: d }` (`d` es 1 si falta).
fn hunk(line: &str) -> Option<Hunk> {
    let plus = line.split(' ').find(|t| t.starts_with('+'))?;
    let mut it = plus[1..].splitn(2, ',');
    let start = it.next()?.parse().ok()?;
    let lines = match it.next() {
        Some(n) => n.parse().ok()?,
        None => 1,
    };
    Some(Hunk { start, lines })
}

/// Quita las comillas de C que git pone en rutas raras (`"a\tb"`, `"\303\261"`).
pub(crate) fn unquote(s: &str) -> String {
    let Some(inner) = s.strip_prefix('"').and_then(|x| x.strip_suffix('"')) else {
        return s.to_owned();
    };
    let b = inner.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let c = b[i + 1];
        let octal = b
            .get(i + 1..i + 4)
            .filter(|d| d.iter().all(|x| (b'0'..=b'7').contains(x)));
        if let Some(d) = octal {
            out.push((d[0] - b'0') * 64 + (d[1] - b'0') * 8 + (d[2] - b'0'));
            i += 4;
            continue;
        }
        out.push(match c {
            b'n' => b'\n',
            b't' => b'\t',
            b'r' => b'\r',
            b'a' => 7,
            b'b' => 8,
            b'f' => 12,
            b'v' => 11,
            other => other,
        });
        i += 2;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "\
diff --git a/src/a.rs b/src/a.rs
index 1..2 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,3 +1,4 @@
 uno
-dos
+DOS
+tres
 cuatro
@@ -10 +11,2 @@ fn x()
+once
+doce
diff --git a/viejo.rs b/nuevo.rs
similarity index 90%
rename from viejo.rs
rename to nuevo.rs
diff --git a/img.png b/img.png
index 1..2 100644
Binary files a/img.png and b/img.png differ
diff --git a/borrado.txt b/borrado.txt
deleted file mode 100644
--- a/borrado.txt
+++ /dev/null
@@ -1 +0,0 @@
-adiós
diff --git a/n.txt b/n.txt
new file mode 100644
--- /dev/null
+++ b/n.txt
@@ -0,0 +1 @@
+hola
\\ No newline at end of file
";

    #[test]
    fn secciones_rutas_estados_y_hunks() {
        let s = parse(DIFF);
        let paths: Vec<_> = s.iter().map(|x| x.path.as_str()).collect();
        assert_eq!(
            paths,
            ["src/a.rs", "nuevo.rs", "img.png", "borrado.txt", "n.txt"]
        );
        assert_eq!(s[0].status, FileStatus::Modified);
        assert_eq!(
            s[0].hunks,
            [
                Hunk { start: 1, lines: 4 },
                Hunk {
                    start: 11,
                    lines: 2
                }
            ]
        );
        assert_eq!((s[0].added, s[0].removed), (4, 1));
        assert_eq!(
            s[1].status,
            FileStatus::Renamed {
                from: "viejo.rs".into()
            }
        );
        assert!(s[2].binary);
        assert_eq!(s[3].status, FileStatus::Deleted);
        assert_eq!((s[3].added, s[3].removed), (0, 1));
        assert_eq!(s[4].status, FileStatus::Added);
        assert_eq!(s[4].hunks, [Hunk { start: 1, lines: 1 }]);
        assert!(s[0].text.starts_with("diff --git a/src/a.rs"));
        assert!(s[0].text.ends_with("+doce\n"));
        let total: usize = s.iter().map(|x| x.text.len()).sum();
        assert_eq!(total, DIFF.len(), "las secciones cubren todo el diff");
    }

    #[test]
    fn rutas_con_espacios_y_comillas() {
        assert_eq!(
            header_path("diff --git a/con espacio.txt b/con espacio.txt").as_deref(),
            Some("con espacio.txt")
        );
        assert_eq!(
            header_path(r#"diff --git "a/x\ty" "b/x\ty""#).as_deref(),
            Some("x\ty")
        );
        assert_eq!(unquote(r#""\303\261and\303\272""#), "ñandú");
        assert_eq!(unquote("simple"), "simple");
        assert_eq!(strip_side(r#""b/a\"b""#, "b/").as_deref(), Some("a\"b"));
    }

    #[test]
    fn diff_vacio_no_tiene_secciones() {
        assert!(parse("").is_empty());
    }
}
