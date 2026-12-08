//! El esqueleto de un archivo: definiciones con su firma en una línea, su
//! documentación resumida y su rango, sin los cuerpos.

use crate::CodeError;
use crate::lang::{DocStyle, Lang, Spec};
use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt::Write as _;
use tree_sitter::{Node, Parser, Tree};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Function,
    Method,
    Struct,
    Enum,
    Trait,
    Interface,
    Impl,
    Class,
    Module,
    Const,
    Type,
    Macro,
}

impl ItemKind {
    pub const fn name(self) -> &'static str {
        match self {
            ItemKind::Function => "fn",
            ItemKind::Method => "method",
            ItemKind::Struct => "struct",
            ItemKind::Enum => "enum",
            ItemKind::Trait => "trait",
            ItemKind::Interface => "interface",
            ItemKind::Impl => "impl",
            ItemKind::Class => "class",
            ItemKind::Module => "mod",
            ItemKind::Const => "const",
            ItemKind::Type => "type",
            ItemKind::Macro => "macro",
        }
    }

    /// Acepta los nombres de `name()` y los de cada lenguaje (`def`, `func`…).
    pub fn parse(s: &str) -> Option<ItemKind> {
        Some(match s {
            "fn" | "function" | "func" | "def" => ItemKind::Function,
            "method" => ItemKind::Method,
            "struct" | "union" => ItemKind::Struct,
            "enum" => ItemKind::Enum,
            "trait" => ItemKind::Trait,
            "interface" => ItemKind::Interface,
            "impl" => ItemKind::Impl,
            "class" => ItemKind::Class,
            "mod" | "module" | "namespace" => ItemKind::Module,
            "const" | "static" | "var" | "let" => ItemKind::Const,
            "type" => ItemKind::Type,
            "macro" => ItemKind::Macro,
            _ => return None,
        })
    }

    /// Sus hijos aparecen anidados en el esqueleto.
    const fn is_container(self) -> bool {
        matches!(
            self,
            ItemKind::Impl
                | ItemKind::Trait
                | ItemKind::Module
                | ItemKind::Class
                | ItemKind::Interface
        )
    }
}

/// Una definición del archivo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: ItemKind,
    pub name: String,
    /// Tipo o módulo que la contiene (`Agent` en `impl Agent { fn new }`).
    pub parent: Option<String>,
    /// Firma en una línea, sin cuerpo.
    pub signature: String,
    /// Primera línea de la documentación.
    pub doc: Option<String>,
    /// Líneas desde 1, incluidas.
    pub start_line: u32,
    pub end_line: u32,
    /// Bytes de la definición completa (con `export` o decoradores).
    pub start_byte: usize,
    pub end_byte: usize,
    pub depth: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outline {
    pub lang: Lang,
    pub lines: u32,
    pub items: Vec<Item>,
}

impl Outline {
    /// Bytes aproximados en memoria, para el tope de la caché.
    pub(crate) fn cost(&self) -> usize {
        64 + self
            .items
            .iter()
            .map(|i| {
                96 + i.name.len()
                    + i.signature.len()
                    + i.doc.as_ref().map_or(0, String::len)
                    + i.parent.as_ref().map_or(0, String::len)
            })
            .sum::<usize>()
    }
}

/// Firmas más largas se cortan con `…`.
const MAX_SIG: usize = 200;
const MAX_DOC: usize = 120;

pub(crate) fn parse(lang: Lang, src: &str) -> Result<Tree, CodeError> {
    thread_local! {
        // Un parser por lenguaje y por hilo: crear uno y cargarle la
        // gramática cuesta más que analizar un archivo chico.
        static PARSERS: RefCell<HashMap<Lang, Parser>> = RefCell::new(HashMap::new());
    }
    PARSERS.with(|cell| {
        let mut parsers = cell.borrow_mut();
        let p = match parsers.entry(lang) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(v) => {
                let language = lang
                    .language()
                    .ok_or_else(|| CodeError::Unsupported(lang.name().into()))?;
                let mut p = Parser::new();
                p.set_language(&language)
                    .map_err(|_| CodeError::Unsupported(lang.name().into()))?;
                v.insert(p)
            }
        };
        p.parse(src, None)
            .ok_or_else(|| CodeError::Parse(lang.name().into()))
    })
}

