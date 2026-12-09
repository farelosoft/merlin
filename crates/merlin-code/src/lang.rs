//! Lenguajes con gramática y su tabla de nodos.
//!
//! La tabla dice qué nodos son definiciones (y de qué tipo), cuáles se
//! atraviesan sin ser definición (`export`, decoradores, declaraciones que
//! agrupan) y cómo luce un comentario de documentación.

use crate::outline::ItemKind;
use std::path::Path;
use tree_sitter::Language;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    Rust,
    TypeScript,
    Tsx,
    JavaScript,
    Python,
    Go,
}

/// Cómo se reconoce la documentación de una definición.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DocStyle {
    /// Comentarios justo encima que empiezan con alguno de estos prefijos.
    Above(&'static [&'static str]),
    /// Primer string del cuerpo (docstring de Python).
    Docstring,
}

#[derive(Debug)]
pub(crate) struct Spec {
    /// Nodo → tipo de definición.
    pub items: &'static [(&'static str, ItemKind)],
    /// Nodos que se atraviesan buscando definiciones dentro, al mismo nivel.
    pub wrappers: &'static [&'static str],
    /// Nodos que no cuentan para buscar la documentación hacia arriba.
    pub skip_above: &'static [&'static str],
    pub doc: DocStyle,
}

impl Lang {
    /// El lenguaje por la extensión; `None` si no hay gramática compilada.
    pub fn from_path(path: &Path) -> Option<Lang> {
        let ext = path.extension()?.to_str()?;
        let lang = match ext {
            "rs" => Lang::Rust,
            "ts" | "mts" | "cts" => Lang::TypeScript,
            "tsx" => Lang::Tsx,
            "js" | "mjs" | "cjs" | "jsx" => Lang::JavaScript,
            "py" | "pyi" => Lang::Python,
            "go" => Lang::Go,
            _ => return None,
        };
        lang.language().map(|_| lang)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Lang::Rust => "Rust",
            Lang::TypeScript => "TypeScript",
            Lang::Tsx => "TSX",
            Lang::JavaScript => "JavaScript",
            Lang::Python => "Python",
            Lang::Go => "Go",
        }
    }

    /// La gramática, si su feature está compilada.
    pub(crate) fn language(self) -> Option<Language> {
        match self {
            #[cfg(feature = "lang-rust")]
            Lang::Rust => Some(Language::new(tree_sitter_rust::LANGUAGE)),
            #[cfg(feature = "lang-ts")]
            Lang::TypeScript => Some(Language::new(tree_sitter_typescript::LANGUAGE_TYPESCRIPT)),
            #[cfg(feature = "lang-ts")]
            Lang::Tsx => Some(Language::new(tree_sitter_typescript::LANGUAGE_TSX)),
            #[cfg(feature = "lang-ts")]
            Lang::JavaScript => Some(Language::new(tree_sitter_javascript::LANGUAGE)),
            #[cfg(feature = "lang-python")]
            Lang::Python => Some(Language::new(tree_sitter_python::LANGUAGE)),
            #[cfg(feature = "lang-go")]
            Lang::Go => Some(Language::new(tree_sitter_go::LANGUAGE)),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }

    pub(crate) fn spec(self) -> &'static Spec {
        match self {
            Lang::Rust => &RUST,
            Lang::TypeScript | Lang::Tsx | Lang::JavaScript => &TS,
            Lang::Python => &PYTHON,
            Lang::Go => &GO,
        }
    }
}

use ItemKind as K;

static RUST: Spec = Spec {
    items: &[
        ("function_item", K::Function),
        ("function_signature_item", K::Function),
        ("struct_item", K::Struct),
        ("union_item", K::Struct),
        ("enum_item", K::Enum),
        ("trait_item", K::Trait),
        ("impl_item", K::Impl),
        ("mod_item", K::Module),
        ("const_item", K::Const),
        ("static_item", K::Const),
        ("type_item", K::Type),
        ("macro_definition", K::Macro),
    ],
    wrappers: &[],
    skip_above: &["attribute_item"],
    doc: DocStyle::Above(&["///", "/**"]),
};

static TS: Spec = Spec {
    items: &[
        ("function_declaration", K::Function),
        ("generator_function_declaration", K::Function),
        ("function_signature", K::Function),
        ("method_definition", K::Method),
        ("method_signature", K::Method),
        ("abstract_method_signature", K::Method),
        ("class_declaration", K::Class),
        ("abstract_class_declaration", K::Class),
        ("interface_declaration", K::Interface),
        ("type_alias_declaration", K::Type),
        ("enum_declaration", K::Enum),
        ("internal_module", K::Module),
        ("module", K::Module),
        ("variable_declarator", K::Const),
    ],
    wrappers: &[
        "export_statement",
        "lexical_declaration",
        "variable_declaration",
        "ambient_declaration",
        "expression_statement",
    ],
    skip_above: &["decorator"],
    doc: DocStyle::Above(&["/**"]),
};

static PYTHON: Spec = Spec {
    items: &[
        ("function_definition", K::Function),
        ("class_definition", K::Class),
    ],
    wrappers: &["decorated_definition"],
    skip_above: &[],
    doc: DocStyle::Docstring,
};

static GO: Spec = Spec {
    items: &[
        ("function_declaration", K::Function),
        ("method_declaration", K::Method),
        ("type_spec", K::Type),
        ("type_alias", K::Type),
        ("const_spec", K::Const),
        ("var_spec", K::Const),
    ],
    wrappers: &["type_declaration", "const_declaration", "var_declaration"],
    skip_above: &[],
    doc: DocStyle::Above(&["//"]),
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensiones() {
        assert_eq!(Lang::from_path(Path::new("a/b.rs")), Some(Lang::Rust));
        assert_eq!(Lang::from_path(Path::new("x.tsx")), Some(Lang::Tsx));
        assert_eq!(Lang::from_path(Path::new("x.mjs")), Some(Lang::JavaScript));
        assert_eq!(Lang::from_path(Path::new("x.pyi")), Some(Lang::Python));
        assert_eq!(Lang::from_path(Path::new("main.go")), Some(Lang::Go));
        assert_eq!(Lang::from_path(Path::new("README.md")), None);
        assert_eq!(Lang::from_path(Path::new("Makefile")), None);
    }

    #[test]
    fn todas_las_gramaticas_cargan() {
        for l in [
            Lang::Rust,
            Lang::TypeScript,
            Lang::Tsx,
            Lang::JavaScript,
            Lang::Python,
            Lang::Go,
        ] {
            let lang = l.language().expect("gramática");
            let mut p = tree_sitter::Parser::new();
            p.set_language(&lang).expect("versión de ABI compatible");
        }
    }
}
