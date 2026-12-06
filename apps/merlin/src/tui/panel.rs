//! El panel lateral (`ctrl-p`): dónde se fue el tiempo y los tokens del
//! turno, y qué tocó la sesión. Sale entero de [`Transcript`]; se arma en
//! cada cuadro, pero solo con números ya sumados (pasos de un turno y
//! archivos de la sesión), no recorriendo la conversación.

use super::render::{bar, duration, tokens, usage};
use super::theme::{Role, Theme};
use super::transcript::Transcript;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use std::collections::BTreeMap;
use unicode_width::UnicodeWidthStr;

/// Ancho del panel, con su borde.
pub const WIDTH: u16 = 40;
/// Celdas de las barras del panel.
const BAR: usize = 24;
/// Niveles de la línea de pasos.
const SPARK: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

pub fn lines(t: &Transcript, width: u16, th: &Theme) -> Vec<Line<'static>> {
    let w = usize::from(width.saturating_sub(2));
    let bar_w = BAR.min(w.saturating_sub(8)).max(4);
    let dim = th.muted();
    let model = th.text(Role::Merlin);
    let tools = th.text(Role::Tool);
    let mut out = Vec::new();

    // Memoria de trabajo: cuánto de la ventana ocupa el contexto.
    out.push(title(" Memoria de trabajo ", Role::Done, th));
    match t.header.work_window.filter(|w| *w > 0) {
        Some(window) => {
            let used = t.stats.context;
            let pct = used.saturating_mul(100) / u64::from(window);
            let role = memory_role(pct);
            let full = usize::try_from(pct.min(100)).unwrap_or(100) * bar_w / 100;
            out.push(Line::from(vec![
                Span::raw(" "),
                Span::styled("█".repeat(full), th.text(role)),
                Span::styled("░".repeat(bar_w - full), dim),
                Span::styled(
                    format!(" {pct} %"),
                    th.text(role).add_modifier(Modifier::BOLD),
                ),
            ]));
            out.push(Line::raw(format!(
                " {} de {} tokens",
                tokens(used),
                tokens(u64::from(window))
            )));
            out.push(Line::styled(" al 85 % Merlin para y te pregunta", dim));
        }
        None => out.push(Line::styled(" sin ventana de trabajo", dim)),
    }

    // Tiempo: Merlin contra herramientas, del turno y de la sesión.
    out.push(Line::default());
    out.push(title(
        if t.running {
            " Turno en curso "
        } else {
            " Último turno "
        },
        Role::Merlin,
        th,
    ));
    let st = &t.stats;
    let (m, k) = bar(st.model_ms, st.tools_ms, st.model_ms + st.tools_ms, bar_w);
    out.push(Line::from(vec![
        Span::raw(" "),
        Span::styled("█".repeat(m), model),
        Span::styled("▓".repeat(k), tools),
    ]));
    out.push(Line::from(vec![
        Span::styled(format!(" █ Merlin {}", duration(st.model_ms)), model),
        Span::styled(format!("  ▓ herramientas {}", duration(st.tools_ms)), tools),
    ]));
    if t.steps.is_empty() {
        out.push(Line::styled(" sin pasos todavía", dim));
    } else {
        let longest = t
            .steps
            .iter()
            .map(|s| s.model_ms + s.tools_ms)
            .max()
            .unwrap_or(0);
        let mut spark = vec![Span::styled(" pasos ", dim)];
        for s in &t.steps {
            let ms = s.model_ms + s.tools_ms;
            let level = (ms * 7)
                .checked_div(longest)
                .map_or(0, |l| usize::try_from(l).unwrap_or(7));
            let st = if s.tools_ms > s.model_ms {
                tools
            } else {
                model
            };
            spark.push(Span::styled(
                SPARK.get(level).copied().unwrap_or('█').to_string(),
                st,
            ));
        }
        out.push(Line::from(spark));
        out.push(Line::styled(format!(" {}", usage(&st.turn)), dim));
    }

    let to = &t.totals;
    out.push(Line::default());
    out.push(title(" Sesión ", Role::Tool, th));
    out.push(Line::raw(format!(
        " {} {} · {} {}",
        to.turns,
        if to.turns == 1 { "turno" } else { "turnos" },
        to.steps,
        if to.steps == 1 { "paso" } else { "pasos" },
    )));
    out.push(Line::from(vec![
        Span::styled(format!(" Merlin {}", duration(to.model_ms)), model),
        Span::styled(format!(" · herramientas {}", duration(to.tools_ms)), tools),
    ]));
    out.push(Line::styled(format!(" {}", usage(&t.stats.session)), dim));

    files(&mut out, "Escritos", "✎", Role::Files, &to.written, w, th);
    files(&mut out, "Leídos", "◦", Role::Read, &to.read, w, th);
    out
}

/// El color de la memoria: cómoda, cerca del corte o pasada.
pub fn memory_role(pct: u64) -> Role {
    match pct {
        0..70 => Role::Done,
        70..85 => Role::Paused,
        _ => Role::Danger,
    }
}

fn title(text: &'static str, role: Role, th: &Theme) -> Line<'static> {
    Line::from(Span::styled(text, th.fill(role)))
}

fn files(
    out: &mut Vec<Line<'static>>,
    title: &str,
    icon: &str,
    role: Role,
    set: &BTreeMap<String, u32>,
    w: usize,
    th: &Theme,
) {
    out.push(Line::default());
    out.push(Line::from(Span::styled(
        format!(" {title} ({}) ", set.len()),
        th.fill(role),
    )));
    if set.is_empty() {
        out.push(Line::styled(" ninguno", th.muted()));
    }
    for (path, n) in set {
        let times = if *n > 1 {
            format!(" ×{n}")
        } else {
            String::new()
        };
        let room = w.saturating_sub(3 + times.width());
        out.push(Line::from(vec![
            Span::styled(format!(" {icon} "), th.text(role)),
            Span::raw(tail(path, room)),
            Span::styled(times, th.muted()),
        ]));
    }
}

/// El final de una ruta que no cabe: `…/pagos/cobro.rs`.
fn tail(path: &str, room: usize) -> String {
    if path.width() <= room {
        return path.to_owned();
    }
    let mut cut = path;
    while cut.width() + 1 > room && !cut.is_empty() {
        let mut cs = cut.chars();
        cs.next();
        cut = cs.as_str();
    }
    format!("…{cut}")
}