/// El esqueleto de `src`.
pub fn outline(lang: Lang, src: &str) -> Result<Outline, CodeError> {
    let tree = parse(lang, src)?;
    let mut w = Walker {
        spec: lang.spec(),
        src,
        items: Vec::new(),
    };
    w.visit(tree.root_node(), 0, None, None);
    let lines = memchr_count(src) + u32::from(!src.is_empty() && !src.ends_with('\n'));
    Ok(Outline {
        lang,
        lines,
        items: w.items,
    })
}

fn memchr_count(s: &str) -> u32 {
    u32::try_from(s.bytes().filter(|&b| b == b'\n').count()).unwrap_or(u32::MAX)
}

struct Walker<'a> {
    spec: &'static Spec,
    src: &'a str,
    items: Vec<Item>,
}

impl<'a> Walker<'a> {
    fn text(&self, n: Node<'_>) -> &'a str {
        self.src.get(n.byte_range()).unwrap_or_default()
    }

    fn kind_of(&self, n: Node<'_>) -> Option<ItemKind> {
        self.spec
            .items
            .iter()
            .find(|(k, _)| *k == n.kind())
            .map(|(_, v)| *v)
    }

    /// `anchor` es el envoltorio más externo (`export`, decoradores): da el
    /// rango completo, y `above` son los comentarios y atributos pegados
    /// encima de él, de donde sale la documentación. Se recorre una sola vez
    /// con un cursor: `prev_sibling` de tree-sitter es lineal y buscar hacia
    /// arriba desde cada definición saldría cuadrático.
    fn visit<'t>(
        &mut self,
        node: Node<'t>,
        depth: u16,
        parent: Option<&str>,
        anchor: Option<(Node<'t>, &[Node<'t>])>,
    ) {
        let mut cursor = node.walk();
        if !cursor.goto_first_child() {
            return;
        }
        let mut above: Vec<Node<'t>> = Vec::new();
        loop {
            let child = cursor.node();
            let k = child.kind();
            if k.contains("comment") || self.spec.skip_above.contains(&k) {
                above.push(child);
            } else {
                let here = anchor.unwrap_or((child, above.as_slice()));
                if let Some(kind) = self.kind_of(child) {
                    self.item(child, kind, depth, parent, here);
                } else if self.spec.wrappers.contains(&k) {
                    self.visit(child, depth, parent, Some(here));
                }
                above.clear();
            }
            if !cursor.goto_next_sibling() {
                break;
            }
        }
    }

    fn item(
        &mut self,
        node: Node<'_>,
        mut kind: ItemKind,
        depth: u16,
        parent: Option<&str>,
        (anchor, above): (Node<'_>, &[Node<'_>]),
    ) {
        let name = self.name(node, kind);
        let mut signature = self.signature(node);
        if node.kind() == "variable_declarator"
            && let Some(value) = node.child_by_field_name("value")
        {
            if matches!(
                value.kind(),
                "arrow_function" | "function_expression" | "function" | "generator_function"
            ) {
                kind = ItemKind::Function;
                let end = value
                    .child_by_field_name("body")
                    .map_or(value.end_byte(), |b| b.start_byte());
                signature = one_line(self.src.get(node.start_byte()..end).unwrap_or_default());
            } else {
                signature = one_line(
                    self.src
                        .get(node.start_byte()..value.start_byte())
                        .unwrap_or_default(),
                );
            }
        }
        let doc = match self.spec.doc {
            DocStyle::Above(prefixes) => self.doc_above(anchor, above, prefixes),
            DocStyle::Docstring => self.docstring(node),
        };
        let parent = parent.map(str::to_owned);
        let container = kind.is_container().then(|| name.clone());
        self.items.push(Item {
            kind,
            name,
            parent,
            signature,
            doc,
            start_line: line(anchor.start_position().row),
            end_line: line(anchor.end_position().row),
            start_byte: anchor.start_byte(),
            end_byte: anchor.end_byte(),
            depth,
        });
        if let Some(container) = container
            && let Some(body) = node.child_by_field_name("body")
        {
            self.visit(body, depth.saturating_add(1), Some(&container), None);
        }
    }

    fn name(&self, node: Node<'_>, kind: ItemKind) -> String {
        if kind == ItemKind::Impl {
            // `impl<T> Trait for Agent<T>` → `Agent`: lo que se busca con `Agent::metodo`.
            return node
                .child_by_field_name("type")
                .map(|t| self.type_name(t))
                .unwrap_or_default();
        }
        node.child_by_field_name("name")
            .map(|n| self.text(n).to_owned())
            .unwrap_or_default()
    }

    /// Nombre de un tipo sin genéricos ni ruta: `a::B<T>` → `B`.
    fn type_name(&self, t: Node<'_>) -> String {
        match t.kind() {
            "generic_type" => t
                .child_by_field_name("type")
                .map(|x| self.type_name(x))
                .unwrap_or_default(),
            "scoped_type_identifier" => t
                .child_by_field_name("name")
                .map(|x| self.text(x).to_owned())
                .unwrap_or_default(),
            _ => self.text(t).to_owned(),
        }
    }

    /// Desde el inicio hasta el cuerpo; sin cuerpo, la primera línea.
    fn signature(&self, node: Node<'_>) -> String {
        let raw = match node.child_by_field_name("body") {
            Some(body) => self
                .src
                .get(node.start_byte()..body.start_byte())
                .unwrap_or_default(),
            None => self.text(node).lines().next().unwrap_or_default(),
        };
        one_line(raw)
    }

    fn doc_above(&self, anchor: Node<'_>, above: &[Node<'_>], prefixes: &[&str]) -> Option<String> {
        let mut comments = Vec::new();
        let mut row = anchor.start_position().row;
        for &n in above.iter().rev() {
            if self.spec.skip_above.contains(&n.kind()) {
                row = n.start_position().row;
                continue;
            }
            // Solo comentarios pegados: una línea en blanco corta el bloque.
            // Un `//` de línea termina en la columna 0 de la línea siguiente.
            let end = n.end_position();
            let end_row = if end.column == 0 {
                end.row.saturating_sub(1)
            } else {
                end.row
            };
            if end_row + 1 < row {
                break;
            }
            comments.push(n);
            row = n.start_position().row;
        }
        // El de más arriba es el principio del bloque.
        comments
            .iter()
            .rev()
            .map(|n| self.text(*n))
            .filter(|t| prefixes.iter().any(|p| t.starts_with(p)))
            .find_map(first_doc_line)
    }

    fn docstring(&self, node: Node<'_>) -> Option<String> {
        let body = node.child_by_field_name("body")?;
        let first = body.named_child(0)?;
        if first.kind() != "expression_statement" {
            return None;
        }
        let s = first.named_child(0)?;
        if s.kind() != "string" {
            return None;
        }
        first_doc_line(self.text(s))
    }
}

