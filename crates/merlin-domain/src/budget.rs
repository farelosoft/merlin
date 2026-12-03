//! Presupuesto de contexto por sección. El harness lo hace cumplir; Manolo y la
//! status line muestran `fraction_used`.

use crate::DomainError;
use serde::{Deserialize, Serialize};

/// Secciones del context pack, en el orden estable que favorece el prompt caching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Tools,
    System,
    Guides,
    Conversation,
}

impl Section {
    pub const ALL: [Section; 4] = [
        Section::Tools,
        Section::System,
        Section::Guides,
        Section::Conversation,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SectionStatus {
    Within,
    /// Se pasó por `over` tokens. Qué recortar lo decide el `ContextBuilder`.
    Exceeded {
        over: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextBudget {
    window: u32,
    /// Fracción de la ventana a partir de la cual se compacta (0, 1].
    compact_at: f32,
    /// Presupuesto por sección, en el orden de [`Section::ALL`].
    limits: [u32; 4],
    used: [u32; 4],
}

impl ContextBudget {
    /// `limits` en el orden de [`Section::ALL`]. Su suma no puede superar la ventana.
    pub fn new(window: u32, compact_at: f32, limits: [u32; 4]) -> Result<Self, DomainError> {
        if window == 0 {
            return Err(DomainError::InvalidBudget("ventana en 0"));
        }
        if !(compact_at > 0.0 && compact_at <= 1.0) {
            return Err(DomainError::InvalidBudget("compact_at fuera de (0, 1]"));
        }
        let total: u64 = limits.iter().map(|&l| u64::from(l)).sum();
        if total > u64::from(window) {
            return Err(DomainError::InvalidBudget(
                "las secciones suman más que la ventana",
            ));
        }
        Ok(Self {
            window,
            compact_at,
            limits,
            used: [0; 4],
        })
    }

    fn idx(s: Section) -> usize {
        s as usize
    }

    pub fn window(&self) -> u32 {
        self.window
    }

    /// Tokens que ocupa hoy la sección (el adaptador los cuenta o estima).
    pub fn set_used(&mut self, s: Section, tokens: u32) {
        self.used[Self::idx(s)] = tokens;
    }

    pub fn used(&self, s: Section) -> u32 {
        self.used[Self::idx(s)]
    }

    pub fn total_used(&self) -> u64 {
        self.used.iter().map(|&u| u64::from(u)).sum()
    }

    pub fn status(&self, s: Section) -> SectionStatus {
        let (u, l) = (self.used(s), self.limits[Self::idx(s)]);
        if u > l {
            SectionStatus::Exceeded { over: u - l }
        } else {
            SectionStatus::Within
        }
    }

    /// Fracción de la ventana en uso, limitada a `0.0..=1.0`.
    pub fn fraction_used(&self) -> f32 {
        (self.total_used() as f64 / f64::from(self.window)).min(1.0) as f32
    }

    pub fn should_compact(&self) -> bool {
        self.fraction_used() >= self.compact_at
    }
}
