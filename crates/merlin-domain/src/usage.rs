//! Consumo por llamada al modelo y su costo. El dinero es entero (micro-USD).

use serde::{Deserialize, Serialize};
use std::ops::{Add, AddAssign};

/// Millonésimas de dólar. Entero para que sumar millones de llamadas no derive.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct MicroUsd(pub u64);

impl Add for MicroUsd {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self(self.0.saturating_add(o.0))
    }
}
impl AddAssign for MicroUsd {
    fn add_assign(&mut self, o: Self) {
        *self = *self + o;
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Usage {
    /// Fracción de la entrada servida desde caché (0 si no hubo entrada).
    pub fn cache_hit_ratio(&self) -> f32 {
        let total = self.input + self.cache_read + self.cache_write;
        if total == 0 {
            0.0
        } else {
            (self.cache_read as f64 / total as f64) as f32
        }
    }
}

impl Add for Usage {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self {
            input: self.input.saturating_add(o.input),
            output: self.output.saturating_add(o.output),
            cache_read: self.cache_read.saturating_add(o.cache_read),
            cache_write: self.cache_write.saturating_add(o.cache_write),
        }
    }
}
impl AddAssign for Usage {
    fn add_assign(&mut self, o: Self) {
        *self = *self + o;
    }
}

/// Precio de un modelo, en micro-USD por millón de tokens (tabla en DB).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pricing {
    pub input: MicroUsd,
    pub output: MicroUsd,
    pub cache_read: MicroUsd,
    pub cache_write: MicroUsd,
}

impl Pricing {
    /// Costo redondeado al micro-USD más cercano.
    pub fn cost(&self, u: &Usage) -> MicroUsd {
        let part = |tokens: u64, price: MicroUsd| u128::from(tokens) * u128::from(price.0);
        let num = part(u.input, self.input)
            + part(u.output, self.output)
            + part(u.cache_read, self.cache_read)
            + part(u.cache_write, self.cache_write);
        let rounded = (num + 500_000) / 1_000_000;
        MicroUsd(u64::try_from(rounded).unwrap_or(u64::MAX))
    }
}
