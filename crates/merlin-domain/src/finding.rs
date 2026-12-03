//! Hallazgo de Melba: sin `archivo:línea` y falla observable no hay hallazgo.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::num::NonZeroU32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FindingError {
    #[error("ubicación inválida `{0}`: se espera `ruta/relativa:línea`")]
    BadLocation(String),
    #[error("falta {0}")]
    Missing(&'static str),
}

/// `ruta:línea`, ruta relativa al workspace y sin `..`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Location {
    file: String,
    line: NonZeroU32,
}

impl Location {
    pub fn new(file: &str, line: u32) -> Result<Self, FindingError> {
        let bad = || FindingError::BadLocation(format!("{file}:{line}"));
        let f = file.trim();
        let escapes = f.split(['/', '\\']).any(|seg| seg == "..");
        if f.is_empty() || f.starts_with('/') || f.starts_with('\\') || escapes {
            return Err(bad());
        }
        let line = NonZeroU32::new(line).ok_or_else(bad)?;
        Ok(Self {
            file: f.to_owned(),
            line,
        })
    }

    pub fn file(&self) -> &str {
        &self.file
    }
    pub fn line(&self) -> u32 {
        self.line.get()
    }
}

impl std::str::FromStr for Location {
    type Err = FindingError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (file, line) = s
            .rsplit_once(':')
            .ok_or_else(|| FindingError::BadLocation(s.to_owned()))?;
        let line = line
            .trim()
            .parse()
            .map_err(|_| FindingError::BadLocation(s.to_owned()))?;
        Self::new(file, line)
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.file, self.line)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    location: Location,
    severity: Severity,
    /// Qué input o escenario lo dispara.
    trigger: String,
    /// Qué se ve fallar (error, dato corrupto, latencia…).
    failure: String,
    /// Test o comando que lo reproduce (opcional en v0.1).
    repro: Option<String>,
}

impl Finding {
    pub fn new(
        location: Location,
        severity: Severity,
        trigger: &str,
        failure: &str,
        repro: Option<&str>,
    ) -> Result<Self, FindingError> {
        let req = |s: &str, what| {
            let t = s.trim();
            if t.is_empty() {
                Err(FindingError::Missing(what))
            } else {
                Ok(t.to_owned())
            }
        };
        Ok(Self {
            location,
            severity,
            trigger: req(trigger, "el disparador")?,
            failure: req(failure, "la falla observable")?,
            repro: repro
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(str::to_owned),
        })
    }

    pub fn location(&self) -> &Location {
        &self.location
    }
    pub fn severity(&self) -> Severity {
        self.severity
    }
    pub fn trigger(&self) -> &str {
        &self.trigger
    }
    pub fn failure(&self) -> &str {
        &self.failure
    }
    pub fn repro(&self) -> Option<&str> {
        self.repro.as_deref()
    }
}
