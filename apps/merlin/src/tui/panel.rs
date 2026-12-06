//! El panel lateral (`ctrl-p`): dónde se fue el tiempo y los tokens del
//! turno, y qué tocó la sesión. Sale entero de [`Transcript`]; se arma en
//! cada cuadro, pero solo con números ya sumados (pasos de un turno y
//! archivos de la sesión), no recorriendo la conversación.

use super::render::{MODEL, TOOLS, bar, duration, tokens, usage};
use super::transcript::Transcript;
use merlin_domain::Usage;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::collections::BTreeMap;
use unicode_width::UnicodeWidthStr;

/// Ancho del panel, con su borde.
pub const WIDTH: u16 = 44;
/// Celdas de las barras del panel.
const BAR: usize = 12;

pub fn lines(t: &Transcript, width: u16) -> Vec<Line<'static>> {
    let w = usize::from(width.saturating_sub(2));
    let head = Style::new().add_modifier(Modifier::BOLD);
    let dim = Style::new().add_modifier(Modifier::DIM);
    let mut out = vec![Line::styled(
        if t.running {
            "Turno en curso"
        } else {
            "Último turno"
        },
        head,
    )];
    if t.steps.is_empty() {
        out.push(Line::styled("  sin pasos todavía", dim));
    } else {
        out.push(Line::styled("paso entrada caché   tiempo", dim));
        let longest = t
            .steps
            .iter()
            .map(|s| s.model_ms + s.tools_ms)
            .max()
            .unwrap_or(0);
        for (i, s) in t.steps.iter().enumerate() {
            let (m, k) = bar(s.model_ms, s.tools_ms, longest, BAR);
            out.push(Line::from(vec![
                Span::raw(format!(
                    "{:>4} {:>7} {:>5}  ",
                    i + 1,
                    tokens(input(&s.usage)),
                    cache(&s.usage)
                )),
                Span::styled("█".repeat(m), Style::new().fg(MODEL)),
                Span::styled("▓".repeat(k), Style::new().fg(TOOLS)),
                Span::raw(format!(
                    "{} {}",
                    " ".repeat(BAR - m - k),
                    duration(s.model_ms + s.tools_ms)
                )),
            ]));
        }
    }
    out.push(Line::from(vec![
        Span::styled("█ modelo", Style::new().fg(MODEL)),
        Span::raw("  "),
        Span::styled("▓ tools", Style::new().fg(TOOLS)),
    ]));

    let to = &t.totals;
    out.push(Line::default());
    out.push(Line::styled("Sesión", head));
    out.push(Line::raw(format!(
        "  {} {} · {} {}",
        to.turns,
        if to.turns == 1 { "turno" } else { "turnos" },
        to.steps,
        if to.steps == 1 { "paso" } else { "pasos" },
    )));
    let (m, k) = bar(
        to.model_ms,
        to.tools_ms,
        to.model_ms + to.tools_ms,
        w.saturating_sub(2),
    );
    out.push(Line::from(vec![
        Span::raw("  "),
        Span::styled("█".repeat(m), Style::new().fg(MODEL)),
        Span::styled("▓".repeat(k), Style::new().fg(TOOLS)),
    ]));
    out.push(Line::from(vec![
        Span::styled(
            format!("  modelo {}", duration(to.model_ms)),
            Style::new().fg(MODEL),
        ),
        Span::styled(
            format!(" · tools {}", duration(to.tools_ms)),
            Style::new().fg(TOOLS),
        ),
    ]));
    out.push(Line::raw(format!("  {}", usage(&t.stats.session))));

    files(&mut out, "Escritos", &to.written, w);
    files(&mut out, "Leídos", &to.read, w);
    out
}

fn files(out: &mut Vec<Line<'static>>, title: &str, set: &BTreeMap<String, u32>, w: usize) {
    out.push(Line::default());
    out.push(Line::styled(
        format!("{title} ({})", set.len()),
        Style::new().add_modifier(Modifier::BOLD),
    ));
    if set.is_empty() {
        out.push(Line::styled(
            "  ninguno",
            Style::new().add_modifier(Modifier::DIM),
        ));
    }
    for (path, n) in set {
        let times = if *n > 1 {
            format!(" ×{n}")
        } else {
            String::new()
        };
        let room = w.saturating_sub(2 + times.width());
        out.push(Line::from(vec![
            Span::raw(format!("  {}", tail(path, room))),
            Span::styled(times, Style::new().add_modifier(Modifier::DIM)),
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

fn input(u: &Usage) -> u64 {
    u.input + u.cache_read + u.cache_write
}

fn cache(u: &Usage) -> String {
    if input(u) == 0 {
        return "-".into();
    }
    format!("{:.0} %", u.cache_hit_ratio() * 100.0)
}
