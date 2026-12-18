//! Errores HTTP y de la API → `PortError`.

use crate::wire::ApiError;
use merlin_ports::PortError;

/// Espera ante un 429 sin cabeceras que digan cuánto.
pub(crate) const DEFAULT_RETRY_MS: u64 = 2_000;

/// Tipos de error que significan «la cuota se acabó», no «espera un poco».
const QUOTA_KINDS: &[&str] = &["insufficient_quota", "quota_exceeded"];

pub(crate) fn from_http(
    provider: &str,
    status: u16,
    err: &ApiError,
    retry_ms: Option<u64>,
) -> PortError {
    let msg = message(provider, status, err);
    match status {
        429 if QUOTA_KINDS.contains(&err.kind.as_str()) => {
            PortError::QuotaExhausted { until_ms: None }
        }
        429 => PortError::RateLimited {
            retry_after_ms: retry_ms.unwrap_or(DEFAULT_RETRY_MS),
        },
        401 | 403 => PortError::Unauthorized(msg),
        402 => PortError::Unauthorized(format!("{msg} (sin crédito en {provider})")),
        413 => too_large(provider, msg),
        400 if err
            .message
            .to_ascii_lowercase()
            .contains("request too large") =>
        {
            too_large(provider, msg)
        }
        400 | 422 => PortError::Invalid(msg),
        404 if provider == "openrouter"
            && err.message.to_ascii_lowercase().contains("data policy") =>
        {
            PortError::NotFound(format!(
                "{msg}. Causa: ningún proveedor cumple data_collection: deny. Elige otro modelo con ⌃O m o `merlin model`."
            ))
        }
        404 => PortError::NotFound(msg),
        408 | 504 => PortError::Timeout(0),
        500..=599 => PortError::Unavailable(msg),
        _ => PortError::Other(msg),
    }
}

/// Error dentro de un stream ya abierto (HTTP 200). Nunca es una respuesta.
pub(crate) fn from_stream(provider: &str, err: &ApiError) -> PortError {
    if let Some(code) = err.code
        && code != 200
    {
        return from_http(provider, code, err, None);
    }
    let msg = message(provider, 200, err);
    match err.kind.as_str() {
        k if QUOTA_KINDS.contains(&k) => PortError::QuotaExhausted { until_ms: None },
        "rate_limit_exceeded" | "rate_limit" => PortError::RateLimited {
            retry_after_ms: DEFAULT_RETRY_MS,
        },
        "timeout" => PortError::Timeout(0),
        "server_error" | "provider_overloaded" | "overloaded" | "service_unavailable" => {
            PortError::Unavailable(msg)
        }
        _ => PortError::Other(msg),
    }
}

/// #208: el plan gratis de Groq no admite ninguna petición de más tokens que
/// su límite por minuto; esperar no sirve.
fn too_large(provider: &str, msg: String) -> PortError {
    let why = if msg.to_ascii_lowercase().contains("tokens per minute") {
        "el contexto supera el límite de tokens por minuto de tu plan"
    } else {
        "la petición supera el tamaño que acepta"
    };
    // La causa va primero: el motivo del turno se corta si es largo.
    PortError::TooLarge(format!(
        "{why} en {provider}. Usa como respaldo un modelo con más límite (⌃O m o `merlin model`). Detalle: {msg}"
    ))
}

fn message(provider: &str, status: u16, err: &ApiError) -> String {
    match (err.message.is_empty(), err.kind.is_empty()) {
        (false, _) => format!("{provider}: {}", err.message),
        (true, false) => format!("{provider} respondió {status} {}", err.kind),
        (true, true) => format!("{provider} respondió {status}"),
    }
}

/// Una duración de cabecera en ms: `7` o `7.5` (segundos), `250ms`, `1.5s`
/// o `1m30s` (el formato de `x-ratelimit-reset-*`).
pub(crate) fn duration_ms(value: &str) -> Option<u64> {
    let v = value.trim();
    if let Ok(secs) = v.parse::<f64>() {
        return to_ms(secs * 1000.0);
    }
    let mut total = 0.0;
    let mut rest = v;
    while !rest.is_empty() {
        let num_end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .filter(|&i| i > 0)?;
        let n: f64 = rest[..num_end].parse().ok()?;
        rest = &rest[num_end..];
        let unit_end = rest
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(rest.len());
        total += n * match &rest[..unit_end] {
            "ms" => 1.0,
            "s" => 1000.0,
            "m" => 60_000.0,
            "h" => 3_600_000.0,
            _ => return None,
        };
        rest = &rest[unit_end..];
    }
    to_ms(total)
}

