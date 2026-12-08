//! Contra GitHub de verdad, solo lecturas. Se corre a mano:
//!
//! ```sh
//! GITHUB_TOKEN="$(gh auth token)" cargo test -p merlin-github --test live -- --ignored
//! ```
//!
//! `MERLIN_GITHUB_REPO` (owner/name) y `MERLIN_GITHUB_ISSUE` eligen el repo
//! de prueba; por defecto, el de merlin y el issue #161.
#![allow(clippy::expect_used)]

use merlin_github::GitHub;
use merlin_ports::{CiProvider, CodeHost, IssueTracker, PortError, RepoRef};
use pollster::block_on;

fn repo() -> RepoRef {
    let r = std::env::var("MERLIN_GITHUB_REPO").unwrap_or_else(|_| "farelosoft/merlin".into());
    let (owner, name) = r.split_once('/').expect("owner/name");
    RepoRef {
        owner: owner.into(),
        name: name.into(),
    }
}

#[test]
#[ignore = "red: GitHub real con GITHUB_TOKEN"]
fn lecturas_reales() {
    let gh = GitHub::connect().expect("token");
    let account = block_on(gh.account()).expect("cuenta");
    assert!(!account.login.is_empty());
    let n: u64 = std::env::var("MERLIN_GITHUB_ISSUE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(161);
    let issue = block_on(gh.issue(&repo(), n)).expect("issue");
    assert_eq!(issue.number, n);
    assert_eq!(
        block_on(gh.find_pull_request(&repo(), "merlin-rama-que-no-existe")).expect("buscar"),
        None
    );
    assert!(matches!(
        block_on(gh.failed_log(&repo(), 1, 64)),
        Err(PortError::NotFound(_))
    ));
}
