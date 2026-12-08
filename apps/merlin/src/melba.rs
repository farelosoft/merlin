//! `merlin melba`: pide al daemon una revisión de Melba del cambio de la
//! rama (ADR-0018 §10), la sigue hasta el veredicto e imprime los hallazgos
//! como `archivo:línea  severidad  disparador → falla`.
//!
//! Código de salida: 0 sin hallazgos, 1 rechaza, 2 con observaciones; 3 si
//! la revisión no pudo correr.

use crate::args::MelbaOpts;
use crate::config;
use anyhow::{Context, Result, bail};
use merlin_domain::melba::{RiskAssessment, Routed};
use merlin_domain::{Finding, Severity};
use merlin_ports::Offset;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlin_protocol::{Event, FindingFlag, Verdict};
use std::collections::BTreeMap;
use std::io::Write;
use std::process::ExitCode;

/// La revisión no pudo correr (no es repo, no hay base, daemon caído…).
pub const EXIT_ERROR: u8 = 3;

/// Lo que se juntó de la sesión de Melba.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Por id; un `merged` reemplaza al anterior.
    pub findings: BTreeMap<u32, (Finding, bool)>,
    pub finished: Option<Event>,
}

impl Outcome {
    /// Suma un evento de la sesión. `true` cuando llega `ReviewFinished`.
    pub fn apply(&mut self, ev: Event) -> bool {
        match ev {
            Event::MelbaFinding { id, finding, flags } => {
                let outside = flags.contains(&FindingFlag::OutsideDiff);
                self.findings.insert(id, (finding, outside));
                false
            }
            ev @ Event::ReviewFinished { .. } => {
                self.finished = Some(ev);
                true
            }
            _ => false,
        }
    }

    pub fn verdict(&self) -> Option<Verdict> {
        match &self.finished {
            Some(Event::ReviewFinished { verdict, .. }) => Some(*verdict),
            _ => None,
        }
    }
}

pub fn exit_code(v: Verdict) -> u8 {
    match v {
        Verdict::Rejected => 1,
        Verdict::WithObservations => 2,
        _ => 0,
    }
}

fn severity(s: Severity) -> &'static str {
    match s {
        Severity::Critical => "critical",
        Severity::High => "high",
        Severity::Medium => "medium",
        Severity::Low => "low",
    }
}

fn verdict_text(v: Verdict) -> &'static str {
    match v {
        Verdict::Rejected => "rechaza",
        Verdict::WithObservations => "con observaciones",
        Verdict::NoFindings => "sin hallazgos",
        Verdict::Superficial => "revisión superficial: no leyó ningún archivo cambiado",
        _ => "desconocido",
    }
}

/// Una línea por hallazgo, de más a menos grave; las sugerencias (fuera del
/// cambio) al final.
pub fn lines(o: &Outcome) -> Vec<String> {
    let mut all: Vec<_> = o.findings.values().collect();
    all.sort_by_key(|(f, outside)| (*outside, std::cmp::Reverse(f.severity())));
    all.into_iter()
        .map(|(f, outside)| {
            let tag = if *outside { "  (sugerencia)" } else { "" };
            format!(
                "{}  {}  {} → {}{tag}",
                f.location(),
                severity(f.severity()),
                f.trigger(),
                f.failure()
            )
        })
        .collect()
}

/// El resumen final, para stderr.
pub fn summary(o: &Outcome) -> Option<String> {
    let Some(Event::ReviewFinished {
        verdict,
        findings,
        suggestions,
        files_read,
        files_changed,
        rejected,
        discarded,
        incomplete,
        ..
    }) = &o.finished
    else {
        return None;
    };
    let mut s = format!(
        "Melba: {} · {findings} hallazgos, {suggestions} sugerencias · leyó {files_read} de {files_changed} archivos cambiados",
        verdict_text(*verdict)
    );
    if rejected + discarded > 0 {
        s.push_str(&format!(
            " · {rejected} rechazados, {discarded} descartados"
        ));
    }
    if *incomplete {
        s.push_str(" · incompleta (no terminó con melba.done)");
    }
    Some(s)
}

/// Riesgo y modelo, al empezar: «riesgo alto (toca `x`) · modelo m».
pub fn started_line(risk: Option<&RiskAssessment>, model: Option<&Routed>) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(r) = risk {
        parts.push(format!("riesgo {} ({})", r.level.label(), r.reason));
    }
    if let Some(m) = model {
        parts.push(format!("modelo {}", m.used));
        if let Some(n) = &m.note {
            parts.push(format!("no se usó lo pedido: {n}"));
        }
    }
    (!parts.is_empty()).then(|| format!("  {}", parts.join(" · ")))
}

/// La salida de `--json`.
pub fn json(session: &str, o: &Outcome) -> serde_json::Value {
    let findings: Vec<_> = o
        .findings
        .iter()
        .map(|(id, (f, outside))| {
            serde_json::json!({
                "id": id,
                "file": f.location().file(),
                "line": f.location().line(),
                "severity": severity(f.severity()),
                "trigger": f.trigger(),
                "failure": f.failure(),
                "repro": f.repro(),
                "outside_diff": outside,
            })
        })
        .collect();
    serde_json::json!({
        "session": session,
        "review": o.finished,
        "findings": findings,
    })
}

