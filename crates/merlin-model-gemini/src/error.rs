//! Errores HTTP y de la API → `PortError`.

use crate::wire::ApiError;
use merlin_ports::PortError;
use serde_json::Value;

/// Espera por defecto ante un 429 sin `retryDelay`.
const DEFAULT_RETRY_MS: u64 = 2_000;
/// Un 429 que pide esperar más que esto ya no es «por minuto»: es cuota
/// agotada y no se reintenta (el respaldo de #150 cambia de proveedor).
const QUOTA_MIN_WAIT_MS: u64 = 10 * 60 * 1000;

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
        429 => {
            let wait = retry_delay_ms(&err.details);
            if per_day(&err.details) || wait.is_some_and(|w| w >= QUOTA_MIN_WAIT_MS) {
                PortError::QuotaExhausted {
                    until_ms: wait.map(|w| now_ms().saturating_add(w)),
                }
            } else {
                PortError::RateLimited {
                    retry_after_ms: wait.unwrap_or(DEFAULT_RETRY_MS),
                }
            }
        }
        408 | 504 => PortError::Timeout(0),
        499 => PortError::Cancelled,
        500..=599 => PortError::Unavailable(msg),
        _ => PortError::Other(msg),
    }
}

/// `QuotaFailure` con una cuota diaria (`quotaId`
/// `GenerateRequestsPerDayPerProjectPerModel-FreeTier`).
fn per_day(details: &[Value]) -> bool {
    details.iter().any(|d| {
        d.get("@type")
            .and_then(Value::as_str)
            .is_some_and(|t| t.ends_with("google.rpc.QuotaFailure"))
            && d.get("violations")
                .and_then(Value::as_array)
                .is_some_and(|vs| {
                    vs.iter().any(|v| {
                        v.get("quotaId")
                            .and_then(Value::as_str)
                            .is_some_and(|q| q.contains("PerDay"))
                    })
                })
    })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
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

    #[test]
    fn la_cuota_diaria_no_se_reintenta() {
        // El cuerpo real del 429 del plan gratis (recortado).
        let details = vec![
            json!({"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[
                {"quotaId":"GenerateRequestsPerDayPerProjectPerModel-FreeTier","quotaValue":"20"}
            ]}),
            json!({"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"51728s"}),
        ];
        let before = now_ms();
        let e = from_api(429, &api(429, "RESOURCE_EXHAUSTED", details));
        let u = match e {
            PortError::QuotaExhausted { until_ms: Some(u) } => u,
            _ => 0,
        };
        assert!(u >= before + 51_728_000 && u < before + 51_738_000, "{u}");
        assert!(!e.is_retryable());
        // Una espera larga sin QuotaFailure también es cuota.
        let long =
            vec![json!({"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"3600s"})];
        assert!(matches!(
            from_api(429, &api(429, "RESOURCE_EXHAUSTED", long)),
            PortError::QuotaExhausted { until_ms: Some(_) }
        ));
        // Por minuto sigue siendo reintento.
        let minute = vec![
            json!({"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[
                {"quotaId":"GenerateRequestsPerMinutePerProjectPerModel-FreeTier"}
            ]}),
        ];
        assert!(matches!(
            from_api(429, &api(429, "RESOURCE_EXHAUSTED", minute)),
            PortError::RateLimited { .. }
        ));
    }
}
