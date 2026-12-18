//! `merlin-github`: el adaptador de GitHub (ADR-0021). Implementa
//! [`CodeHost`], [`CiProvider`] e [`IssueTracker`] sobre la API REST v3; el
//! estado en un Project (v2) solo existe en GraphQL ([`IssueTracker::set_status`]).
//!
//! - El token solo lo lee el harness ([`token`]); el modelo nunca lo ve.
//! - El push no va por la API: lo hace `git` con el token solo en su entorno
//!   (HU #167). Aquí [`CodeHost::push`] devuelve un error que lo explica.
//! - Las consultas de checks usan `ETag`: una respuesta `304` no gasta cuota
//!   y devuelve lo que ya se tenía.
//! - Cada petición corre en un hilo propio (ureq es bloqueante); el futuro
//!   no bloquea el runtime del daemon.
//! - Todo mensaje de error pasa por el redactor de `merlin-domain`.

mod api;
pub mod http;
pub mod token;

use http::{Http, Overflow, Request, Response, UreqHttp};
use merlin_ports::{
    CheckRun, CiProvider, CodeHost, Issue, IssueTracker, IssueUpdate, NewPullRequest, PortError,
    PullRequest, RepoRef,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
pub use token::Token;

/// Entradas de la caché de `ETag` antes de vaciarla.
const ETAG_CACHE: usize = 64;
/// Checks por página (máximo de la API).
const PER_PAGE: usize = 100;
/// Páginas de checks como mucho (500 checks por commit).
const MAX_PAGES: usize = 5;

/// URL de la primera página → (`ETag`, checks).
type EtagCache = HashMap<String, (String, Vec<CheckRun>)>;

/// Cliente de GitHub. Barato de clonar.
#[derive(Debug)]
pub struct GitHub<H = UreqHttp> {
    http: Arc<H>,
    etags: Arc<Mutex<EtagCache>>,
}

impl<H> Clone for GitHub<H> {
    fn clone(&self) -> Self {
        Self {
            http: Arc::clone(&self.http),
            etags: Arc::clone(&self.etags),
        }
    }
}

impl GitHub<UreqHttp> {
    /// Con el token de `GITHUB_TOKEN` o del llavero.
    pub fn connect() -> Result<Self, PortError> {
        let (token, _) = Token::load()?;
        Ok(Self::new(UreqHttp::new(token)))
    }
}

/// La cuenta del token, para confirmar que quedó conectado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub login: String,
    /// Permisos de un token clásico (`repo, workflow…`); `None` en los
    /// *fine-grained*, que no los informan.
    pub scopes: Option<String>,
}

impl<H: Http> GitHub<H> {
    pub fn new(http: H) -> Self {
        Self {
            http: Arc::new(http),
            etags: Arc::default(),
        }
    }

    /// Ejecuta la petición en un hilo propio.
    async fn send(&self, req: Request) -> Result<Response, PortError> {
        let http = Arc::clone(&self.http);
        let (tx, rx) = futures_channel::oneshot::channel();
        std::thread::Builder::new()
            .name("merlin-github".into())
            .spawn(move || {
                let _ = tx.send(http.send(&req));
            })
            .map_err(|e| PortError::Other(format!("github: no se pudo crear el hilo: {e}")))?;
        rx.await
            .map_err(|_| PortError::Other("github: el hilo terminó sin respuesta".into()))?
    }

    /// `GET`, exigiendo 2xx.
    async fn get_json<T: serde::de::DeserializeOwned>(&self, path: String) -> Result<T, PortError> {
        let resp = self.send(Request::get(path.clone())).await?;
        ok(&path, &resp)?;
        decode(&path, &resp.body)
    }

    /// Una consulta GraphQL. Los errores vienen con `200` y una lista
    /// `errors`: se pasan al puerto por su `type`.
    async fn graphql<T: serde::de::DeserializeOwned>(
        &self,
        query: &str,
        variables: serde_json::Value,
    ) -> Result<T, PortError> {
        const PATH: &str = "/graphql";
        let json =
            serde_json::to_vec(&serde_json::json!({ "query": query, "variables": variables }))
                .map_err(|e| PortError::Other(format!("github: {e}")))?;
        let resp = self.send(Request::post(PATH, json)).await?;
        ok(PATH, &resp)?;
        let r: api::GraphQl<T> = decode(PATH, &resp.body)?;
        if let Some(e) = r.errors.into_iter().next() {
            let msg = merlin_domain::redact(&e.message).into_owned();
            return Err(match e.kind.as_deref() {
                Some("NOT_FOUND") => PortError::NotFound(format!("github: {msg}")),
                Some("FORBIDDEN" | "INSUFFICIENT_SCOPES") => {
                    PortError::Unauthorized(format!("github: {msg}"))
                }
                _ => PortError::Invalid(format!("github: {msg}")),
            });
        }
        r.data
            .ok_or_else(|| PortError::Other("github: GraphQL sin datos ni errores".into()))
    }

