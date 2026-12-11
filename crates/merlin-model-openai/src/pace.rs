//! Ritmo por minuto (#201): si un 200 dijo que no quedan peticiones en el
//! minuto, la siguiente daría 429 y gastaría un intento. Se espera sin
//! mandarla, hasta que la más vieja de las propias salga de la ventana: ahí
//! se libera un lugar.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(60);

/// Peticiones mandadas en el último minuto y si el proveedor dijo que se
/// acabaron. Una por adaptador: otra sesión con la misma key no se ve, pero
/// su 429 trae `retry-after`.
#[derive(Debug, Default)]
pub(crate) struct Pace(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    sent: VecDeque<Instant>,
    /// No quedan peticiones hasta este momento.
    spent_until: Option<Instant>,
}

impl Pace {
    /// Cuánto esperar antes de mandar a `now` (`None` = mandar ya). Si se
    /// manda, queda anotada.
    pub(crate) fn admit(&self, now: Instant) -> Option<Duration> {
        let mut s = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        while s
            .sent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= WINDOW)
        {
            s.sent.pop_front();
        }
        match s.spent_until {
            Some(until) if until > now => return Some(until - now),
            Some(_) => s.spent_until = None,
            None => {}
        }
        s.sent.push_back(now);
        None
    }

    /// Lo que dijo la cabecera de un 200: `0` = no quedan en el minuto.
    /// Sin propias en la ventana (otra sesión gastó el minuto) se espera
    /// un minuto entero desde `now`.
    pub(crate) fn remaining(&self, value: &str, now: Instant) {
        let mut s = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        s.spent_until = (value.trim() == "0").then(|| {
            let oldest = s
                .sent
                .iter()
                .copied()
                .find(|t| now.duration_since(*t) < WINDOW)
                .unwrap_or(now);
            oldest + WINDOW
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sin_aviso_del_proveedor_no_frena() {
        let p = Pace::default();
        let t0 = Instant::now();
        for i in 0..20 {
            assert_eq!(p.admit(t0 + Duration::from_millis(i)), None);
        }
    }

    #[test]
    fn en_cero_espera_a_que_la_mas_vieja_salga_del_minuto() {
        let p = Pace::default();
        let t0 = Instant::now();
        assert_eq!(p.admit(t0), None);
        assert_eq!(p.admit(t0 + Duration::from_secs(10)), None);
        p.remaining("0", t0 + Duration::from_secs(11));
        assert_eq!(
            p.admit(t0 + Duration::from_secs(12)),
            Some(Duration::from_secs(48))
        );
        // La primera salió del minuto: hay lugar para una.
        assert_eq!(p.admit(t0 + Duration::from_secs(60)), None);
    }

    #[test]
    fn sin_propias_en_la_ventana_espera_un_minuto() {
        let p = Pace::default();
        let t0 = Instant::now();
        p.remaining("0", t0);
        assert_eq!(
            p.admit(t0 + Duration::from_secs(5)),
            Some(Duration::from_secs(55))
        );
    }

    #[test]
    fn si_vuelven_a_quedar_no_espera() {
        let p = Pace::default();
        let t0 = Instant::now();
        assert_eq!(p.admit(t0), None);
        p.remaining("0", t0);
        p.remaining(" 3 ", t0);
        assert_eq!(p.admit(t0 + Duration::from_secs(1)), None);
    }
}
