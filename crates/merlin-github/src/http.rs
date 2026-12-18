//! Transporte HTTP: la parte que habla con la red, separada para poder
//! reemplazarla por respuestas grabadas en los tests de contrato.

use crate::token::Token;
use merlin_ports::PortError;
use std::io::Read;
use std::time::Duration;

/// Raíz de la API pública.
pub const API: &str = "https://api.github.com";
/// Tope del cuerpo de una respuesta JSON.
pub const MAX_JSON: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Patch,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Patch => "PATCH",
        }
    }
}

/// Qué hacer con un cuerpo más grande que `max_body`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overflow {
    /// Error (JSON cortado no sirve).
    Fail,
    /// Quedarse con los últimos `max_body` bytes (cola de un log).
    Tail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    /// Ruta y query desde la raíz de la API (`/repos/o/r/pulls?…`).
    pub path: String,
    pub body: Option<Vec<u8>>,
    pub if_none_match: Option<String>,
    pub max_body: usize,
    pub overflow: Overflow,
}

impl Request {
    pub fn get(path: impl Into<String>) -> Self {
        Self {
            method: Method::Get,
            path: path.into(),
            body: None,
            if_none_match: None,
            max_body: MAX_JSON,
            overflow: Overflow::Fail,
        }
    }

    pub fn post(path: impl Into<String>, body: Vec<u8>) -> Self {
        Self {
            method: Method::Post,
            body: Some(body),
            ..Self::get(path)
        }
    }

    pub fn patch(path: impl Into<String>, body: Vec<u8>) -> Self {
        Self {
            method: Method::Patch,
            body: Some(body),
            ..Self::get(path)
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub etag: Option<String>,
    /// `x-ratelimit-remaining`.
    pub remaining: Option<u64>,
    /// `x-ratelimit-reset`: segundos Unix.
    pub reset: Option<u64>,
    /// `retry-after`: segundos.
    pub retry_after: Option<u64>,
    /// `x-oauth-scopes` (solo tokens clásicos).
    pub scopes: Option<String>,
    pub body: Vec<u8>,
}

/// Un intercambio HTTP bloqueante. El adaptador lo llama en un hilo propio.
pub trait Http: Send + Sync + 'static {
    fn send(&self, req: &Request) -> Result<Response, PortError>;
}

/// Transporte real sobre `ureq`, con el token en `Authorization`.
#[derive(Debug)]
pub struct UreqHttp {
    agent: ureq::Agent,
    base: String,
    token: Token,
}

impl UreqHttp {
    pub fn new(token: Token) -> Self {
        Self::with_base(token, API)
    }

    /// Otra raíz (GitHub Enterprise o un servidor de prueba).
    pub fn with_base(token: Token, base: &str) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(60)))
            // Los logs de Actions redirigen a otro host: el token no viaja.
            .redirect_auth_headers(ureq::config::RedirectAuthHeaders::Never)
            .user_agent(concat!("merlin/", env!("CARGO_PKG_VERSION")))
            .build();
        Self {
            agent: config.into(),
            base: base.trim_end_matches('/').to_owned(),
            token,
        }
    }
}

fn header_u64(r: &ureq::http::Response<ureq::Body>, name: &str) -> Option<u64> {
    r.headers().get(name)?.to_str().ok()?.trim().parse().ok()
}

fn header_str(r: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    Some(r.headers().get(name)?.to_str().ok()?.to_owned())
}

impl Http for UreqHttp {
    fn send(&self, req: &Request) -> Result<Response, PortError> {
        let url = format!("{}{}", self.base, req.path);
        let auth = format!("Bearer {}", self.token.secret());
        let result = match req.method {
            Method::Get => {
                let mut r = self
                    .agent
                    .get(&url)
                    .header("authorization", &auth)
                    .header("accept", "application/vnd.github+json")
                    .header("x-github-api-version", "2022-11-28");
                if let Some(etag) = &req.if_none_match {
                    r = r.header("if-none-match", etag);
                }
                r.call()
            }
            Method::Post => self
                .agent
                .post(&url)
                .header("authorization", &auth)
                .header("accept", "application/vnd.github+json")
                .header("x-github-api-version", "2022-11-28")
                .header("content-type", "application/json")
                .send(req.body.as_deref().unwrap_or_default()),
            Method::Patch => self
                .agent
                .patch(&url)
                .header("authorization", &auth)
                .header("accept", "application/vnd.github+json")
                .header("x-github-api-version", "2022-11-28")
                .header("content-type", "application/json")
                .send(req.body.as_deref().unwrap_or_default()),
        };
        let resp = result.map_err(|e| match e {
            ureq::Error::Timeout(_) => PortError::Timeout(60_000),
            other => PortError::Unavailable(format!("github: {other}")),
        })?;
        let mut out = Response {
            status: resp.status().as_u16(),
            etag: header_str(&resp, "etag"),
            remaining: header_u64(&resp, "x-ratelimit-remaining"),
            reset: header_u64(&resp, "x-ratelimit-reset"),
            retry_after: header_u64(&resp, "retry-after"),
            scopes: header_str(&resp, "x-oauth-scopes"),
            body: Vec::new(),
        };
        let reader = resp.into_body().into_reader();
        out.body = read_body(reader, req.max_body, req.overflow)
            .map_err(|e| PortError::Unavailable(format!("github: se cortó la respuesta: {e}")))?
            .ok_or_else(|| {
                PortError::Invalid(format!(
                    "la respuesta de {} pasa de {} MiB",
                    req.path,
                    req.max_body / (1024 * 1024)
                ))
            })?;
        Ok(out)
    }
}

/// Lee el cuerpo con tope. `None` si pasa del tope con [`Overflow::Fail`].
/// Con [`Overflow::Tail`] guarda solo la cola, en un búfer de a lo sumo el
/// doble del tope.
pub fn read_body(
    mut reader: impl Read,
    max: usize,
    overflow: Overflow,
) -> std::io::Result<Option<Vec<u8>>> {
    match overflow {
        Overflow::Fail => {
            let mut buf = Vec::new();
            reader.by_ref().take(max as u64 + 1).read_to_end(&mut buf)?;
            Ok((buf.len() <= max).then_some(buf))
        }
        Overflow::Tail => {
            let mut buf: Vec<u8> = Vec::with_capacity(max.min(1 << 20) * 2);
            let mut chunk = [0u8; 16 * 1024];
            loop {
                let n = reader.read(&mut chunk)?;
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > max * 2 {
                    buf.drain(..buf.len() - max);
                }
            }
            if buf.len() > max {
                buf.drain(..buf.len() - max);
            }
            Ok(Some(buf))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuerpo_con_tope_falla_si_se_pasa() {
        let ok = read_body(&b"12345"[..], 5, Overflow::Fail).ok().flatten();
        assert_eq!(ok.as_deref(), Some(&b"12345"[..]));
        assert_eq!(
            read_body(&b"123456"[..], 5, Overflow::Fail).ok().flatten(),
            None
        );
    }

    #[test]
    fn cola_del_cuerpo_sin_guardarlo_entero() {
        let big: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let tail = read_body(&big[..], 1000, Overflow::Tail).ok().flatten();
        assert_eq!(tail.as_deref(), Some(&big[big.len() - 1000..]));
    }
}
