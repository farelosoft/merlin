//! Las pestañas Actividad y Archivos (ADR-0016): la sesión paso a paso y
//! los archivos que tocó. Salen de lo que el [`Transcript`] ya juntó de los
//! eventos; aquí solo se dibuja lo visible.

use super::phrases::{self, Form};
use super::render::{detail_lines, duration};
use super::theme::{Role, Theme};
use super::transcript::{Actor, Block, Moment, Transcript, What};
use merlin_domain::TurnState;
use merlin_domain::settings::Detail;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// Celdas de la barra de duración.
const BAR: usize = 12;

/// Las filas de Actividad que caben en `height`, `scroll` filas por encima
/// del final. Devuelve también el `scroll` máximo.
pub fn activity(
    t: &Transcript,
    width: u16,
    height: usize,
    scroll: usize,
    detail: Detail,
    th: &Theme,
) -> (Vec<Line<'static>>, usize) {
    let n = t.moments.len();
    if n == 0 {
        return (
            vec![Line::styled(
                " todavía no pasó nada en esta sesión",
                th.muted(),
            )],
            0,
        );
    }
    let body = height.saturating_sub(1).max(1);
    let max = n.saturating_sub(body);
    let scroll = scroll.min(max);
    let end = n - scroll;
    let start = end.saturating_sub(body);
    // La barra compara pasos: el turno entero no entra en la cuenta.
    let longest = t
        .moments
        .iter()
        .filter(|m| !matches!(m.what, What::Ended(_)))
        .map(|m| m.ms)
        .max()
        .unwrap_or(0)
        .max(1);
    let started = t.started.unwrap_or(0);
    let w = usize::from(width);
    let mut out = vec![Line::styled(
        format!(
            " {:<6} {:<12} {:<w2$}  {:<BAR$} {:>8}",
            "a los",
            "quién",
            "qué",
            "",
            "dura",
            w2 = room(w)
        ),
        th.muted().add_modifier(Modifier::BOLD),
    )];
    for m in t.moments.get(start..end).unwrap_or_default() {
        out.push(row(t, m, started, longest, w, detail, th));
    }
    (out, max)
}

fn row(
    t: &Transcript,
    m: &Moment,
    started: u64,
    longest: u64,
    w: usize,
    detail: Detail,
    th: &Theme,
) -> Line<'static> {
    let (who, role) = match m.who {
        Actor::You => ("Tú", Role::You),
        Actor::Merlin => ("Merlin", Role::Merlin),
        Actor::Tool => ("Herramienta", Role::Tool),
    };
    let what = describe(t, m, detail);
    let room = room(w);
    let what = clip(&what, room);
    let pad = room.saturating_sub(what.width());
    let cells = usize::try_from(m.ms * BAR as u64 / longest)
        .unwrap_or(BAR)
        .min(BAR);
    let cells = if m.ms > 0 { cells.max(1) } else { 0 };
    let mark = match m.ok {
        Some(true) => Span::styled(" ✓", th.text(Role::Done)),
        Some(false) => Span::styled(" ✗", th.text(Role::Danger)),
        None => Span::raw("  "),
    };
    Line::from(vec![
        Span::styled(
            format!(" {:<6} ", clock(m.at.saturating_sub(started))),
            th.muted(),
        ),
        Span::styled(
            format!("{who:<12}"),
            th.text(role).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::raw(what),
        Span::raw(" ".repeat(pad + 2)),
        Span::styled("█".repeat(cells), th.text(role)),
        Span::raw(" ".repeat(BAR - cells)),
        Span::styled(
            if m.ms > 0 {
                format!(" {:>8}", duration(m.ms))
            } else {
                " ".repeat(9)
            },
            th.muted(),
        ),
        mark,
    ])
}

/// Ancho de la columna «qué»: lo que dejan las demás (hora 8, quién 13,
/// separación 2, barra, duración 9 y marca 2).
fn room(w: usize) -> usize {
    w.saturating_sub(8 + 13 + 2 + BAR + 9 + 2).max(10)
}