fn line(row: usize) -> u32 {
    u32::try_from(row + 1).unwrap_or(u32::MAX)
}

/// Junta espacios y saltos y quita lo que sobra al final (`{`, `:`, `;`, `=`).
fn one_line(raw: &str) -> String {
    let mut s = String::with_capacity(raw.len().min(MAX_SIG + 4));
    for (i, w) in raw.split_whitespace().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(w);
        if s.len() > MAX_SIG {
            break;
        }
    }
    let s = s.trim_end_matches(['{', ':', ';', '=', ' ']).to_owned();
    cut(s, MAX_SIG)
}

fn cut(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut i = max;
        while !s.is_char_boundary(i) {
            i -= 1;
        }
        s.truncate(i);
        s.push('…');
    }
    s
}

/// Primera línea con texto de un comentario o docstring, sin marcadores.
fn first_doc_line(t: &str) -> Option<String> {
    t.lines()
        .map(|l| {
            l.trim()
                .trim_start_matches(['/', '*', '!'])
                .trim_start_matches("r\"\"\"")
                .trim_start_matches("\"\"\"")
                .trim_start_matches("'''")
                .trim_end_matches("*/")
                .trim_end_matches("\"\"\"")
                .trim_end_matches("'''")
                .trim()
        })
        .find(|l| !l.is_empty())
        .map(|l| cut(l.to_owned(), MAX_DOC))
}