    /// A quién pertenece el token.
    pub async fn account(&self) -> Result<Account, PortError> {
        let resp = self.send(Request::get("/user")).await?;
        ok("/user", &resp)?;
        let user: api::User = decode("/user", &resp.body)?;
        Ok(Account {
            login: user.login,
            scopes: resp.scopes,
        })
    }

    /// Checks del commit, con la caché de `ETag` en la primera página.
    async fn check_runs(&self, repo: &RepoRef, sha: &str) -> Result<Vec<CheckRun>, PortError> {
        let base = format!(
            "{}/commits/{}/check-runs?per_page={PER_PAGE}",
            repo_path(repo),
            segment(sha)?
        );
        let cached = self
            .etags
            .lock()
            .map_err(|_| poisoned())?
            .get(&base)
            .cloned();
        let mut req = Request::get(base.clone());
        req.if_none_match = cached.as_ref().map(|(etag, _)| etag.clone());
        let resp = self.send(req).await?;
        if resp.status == 304
            && let Some((_, runs)) = cached
        {
            return Ok(runs);
        }
        ok(&base, &resp)?;
        let first: api::CheckRuns = decode(&base, &resp.body)?;
        let total = first.total_count;
        let mut runs: Vec<CheckRun> = first.check_runs.into_iter().map(api::check_run).collect();
        let mut page = 2;
        while runs.len() < total && page <= MAX_PAGES {
            let path = format!("{base}&page={page}");
            let more: api::CheckRuns = self.get_json(path).await?;
            if more.check_runs.is_empty() {
                break;
            }
            runs.extend(more.check_runs.into_iter().map(api::check_run));
            page += 1;
        }
        if let Some(etag) = resp.etag {
            let mut cache = self.etags.lock().map_err(|_| poisoned())?;
            if cache.len() >= ETAG_CACHE {
                cache.clear();
            }
            cache.insert(base, (etag, runs.clone()));
        }
        Ok(runs)
    }
}

impl<H: Http> CodeHost for GitHub<H> {
    async fn push(&self, _repo: &RepoRef, branch: &str) -> Result<String, PortError> {
        Err(PortError::Invalid(format!(
            "el push de {branch} lo hace git con el token solo en su entorno (ADR-0021, HU #167), no la API"
        )))
    }

    async fn open_pull_request(
        &self,
        repo: &RepoRef,
        pr: &NewPullRequest,
    ) -> Result<PullRequest, PortError> {
        let path = format!("{}/pulls", repo_path(repo));
        let body = serde_json::to_vec(&api::NewPull {
            title: &pr.title,
            head: &pr.head,
            base: &pr.base,
            body: &pr.body,
            draft: pr.draft,
        })
        .map_err(|e| PortError::Other(format!("github: {e}")))?;
        let resp = self.send(Request::post(path.clone(), body)).await?;
        ok(&path, &resp)?;
        let pull: api::Pull = decode(&path, &resp.body)?;
        Ok(pull.into())
    }

    async fn find_pull_request(
        &self,
        repo: &RepoRef,
        head: &str,
    ) -> Result<Option<PullRequest>, PortError> {
        let path = format!(
            "{}/pulls?state=open&per_page=1&head={}:{}",
            repo_path(repo),
            encode(&repo.owner),
            encode(head)
        );
        let pulls: Vec<api::Pull> = self.get_json(path).await?;
        Ok(pulls.into_iter().next().map(Into::into))
    }

    async fn update_pull_request_body(
        &self,
        repo: &RepoRef,
        number: u64,
        body: &str,
    ) -> Result<(), PortError> {
        let path = format!("{}/pulls/{number}", repo_path(repo));
        let json = serde_json::to_vec(&api::PullBody { body })
            .map_err(|e| PortError::Other(format!("github: {e}")))?;
        let resp = self.send(Request::patch(path.clone(), json)).await?;
        ok(&path, &resp)
    }
}

impl<H: Http> CiProvider for GitHub<H> {
    async fn checks(&self, repo: &RepoRef, sha: &str) -> Result<Vec<CheckRun>, PortError> {
        self.check_runs(repo, sha).await
    }

    /// Cola del log del job de Actions (en Actions, el id del check es el
    /// del job). La descarga sigue la redirección sin el token.
    async fn failed_log(
        &self,
        repo: &RepoRef,
        check_id: u64,
        max_bytes: usize,
    ) -> Result<String, PortError> {
        let path = format!("{}/actions/jobs/{check_id}/logs", repo_path(repo));
        let mut req = Request::get(path.clone());
        req.max_body = max_bytes;
        req.overflow = Overflow::Tail;
        let resp = self.send(req).await?;
        if resp.status == 404 || resp.status == 410 {
            return Err(PortError::NotFound(format!(
                "log del check {check_id} (no existe, venció o no es de Actions)"
            )));
        }
        ok(&path, &resp)?;
        Ok(log_tail(&resp.body, max_bytes))
    }

