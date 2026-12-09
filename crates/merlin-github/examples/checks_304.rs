//! Costo de una consulta de checks que GitHub responde con `304` (ADR-0021
//! §4): el daemon la repite cada 15–60 s mientras espera al CI, así que
//! tiene que ser casi gratis. Sin red: el transporte responde en memoria.
//!
//! ```sh
//! cargo run --release -p merlin-github --example checks_304
//! ```
//!
//! Presupuesto: < 1 ms de CPU por consulta (incluye el hilo propio de cada
//! petición).
#![allow(clippy::print_stdout, clippy::expect_used)]

use merlin_github::GitHub;
use merlin_github::http::{Http, Request, Response};
use merlin_ports::{CiProvider, PortError, RepoRef};
use std::time::Instant;

const ROUNDS: u32 = 2_000;

/// La primera vez, 30 checks con `ETag`; después, `304`.
struct NotModified {
    body: Vec<u8>,
}

impl Http for NotModified {
    fn send(&self, req: &Request) -> Result<Response, PortError> {
        Ok(match req.if_none_match {
            Some(_) => Response {
                status: 304,
                ..Response::default()
            },
            None => Response {
                status: 200,
                etag: Some("\"abc\"".into()),
                body: self.body.clone(),
                ..Response::default()
            },
        })
    }
}

fn main() {
    let runs: Vec<String> = (0..30)
        .map(|i| {
            format!(
                r#"{{"id":{i},"name":"job {i}","status":"completed","conclusion":"success","html_url":"https://github.com/o/r/runs/{i}"}}"#
            )
        })
        .collect();
    let body = format!(r#"{{"total_count":30,"check_runs":[{}]}}"#, runs.join(",")).into_bytes();
    let gh = GitHub::new(NotModified { body });
    let repo = RepoRef {
        owner: "o".into(),
        name: "r".into(),
    };
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let first = pollster::block_on(gh.checks(&repo, sha)).expect("primera consulta");
    assert_eq!(first.len(), 30);

    let start = Instant::now();
    for _ in 0..ROUNDS {
        let again = pollster::block_on(gh.checks(&repo, sha)).expect("304");
        assert_eq!(again.len(), 30);
    }
    let each = start.elapsed() / ROUNDS;
    println!("checks con 304: {each:?} por consulta ({ROUNDS} rondas, 30 checks en caché)");
    assert!(each.as_micros() < 1_000, "pasa el presupuesto de 1 ms");
}