pub fn melba(opts: MelbaOpts) -> Result<ExitCode> {
    let workspace = std::env::current_dir().context("directorio actual")?;
    let home = config::merlin_dir()?;
    let mut c = merlin_client::connect_or_spawn(&home, &merlin_client::daemon_bin(), "cli")?;
    let req = ClientMsg::StartReview {
        workspace: workspace.display().to_string(),
        parent: opts.session,
        base: opts.base,
        focus: opts.focus,
    };
    let mut err = std::io::stderr().lock();
    let session = match c.request(&req)? {
        ServerMsg::ReviewCreated {
            session: Some(s),
            note,
        } => {
            if let Some(n) = note {
                writeln!(err, "{n}")?;
            }
            s
        }
        ServerMsg::ReviewCreated {
            session: None,
            note,
        } => {
            writeln!(err, "{}", note.unwrap_or_else(|| "nada que revisar".into()))?;
            return Ok(ExitCode::SUCCESS);
        }
        ServerMsg::Error { message } => bail!("{message}"),
        other => bail!("respuesta inesperada del daemon: {other:?}"),
    };
    writeln!(err, "Melba revisa el cambio (sesión {session})…")?;
    c.send(&ClientMsg::Subscribe {
        session,
        from: Offset(1),
    })?;
    let mut out = Outcome::default();
    loop {
        match c.recv()? {
            ServerMsg::Event(f) => {
                let ev = f.event()?;
                match &ev {
                    Event::ToolCallProposed { tool, paths, .. } if tool != "melba.report" => {
                        writeln!(err, "  {tool} {}", paths.join(" "))?;
                    }
                    Event::ReviewStarted { risk, model, .. } => {
                        if let Some(l) = started_line(risk.as_deref(), model.as_deref()) {
                            writeln!(err, "{l}")?;
                        }
                    }
                    // Sin nadie que decida, la pausa termina con lo hallado.
                    Event::TurnPaused { .. } => {
                        writeln!(err, "  contexto al 85 %: termina con lo encontrado")?;
                        c.send(&ClientMsg::ResolvePause {
                            session,
                            extend: false,
                        })?;
                    }
                    _ => {}
                }
                if out.apply(ev) {
                    break;
                }
            }
            ServerMsg::Lagged { last, .. } => c.send(&ClientMsg::Subscribe {
                session,
                from: Offset(last.0 + 1),
            })?,
            ServerMsg::Error { message } => bail!("{message}"),
            _ => {}
        }
    }
    let mut stdout = std::io::stdout().lock();
    if opts.json {
        writeln!(stdout, "{}", json(&session.to_string(), &out))?;
    } else {
        for l in lines(&out) {
            writeln!(stdout, "{l}")?;
        }
    }
    if let Some(s) = summary(&out) {
        writeln!(err, "{s}")?;
    }
    Ok(ExitCode::from(out.verdict().map_or(EXIT_ERROR, exit_code)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_domain::Location;

    fn finding(line: u32, sev: Severity) -> Finding {
        Finding::new(
            Location::new("src/a.rs", line).expect("loc"),
            sev,
            "b = 0",
            "pánico",
            None,
        )
        .expect("finding")
    }

    fn finished(verdict: Verdict) -> Event {
        Event::ReviewFinished {
            verdict,
            findings: 2,
            suggestions: 1,
            files_read: 1,
            files_changed: 2,
            rejected: 1,
            discarded: 0,
            incomplete: false,
            cost_micro_usd: None,
            review_session: None,
            diff_hash: None,
            usage: None,
        }
    }

    #[test]
    fn lineas_ordenadas_por_gravedad_y_merged_reemplaza() {
        let mut o = Outcome::default();
        o.apply(Event::MelbaFinding {
            id: 1,
            finding: finding(3, Severity::Low),
            flags: vec![],
        });
        o.apply(Event::MelbaFinding {
            id: 2,
            finding: finding(9, Severity::Critical),
            flags: vec![FindingFlag::OutsideDiff],
        });
        o.apply(Event::MelbaFinding {
            id: 3,
            finding: finding(5, Severity::High),
            flags: vec![],
        });
        // Un merged con el mismo id no suma.
        o.apply(Event::MelbaFinding {
            id: 1,
            finding: finding(3, Severity::Low),
            flags: vec![FindingFlag::Merged],
        });
        assert!(o.apply(finished(Verdict::Rejected)));
        assert_eq!(
            lines(&o),
            [
                "src/a.rs:5  high  b = 0 → pánico",
                "src/a.rs:3  low  b = 0 → pánico",
                "src/a.rs:9  critical  b = 0 → pánico  (sugerencia)",
            ]
        );
        let s = summary(&o).expect("resumen");
        assert!(
            s.starts_with("Melba: rechaza · 2 hallazgos, 1 sugerencias"),
            "{s}"
        );
        let j = json("S", &o);
        assert_eq!(j["findings"].as_array().map(Vec::len), Some(3));
        assert_eq!(j["review"]["verdict"], "rejected");
    }

    #[test]
    fn linea_de_inicio_con_riesgo_y_modelo() {
        use merlin_domain::melba::Risk;
        let risk = RiskAssessment {
            level: Risk::High,
            reason: "toca `src/auth/a.rs`".into(),
        };
        let model = Routed {
            requested: Some("groq/x".into()),
            used: "gemini-4".into(),
            note: Some("groq/x: sin adaptador".into()),
        };
        assert_eq!(
            started_line(Some(&risk), Some(&model)).as_deref(),
            Some(
                "  riesgo alto (toca `src/auth/a.rs`) · modelo gemini-4 · no se usó lo pedido: groq/x: sin adaptador"
            )
        );
        assert_eq!(started_line(None, None), None);
    }

    #[test]
    fn codigos_de_salida() {
        assert_eq!(exit_code(Verdict::NoFindings), 0);
        assert_eq!(exit_code(Verdict::Superficial), 0);
        assert_eq!(exit_code(Verdict::Rejected), 1);
        assert_eq!(exit_code(Verdict::WithObservations), 2);
    }
}
