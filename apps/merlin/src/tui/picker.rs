//! El inicio (`ctrl-s` o la pestaña 4): agentes trabajando, lo que te
//! espera, el consumo reciente y los proyectos con sus sesiones. Todo sale
//! de lo que manda el daemon (`WatchSessions` y `ListProjects`); aquí solo
//! se ordena y se dibuja.

use super::render::tokens;
use super::theme::{Role, Theme};
use merlin_domain::{Project, SessionId, TaskStatus};
use merlin_protocol::wire::{Overview, SessionInfo, TaskInfo};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

const LOOSE: &str = "sin proyecto";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row<'a> {
    Project(&'a str),
    /// Una tarea sin terminar; sus sesiones no se listan aparte.
    Task(&'a TaskInfo),
    Session(&'a SessionInfo),
}

/// Proyectos por nombre (los registrados, aunque no tengan sesiones, y los
/// que nombran las sesiones) y, al final, las sesiones sueltas. Dentro de
/// cada uno, primero las tareas sin terminar y después las sesiones que no
/// son de una, en el orden del daemon (la más reciente primero).
pub fn rows<'a>(
    sessions: &'a [SessionInfo],
    projects: &'a [Project],
    tasks: &'a [TaskInfo],
) -> Vec<Row<'a>> {
    let in_task = |s: &SessionInfo| tasks.iter().any(|t| s.task.as_deref() == Some(&t.task.id));
    let mut names: Vec<&str> = projects.iter().map(|p| p.name.as_str()).collect();
    names.extend(sessions.iter().filter_map(|s| s.project.as_deref()));
    names.extend(tasks.iter().filter_map(|t| t.task.project.as_deref()));
    names.sort_unstable();
    names.dedup();
    let mut out = Vec::with_capacity(names.len() + sessions.len() + 1);
    for name in names {
        out.push(Row::Project(name));
        out.extend(open_tasks(tasks, Some(name)));
        out.extend(
            sessions
                .iter()
                .filter(|s| s.project.as_deref() == Some(name) && !in_task(s))
                .map(Row::Session),
        );
    }
    let loose = |s: &&SessionInfo| s.project.is_none() && !in_task(s);
    if sessions.iter().any(|s| loose(&s)) || open_tasks(tasks, None).next().is_some() {
        out.push(Row::Project(LOOSE));
        out.extend(open_tasks(tasks, None));
        out.extend(sessions.iter().filter(loose).map(Row::Session));
    }
    out
}

/// Las tareas sin terminar de un proyecto (`None`: las sueltas).
fn open_tasks<'a>(tasks: &'a [TaskInfo], project: Option<&str>) -> impl Iterator<Item = Row<'a>> {
    tasks
        .iter()
        .filter(move |t| !t.status.is_closed() && t.task.project.as_deref() == project)
        .map(Row::Task)
}

/// Las sesiones de `rows`, en orden: el cursor se mueve entre ellas. Una
/// tarea va con la suya.
pub fn session_ids(rows: &[Row<'_>]) -> Vec<SessionId> {
    rows.iter()
        .filter_map(|r| match r {
            Row::Task(t) => t.session,
            Row::Session(s) => Some(s.session),
            Row::Project(_) => None,
        })
        .collect()
}

/// En qué anda una sesión, en una etiqueta de color: «trabajando», «te
/// espera»… y un detalle simple.
pub fn tag(s: &SessionInfo, th: &Theme) -> (&'static str, &'static str, Style) {
    let soft = |r: Role| th.tint(r).patch(th.text(r));
    if !s.live {
        return (
            "quieta",
            "solo lectura: para seguir, abre una nueva",
            th.muted(),
        );
    }
    if s.paused {
        return ("pausada", "decide si amplía o termina", th.fill(Role::You));
    }
    if s.approval {
        return ("te espera", "pide permiso", th.fill(Role::You));
    }
    if s.queued {
        return ("en fila", "espera un lugar libre", soft(Role::Paused));
    }
    if s.running {
        return ("trabajando", "Merlin está en ello", soft(Role::Tool));
    }
    ("quieta", "lista para un mensaje", th.muted())
}

/// Lo mismo para una tarea: manda lo que hace su sesión viva.
pub fn task_tag(
    t: &TaskInfo,
    sessions: &[SessionInfo],
    th: &Theme,
) -> (&'static str, String, Style) {
    let soft = |r: Role| th.tint(r).patch(th.text(r));
    let live = sessions
        .iter()
        .find(|s| Some(s.session) == t.session && s.live);
    if let Some(s) = live.filter(|s| s.paused || s.approval || s.queued || s.running) {
        let (label, detail, st) = tag(s, th);
        return (label, detail.to_owned(), st);
    }
    let pr = t.task.pr.as_ref().map(|(n, _)| format!("PR #{n}"));
    match t.status {
        TaskStatus::Active => ("en curso", "lista para un mensaje".into(), soft(Role::Tool)),
        TaskStatus::Paused => ("pausada", "Enter la retoma".into(), soft(Role::Paused)),
        TaskStatus::InReview => ("en revisión", pr.unwrap_or_default(), soft(Role::Done)),
        TaskStatus::Done => ("hecha", pr.unwrap_or_default(), th.muted()),
        TaskStatus::Dropped => ("descartada", String::new(), th.muted()),
    }
}

/// La rama de un proyecto: la de la sesión más reciente que la conoce.
fn branch<'a>(sessions: &'a [SessionInfo], project: &str) -> Option<&'a str> {
    sessions
        .iter()
        .filter(|s| s.project.as_deref() == Some(project))
        .find_map(|s| s.branch.as_deref())
}