/// El esqueleto como texto para el modelo: una línea por definición,
/// `inicio-fin  firma  // doc`, con sangría por nivel.
pub fn render(path: &str, o: &Outline) -> String {
    let mut out = String::with_capacity(64 + o.items.len() * 64);
    let _ = writeln!(
        out,
        "{path} · {} · {} líneas · {} definiciones",
        o.lang.name(),
        o.lines,
        o.items.len()
    );
    if o.items.is_empty() {
        out.push_str("(sin definiciones; usa fs.read)\n");
    }
    for i in &o.items {
        for _ in 0..i.depth {
            out.push_str("  ");
        }
        let _ = write!(out, "{}-{}  {}", i.start_line, i.end_line, i.signature);
        if let Some(d) = &i.doc {
            let _ = write!(out, "  // {d}");
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sigs(lang: Lang, src: &str) -> Vec<(u16, String, Option<String>, Option<String>)> {
        outline(lang, src)
            .expect("outline")
            .items
            .into_iter()
            .map(|i| (i.depth, i.signature, i.doc, i.parent))
            .collect()
    }

    #[test]
    fn rust_con_impl_doc_y_atributos() {
        let src = r#"//! Módulo.
use std::fmt;

/// Un agente.
/// Segunda línea.
#[derive(Debug)]
pub struct Agent<M> {
    model: M,
}

impl<M: Clone> Agent<M> {
    /// Crea el agente.
    pub fn new(model: M) -> Self {
        Self { model }
    }

    fn privado(&self) {}
}

pub trait Port {
    /// Corre.
    fn run(&self) -> u32;
}

pub const MAX: usize = 3;

mod dentro {
    pub enum E { A, B }
}
"#;
        let o = outline(Lang::Rust, src).expect("outline");
        let got: Vec<_> = o
            .items
            .iter()
            .map(|i| (i.depth, i.kind, i.name.as_str(), i.signature.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, ItemKind::Struct, "Agent", "pub struct Agent<M>"),
                (0, ItemKind::Impl, "Agent", "impl<M: Clone> Agent<M>"),
                (1, ItemKind::Function, "new", "pub fn new(model: M) -> Self"),
                (1, ItemKind::Function, "privado", "fn privado(&self)"),
                (0, ItemKind::Trait, "Port", "pub trait Port"),
                (1, ItemKind::Function, "run", "fn run(&self) -> u32"),
                (0, ItemKind::Const, "MAX", "pub const MAX: usize = 3"),
                (0, ItemKind::Module, "dentro", "mod dentro"),
                (1, ItemKind::Enum, "E", "pub enum E"),
            ]
        );
        assert_eq!(o.items[0].doc.as_deref(), Some("Un agente."));
        // El rango empieza en el struct (los atributos van aparte).
        assert_eq!((o.items[0].start_line, o.items[0].end_line), (7, 9));
        assert_eq!(o.items[2].doc.as_deref(), Some("Crea el agente."));
        assert_eq!(o.items[2].parent.as_deref(), Some("Agent"));
        assert_eq!(o.items[3].doc, None);
        assert_eq!(o.items[5].doc.as_deref(), Some("Corre."));
        assert_eq!(o.lines, 29);
    }

    #[test]
    fn rust_comentario_separado_no_es_doc() {
        let src = "/// Suelto.\n\nfn f() {}\n// normal\nfn g() {}\n";
        let s = sigs(Lang::Rust, src);
        assert_eq!(s[0].2, None);
        assert_eq!(s[1].2, None, "un // normal no es documentación");
    }

    #[test]
    fn typescript_export_clase_y_flechas() {
        let src = r#"/** Suma dos números. */
export function sum(a: number, b: number): number {
  return a + b;
}

export const twice = (x: number): number => x * 2;
const LIMIT = 10;

export interface Port {
  run(): void;
}

/** Un servicio. */
export class Service extends Base {
  /** Arranca. */
  async start(port: number): Promise<void> {}
}

export type Id = string;
enum Color { Red }
"#;
        let got = sigs(Lang::TypeScript, src);
        let s: Vec<_> = got.iter().map(|g| (g.0, g.1.as_str())).collect();
        assert_eq!(
            s,
            vec![
                (0, "function sum(a: number, b: number): number"),
                (0, "twice = (x: number): number =>"),
                (0, "LIMIT"),
                (0, "interface Port"),
                (1, "run(): void"),
                (0, "class Service extends Base"),
                (1, "async start(port: number): Promise<void>"),
                (0, "type Id = string"),
                (0, "enum Color"),
            ]
        );
        assert_eq!(got[0].2.as_deref(), Some("Suma dos números."));
        assert_eq!(got[5].2.as_deref(), Some("Un servicio."));
        assert_eq!(got[6].2.as_deref(), Some("Arranca."));
        assert_eq!(got[6].3.as_deref(), Some("Service"));
    }

    #[test]
    fn javascript_y_tsx() {
        let js = "function a(x) { return x }\nclass B { m() {} }\nmodule.exports = { a };\n";
        let s = sigs(Lang::JavaScript, js);
        assert_eq!(s.len(), 3, "{s:?}");
        let tsx = "export function App(): JSX.Element { return <div/>; }\n";
        assert_eq!(sigs(Lang::Tsx, tsx)[0].1, "function App(): JSX.Element");
    }

    #[test]
    fn python_con_docstring_y_decorador() {
        let src = r#"import os

def top(a: int, b=2) -> int:
    """Suma.

    Más detalle.
    """
    return a + b

@dataclass
class Pedido(Base):
    '''Un pedido.'''

    def total(self) -> float:
        return 0.0

    def _interno(self):
        pass
"#;
        let got = sigs(Lang::Python, src);
        let s: Vec<_> = got.iter().map(|g| (g.0, g.1.as_str())).collect();
        assert_eq!(
            s,
            vec![
                (0, "def top(a: int, b=2) -> int"),
                (0, "class Pedido(Base)"),
                (1, "def total(self) -> float"),
                (1, "def _interno(self)"),
            ]
        );
        assert_eq!(got[0].2.as_deref(), Some("Suma."));
        assert_eq!(got[1].2.as_deref(), Some("Un pedido."));
        let o = outline(Lang::Python, src).expect("outline");
        // El rango del decorado incluye el decorador.
        assert_eq!(o.items[1].start_line, 10);
    }

    #[test]
    fn go_funciones_metodos_y_tipos() {
        let src = r#"package main

// Server atiende pedidos.
type Server struct {
	port int
}

const Max = 3

// Start arranca el servidor.
func (s *Server) Start(ctx context.Context) error {
	return nil
}

func main() {}
"#;
        let got = sigs(Lang::Go, src);
        let s: Vec<_> = got.iter().map(|g| (g.0, g.1.as_str())).collect();
        assert_eq!(
            s,
            vec![
                (0, "Server struct"),
                (0, "Max = 3"),
                (0, "func (s *Server) Start(ctx context.Context) error"),
                (0, "func main()"),
            ]
        );
        assert_eq!(got[0].2.as_deref(), Some("Server atiende pedidos."));
        assert_eq!(got[2].2.as_deref(), Some("Start arranca el servidor."));
    }

    #[test]
    fn render_compacto() {
        let src = "/// Doc.\nfn f(a: u8) -> u8 {\n    a\n}\n";
        let o = outline(Lang::Rust, src).expect("outline");
        assert_eq!(
            render("src/a.rs", &o),
            "src/a.rs · Rust · 4 líneas · 1 definiciones\n2-4  fn f(a: u8) -> u8  // Doc.\n"
        );
        let vacio = outline(Lang::Rust, "").expect("outline");
        assert!(render("x.rs", &vacio).contains("sin definiciones"));
    }

    #[test]
    fn firma_larga_se_corta() {
        let params: Vec<String> = (0..80).map(|i| format!("a{i}: u32")).collect();
        let src = format!("fn larga({}) {{}}\n", params.join(", "));
        let s = &sigs(Lang::Rust, &src)[0].1;
        assert!(s.ends_with('…') && s.len() <= MAX_SIG + 3, "{s}");
    }

    #[test]
    fn kind_parse() {
        assert_eq!(ItemKind::parse("def"), Some(ItemKind::Function));
        assert_eq!(ItemKind::parse("struct"), Some(ItemKind::Struct));
        assert_eq!(ItemKind::parse("x"), None);
    }
}