fn to_ms(ms: f64) -> Option<u64> {
    (ms.is_finite() && ms >= 0.0).then(|| ms.ceil() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(kind: &str) -> ApiError {
        ApiError {
            message: "m".into(),
            kind: kind.into(),
            code: None,
        }
    }

    #[test]
    fn openrouter_404_politica_de_datos() {
        let err = ApiError {
            message: "No endpoints found matching your data policy (Free model training). Configure: https://openrouter.ai/settings/privacy".into(),
            kind: "".into(),
            code: Some(404),
        };
        let res = from_http("openrouter", 404, &err, None);
        let m = match res {
            PortError::NotFound(m) => m,
            other => {
                let msg = format!("esperaba NotFound con detalle, llegó {other:?}");
                assert_eq!(msg, "");
                String::new()
            }
        };
        assert!(m.contains("data policy"));
        assert!(m.contains("ningún proveedor cumple data_collection: deny"));
        assert!(m.contains("⌃O m"));
        assert!(m.contains("merlin model"));

        // Cualquier otro 404 se comporta igual que hoy
        let err_otro = ApiError {
            message: "Not found".into(),
            kind: "".into(),
            code: Some(404),
        };
        let res_otro = from_http("openrouter", 404, &err_otro, None);
        assert!(matches!(res_otro, PortError::NotFound(_)));
        if let PortError::NotFound(m) = res_otro {
            assert!(!m.contains("data_collection"));
        }
    }

    #[test]
    fn mapea_codigos() {
        let p = "openai";
        assert!(matches!(
            from_http(p, 401, &api(""), None),
            PortError::Unauthorized(_)
        ));
        assert!(
            matches!(from_http(p, 402, &api(""), None), PortError::Unauthorized(m) if m.contains("crédito"))
        );
        assert!(matches!(
            from_http(p, 400, &api(""), None),
            PortError::Invalid(_)
        ));
        assert!(from_http(p, 503, &ApiError::default(), None).is_retryable());
        assert_eq!(
            from_http(p, 429, &api("rate_limit_exceeded"), Some(7_000)),
            PortError::RateLimited {
                retry_after_ms: 7_000
            }
        );
        assert_eq!(
            from_http(p, 429, &api(""), None),
            PortError::RateLimited {
                retry_after_ms: DEFAULT_RETRY_MS
            }
        );
        let quota = from_http(p, 429, &api("insufficient_quota"), Some(1));
        assert_eq!(quota, PortError::QuotaExhausted { until_ms: None });
        assert!(!quota.is_retryable());
    }

    #[test]
    fn errores_a_mitad_del_stream() {
        let p = "openrouter";
        assert!(from_stream(p, &api("provider_overloaded")).is_retryable());
        assert!(from_stream(p, &api("server_error")).is_retryable());
        assert!(matches!(
            from_stream(p, &api("rate_limit_exceeded")),
            PortError::RateLimited { .. }
        ));
        assert!(
            matches!(from_stream(p, &api("content_filter")), PortError::Other(m) if m.contains("openrouter"))
        );
        let code = ApiError {
            code: Some(502),
            ..api("")
        };
        assert!(matches!(from_stream(p, &code), PortError::Unavailable(_)));
    }

    #[test]
    fn duraciones_de_cabecera() {
        assert_eq!(duration_ms("7"), Some(7_000));
        assert_eq!(duration_ms("0.25"), Some(250));
        assert_eq!(duration_ms("250ms"), Some(250));
        assert_eq!(duration_ms("1.5s"), Some(1_500));
        assert_eq!(duration_ms("1m30s"), Some(90_000));
        assert_eq!(duration_ms("2h"), Some(7_200_000));
        assert_eq!(duration_ms("Wed, 21 Oct 2015 07:28:00 GMT"), None);
        assert_eq!(duration_ms("-1"), None);
        assert_eq!(duration_ms("5x"), None);
    }
}
