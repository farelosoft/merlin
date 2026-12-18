/// Error común de todos los puertos.
///
/// Los mensajes llegan ya redactados por el adaptador: nunca contienen secretos.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PortError {
    /// El servicio no responde o devolvió un 5xx.
    #[error("servicio no disponible: {0}")]
    Unavailable(String),
    #[error("tiempo de espera agotado tras {0} ms")]
    Timeout(u64),
    #[error("límite de tasa; reintentar en {retry_after_ms} ms")]
    RateLimited { retry_after_ms: u64 },
    /// Cuota del proveedor agotada (diaria, mensual o sin crédito de
    /// prueba): reintentar en el mismo proveedor no sirve. `until_ms` es el
    /// instante (ms desde la época Unix) en que vuelve, si se sabe. Es la
    /// señal del respaldo entre proveedores (ADR-0020 §3).
    #[error("cuota agotada{}", quota_until(*until_ms))]
    QuotaExhausted { until_ms: Option<u64> },
    /// Credenciales ausentes, vencidas o sin permiso. No se reintenta.
    #[error("sin autorización: {0}")]
    Unauthorized(String),
    #[error("no encontrado: {0}")]
    NotFound(String),
    /// La petición es demasiado grande para este modelo (límite de tokens por
    /// minuto del plan, cuerpo máximo): repetirla no sirve, otro modelo de la
    /// cadena quizá sí.
    #[error("petición demasiado grande para el modelo: {0}")]
    TooLarge(String),
    /// La petición es inválida (argumentos, esquema, ruta fuera del workspace…).
    #[error("petición inválida: {0}")]
    Invalid(String),
    /// El sandbox bloqueó la operación.
    #[error("bloqueado por el sandbox: {0}")]
    Denied(String),
    #[error("cancelado")]
    Cancelled,
    #[error("{0}")]
    Other(String),
}

fn quota_until(until_ms: Option<u64>) -> String {
    match until_ms {
        Some(ms) => format!(" hasta {} s (Unix)", ms / 1000),
        None => String::new(),
    }
}

impl PortError {
    /// Si tiene sentido reintentar la misma petición sin cambiar nada.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            PortError::Unavailable(_) | PortError::Timeout(_) | PortError::RateLimited { .. }
        )
    }
}