/// El inicio para `height` filas de `width` columnas, con el cursor a la
/// vista.
#[allow(clippy::too_many_arguments)]
pub fn home(
    sessions: &[SessionInfo],
    projects: &[Project],
    tasks: &[TaskInfo],
    overview: Option<&Overview>,
    cursor: Option<SessionId>,
    current: SessionId,
    width: u16,
    height: usize,
    th: &Theme,
) -> Vec<Line<'static>> {
    let w = usize::from(width);
    let dim = th.muted();
    let mut out: Vec<Line<'static>> = Vec::new();

    // Agentes trabajando: lugares ocupados y en fila.
    let working = sessions
        .iter()
        .filter(|s| s.live && s.running && !s.queued)
        .count();
    let queued = sessions.iter().filter(|s| s.live && s.queued).count();
    let max = overview.map_or(working, |o| o.max_agents as usize);
    let mut seats = vec![Span::styled(" Agentes trabajando  ", th.strong())];
    for i in 0..max.max(working) {
        let (dot, st) = if i < working {
            ("● ", th.text(Role::Tool))
        } else {
            ("○ ", dim)
        };
        seats.push(Span::styled(dot, st));
    }
    seats.push(Span::styled(
        format!(" {working} de {max}"),
        th.text(Role::Tool),
    ));
    if queued > 0 {
        seats.push(Span::styled(
            format!(" · {queued} en fila"),
            th.text(Role::Paused),
        ));
    }
    out.push(Line::from(seats));

    // Lo que te espera: permisos y pausas.
    let waiting: Vec<&SessionInfo> = sessions
        .iter()
        .filter(|s| s.live && (s.approval || s.paused))
        .collect();
    if waiting.is_empty() {
        out.push(Line::from(vec![
            Span::styled(" Te esperan  ", th.strong()),
            Span::styled("✓ nada por ahora", th.text(Role::Done)),
        ]));
    } else {
        out.push(Line::from(vec![
            Span::styled(" Te esperan  ", th.strong()),
            Span::styled(format!(" {} ", waiting.len()), th.fill(Role::You)),
        ]));
        for s in &waiting {
            let (icon, what) = if s.paused {
                ("◇", "pausa: decide si sigue")
            } else {
                ("◆", "pide permiso")
            };
            let title = s.title.clone().unwrap_or_else(|| short(s.session));
            let project = s
                .project
                .clone()
                .map_or(String::new(), |p| format!("{p} · "));
            out.push(Line::from(vec![
                Span::styled(format!("   {icon} "), th.text(Role::You)),
                Span::raw(clip(&format!("{project}{title}"), w.saturating_sub(30))),
                Span::styled(format!(" — {what}"), th.text(Role::You)),
            ]));
        }
    }

    // Consumo reciente.
    if let Some(o) = overview {
        out.push(Line::from(vec![
            Span::styled(" Últimas 24 h  ", th.strong()),
            Span::styled(
                format!(
                    "{} {} · {} entrada · {} salida",
                    o.turns,
                    if o.turns == 1 { "turno" } else { "turnos" },
                    tokens(o.input),
                    tokens(o.output)
                ),
                th.text(Role::Files),
            ),
        ]));
    }
    let top = out.len();

    // Proyectos y sus sesiones.
    let rows = rows(sessions, projects, tasks);
    let mut at = None;
    for r in &rows {
        match r {
            Row::Project(name) => {
                out.push(Line::default());
                let mut spans = vec![
                    Span::raw(" "),
                    Span::styled(format!(" {name} "), th.fill(Role::Files)),
                ];
                if let Some(p) = projects.iter().find(|p| p.name == *name) {
                    spans.push(Span::styled(format!("  {}", clip(&p.root, w / 2)), dim));
                }
                if let Some(b) = branch(sessions, name) {
                    spans.push(Span::styled(format!("  ⎇ {b}"), th.text(Role::Read)));
                }
                out.push(Line::from(spans));
            }
            Row::Task(t) => {
                let (label, detail, st) = task_tag(t, sessions, th);
                let here = t.session == Some(current);
                let room = w.saturating_sub(8 + label.width() + detail.width());
                let title = clip(&format!("#{} {}", t.task.issue, t.task.title), room);
                let pad = room.saturating_sub(title.width());
                let mut line = Line::from(vec![
                    Span::styled(if here { " › " } else { "   " }, th.text(Role::You)),
                    Span::styled(title, if here { th.strong() } else { Style::new() }),
                    Span::raw(" ".repeat(pad + 1)),
                    Span::styled(format!(" {label} "), st),
                    Span::styled(format!(" {detail}"), dim),
                ]);
                if cursor.is_some() && cursor == t.session {
                    line = line.patch_style(Style::new().add_modifier(Modifier::REVERSED));
                    at = Some(out.len());
                }
                out.push(line);
            }
            Row::Session(s) => {
                let (label, detail, st) = tag(s, th);
                let here = s.session == current;
                let title = s.title.clone().unwrap_or_else(|| short(s.session));
                let room = w.saturating_sub(20 + detail.width());
                let mut name_st = if here { th.strong() } else { Style::new() };
                if !s.live {
                    name_st = name_st.patch(dim);
                }
                let mark = if here { " › " } else { "   " };
                let title = clip(&title, room);
                let pad = room.saturating_sub(title.width());
                let mut line = Line::from(vec![
                    Span::styled(mark, th.text(Role::You)),
                    Span::styled(title, name_st),
                    Span::raw(" ".repeat(pad + 1)),
                    Span::styled(format!(" {label} "), st),
                    Span::styled(format!(" {detail}"), dim),
                ]);
                if cursor == Some(s.session) {
                    line = line.patch_style(Style::new().add_modifier(Modifier::REVERSED));
                    at = Some(out.len());
                }
                out.push(line);
            }
        }
    }
    if rows.is_empty() {
        out.push(Line::default());
        out.push(Line::styled(" no hay sesiones todavía", dim));
    }
    // Que el cursor quede a la vista (el resumen de arriba puede irse).
    let skip = at.map_or(0, |a| (a + 1).saturating_sub(height));
    let skip = if skip > 0 { skip.max(top) } else { 0 };
    out.into_iter().skip(skip).take(height).collect()
}

