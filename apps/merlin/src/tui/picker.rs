//! El selector de sesiones (`ctrl-s`): proyectos y, bajo cada uno, sus
//! sesiones con su estado. Todo sale de lo que manda el daemon
//! (`WatchSessions` y `ListProjects`); aquí solo se ordena y se dibuja.

use merlin_domain::{Project, SessionId};
use merlin_protocol::wire::SessionInfo;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// Ancho del selector, con su borde.
pub const WIDTH: u16 = 36;
const LOOSE: &str = "sin proyecto";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row<'a> {
    Project(&'a str),
    Session(&'a SessionInfo),
}

/// Proyectos por nombre (los registrados, aunque no tengan sesiones, y los
/// que nombran las sesiones) y, al final, las sesiones sueltas. Dentro de
/// cada uno, las sesiones en el orden del daemon (la más reciente primero).
pub fn rows<'a>(sessions: &'a [SessionInfo], projects: &'a [Project]) -> Vec<Row<'a>> {
    let mut names: Vec<&str> = projects.iter().map(|p| p.name.as_str()).collect();
    names.extend(sessions.iter().filter_map(|s| s.project.as_deref()));
    names.sort_unstable();
    names.dedup();
    let mut out = Vec::with_capacity(names.len() + sessions.len() + 1);
    for name in names {
        out.push(Row::Project(name));
        out.extend(
            sessions
                .iter()
                .filter(|s| s.project.as_deref() == Some(name))
                .map(Row::Session),
        );
    }
    if sessions.iter().any(|s| s.project.is_none()) {
        out.push(Row::Project(LOOSE));
        out.extend(
            sessions
                .iter()
                .filter(|s| s.project.is_none())
                .map(Row::Session),
        );
    }
    out
}

/// Las sesiones de `rows`, en orden: el cursor se mueve entre ellas.
pub fn session_ids(rows: &[Row<'_>]) -> Vec<SessionId> {
    rows.iter()
        .filter_map(|r| match r {
            Row::Session(s) => Some(s.session),
            Row::Project(_) => None,
        })
        .collect()
}

/// Ícono, texto y estilo del estado de una sesión.
pub fn state(s: &SessionInfo) -> (&'static str, &'static str, Style) {
    if !s.live {
        return ("·", "sin agente", Style::new().add_modifier(Modifier::DIM));
    }
    if s.paused {
        return (
            "◇",
            "pausada: decide si sigue",
            Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        );
    }
    if s.approval {
        return (
            "◆",
            "esperando aprobación",
            Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        );
    }
    if s.queued {
        return ("⏸", "en espera", Style::new().fg(Color::Cyan));
    }
    if s.running {
        return ("●", "en curso", Style::new().fg(Color::Magenta));
    }
    ("○", "lista", Style::new().fg(Color::Green))
}

/// Las líneas del selector para `height` filas, con el cursor a la vista.
pub fn lines(
    rows: &[Row<'_>],
    cursor: Option<SessionId>,
    current: SessionId,
    width: u16,
    height: usize,
) -> Vec<Line<'static>> {
    let w = usize::from(width.saturating_sub(1));
    let dim = Style::new().add_modifier(Modifier::DIM);
    let mut out: Vec<Line<'static>> = Vec::with_capacity(rows.len());
    let mut at = 0;
    for r in rows {
        match r {
            Row::Project(name) => {
                if !out.is_empty() {
                    out.push(Line::default());
                }
                out.push(Line::styled(
                    clip(name, w),
                    Style::new().add_modifier(Modifier::BOLD),
                ));
            }
            Row::Session(s) => {
                let (icon, what, st) = state(s);
                let here = s.session == current;
                let mark = if here { "›" } else { " " };
                let id = s.session.to_string();
                let short = id.get(id.len().saturating_sub(6)..).unwrap_or(&id);
                let title = s.title.clone().unwrap_or_else(|| format!("sesión {short}"));
                let room = w.saturating_sub(4);
                let mut name_st = if here {
                    Style::new().add_modifier(Modifier::BOLD)
                } else {
                    Style::new()
                };
                if !s.live {
                    name_st = name_st.add_modifier(Modifier::DIM);
                }
                let mut line = Line::from(vec![
                    Span::styled(mark, Style::new().fg(Color::Cyan)),
                    Span::raw(" "),
                    Span::styled(icon, st),
                    Span::raw(" "),
                    Span::styled(clip(&title, room), name_st),
                ]);
                if cursor == Some(s.session) {
                    line = line.patch_style(Style::new().add_modifier(Modifier::REVERSED));
                    at = out.len();
                }
                out.push(line);
                // El estado, en palabras, debajo de las que piden algo.
                if s.approval || s.queued || s.paused {
                    out.push(Line::styled(format!("      {what}"), st));
                } else if !s.live && here {
                    out.push(Line::styled(format!("      {what}"), dim));
                }
            }
        }
    }
    if out.is_empty() {
        out.push(Line::styled("no hay sesiones todavía", dim));
    }
    // Que el cursor quede a la vista.
    let skip = (at + 1).saturating_sub(height);
    out.into_iter().skip(skip).take(height).collect()
}

fn clip(s: &str, room: usize) -> String {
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
    use super::*;
    use merlin_ports::Offset;

    fn info(n: u128, project: Option<&str>, title: Option<&str>) -> SessionInfo {
        SessionInfo {
            session: SessionId::from_u128(n),
            last_offset: Offset(1),
            live: true,
            queued: false,
            running: false,
            approval: false,
            paused: false,
            title: title.map(Into::into),
            project: project.map(Into::into),
            task: None,
        }
    }

    #[test]
    fn agrupa_por_proyecto_con_los_registrados_y_las_sueltas_al_final() {
        let sessions = [
            info(1, Some("pagos"), Some("a")),
            info(2, None, Some("b")),
            info(3, Some("api"), Some("c")),
            info(4, Some("pagos"), Some("d")),
        ];
        let projects = [Project {
            name: "web".into(),
            root: "/r/web".into(),
        }];
        let r = rows(&sessions, &projects);
        let shape: Vec<String> = r
            .iter()
            .map(|r| match r {
                Row::Project(p) => format!("[{p}]"),
                Row::Session(s) => s.title.clone().unwrap_or_default(),
            })
            .collect();
        assert_eq!(
            shape,
            [
                "[api]",
                "c",
                "[pagos]",
                "a",
                "d",
                "[web]",
                "[sin proyecto]",
                "b"
            ]
        );
        let ids = session_ids(&r);
        let want: Vec<SessionId> = [3, 1, 4, 2].map(SessionId::from_u128).to_vec();
        assert_eq!(ids, want, "el cursor sigue el orden de la lista");
    }

    #[test]
    fn el_estado_se_distingue_a_simple_vista() {
        let mut s = info(1, None, None);
        assert_eq!(state(&s).0, "○");
        s.running = true;
        assert_eq!(state(&s).0, "●");
        s.queued = true;
        assert_eq!(state(&s).0, "⏸");
        s.approval = true;
        assert_eq!(state(&s).1, "esperando aprobación");
        s.paused = true;
        assert_eq!(state(&s).0, "◇");
        s.live = false;
        assert_eq!(state(&s).1, "sin agente");
    }

    #[test]
    fn el_cursor_queda_a_la_vista() {
        let sessions: Vec<SessionInfo> = (1..=30)
            .map(|n| info(n, Some("p"), Some(&format!("s{n}"))))
            .collect();
        let r = rows(&sessions, &[]);
        let cur = SessionId::from_u128(30);
        let l = lines(&r, Some(cur), SessionId::from_u128(1), 36, 10);
        assert_eq!(l.len(), 10);
        assert!(l.last().is_some_and(|l| l.to_string().contains("s30")));
    }
}
