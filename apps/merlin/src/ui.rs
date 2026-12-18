//! Terminal: el texto del modelo va a stdout (se puede redirigir); tools,
//! aprobaciones y resumen van a stderr.

use merlin_core::{ApprovalRequest, Approver, Observer};
use merlin_domain::{PermissionClass, TurnFailure, TurnState};
use merlin_ports::{ModelEvent, ModelSink};
use merlin_protocol::Event;
use std::io::{BufRead, IsTerminal, Write};

/// Ancho máximo de una línea de resumen de tool.
const LINE: usize = 100;

#[derive(Debug, Default)]
pub struct Terminal {
    /// Hay texto en stdout sin salto de línea final.
    open_line: bool,
    thinking_shown: bool,
    /// El flujo de git: sus eventos (commits) van a la sesión.
    flow: Option<merlin_flow::SharedFlow>,
}

impl Terminal {
    pub fn with_flow(flow: Option<merlin_flow::SharedFlow>) -> Self {
        Self {
            flow,
            ..Self::default()
        }
    }

    fn err(&mut self, msg: &str) {
        self.end_line();
        let _ = writeln!(std::io::stderr().lock(), "{msg}");
    }

    fn end_line(&mut self) {
        if self.open_line {
            let _ = writeln!(std::io::stdout().lock());
            self.open_line = false;
        }
    }
}

impl ModelSink for Terminal {
    fn on_event(&mut self, ev: ModelEvent<'_>) {
        match ev {
            ModelEvent::TextDelta(t) => {
                let mut out = std::io::stdout().lock();
                let _ = out.write_all(t.as_bytes());
                let _ = out.flush();
                self.open_line = !t.ends_with('\n');
            }
            ModelEvent::ThinkingDelta(_) if !self.thinking_shown => {
                self.thinking_shown = true;
                self.err("· pensando…");
            }
            _ => {}
        }
    }
}

impl Observer for Terminal {
    fn take_extra(&mut self) -> Vec<Event> {
        self.flow.as_ref().map_or_else(Vec::new, |f| {
            f.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take_events()
        })
    }

    fn on_stored(&mut self, ev: &Event, _: merlin_core::Stored<'_>) {
        if let Some(f) = &self.flow {
            f.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .observe(ev);
        }
        match ev {
            Event::ModelResponded { .. } => {
                self.end_line();
                self.thinking_shown = false;
            }
            Event::ToolCallProposed {
                tool,
                args_json,
                paths,
                ..
            } => self.err(&format!("▸ {tool} {}", summary(tool, args_json, paths))),
            Event::ToolCallFinished {
                head,
                total_bytes,
                is_error,
                ..
            } => {
                let mark = if *is_error { "✗" } else { "✓" };
                let first = head.lines().next().unwrap_or_default();
                self.err(&format!("  {mark} {} ({total_bytes} B)", clip(first)));
            }
            Event::ModelSwitched {
                from, to, reason, ..
            } => {
                self.end_line();
                self.err(&format!("◆ modelo {from} → {to} ({reason})"));
            }
            Event::IssueLoaded {
                repo,
                number,
                title,
                ..
            } => self.err(&format!("◆ issue #{number} de {repo}: {}", clip(title))),
            Event::BranchCreated {
                name,
                base,
                existed,
            } => self.err(&if *existed {
                format!("◆ rama {name} (ya existía)")
            } else {
                format!("◆ rama {name} creada desde {base}")
            }),
            Event::Committed { sha, title, files } => self.err(&format!(
                "◆ commit {} · {} ({files} archivos)",
                sha.get(..7).unwrap_or(sha),
                clip(title)
            )),
            Event::Pushed { branch, sha } => self.err(&format!(
                "◆ push de {branch} ({})",
                sha.get(..7).unwrap_or(sha)
            )),
            Event::PullRequestOpened {
                number,
                url,
                updated,
                ..
            } => self.err(&format!(
                "◆ PR #{number} {} · {url}",
                if *updated { "actualizado" } else { "abierto" }
            )),
            Event::ClaimsUnbacked { claims, .. } => self.err(&format!(
                "⚠ lo que dice no cuadra con lo que hizo: {}",
                claims.join("; ")
            )),
            Event::ModelRetry {
                attempt,
                error,
                wait_ms,
                ..
            } => self.err(&format!(
                "↻ {} — reintento {attempt} en {:.1} s",
                clip(error),
                *wait_ms as f64 / 1000.0
            )),
            Event::TurnFinished { state, usage, .. } => {
                let estado = match state {
                    TurnState::Finished => "terminado".to_owned(),
                    TurnState::Cancelled => "cancelado".to_owned(),
                    TurnState::Failed(TurnFailure::StepLimit) => {
                        "falló: se agotaron los pasos (--max-steps)".to_owned()
                    }
                    TurnState::Failed(TurnFailure::Error(e)) => format!("falló: {e}"),
                    TurnState::Open => "abierto".to_owned(),
                };
                self.err(&format!(
                    "— {estado} · tokens: {} entrada, {} desde caché, {} salida",
                    usage.input, usage.cache_read, usage.output
                ));
            }
            _ => {}
        }
    }
}