    async fn rerun(&self, repo: &RepoRef, check_id: u64) -> Result<(), PortError> {
        let path = format!("{}/actions/jobs/{check_id}/rerun", repo_path(repo));
        let resp = self
            .send(Request::post(path.clone(), b"{}".to_vec()))
            .await?;
        ok(&path, &resp)
    }
}

impl<H: Http> IssueTracker for GitHub<H> {
    async fn issue(&self, repo: &RepoRef, number: u64) -> Result<Issue, PortError> {
        let path = format!("{}/issues/{number}", repo_path(repo));
        let issue: api::IssueBody = self.get_json(path).await?;
        if issue.pull_request.is_some() {
            return Err(PortError::Invalid(format!(
                "#{number} es un PR, no un issue"
            )));
        }
        Ok(issue.into())
    }

    async fn sub_issues(&self, repo: &RepoRef, number: u64) -> Result<Vec<Issue>, PortError> {
        let path = format!(
            "{}/issues/{number}/sub_issues?per_page=100",
            repo_path(repo)
        );
        let list: Vec<api::IssueBody> = self.get_json(path).await?;
        // Los de la lista no traen su padre: es `number`.
        Ok(list
            .into_iter()
            .map(|i| Issue {
                parent: Some(number),
                ..i.into()
            })
            .collect())
    }

    async fn update_issue(
        &self,
        repo: &RepoRef,
        number: u64,
        update: &IssueUpdate,
    ) -> Result<(), PortError> {
        let path = format!("{}/issues/{number}", repo_path(repo));
        if let Some(body) = &update.body {
            let json = serde_json::to_vec(&serde_json::json!({ "body": body }))
                .map_err(|e| PortError::Other(format!("github: {e}")))?;
            let resp = self.send(Request::patch(path.clone(), json)).await?;
            ok(&path, &resp)?;
        }
        if !update.add_labels.is_empty() {
            // `POST …/labels` suma; no reemplaza las que tiene.
            let path = format!("{path}/labels");
            let json = serde_json::to_vec(&serde_json::json!({ "labels": update.add_labels }))
                .map_err(|e| PortError::Other(format!("github: {e}")))?;
            let resp = self.send(Request::post(path.clone(), json)).await?;
            ok(&path, &resp)?;
        }
        Ok(())
    }

    async fn set_status(&self, repo: &RepoRef, number: u64, status: &str) -> Result<(), PortError> {
        let found: api::ItemsData = self
            .graphql(
                api::ITEMS_QUERY,
                serde_json::json!({
                    "owner": repo.owner, "name": repo.name,
                    "number": number,
                }),
            )
            .await?;
        let issue = found
            .repository
            .and_then(|r| r.issue)
            .ok_or_else(|| PortError::NotFound(format!("issue #{number}")))?;
        let mut moved = 0;
        for item in issue.project_items.nodes.into_iter().flatten() {
            let Some(field) = item.project.field else {
                continue;
            };
            let Some(option) = field.options.iter().find(|o| o.name == status) else {
                continue;
            };
            let _: serde_json::Value = self
                .graphql(
                    api::SET_STATUS,
                    serde_json::json!({
                        "project": item.project.id, "item": item.id,
                        "field": field.id, "option": option.id,
                    }),
                )
                .await?;
            moved += 1;
        }
        if moved == 0 {
            return Err(PortError::NotFound(format!(
                "el issue #{number} no está en un Project con el estado «{status}»"
            )));
        }
        Ok(())
    }
}

/// Texto de la cola del log: UTF-8 sin cortar un carácter, redactado y con
/// a lo sumo `max_bytes`.
fn log_tail(bytes: &[u8], max_bytes: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let red = merlin_domain::redact(&text);
    let mut start = red.len().saturating_sub(max_bytes);
    while !red.is_char_boundary(start) {
        start += 1;
    }
    red[start..].to_owned()
}

fn repo_path(repo: &RepoRef) -> String {
    format!("/repos/{}/{}", encode(&repo.owner), encode(&repo.name))
}

/// Un segmento de ruta sin `/`, `?` ni `#`.
fn segment(s: &str) -> Result<&str, PortError> {
    if s.is_empty()
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
    {
        return Err(PortError::Invalid(format!("ref inválida: {s:?}")));
    }
    Ok(s)
}

/// Codificación de porcentaje para un valor de query o un segmento.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn poisoned() -> PortError {
    PortError::Other("github: mutex envenenado".into())
}

