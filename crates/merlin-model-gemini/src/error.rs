//! Errores HTTP y de la API → `PortError`.

use crate::wire::ApiError;
use merlin_ports::PortError;
use serde_json::Value;

/// Espera por defecto ante un 429 sin `retryDelay`.
const DEFAULT_RETRY_MS: u64 = 2_000;

pub(crate) fn from_api(http_status: u16, err: &ApiError) -> PortError {
    let code = if err.code == 0 { http_status } else { err.code };
    let msg = if err.message.is_empty() {
        format!("gemini respondió {code} {}", err.status)
    } else {
        format!("gemini: {}", err.message)
    };
    match code {
        400 if err.status == "FAILED_PRECONDITION" => PortError::Unauthorized(msg),
        400 | 413 | 416 => PortError::Invalid(msg),
        401 | 403 => PortError::Unauthorized(msg),
        // Sin saldo prepago: reintentar no sirve.
        402 => PortError::Unauthorized(msg),
        404 => PortError::NotFound(msg),
        429 => PortError::RateLimited {
            retry_after_ms: retry_delay_ms(&err.details).unwrap_or(DEFAULT_RETRY_MS),
        },
        408 | 504 => PortError::Timeout(0),
        499 => PortError::Cancelled,
        500..=599 => PortError::Unavailable(msg),
        _ => PortError::Other(msg),
    }
}

/// `RetryInfo.retryDelay` (p. ej. `"12s"` o `"1.5s"`) si la API lo envía.
fn retry_delay_ms(details: &[Value]) -> Option<u64> {
    details.iter().find_map(|d| {
        let ty = d.get("@type")?.as_str()?;
        if !ty.ends_with("google.rpc.RetryInfo") {
            return None;
        }
        let secs: f64 = d
            .get("retryDelay")?
            .as_str()?
            .strip_suffix('s')?
            .parse()
            .ok()?;
        (secs.is_finite() && secs >= 0.0).then(|| (secs * 1000.0).round() as u64)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn api(code: u16, status: &str, details: Vec<Value>) -> ApiError {
        ApiError {
            code,
            message: "m".into(),
            status: status.into(),
            details,
        }
    }

    #[test]
    fn mapea_codigos() {
        assert!(matches!(
            from_api(400, &api(400, "INVALID_ARGUMENT", vec![])),
            PortError::Invalid(_)
        ));
        assert!(matches!(
            from_api(403, &api(403, "PERMISSION_DENIED", vec![])),
            PortError::Unauthorized(_)
        ));
        assert!(matches!(
            from_api(400, &api(400, "FAILED_PRECONDITION", vec![])),
            PortError::Unauthorized(_)
        ));
        assert!(from_api(503, &api(503, "UNAVAILABLE", vec![])).is_retryable());
        assert!(from_api(500, &ApiError::default()).is_retryable());
        assert!(!from_api(402, &api(402, "RESOURCE_EXHAUSTED", vec![])).is_retryable());
    }

    #[test]
    fn rate_limit_usa_retry_delay() {
        let details =
            vec![json!({"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"1.5s"})];
        assert_eq!(
            from_api(429, &api(429, "RESOURCE_EXHAUSTED", details)),
            PortError::RateLimited {
                retry_after_ms: 1500
            }
        );
        assert_eq!(
            from_api(429, &api(429, "RESOURCE_EXHAUSTED", vec![])),
            PortError::RateLimited {
                retry_after_ms: DEFAULT_RETRY_MS
            }
        );
    }
}