/// Lo más útil de una llamada en una línea: el comando de shell o las rutas.
pub(crate) fn summary(tool: &str, args_json: &str, paths: &[String]) -> String {
    if tool.starts_with("shell") {
        let cmd = serde_json::from_str::<serde_json::Value>(args_json)
            .ok()
            .and_then(|v| v.get("command").and_then(|c| c.as_str()).map(str::to_owned));
        if let Some(cmd) = cmd {
            return format!("$ {}", clip(&cmd));
        }
    }
    clip(&paths.join(", "))
}

fn clip(s: &str) -> String {
    let s = s.replace('\n', " ⏎ ");
    if s.chars().count() <= LINE {
        return s;
    }
    let cut: String = s.chars().take(LINE).collect();
    format!("{cut}…")
}

/// Aprobación por terminal. `--yes` aprueba lo de clase Write; lo
/// Destructive siempre pregunta. Sin terminal interactiva, se deniega.
#[derive(Debug)]
pub struct TerminalApprover {
    pub yes: bool,
    /// El flujo de la sesión: saltar el refinamiento lo cambia.
    pub flow: Option<merlin_flow::SharedFlow>,
    /// La nota de la última respuesta, para el modelo.
    pub note: Option<String>,
}

impl TerminalApprover {
    pub fn new(yes: bool, flow: Option<merlin_flow::SharedFlow>) -> Self {
        Self {
            yes,
            flow,
            note: None,
        }
    }

    /// `criteria.propose` (ADR-0023 §0): la propuesta y aprobar, corregir o
    /// saltar. `--yes` no cuenta: los criterios los aprueba alguien.
    fn criteria(&mut self, args_json: &str) -> bool {
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "{}", proposal(args_json));
        if !std::io::stdin().is_terminal() {
            let _ = writeln!(
                err,
                "  ✗ sin terminal para aprobar los criterios: quedan sin aprobar"
            );
            self.note = Some(
                "no hay nadie para aprobar los criterios: termina el turno y espera a la persona"
                    .into(),
            );
            return false;
        }
        loop {
            let _ = write!(err, "¿[a]probar, [c]orregir o [s]altar el refinamiento? ");
            let _ = err.flush();
            let answer = read_line().unwrap_or_default().to_lowercase();
            match answer.as_str() {
                "a" | "aprobar" => return true,
                "c" | "corregir" => {
                    let _ = write!(err, "Qué cambiar (le llega al agente): ");
                    let _ = err.flush();
                    self.note = read_line().filter(|t| !t.is_empty());
                    return false;
                }
                "s" | "saltar" => {
                    let _ = write!(err, "Motivo para saltarlo: ");
                    let _ = err.flush();
                    let reason = read_line()
                        .filter(|t| !t.is_empty())
                        .unwrap_or_else(|| "sin motivo".into());
                    if let Some(f) = &self.flow {
                        f.lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .skip(reason.clone());
                    }
                    self.note = Some(format!(
                        "la persona saltó el refinamiento ({reason}): valen los criterios del issue tal como están y ya puedes construir"
                    ));
                    return false;
                }
                _ => {}
            }
        }
    }
}

fn read_line() -> Option<String> {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).ok()?;
    Some(line.trim().to_owned())
}