fn decode<T: serde::de::DeserializeOwned>(path: &str, body: &[u8]) -> Result<T, PortError> {
    serde_json::from_slice(body).map_err(|e| {
        PortError::Other(format!(
            "github: respuesta inesperada de {}: {e}",
            strip_query(path)
        ))
    })
}

fn strip_query(path: &str) -> &str {
    path.split_once('?').map_or(path, |(p, _)| p)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// 2xx → `Ok`; el resto, al error del puerto que corresponde.
fn ok(path: &str, resp: &Response) -> Result<(), PortError> {
    if (200..300).contains(&resp.status) {
        return Ok(());
    }
    Err(status_error(path, resp, now_secs()))
}

fn status_error(path: &str, resp: &Response, now: u64) -> PortError {
    let path = strip_query(path);
    let msg = serde_json::from_slice::<api::ApiError>(&resp.body)
        .map(|e| e.text())
        .unwrap_or_default();
    let msg = merlin_domain::redact(&msg).into_owned();
    let rate_limited = resp.status == 429
        || (resp.status == 403 && (resp.remaining == Some(0) || resp.retry_after.is_some()));
    if rate_limited {
        let secs = resp
            .retry_after
            .or_else(|| resp.reset.map(|r| r.saturating_sub(now)))
            .unwrap_or(60);
        return PortError::RateLimited {
            retry_after_ms: secs.max(1) * 1000,
        };
    }
    match resp.status {
        401 => PortError::Unauthorized(format!(
            "GitHub rechazó el token (vencido o revocado); {}",
            token::HOW_TO_CONNECT
        )),
        403 => PortError::Unauthorized(format!("sin permiso para {path}: {msg}")),
        404 => PortError::NotFound(format!("{path} (no existe o el token no tiene acceso)")),
        409 | 422 => PortError::Invalid(if msg.is_empty() {
            format!("GitHub rechazó {path}")
        } else {
            msg
        }),
        s if s >= 500 => PortError::Unavailable(format!("GitHub respondió {s} en {path}")),
        s => PortError::Other(format!("GitHub respondió {s} en {path}: {msg}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(status: u16, body: &str) -> Response {
        Response {
            status,
            body: body.as_bytes().to_vec(),
            ..Response::default()
        }
    }

    #[test]
    fn errores_de_la_api_al_puerto() {
        let p = "/repos/o/r/pulls?head=x";
        assert!(matches!(
            status_error(p, &resp(401, "{}"), 0),
            PortError::Unauthorized(_)
        ));
        assert!(
            matches!(status_error(p, &resp(404, "{}"), 0), PortError::NotFound(m) if !m.contains('?'))
        );
        assert!(matches!(
            status_error(p, &resp(502, ""), 0),
            PortError::Unavailable(_)
        ));
        let dup = r#"{"message":"Validation Failed","errors":[{"resource":"PullRequest","code":"custom","message":"A pull request already exists for o:x."}]}"#;
        assert!(
            matches!(status_error(p, &resp(422, dup), 0), PortError::Invalid(m) if m.contains("already exists"))
        );
        let mut limit = resp(403, r#"{"message":"API rate limit exceeded"}"#);
        limit.remaining = Some(0);
        limit.reset = Some(130);
        assert_eq!(
            status_error(p, &limit, 100),
            PortError::RateLimited {
                retry_after_ms: 30_000
            }
        );
        let mut secondary = resp(403, "{}");
        secondary.retry_after = Some(5);
        assert_eq!(
            status_error(p, &secondary, 0),
            PortError::RateLimited {
                retry_after_ms: 5_000
            }
        );
        assert!(matches!(
            status_error(p, &resp(403, r#"{"message":"Resource not accessible"}"#), 0),
            PortError::Unauthorized(_)
        ));
    }

    #[test]
    fn el_error_no_filtra_secretos() {
        let body = r#"{"message":"bad ghp_0123456789abcdefghijABCDEFGHIJ0123"}"#;
        let e = status_error("/x", &resp(403, body), 0).to_string();
        assert!(!e.contains("ghp_0123"), "{e}");
    }

    #[test]
    fn cola_del_log_respeta_utf8_y_redacta() {
        let log = "paso 1\ntoken=ghp_0123456789abcdefghijABCDEFGHIJ0123\nfalló en ñandú";
        let tail = log_tail(log.as_bytes(), 1000);
        assert!(!tail.contains("ghp_0123"));
        let short = log_tail("ñandú".as_bytes(), 3);
        assert!(short.len() <= 3 && "ñandú".ends_with(&short));
    }

    #[test]
    fn rutas_codificadas() {
        assert_eq!(encode("victorfrl/feat/1-a b"), "victorfrl/feat/1-a%20b");
        assert_eq!(encode("a&b=c#d"), "a%26b%3Dc%23d");
        assert!(segment("0123abc").is_ok());
        assert!(segment("main/../x").is_err());
        assert!(segment("").is_err());
    }
}
