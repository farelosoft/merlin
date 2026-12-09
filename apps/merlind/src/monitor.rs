//! Costo en vivo y avisos de gasto (ADR-0019 §6 y §7).
//!
//! El daemon guarda los precios, lo gastado hoy y los umbrales; cada sesión
//! lleva lo suyo en su observer. Con cada `ModelResponded` se suma el costo
//! del paso, se manda `ServerMsg::Spend` y, si se pasa un umbral, queda un
//! `SpendWarning` para guardar (una vez por sesión o por día). Nada pausa.

use merlin_domain::{MicroUsd, PriceBook, Spend, Usage, settings};
use merlin_ports::{ConfigStore, UnixMillis};
use merlin_protocol::{Event, SpendScope};
use merlin_store::SqliteStore;
use std::sync::{Arc, Mutex, PoisonError};

const DAY_MS: u64 = 86_400_000;

/// Lo que comparten todas las sesiones.
#[derive(Debug, Default)]
pub struct Monitor {
    pub book: PriceBook,
    /// Comienzo del día local en curso y lo gastado desde entonces.
    day_start: u64,
    day: Spend,
    day_warned: bool,
    /// Umbrales `(sesión, día)`; `None`: sin aviso.
    limits: (Option<MicroUsd>, Option<MicroUsd>),
}

pub type Shared = Arc<Mutex<Monitor>>;

impl Monitor {
    /// El costo de un paso, o `None` sin precio. Una llamada sin tokens
    /// informados tampoco se costea: no es gratis, no se sabe.
    pub fn cost(&self, provider: &str, model: &str, ts: u64, u: &Usage) -> Option<MicroUsd> {
        if u.input + u.output + u.cache_read + u.cache_write == 0 {
            return None;
        }
        self.book.cost(provider, model, ts, u)
    }

    pub fn session_limit(&self) -> Option<MicroUsd> {
        self.limits.0
    }

    /// Suma un paso al día. Devuelve el aviso si con él se pasó el umbral
    /// del día por primera vez.
    pub fn add_to_day(&mut self, ts: u64, cost: Option<MicroUsd>) -> Option<Event> {
        if ts >= self.day_start.saturating_add(DAY_MS) {
            // Pasó la medianoche: día nuevo. (El próximo `refresh` ajusta el
            // comienzo exacto; un cambio de horario corre como mucho 1 h.)
            self.day_start = ts - (ts - self.day_start) % DAY_MS;
            self.day = Spend::default();
            self.day_warned = false;
        }
        self.day.add(cost);
        let limit = self.limits.1?;
        (!self.day_warned && self.day.cost > limit).then(|| {
            self.day_warned = true;
            warning(SpendScope::Day, limit, self.day)
        })
    }
}

/// El aviso de gasto de `scope`.
pub fn warning(scope: SpendScope, limit: MicroUsd, spent: Spend) -> Event {
    Event::SpendWarning {
        scope,
        limit_micro_usd: limit.0,
        spent_micro_usd: spent.cost.0,
        unpriced: spent.unpriced,
    }
}

/// Lee los precios, los umbrales y lo gastado hoy. Al arrancar y antes de
/// cada turno: los precios cambian con `merlin prices set`, sin el daemon.
pub async fn refresh(store: &SqliteStore, shared: &Shared) {
    let limits = match store.config().await {
        Ok(pairs) => {
            let pairs: Vec<(&str, &str)> = pairs
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            settings::spend_limits(&pairs)
        }
        Err(e) => {
            crate::log(&format!("monitor: leyendo la configuración: {e}"));
            return;
        }
    };
    // Precios y día local, sin filas (desde el fin de los tiempos).
    let Ok(now) = store.spend(None, UnixMillis(u64::MAX)).await else {
        return;
    };
    let new_day = {
        let mut m = shared.lock().unwrap_or_else(PoisonError::into_inner);
        m.book = now.book;
        m.limits = limits;
        m.day_start != now.today
    };
    if !new_day {
        return;
    }
    // Día nuevo (o recién arrancado): lo gastado hoy, sesiones de antes
    // incluidas. Después lo van sumando las sesiones.
    if let Ok(today) = store.spend(None, UnixMillis(now.today)).await {
        let mut m = shared.lock().unwrap_or_else(PoisonError::into_inner);
        m.day_start = now.today;
        m.day = today.spent;
        m.day_warned = m.limits.1.is_some_and(|l| today.spent.cost > l);
    }
}

