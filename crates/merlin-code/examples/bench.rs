//! Mide `outline` en frío y desde la caché, y cuánto pesa el esqueleto frente
//! al archivo entero (lo que leería `fs.read`).
//! Uso: cargo run --release -p merlin-code --example bench -- <archivo>...
#![allow(clippy::print_stdout, clippy::expect_used, clippy::panic)]

use merlin_code::{Lang, OutlineCache, outline, render};
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    for arg in std::env::args().skip(1) {
        let path = PathBuf::from(&arg);
        let src = std::fs::read_to_string(&path).expect("leer");
        let lang = Lang::from_path(&path).expect("lenguaje");
        let runs = 50;
        // Frío: parsear y armar el esqueleto (sin caché).
        let t = Instant::now();
        let mut items = 0;
        for _ in 0..runs {
            items = outline(lang, &src).expect("outline").items.len();
        }
        let cold = t.elapsed().as_secs_f64() * 1000.0 / f64::from(runs);
        // Solo el parser de tree-sitter, para separar su parte.
        let language = lang_of(lang);
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&language).expect("lang");
        let t = Instant::now();
        for _ in 0..runs {
            parser.parse(&src, None).expect("parse");
        }
        let parse = t.elapsed().as_secs_f64() * 1000.0 / f64::from(runs);
        // Caché: metadata + búsqueda.
        let cache = OutlineCache::default();
        let o = cache.get(&path, &arg).expect("get");
        let t = Instant::now();
        for _ in 0..1000 {
            cache.get(&path, &arg).expect("get");
        }
        let hot = t.elapsed().as_secs_f64() * 1000.0 / 1000.0;
        let text = render(&arg, &o);
        println!(
            "{arg}: {} líneas, {items} definiciones · frío {cold:.2} ms (parser {parse:.2}) · caché {hot:.3} ms · \
             esqueleto {} B frente a {} B del archivo ({:.0} %)",
            o.lines,
            text.len(),
            src.len(),
            100.0 * text.len() as f64 / src.len() as f64
        );
    }
}

fn lang_of(l: Lang) -> tree_sitter::Language {
    match l {
        Lang::Rust => tree_sitter::Language::new(tree_sitter_rust::LANGUAGE),
        _ => panic!("el bench de parser solo mide Rust"),
    }
}
