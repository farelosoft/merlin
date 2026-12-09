//! Errores de sintaxis: lo que tree-sitter no pudo encajar en la gramática
//! (`ERROR`) y lo que tuvo que inventar para seguir (`MISSING`).

use crate::CodeError;
use crate::lang::Lang;
use crate::outline::parse;
use std::collections::HashMap;
use tree_sitter::Node;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    /// Línea desde 1.
    pub line: u32,
    /// `falta `}`` o `sintaxis inesperada`.
    pub message: String,
    /// La línea del error, recortada.
    pub snippet: String,
}

const MAX_SNIPPET: usize = 80;

/// Hasta `max` errores de sintaxis de `src`, en orden.
pub fn syntax_errors(lang: Lang, src: &str, max: usize) -> Result<Vec<SyntaxError>, CodeError> {
    let tree = parse(lang, src)?;
    let mut out = Vec::new();
    let root = tree.root_node();
    if root.has_error() {
        collect(root, src, max, &mut out);
    }
    Ok(out)
}

fn collect(node: Node<'_>, src: &str, max: usize, out: &mut Vec<SyntaxError>) {
    if out.len() >= max {
        return;
    }
    if node.is_missing() {
        out.push(error(node, src, format!("falta `{}`", node.kind())));
        return;
    }
    if node.is_error() {
        out.push(error(node, src, "sintaxis inesperada".into()));
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.has_error() || child.is_missing() {
            collect(child, src, max, out);
        }
    }
}

fn error(node: Node<'_>, src: &str, message: String) -> SyntaxError {
    let row = node.start_position().row;
    let text = src.lines().nth(row).unwrap_or_default().trim();
    let mut snippet = text.to_owned();
    if snippet.len() > MAX_SNIPPET {
        let mut i = MAX_SNIPPET;
        while !snippet.is_char_boundary(i) {
            i -= 1;
        }
        snippet.truncate(i);
        snippet.push('…');
    }
    SyntaxError {
        line: u32::try_from(row + 1).unwrap_or(u32::MAX),
        message,
        snippet,
    }
}

/// Los errores de `after` que no estaban en `before`. Las líneas se mueven al
/// editar, así que se comparan por mensaje y texto de la línea.
pub fn new_errors(
    lang: Lang,
    before: &str,
    after: &str,
    max: usize,
) -> Result<Vec<SyntaxError>, CodeError> {
    let now = syntax_errors(lang, after, usize::MAX)?;
    if now.is_empty() {
        return Ok(now);
    }
    let mut old: HashMap<(String, String), usize> = HashMap::new();
    for e in syntax_errors(lang, before, usize::MAX)? {
        *old.entry((e.message, e.snippet)).or_default() += 1;
    }
    let mut out = Vec::new();
    for e in now {
        let key = (e.message.clone(), e.snippet.clone());
        match old.get_mut(&key) {
            Some(n) if *n > 0 => *n -= 1,
            _ => out.push(e),
        }
        if out.len() >= max {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sin_errores() {
        let e = syntax_errors(Lang::Rust, "fn f() { let x = 1; }\n", 5).expect("parse");
        assert!(e.is_empty());
    }

    #[test]
    fn llave_sin_cerrar() {
        let src = "fn f() {\n    let x = 1;\n\nfn g() {}\n";
        let e = syntax_errors(Lang::Rust, src, 5).expect("parse");
        assert!(!e.is_empty(), "{e:?}");
        assert_eq!(e[0].line, 1, "{e:?}");
    }

    #[test]
    fn basura_en_python_y_typescript() {
        let e = syntax_errors(Lang::Python, "def f(:\n    pass\n", 5).expect("parse");
        assert!(!e.is_empty());
        assert_eq!(e[0].line, 1);
        let e = syntax_errors(Lang::TypeScript, "const x = ;\nlet y = 2;\n", 5).expect("parse");
        assert_eq!(e[0].line, 1, "{e:?}");
        assert_eq!(e[0].snippet, "const x = ;");
    }

    #[test]
    fn tope_de_errores() {
        let src = "fn a( {}\nfn b( {}\nfn c( {}\n";
        assert_eq!(syntax_errors(Lang::Rust, src, 1).expect("parse").len(), 1);
    }

    #[test]
    fn solo_los_nuevos() {
        let before = "fn a( {}\nfn ok() {}\n";
        // El error viejo se movió de línea; el nuevo es el de `c`.
        let after = "\n\nfn a( {}\nfn ok() {}\nfn c() { let = ; }\n";
        let e = new_errors(Lang::Rust, before, after, 5).expect("parse");
        assert!(!e.is_empty());
        assert!(e.iter().all(|x| x.line == 5), "{e:?}");
        assert!(
            new_errors(Lang::Rust, before, before, 5)
                .expect("parse")
                .is_empty()
        );
    }
}