/// Lo que lleva cada sesión.
#[derive(Debug, Default)]
pub struct SessionSpend {
    pub provider: String,
    pub model: String,
    pub spent: Spend,
    pub usage: Usage,
    warned: bool,
}

impl SessionSpend {
    /// Suma un paso. Devuelve el aviso de la sesión si con él se pasó el
    /// umbral por primera vez.
    pub fn add(
        &mut self,
        cost: Option<MicroUsd>,
        usage: Usage,
        limit: Option<MicroUsd>,
    ) -> Option<Event> {
        self.spent.add(cost);
        self.usage += usage;
        let limit = limit?;
        (!self.warned && self.spent.cost > limit).then(|| {
            self.warned = true;
            warning(SpendScope::Session, limit, self.spent)
        })
    }

    pub fn cache_pct(&self) -> u8 {
        (self.usage.cache_hit_ratio() * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_domain::{PriceEntry, Pricing};

    fn monitor(limit_day: Option<u64>) -> Monitor {
        Monitor {
            book: PriceBook::new(vec![PriceEntry {
                provider: "gemini".into(),
                model: "m".into(),
                valid_from: 0,
                above_input_tokens: 0,
                pricing: Pricing {
                    input: MicroUsd(1_000_000),
                    output: MicroUsd(0),
                    cache_read: MicroUsd(0),
                    cache_write: MicroUsd(0),
                },
                source: None,
            }]),
            day_start: 0,
            limits: (Some(MicroUsd(1_500)), limit_day.map(MicroUsd)),
            ..Monitor::default()
        }
    }

    fn u(input: u64) -> Usage {
        Usage {
            input,
            ..Usage::default()
        }
    }

    #[test]
    fn el_aviso_de_sesion_sale_una_vez_y_sin_umbral_no_sale() {
        let m = monitor(None);
        let mut s = SessionSpend::default();
        let step = |s: &mut SessionSpend, limit| {
            s.add(m.cost("gemini", "m", 1, &u(1_000)), u(1_000), limit)
        };
        assert_eq!(
            step(&mut s, m.session_limit()),
            None,
            "1.000 µUSD: no pasa 1.500"
        );
        assert!(matches!(
            step(&mut s, m.session_limit()),
            Some(Event::SpendWarning {
                scope: SpendScope::Session,
                spent_micro_usd: 2_000,
                ..
            })
        ));
        assert_eq!(step(&mut s, m.session_limit()), None, "una sola vez");
        let mut quiet = SessionSpend::default();
        for _ in 0..5 {
            assert_eq!(step(&mut quiet, None), None);
        }
    }

    #[test]
    fn el_aviso_del_dia_sale_una_vez_y_vuelve_al_dia_siguiente() {
        let mut m = monitor(Some(1_500));
        let c = m.cost("gemini", "m", 1, &u(1_000));
        assert_eq!(m.add_to_day(10, c), None);
        assert!(m.add_to_day(20, c).is_some());
        assert_eq!(m.add_to_day(30, c), None);
        // Al día siguiente, de cero.
        assert_eq!(m.add_to_day(DAY_MS + 5, c), None);
        assert!(m.add_to_day(DAY_MS + 6, c).is_some());
        // Sin precio: cuenta aparte, no suma 0.
        assert_eq!(m.cost("x", "y", 1, &u(5)), None);
        assert_eq!(m.cost("gemini", "m", 1, &u(0)), None);
    }
}