fn short(s: SessionId) -> String {
    let id = s.to_string();
    format!(
        "sesión {}",
        id.get(id.len().saturating_sub(6)..).unwrap_or(&id)
    )
}

pub(super) fn clip(s: &str, room: usize) -> String {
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
            branch: None,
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
        let r = rows(&sessions, &projects, &[]);
        let shape: Vec<String> = r
            .iter()
            .map(|r| match r {
                Row::Project(p) => format!("[{p}]"),
                Row::Task(t) => format!("#{}", t.task.issue),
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

    fn task(issue: u64, session: u128, status: TaskStatus) -> TaskInfo {
        TaskInfo {
            task: merlin_domain::Task {
                id: format!("o/r#{issue}"),
                project: Some("pagos".into()),
                issue,
                title: "exportar".into(),
                url: String::new(),
                branch: String::new(),
                workspace: String::new(),
                state: merlin_domain::TaskState::Open,
                pr: Some((3, String::new())),
                updated: 0,
            },
            status,
            session: Some(SessionId::from_u128(session)),
            sessions: 1,
        }
    }

    #[test]
    fn las_tareas_van_primero_y_sus_sesiones_no_se_repiten() {
        let mut of_task = info(1, Some("pagos"), Some("de la tarea"));
        of_task.task = Some("o/r#7".into());
        of_task.live = false;
        let mut closed = info(3, Some("pagos"), Some("de una hecha"));
        closed.task = Some("o/r#8".into());
        let sessions = [info(2, Some("pagos"), Some("suelta")), of_task, closed];
        let tasks = [
            task(7, 1, TaskStatus::Paused),
            task(8, 3, TaskStatus::Done),
            task(9, 4, TaskStatus::InReview),
        ];
        let r = rows(&sessions, &[], &tasks);
        assert_eq!(session_ids(&r), [1, 4, 2].map(SessionId::from_u128));
        let l = home(
            &sessions,
            &[],
            &tasks,
            None,
            None,
            SessionId::from_u128(2),
            90,
            20,
            &Theme::default(),
        );
        let all: Vec<String> = l.iter().map(|l| l.to_string()).collect();
        let all = all.join("\n");
        assert!(all.contains("#7 exportar"), "{all}");
        assert!(all.contains(" pausada  Enter la retoma"), "{all}");
        assert!(all.contains(" en revisión  PR #3"), "{all}");
        assert!(!all.contains("#8") && !all.contains("de la tarea"), "{all}");
    }

    #[test]
    fn lo_que_hace_la_sesion_viva_manda_sobre_el_estado() {
        let th = Theme::default();
        let mut s = info(1, Some("pagos"), None);
        let t = task(7, 1, TaskStatus::Active);
        assert_eq!(task_tag(&t, &[s.clone()], &th).0, "en curso");
        s.approval = true;
        assert_eq!(task_tag(&t, &[s], &th).0, "te espera");
    }

    #[test]
    fn el_estado_se_distingue_a_simple_vista() {
        let th = Theme::default();
        let mut s = info(1, None, None);
        assert_eq!(tag(&s, &th).0, "quieta");
        s.running = true;
        assert_eq!(tag(&s, &th).0, "trabajando");
        s.queued = true;
        assert_eq!(tag(&s, &th).0, "en fila");
        s.approval = true;
        assert_eq!(tag(&s, &th).0, "te espera");
        assert_eq!(tag(&s, &th).2, th.fill(Role::You), "destacada");
        s.paused = true;
        assert_eq!(tag(&s, &th).0, "pausada");
        s.live = false;
        assert_eq!(tag(&s, &th).1, "solo lectura: para seguir, abre una nueva");
    }

    #[test]
    fn el_inicio_cuenta_agentes_lo_que_espera_y_el_consumo() {
        let mut a = info(1, Some("pagos"), Some("arregla el test"));
        a.running = true;
        a.approval = true;
        a.branch = Some("feat/12".into());
        let mut b = info(2, Some("pagos"), Some("migra la base"));
        b.running = true;
        let mut c = info(3, None, Some("en cola"));
        c.queued = true;
        let o = Overview {
            max_agents: 3,
            turns: 12,
            input: 1_200_000,
            output: 40_000,
        };
        let projects = [Project {
            name: "pagos".into(),
            root: "/repos/pagos".into(),
        }];
        let l = home(
            &[a, b, c],
            &projects,
            &[],
            Some(&o),
            None,
            SessionId::from_u128(9),
            100,
            30,
            &Theme::default(),
        );
        let s: Vec<String> = l.iter().map(|l| l.to_string()).collect();
        let all = s.join("\n");
        assert!(
            all.contains("Agentes trabajando  ● ● ○  2 de 3 · 1 en fila"),
            "{all}"
        );
        assert!(all.contains("Te esperan   1"), "{all}");
        assert!(
            all.contains("◆ pagos · arregla el test — pide permiso"),
            "{all}"
        );
        assert!(
            all.contains("Últimas 24 h  12 turnos · 1,2M entrada · 40,0k salida"),
            "{all}"
        );
        assert!(all.contains(" pagos   /repos/pagos  ⎇ feat/12"), "{all}");
        assert!(all.contains(" te espera  pide permiso"), "{all}");
        assert!(all.contains(" trabajando  Merlin está en ello"), "{all}");
        assert!(all.contains(" en fila  espera un lugar libre"), "{all}");
    }

    #[test]
    fn el_cursor_queda_a_la_vista() {
        let sessions: Vec<SessionInfo> = (1..=30)
            .map(|n| info(n, Some("p"), Some(&format!("s{n}"))))
            .collect();
        let cur = SessionId::from_u128(30);
        let l = home(
            &sessions,
            &[],
            &[],
            None,
            Some(cur),
            SessionId::from_u128(1),
            60,
            10,
            &Theme::default(),
        );
        assert_eq!(l.len(), 10);
        assert!(l.last().is_some_and(|l| l.to_string().contains("s30")));
    }
}
