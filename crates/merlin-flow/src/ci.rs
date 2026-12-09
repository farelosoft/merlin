//! El CI de un push (ADR-0021 §4): el resumen de los checks y la espera
//! entre consultas, que usa el daemon sin modelo, y las tools `ci.status`
//! (read) y `ci.rerun` (write) para el agente.

use crate::{Flow, RemoteSlot, lock, output};
use merlin_ports::{CheckConclusion, CheckRun, CheckStatus, CiProvider, PortError, ToolOutput};
use merlin_protocol::Event;
use serde::Deserialize;
use std::sync::Mutex;
use std::time::Duration;

/// Cola del log de un check fallido que ve el agente.
pub const LOG_TAIL_BYTES: usize = 6 * 1024;

/// Los checks de un sha, contados.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChecksSummary {
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
    /// `(id, nombre)` de los fallidos, en orden de nombre.
    pub failures: Vec<(u64, String)>,
}

impl ChecksSummary {
    /// Terminaron todos (y hay al menos uno).
    pub fn done(&self) -> bool {
        self.pending == 0 && self.passed + self.failed > 0
    }

    pub fn event(&self, sha: &str, timed_out: bool) -> Event {
        Event::ChecksUpdated {
            sha: sha.to_owned(),
            passed: self.passed,
            failed: self.failed,
            pending: self.pending,
            failed_names: self.failures.iter().map(|(_, n)| n.clone()).collect(),
            failed_ids: self.failures.iter().map(|(id, _)| *id).collect(),
            timed_out,
        }
    }

    /// `3 ok · 1 falló (clippy) · 2 en curso`.
    pub fn line(&self) -> String {
        let mut s = format!("{} ok · {} fallaron", self.passed, self.failed);
        if !self.failures.is_empty() {
            let names: Vec<&str> = self.failures.iter().map(|(_, n)| n.as_str()).collect();
            s.push_str(&format!(" ({})", names.join(", ")));
        }
        s.push_str(&format!(" · {} en curso", self.pending));
        s
    }
}

pub fn summarize(runs: &[CheckRun]) -> ChecksSummary {
    let mut s = ChecksSummary::default();
    for r in runs {
        if r.status != CheckStatus::Completed {
            s.pending += 1;
        } else if r.is_failed() {
            s.failed += 1;
            s.failures.push((r.id, r.name.clone()));
        } else if matches!(
            r.conclusion,
            Some(CheckConclusion::Success | CheckConclusion::Skipped | CheckConclusion::Neutral)
        ) {
            s.passed += 1;
        } else {
            s.pending += 1;
        }
    }
    s.failures.sort_by(|a, b| a.1.cmp(&b.1));
    s
}

/// Espera hasta la próxima consulta: `unit`, `2·unit`, `4·unit` y de ahí en
/// más el tope (15 s, 30 s, 60 s con la unidad de 15 s).
pub fn next_delay(prev: Option<Duration>, unit: Duration) -> Duration {
    match prev {
        None => unit,
        Some(p) => (p * 2).min(unit * 4),
    }
}

/// Hasta cuándo se consulta: 45 min con la unidad de 15 s.
pub fn deadline(unit: Duration) -> Duration {
    unit * 180
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StatusArgs {
    #[serde(default)]
    check_id: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RerunArgs {
    check_id: u64,
}

pub(crate) fn parse_status(json: &str) -> Result<StatusArgs, PortError> {
    serde_json::from_str(json).map_err(|e| PortError::Invalid(format!("ci.status: {e}")))
}

pub(crate) fn parse_rerun(json: &str) -> Result<RerunArgs, PortError> {
    serde_json::from_str(json).map_err(|e| PortError::Invalid(format!("ci.rerun: {e}")))
}

const NO_PUSH: &str = "todavía no hay push en esta sesión: publica con pr.open";

pub(crate) async fn status<H: CiProvider>(
    flow: &Mutex<Flow>,
    remote: &RemoteSlot<H>,
    args: StatusArgs,
) -> Result<ToolOutput, PortError> {
    let remote = match remote {
        Ok(r) => r,
        Err(why) => return Ok(output(format!("no puedo ver el CI: {why}"), true)),
    };
    let Some((repo, sha)) = lock(flow)?.last_push.clone() else {
        return Ok(output(NO_PUSH.into(), true));
    };
    let runs = remote.host.checks(&repo, &sha).await?;
    let s = summarize(&runs);
    let short = sha.get(..7).unwrap_or(&sha);
    let mut text = if runs.is_empty() {
        format!("{short}: todavía no hay checks")
    } else {
        format!("{short}: {}", s.line())
    };
    let target = args
        .check_id
        .or_else(|| s.failures.first().map(|(id, _)| *id));
    if let Some(id) = target {
        let name = runs
            .iter()
            .find(|r| r.id == id)
            .map_or_else(|| id.to_string(), |r| r.name.clone());
        match remote.host.failed_log(&repo, id, LOG_TAIL_BYTES).await {
            Ok(log) => {
                let log = merlin_domain::redact(&log);
                text.push_str(&format!("\n--- cola del log de {name} ---\n{log}"));
            }
            Err(e) => text.push_str(&format!("\n(no pude leer el log de {name}: {e})")),
        }
    }
    Ok(output(text, false))
}

pub(crate) async fn rerun<H: CiProvider>(
    flow: &Mutex<Flow>,
    remote: &RemoteSlot<H>,
    args: RerunArgs,
) -> Result<ToolOutput, PortError> {
    let remote = match remote {
        Ok(r) => r,
        Err(why) => {
            return Ok(output(
                format!("no puedo volver a correr el check: {why}"),
                true,
            ));
        }
    };
    let Some((repo, _)) = lock(flow)?.last_push.clone() else {
        return Ok(output(NO_PUSH.into(), true));
    };
    match remote.host.rerun(&repo, args.check_id).await {
        Ok(()) => Ok(output(
            format!(
                "check {} relanzado; el daemon avisa cuando termine",
                args.check_id
            ),
            false,
        )),
        Err(PortError::NotFound(m) | PortError::Invalid(m)) => Ok(output(m, true)),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: u64, name: &str, status: CheckStatus, c: Option<CheckConclusion>) -> CheckRun {
        CheckRun {
            id,
            name: name.into(),
            status,
            conclusion: c,
        }
    }

    #[test]
    fn resume_los_checks() {
        use CheckConclusion as C;
        use CheckStatus as S;
        let s = summarize(&[
            run(1, "test", S::Completed, Some(C::Success)),
            run(2, "fmt", S::Completed, Some(C::Skipped)),
            run(3, "clippy", S::Completed, Some(C::Failure)),
            run(4, "bench", S::InProgress, None),
            run(5, "deny", S::Completed, Some(C::TimedOut)),
        ]);
        assert_eq!((s.passed, s.failed, s.pending), (2, 2, 1));
        assert_eq!(s.failures, [(3, "clippy".into()), (5, "deny".into())]);
        assert!(!s.done());
        assert_eq!(s.line(), "2 ok · 2 fallaron (clippy, deny) · 1 en curso");
        assert!(!summarize(&[]).done(), "sin checks no terminó");
    }

    #[test]
    fn espera_15_30_60_y_tope() {
        let u = Duration::from_secs(15);
        let a = next_delay(None, u);
        let b = next_delay(Some(a), u);
        let c = next_delay(Some(b), u);
        let d = next_delay(Some(c), u);
        assert_eq!([a, b, c, d].map(|x| x.as_secs()), [15, 30, 60, 60]);
        assert_eq!(deadline(u).as_secs(), 45 * 60);
    }
}