/// Qué pasó, en palabras.
fn describe(t: &Transcript, m: &Moment, detail: Detail) -> String {
    let card = |i: usize| match t.blocks().get(i) {
        Some(Block::Tool(c)) => Some(c),
        _ => None,
    };
    match &m.what {
        What::Asked(p) => format!("pediste: {p}"),
        What::Thought(n) => format!("pensó (paso {n})"),
        What::Tool(i) => match card(*i) {
            Some(c) if detail == Detail::Detailed => format!("{} {}", c.tool, c.target),
            Some(c) => phrases::phrase(c, Form::Done).unwrap_or_else(|| c.tool.clone()),
            None => "una herramienta".into(),
        },
        What::Answered { block, yes } => {
            let want = card(*block)
                .and_then(|c| phrases::phrase(c, Form::Want))
                .unwrap_or_else(|| "usar una herramienta".into());
            if *yes {
                format!("diste permiso para {want}")
            } else {
                format!("negaste el permiso para {want}")
            }
        }
        What::Paused => "se detuvo: la memoria llegó al 85 %".into(),
        What::Decided { extend: true } => "ampliaste la memoria".into(),
        What::Decided { extend: false } => "terminaste el turno en la pausa".into(),
        What::Cleared => "limpiaste el contexto".into(),
        What::Ended(TurnState::Finished) => "terminó el turno".into(),
        What::Ended(TurnState::Cancelled) => "el turno se canceló".into(),
        What::Ended(TurnState::Failed(_)) => "el turno falló".into(),
        What::Ended(TurnState::Open) => "…".into(),
    }
}

/// `mm:ss` (o `h:mm:ss`) desde el principio de la sesión.
fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// Los archivos de la sesión, con el cursor en `cursor` y, si `open`, el
/// diff de ese archivo debajo. Devuelve las líneas y en cuál va el cursor.
pub fn files(
    t: &Transcript,
    cursor: usize,
    open: bool,
    width: u16,
    th: &Theme,
) -> (Vec<Line<'static>>, usize) {
    let w = usize::from(width);
    if t.files.is_empty() {
        return (
            vec![Line::styled(
                " la sesión todavía no tocó archivos",
                th.muted(),
            )],
            0,
        );
    }
    let mut out = Vec::new();
    let mut at = 0;
    for (i, (path, f)) in t.files.iter().enumerate() {
        let (icon, role) = if f.writes > 0 {
            ("✎", Role::Files)
        } else {
            ("◦", Role::Read)
        };
        let times = |n: u32, one: &str, many: &str| match n {
            0 => None,
            1 => Some(format!("{one} 1 vez")),
            n => Some(format!("{many} {n} veces")),
        };
        let what: Vec<String> = [
            times(f.writes, "cambiado", "cambiado"),
            times(f.reads, "leído", "leído"),
        ]
        .into_iter()
        .flatten()
        .collect();
        let mut spans = vec![
            Span::styled(format!(" {icon} "), th.text(role)),
            Span::raw(clip(path, w.saturating_sub(40))),
            Span::raw("  "),
        ];
        if f.writes > 0 {
            spans.push(Span::styled(format!("+{}", f.added), th.text(Role::Done)));
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                format!("−{}", f.removed),
                th.text(Role::Danger),
            ));
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(what.join(" · "), th.muted()));
        let mut line = Line::from(spans);
        if i == cursor {
            line = line.patch_style(th.tint(Role::You).add_modifier(Modifier::BOLD));
            at = out.len();
        }
        out.push(line);
        if i == cursor && open {
            if f.changes.is_empty() {
                out.push(Line::styled(
                    "     solo se leyó: no hay cambios",
                    th.muted(),
                ));
            }
            for b in &f.changes {
                if let Some(Block::Tool(c)) = t.blocks().get(*b) {
                    out.extend(detail_lines(c, w.saturating_sub(2), th));
                }
            }
        }
    }
    (out, at)
}

fn clip(s: &str, room: usize) -> String {
    let room = room.max(4);
    if s.width() <= room {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if w + cw + 1 > room {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn la_hora_es_desde_el_principio_de_la_sesion() {
        assert_eq!(clock(0), "00:00");
        assert_eq!(clock(125_400), "02:05");
        assert_eq!(clock(3_725_000), "1:02:05");
    }
}