/// La propuesta de criterios, para leerla en la terminal.
pub fn proposal(args_json: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(args_json).unwrap_or_default();
    let list = |k: &str| -> Vec<String> {
        v[k].as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut out = String::from("  ◇ El agente propone estos criterios de aceptación:");
    for (i, c) in list("criteria").iter().enumerate() {
        out.push_str(&format!("\n    C{}. {c}", i + 1));
    }
    if let Some(s) = v["scope"].as_str().filter(|s| !s.trim().is_empty()) {
        out.push_str(&format!("\n    Alcance: {s}"));
    }
    for d in list("decisions") {
        out.push_str(&format!("\n    Decisión: {d}"));
    }
    for q in list("questions") {
        out.push_str(&format!("\n    Pregunta: {q}"));
    }
    out
}

impl Approver for TerminalApprover {
    fn note(&mut self) -> Option<String> {
        self.note.take()
    }

    async fn approve(&mut self, req: &ApprovalRequest<'_>) -> bool {
        self.note = None;
        if merlin_domain::HUMAN_ONLY.contains(&req.tool) {
            return self.criteria(req.args_json);
        }
        if self.yes && req.class == PermissionClass::Write {
            return true;
        }
        let what = summary(req.tool, req.args_json, req.paths);
        let mut err = std::io::stderr().lock();
        if !std::io::stdin().is_terminal() {
            let _ = writeln!(
                err,
                "  ✗ {} {what}: sin terminal para aprobar; denegado{}",
                req.tool,
                if req.class == PermissionClass::Write {
                    " (usa --yes para escrituras)"
                } else {
                    ""
                }
            );
            return false;
        }
        let class = match req.class {
            PermissionClass::Destructive => " [destructive]",
            _ => "",
        };
        let _ = write!(err, "¿Permitir {}{class} {what}? [s/N] ", req.tool);
        let _ = err.flush();
        drop(err);
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line).is_err() {
            return false;
        }
        matches!(
            line.trim().to_lowercase().as_str(),
            "s" | "si" | "sí" | "y" | "yes"
        )
    }

    /// Pausa por la ventana de trabajo: pregunta si amplía. `--yes` no
    /// cuenta (ampliar cuesta: lo decide alguien) y sin terminal se termina.
    async fn extend(&mut self, offer: &merlin_core::PauseOffer) -> bool {
        let mut err = std::io::stderr().lock();
        let pct = offer.used.saturating_mul(100) / u64::from(offer.window.max(1));
        let _ = writeln!(
            err,
            "  ⏸ el contexto llegó al {pct} % de la ventana de trabajo ({} de {} tokens)",
            offer.used, offer.window
        );
        let Some(to) = offer.extend_to else {
            let _ = writeln!(err, "  ya es la ventana del modelo: el turno termina");
            return false;
        };
        if !std::io::stdin().is_terminal() {
            let _ = writeln!(err, "  sin terminal para decidir: el turno termina");
            return false;
        }
        let _ = write!(
            err,
            "¿Ampliar a {to} tokens? Cada paso reenvía {} tokens o más [s/N] ",
            offer.used
        );
        let _ = err.flush();
        drop(err);
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line).is_err() {
            return false;
        }
        matches!(
            line.trim().to_lowercase().as_str(),
            "s" | "si" | "sí" | "y" | "yes"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_propuesta_en_la_terminal() {
        let p = proposal(
            r#"{"criteria":["Exporta.","Con encabezados."],"scope":"solo CSV","decisions":["UTF-8"],"questions":["¿Coma?"]}"#,
        );
        assert_eq!(
            p,
            "  ◇ El agente propone estos criterios de aceptación:\n    C1. Exporta.\n    C2. Con encabezados.\n    Alcance: solo CSV\n    Decisión: UTF-8\n    Pregunta: ¿Coma?"
        );
    }

    #[test]
    fn resumen_muestra_el_comando_de_shell_o_las_rutas() {
        assert_eq!(
            summary("shell", r#"{"command":"cargo test"}"#, &[".".into()]),
            "$ cargo test"
        );
        assert_eq!(summary("fs.write", "{}", &["src/a.rs".into()]), "src/a.rs");
        assert!(clip(&"x".repeat(300)).ends_with('…'));
        assert_eq!(clip("a\nb"), "a ⏎ b");
    }
}
