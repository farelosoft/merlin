//! Capacidades de alojamiento de código y CI (GitHub en v0.1).
//!
//! Commit y ramas locales son git (adaptador local); aquí solo lo remoto.

use crate::PortError;
use merlin_domain::PermissionClass;
use serde::{Deserialize, Serialize};
use std::future::Future;

/// Empujar una rama al remoto. Nunca forzado: ese caso no existe en el puerto.
pub const PUSH_CLASS: PermissionClass = PermissionClass::Write;
/// Abrir un PR publica trabajo hacia otras personas.
pub const OPEN_PR_CLASS: PermissionClass = PermissionClass::Write;
/// Re-ejecutar CI consume recursos compartidos.
pub const CI_RERUN_CLASS: PermissionClass = PermissionClass::Write;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RepoRef {
    pub owner: String,
    pub name: String,
}

impl RepoRef {
    /// `owner/name` desde la URL de un remoto de GitHub: HTTPS
    /// (`https://github.com/o/r(.git)`), SSH (`git@github.com:o/r.git`) o
    /// `ssh://git@github.com/o/r`. `None` si no es de `github.com` o no tiene
    /// la forma `owner/name`.
    pub fn from_remote_url(url: &str) -> Option<Self> {
        let url = url.trim();
        let path = if let Some(rest) = url.strip_prefix("git@github.com:") {
            rest
        } else {
            let rest = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
                .or_else(|| url.strip_prefix("ssh://"))
                .or_else(|| url.strip_prefix("git://"))?;
            // Usuario opcional (`git@`, `x-access-token:…@`) antes del host.
            let rest = rest.rsplit_once('@').map_or(rest, |(_, h)| h);
            let rest = rest
                .strip_prefix("github.com")
                .or_else(|| rest.strip_prefix("www.github.com"))?;
            let rest = rest.strip_prefix(":22").unwrap_or(rest);
            rest.strip_prefix('/')?
        };
        let path = path.trim_end_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        let (owner, name) = path.split_once('/')?;
        let ok = |s: &str| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        };
        (ok(owner) && ok(name)).then(|| Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }
}

impl std::fmt::Display for RepoRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewPullRequest {
    pub head: String,
    pub base: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    pub head: String,
    pub head_sha: String,
    pub open: bool,
    /// El cuerpo como está ahora en el host (alguien pudo editarlo).
    #[serde(default)]
    pub body: String,
}

pub trait CodeHost: Send + Sync {
    /// Empuja `branch` local al remoto (crea o avanza; nunca reescribe historia).
    fn push(
        &self,
        repo: &RepoRef,
        branch: &str,
    ) -> impl Future<Output = Result<String, PortError>> + Send;

    fn open_pull_request(
        &self,
        repo: &RepoRef,
        pr: &NewPullRequest,
    ) -> impl Future<Output = Result<PullRequest, PortError>> + Send;

    /// PR abierto cuya rama es `head`, si existe (para no duplicar).
    fn find_pull_request(
        &self,
        repo: &RepoRef,
        head: &str,
    ) -> impl Future<Output = Result<Option<PullRequest>, PortError>> + Send;

    /// Reemplaza el cuerpo del PR `number`; el título y lo demás quedan.
    fn update_pull_request_body(
        &self,
        repo: &RepoRef,
        number: u64,
        body: &str,
    ) -> impl Future<Output = Result<(), PortError>> + Send;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Queued,
    InProgress,
    Completed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckConclusion {
    Success,
    Failure,
    Cancelled,
    Skipped,
    TimedOut,
    Neutral,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRun {
    pub id: u64,
    pub name: String,
    pub status: CheckStatus,
    pub conclusion: Option<CheckConclusion>,
}

impl CheckRun {
    pub fn is_failed(&self) -> bool {
        matches!(
            self.conclusion,
            Some(CheckConclusion::Failure | CheckConclusion::TimedOut | CheckConclusion::Cancelled)
        )
    }
}

pub trait CiProvider: Send + Sync {
    fn checks(
        &self,
        repo: &RepoRef,
        sha: &str,
    ) -> impl Future<Output = Result<Vec<CheckRun>, PortError>> + Send;

    /// Cola del log de un check fallido (los últimos `max_bytes`), ya redactado.
    fn failed_log(
        &self,
        repo: &RepoRef,
        check_id: u64,
        max_bytes: usize,
    ) -> impl Future<Output = Result<String, PortError>> + Send;

    fn rerun(
        &self,
        repo: &RepoRef,
        check_id: u64,
    ) -> impl Future<Output = Result<(), PortError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::RepoRef;

    fn r(o: &str, n: &str) -> Option<RepoRef> {
        Some(RepoRef {
            owner: o.into(),
            name: n.into(),
        })
    }

    #[test]
    fn repo_desde_las_formas_de_remoto() {
        for url in [
            "https://github.com/farelosoft/merlin.git",
            "https://github.com/farelosoft/merlin",
            "https://github.com/farelosoft/merlin/",
            "git@github.com:farelosoft/merlin.git",
            "ssh://git@github.com/farelosoft/merlin.git",
            "ssh://git@github.com:22/farelosoft/merlin",
            "https://x-access-token:abc@github.com/farelosoft/merlin.git",
            "  git@github.com:farelosoft/merlin.git\n",
        ] {
            assert_eq!(
                RepoRef::from_remote_url(url),
                r("farelosoft", "merlin"),
                "{url}"
            );
        }
        assert_eq!(
            RepoRef::from_remote_url("git@github.com:a-b/c_d.e.git"),
            r("a-b", "c_d.e")
        );
    }

    #[test]
    fn repo_rechaza_lo_que_no_es_github() {
        for url in [
            "https://gitlab.com/o/r.git",
            "git@bitbucket.org:o/r.git",
            "https://github.com.evil.example/o/r",
            "https://github.com/o",
            "https://github.com/o/r/extra",
            "https://github.com/../r",
            "/tmp/repo",
            "",
        ] {
            assert_eq!(RepoRef::from_remote_url(url), None, "{url}");
        }
    }
}
