//! Estado de la pantalla: la conversación (que viene toda del daemon), lo
//! que se está escribiendo y el desplazamiento. Las teclas y los mensajes
//! del daemon entran aquí; lo que hay que mandar al daemon sale como
//! [`ClientMsg`]. Nada de esto toca la terminal: se prueba con `TestBackend`.

use super::render::{Layout, Opts};
use super::render::{activity_line, duration};
use super::transcript::{Phase, Transcript};
use merlin_domain::SessionId;
use merlin_domain::Usage;
use merlin_ports::Offset;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout as Split, Position};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use unicode_width::UnicodeWidthStr;

/// Qué tiene que hacer el bucle tras una tecla.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Send(ClientMsg),
    Quit,
}

#[derive(Debug)]
pub struct App {
    pub session: SessionId,
    pub transcript: Transcript,
    layout: Layout,
    input: String,
    /// Líneas por encima del final; 0 sigue lo que va llegando.
    scroll: usize,
    max_scroll: Option<usize>,
    /// Alto de la conversación en el último cuadro (para PgUp/PgDn).
    page: usize,
    fold_thinking: bool,
    /// Último error del daemon o de la conexión; se borra al escribir.
    notice: Option<String>,
    /// Se pulsó ctrl-c una vez: la siguiente sale.
    quit_armed: bool,
    pub conn: Conn,
    /// Reloj de pared para el tiempo del turno en curso; lo pone el bucle.
    now_ms: u64,
}

impl App {
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            transcript: Transcript::new(),
            layout: Layout::default(),
            input: String::new(),
            scroll: 0,
            max_scroll: None,
            page: 10,
            fold_thinking: true,
            notice: None,
            quit_armed: false,
            conn: Conn::Connected,
            now_ms: 0,
        }
    }

    /// Bloques ajustados en el último cuadro.
    #[cfg(test)]
    pub fn laid_out(&self) -> usize {
        self.layout.laid_out
    }

    /// Lo que manda el daemon. Devuelve un comando si hay que responder
    /// (volver a suscribirse tras `Lagged`).
    pub fn on_server(&mut self, msg: ServerMsg) -> Option<ClientMsg> {
        match msg {
            ServerMsg::Event(f) if f.session == self.session => {
                self.conn = Conn::Connected;
                self.transcript.apply(&f);
            }
            ServerMsg::Delta {
                session,
                thinking,
                text,
                ..
            } if session == self.session => self.transcript.delta(thinking, &text),
            ServerMsg::Lagged { session, last } if session == self.session => {
                // El replay sigue justo después de lo último que se aplicó.
                let from = Offset(last.0.max(self.transcript.last_offset()) + 1);
                self.conn = Conn::Lagged;
                return Some(ClientMsg::Subscribe { session, from });
            }
            ServerMsg::Error { message } => self.notice = Some(message),
            _ => {}
        }
        None
    }

    pub fn on_paste(&mut self, text: &str) {
        // Un pegado con saltos de línea no envía: se aplana en espacios.
        self.input.push_str(&text.replace(['\r', '\n'], " "));
    }

    pub fn on_key(&mut self, k: KeyEvent) -> Option<Action> {
        if k.kind == KeyEventKind::Release {
            return None;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let armed = std::mem::take(&mut self.quit_armed);
        match k.code {
            KeyCode::Char('c') if ctrl => {
                if armed {
                    return Some(Action::Quit);
                }
                self.quit_armed = true;
                self.notice =
                    Some("ctrl-c otra vez para salir (el agente sigue en el daemon)".into());
            }
            KeyCode::Char('d') if ctrl && self.input.is_empty() => return Some(Action::Quit),
            KeyCode::Char('t') if ctrl => self.fold_thinking = !self.fold_thinking,
            KeyCode::Char(c @ ('y' | 'n'))
                if !ctrl
                    && self.input.is_empty()
                    && self.transcript.pending_approval().is_some() =>
            {
                let call = self.transcript.pending_approval().map(|p| p.call)?;
                self.notice = None;
                let session = self.session;
                return Some(Action::Send(if c == 'y' {
                    ClientMsg::Approve { session, call }
                } else {
                    ClientMsg::Deny { session, call }
                }));
            }
            KeyCode::Esc if self.transcript.running && self.transcript.agent_live => {
                return Some(Action::Send(ClientMsg::Cancel {
                    session: self.session,
                }));
            }
            KeyCode::Char(c) if !ctrl => {
                self.notice = None;
                self.input.push(c);
            }
            KeyCode::Backspace => {
                self.input.pop();
            }
            KeyCode::Enter => {
                let text = self.input.trim().to_owned();
                if text.is_empty() {
                    return None;
                }
                self.input.clear();
                self.scroll = 0;
                return Some(Action::Send(ClientMsg::SendMessage {
                    session: self.session,
                    text,
                }));
            }
            KeyCode::PageUp => self.scroll_by(self.page as isize / 2),
            KeyCode::PageDown => self.scroll_by(-(self.page as isize / 2)),
            KeyCode::Up => self.scroll_by(1),
            KeyCode::Down => self.scroll_by(-1),
            KeyCode::End => self.scroll = 0,
            _ => {}
        }
        None
    }

    pub fn notify(&mut self, msg: String) {
        self.notice = Some(msg);
    }

    /// Conectado (o reconectado) a la sesión. `live`: tiene agente vivo
    /// en el daemon; si no, un turno abierto quedó interrumpido.
    pub fn on_attached(&mut self, live: bool) {
        self.conn = Conn::Connected;
        self.notice = None;
        self.transcript.on_attached(live);
    }

    pub fn on_disconnected(&mut self, why: &str) {
        self.conn = Conn::Disconnected;
        self.notice = Some(format!("sin conexión con el daemon: {why}"));
    }

    /// La hora actual, para el tiempo del turno en curso.
    pub fn tick(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
    }

    /// Hay algo en marcha que se dibuja animado (el bucle redibuja seguido).
    pub fn animating(&self) -> bool {
        self.transcript.activity().is_some()
    }

    fn scroll_by(&mut self, n: isize) {
        let s = self.scroll.saturating_add_signed(n);
        self.scroll = self.max_scroll.map_or(s, |m| s.min(m));
    }

    pub fn draw(&mut self, f: &mut Frame<'_>) {
        let [head, body, input] = Split::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(3),
        ])
        .areas(f.area());
        // Con un turno en curso, la última línea dice quién lo tiene.
        let activity = self
            .transcript
            .activity()
            .map(|a| activity_line(&a, self.now_ms));
        let body = match activity {
            Some(line) if body.height > 2 => {
                let [conv, now] =
                    Split::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(body);
                f.render_widget(Paragraph::new(line), now);
                conv
            }
            _ => body,
        };

        self.page = usize::from(body.height);
        let opts = Opts {
            width: body.width,
            fold_thinking: self.fold_thinking,
        };
        let (lines, max) = self.layout.visible(
            &self.transcript,
            opts,
            usize::from(body.height),
            self.scroll,
        );
        self.max_scroll = max;
        if let Some(m) = max {
            self.scroll = self.scroll.min(m);
        }
        f.render_widget(Paragraph::new(lines), body);
        f.render_widget(Paragraph::new(self.status()), head);

        let hint = if self.transcript.pending_approval().is_some() && self.input.is_empty() {
            " y aprueba · n niega · Esc cancela el turno · ctrl-c ctrl-c sale "
        } else if self.transcript.running {
            " Enter encola · Esc cancela el turno · ctrl-t pensamiento · ctrl-c ctrl-c sale "
        } else {
            " Enter envía · ctrl-t pensamiento · PgUp/PgDn · ctrl-d sale "
        };
        let width = usize::from(input.width.saturating_sub(2));
        // Se ve el final de lo que se escribe.
        let mut shown = self.input.as_str();
        while shown.width() >= width && !shown.is_empty() {
            let mut cs = shown.chars();
            cs.next();
            shown = cs.as_str();
        }
        let cursor_x = input.x + 1 + u16::try_from(shown.width()).unwrap_or(0);
        let mut boxed = Block::new().borders(Borders::ALL);
        if let Some(n) = &self.notice {
            boxed = boxed.title(Line::styled(format!(" {n} "), Style::new().fg(Color::Red)));
        }
        f.render_widget(
            Paragraph::new(shown.to_owned()).block(
                boxed.title_bottom(Line::styled(hint, Style::new().add_modifier(Modifier::DIM))),
            ),
            input,
        );
        f.set_cursor_position(Position::new(cursor_x, input.y + 1));
    }

    /// La línea de estado: qué hace el turno, cuánto lleva y gasta, la
    /// conexión y de qué sesión se trata. Todo sale de los eventos.
    fn status(&self) -> Line<'static> {
        let dim = Style::new().add_modifier(Modifier::DIM);
        let sep = || Span::styled(" │ ", dim);
        let t = &self.transcript;
        let st = &t.stats;
        let (label, style) = match t.phase() {
            Phase::Ready => ("○ listo", Style::new().fg(Color::Green)),
            Phase::Thinking => ("● pensando", Style::new().fg(Color::Yellow)),
            Phase::Approval => (
                "◆ esperando aprobación",
                Style::new()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Phase::Tools => ("● corriendo tools", Style::new().fg(Color::Magenta)),
            Phase::Cancelled => ("○ cancelado", Style::new().fg(Color::Yellow)),
            Phase::Failed => ("✗ falló", Style::new().fg(Color::Red)),
            Phase::Interrupted => ("⚠ interrumpido", Style::new().fg(Color::Red)),
        };
        let mut spans = vec![Span::styled(label, style)];
        if let Some(start) = st.turn_started.filter(|_| t.phase() != Phase::Interrupted) {
            let now = self.now_ms.max(st.last_ts);
            spans.push(Span::raw(format!(
                " · paso {} · {}",
                st.steps + 1,
                duration(now.saturating_sub(start))
            )));
        } else if st.steps > 0 {
            spans.push(Span::styled(format!(" · {} pasos", st.steps), dim));
        }
        if let Some(ms) = st.last_step_ms {
            spans.push(Span::styled(format!(" (modelo {})", duration(ms)), dim));
        }
        spans.push(sep());
        spans.push(Span::raw(format!("turno {}", usage(&st.turn))));
        spans.push(Span::styled(
            format!(" · sesión {}", usage(&st.session)),
            dim,
        ));
        spans.push(sep());
        spans.push(match self.conn {
            Conn::Connected => Span::styled("conectado", Style::new().fg(Color::Green)),
            Conn::Lagged => Span::styled(
                "atrasado, poniéndose al día",
                Style::new().fg(Color::Yellow),
            ),
            Conn::Disconnected => {
                Span::styled("desconectado, reconectando…", Style::new().fg(Color::Red))
            }
        });
        spans.push(sep());
        let h = &t.header;
        let id = self.session.to_string();
        let short = id
            .get(id.len().saturating_sub(8)..)
            .unwrap_or(&id)
            .to_owned();
        let mut who = if h.model.is_empty() {
            short
        } else {
            format!("{} · {short}", h.model)
        };
        if let Some(p) = &h.project {
            who.push_str(&format!(" · {p}"));
        }
        if let Some(task) = &h.task {
            who.push_str(&format!(" · {task}"));
        }
        spans.push(Span::styled(who, dim));
        if self.scroll > 0 {
            spans.push(Span::styled(
                format!(" · ↑{} (End vuelve)", self.scroll),
                dim,
            ));
        }
        Line::from(spans)
    }
}

/// Tokens en corto: `12,3k entrada (45 % caché) · 310 salida`.
fn usage(u: &Usage) -> String {
    let entrada = u.input + u.cache_read + u.cache_write;
    let mut s = format!("{} entrada", tokens(entrada));
    if u.cache_read > 0 {
        s.push_str(&format!(" ({:.0} % caché)", u.cache_hit_ratio() * 100.0));
    }
    s.push_str(&format!(" · {} salida", tokens(u.output)));
    s
}

fn tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{},{}k", n / 1000, n % 1000 / 100),
        _ => format!("{},{}M", n / 1_000_000, n % 1_000_000 / 100_000),
    }
}

/// Estado de la conexión con el daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conn {
    Connected,
    /// Llegó `Lagged`: se pidió el replay y aún no llegó nada nuevo.
    Lagged,
    Disconnected,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tui::transcript::tests::{frames, text, turn};
    use merlin_domain::{
        Decision, PermissionClass, ToolCallId, TurnFailure, TurnId, TurnState, Usage,
    };
    use merlin_ports::{Content, StopReason, UnixMillis};
    use merlin_protocol::Event;
    use merlin_protocol::wire::EventFrame;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    pub fn screen(app: &mut App, w: u16, h: u16) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(w, h)).expect("terminal");
        term.draw(|f| app.draw(f)).expect("draw");
        term.backend().buffer().clone()
    }

    pub fn text_of(b: &Buffer) -> String {
        let w = usize::from(b.area.width);
        b.content
            .chunks(w)
            .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn app_with(events: Vec<Event>) -> App {
        let mut app = App::new(SessionId::from_u128(1));
        for f in frames(events) {
            app.on_server(ServerMsg::Event(f));
        }
        app
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    fn el_pensamiento_va_atenuado_y_se_pliega() {
        let mut app = app_with(turn(
            "hola",
            vec![
                Content::Thinking {
                    text: "primero miro el test".into(),
                    signature: None,
                },
                text("listo"),
            ],
        ));
        let s = text_of(&screen(&mut app, 60, 12));
        assert!(s.contains("▸ pensamiento · 1 líneas"), "{s}");
        assert!(!s.contains("primero miro"), "{s}");
        assert!(s.contains("listo"));

        app.on_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
        let buf = screen(&mut app, 60, 12);
        let s = text_of(&buf);
        assert!(s.contains("primero miro el test"), "{s}");
        // Atenuado: la celda del pensamiento lleva DIM y la del texto no.
        let row = s
            .lines()
            .position(|l| l.contains("primero miro"))
            .expect("fila");
        let col = s.lines().nth(row).and_then(|l| l.find('p')).expect("col");
        let cell = |x: usize, y: usize| buf.cell((x as u16, y as u16)).expect("celda").clone();
        let x = s
            .lines()
            .nth(row)
            .map(|l| l[..col].chars().count())
            .expect("x");
        assert!(cell(x, row).modifier.contains(Modifier::DIM));
        let row = s.lines().position(|l| l.trim() == "listo").expect("fila");
        assert!(!cell(0, row).modifier.contains(Modifier::DIM));
    }

    #[test]
    fn la_tool_muestra_nombre_rutas_decision_y_resultado_recortado() {
        let call = ToolCallId::new(1);
        let head: String = (1..=10).map(|i| format!("línea {i}\n")).collect();
        let mut app = app_with(vec![
            Event::TurnStarted {
                turn: TurnId::new(1),
                prompt: "p".into(),
            },
            Event::ToolCallProposed {
                turn: TurnId::new(1),
                call,
                tool_use_id: "u".into(),
                tool: "shell".into(),
                class: PermissionClass::Write,
                args_json: r#"{"command":"cargo test"}"#.into(),
                paths: vec![".".into()],
                decision: Decision::Allow,
            },
            Event::ToolCallFinished {
                call,
                tool_use_id: "u".into(),
                head,
                artifact: None,
                total_bytes: 4096,
                is_error: true,
            },
        ]);
        let buf = screen(&mut app, 80, 16);
        let s = text_of(&buf);
        assert!(
            s.contains("✗ shell $ cargo test · 1 ms  [write · permitido]"),
            "{s}"
        );
        assert!(s.contains("└ línea 1"), "{s}");
        assert!(s.contains("línea 4"), "{s}");
        assert!(!s.contains("línea 5"), "{s}");
        assert!(s.contains("… 6 líneas más (4096 B)"), "{s}");
        let row = s.lines().position(|l| l.contains("✗")).expect("fila");
        let x = s
            .lines()
            .nth(row)
            .and_then(|l| l.find('✗').map(|b| l[..b].chars().count()))
            .expect("x");
        assert_eq!(
            buf.cell((x as u16, row as u16)).map(|c| c.fg),
            Some(Color::Red)
        );
    }

    #[test]
    fn enter_envia_el_mensaje_y_limpia_la_entrada() {
        let mut app = App::new(SessionId::from_u128(1));
        assert_eq!(app.on_key(key(KeyCode::Enter)), None, "vacío no envía");
        for c in "  hola ".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Some(Action::Send(ClientMsg::SendMessage {
                session: SessionId::from_u128(1),
                text: "hola".into()
            }))
        );
        assert!(app.input.is_empty());
        app.on_paste("a\nb");
        assert_eq!(app.input, "a b");
    }

    fn pidiendo_aprobacion() -> App {
        app_with(vec![
            Event::TurnStarted {
                turn: TurnId::new(1),
                prompt: "p".into(),
            },
            Event::ToolCallProposed {
                turn: TurnId::new(1),
                call: ToolCallId::new(3),
                tool_use_id: "u".into(),
                tool: "fs.write".into(),
                class: PermissionClass::Write,
                args_json: "{}".into(),
                paths: vec!["src/a.rs".into()],
                decision: Decision::Ask,
            },
        ])
    }

    #[test]
    fn y_y_n_responden_la_pregunta_solo_con_la_entrada_vacia() {
        let s = SessionId::from_u128(1);
        let call = ToolCallId::new(3);
        let mut app = pidiendo_aprobacion();
        assert_eq!(
            app.on_key(key(KeyCode::Char('y'))),
            Some(Action::Send(ClientMsg::Approve { session: s, call }))
        );
        assert_eq!(
            app.on_key(key(KeyCode::Char('n'))),
            Some(Action::Send(ClientMsg::Deny { session: s, call }))
        );
        // Escribiendo un mensaje, la y es una letra más.
        app.on_key(key(KeyCode::Char('h')));
        assert_eq!(app.on_key(key(KeyCode::Char('y'))), None);
        assert_eq!(app.input, "hy");
        // Sin pregunta pendiente, también.
        let mut app = App::new(s);
        assert_eq!(app.on_key(key(KeyCode::Char('y'))), None);
        assert_eq!(app.input, "y");
    }

    #[test]
    fn esc_cancela_solo_con_turno_en_curso() {
        let s = SessionId::from_u128(1);
        let mut app = pidiendo_aprobacion();
        assert_eq!(
            app.on_key(key(KeyCode::Esc)),
            Some(Action::Send(ClientMsg::Cancel { session: s }))
        );
        let mut app = app_with(turn("hola", vec![text("listo")]));
        assert_eq!(app.on_key(key(KeyCode::Esc)), None);
    }

    #[test]
    fn salir_pide_ctrl_c_dos_veces_y_no_cancela() {
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        let mut app = pidiendo_aprobacion();
        assert_eq!(app.on_key(ctrl('c')), None);
        let s = text_of(&screen(&mut app, 100, 10));
        assert!(s.contains("ctrl-c otra vez para salir"), "{s}");
        assert_eq!(app.on_key(ctrl('c')), Some(Action::Quit));
        // Otra tecla en medio desarma.
        let mut app = pidiendo_aprobacion();
        app.on_key(ctrl('c'));
        app.on_key(key(KeyCode::PageUp));
        assert_eq!(app.on_key(ctrl('c')), None);
        // ctrl-d sale solo con la entrada vacía.
        app.on_key(key(KeyCode::Char('h')));
        assert_eq!(app.on_key(ctrl('d')), None);
        app.on_key(key(KeyCode::Backspace));
        assert_eq!(app.on_key(ctrl('d')), Some(Action::Quit));
    }

    /// Eventos con la hora (ms) en que los guardó el daemon.
    fn timed(app: &mut App, events: Vec<(u64, Event)>) {
        let from = app.transcript.last_offset();
        for (i, (ts, ev)) in events.into_iter().enumerate() {
            app.on_server(ServerMsg::Event(EventFrame {
                session: app.session,
                offset: Offset(from + i as u64 + 1),
                ts: UnixMillis(ts),
                kind: ev.kind().into(),
                payload: ev.encode().expect("encode"),
            }));
        }
    }

    fn status_of(app: &mut App) -> String {
        let s = text_of(&screen(app, 220, 8));
        s.lines().next().unwrap_or_default().trim_end().to_owned()
    }

    fn responded(step: u32, input: u64, cache_read: u64, output: u64) -> Event {
        Event::ModelResponded {
            turn: TurnId::new(1),
            step,
            content: vec![text("…")],
            stop: StopReason::ToolUse,
            usage: Usage {
                input,
                output,
                cache_read,
                cache_write: 0,
            },
        }
    }

    #[test]
    fn la_linea_de_estado_muestra_modelo_sesion_proyecto_y_tarea() {
        let mut app = App::new(SessionId::from_u128(1));
        timed(
            &mut app,
            vec![(
                1,
                Event::SessionStarted {
                    protocol: 1,
                    workspace: "/ws".into(),
                    provider: "gemini".into(),
                    model: "gemini-4-hydrogen".into(),
                    project: Some("pagos".into()),
                    task: Some("HU-12".into()),
                },
            )],
        );
        let id = app.session.to_string();
        let s = status_of(&mut app);
        assert!(s.starts_with("○ listo"), "{s}");
        assert!(
            s.contains(&format!(
                "gemini-4-hydrogen · {} · pagos · HU-12",
                &id[id.len() - 8..]
            )),
            "{s}"
        );
        assert!(s.contains("conectado"), "{s}");
    }

    #[test]
    fn la_fase_sigue_al_turno() {
        let t = TurnId::new(1);
        let call = ToolCallId::new(1);
        let proposed = |decision| Event::ToolCallProposed {
            turn: t,
            call,
            tool_use_id: "u".into(),
            tool: "fs.write".into(),
            class: PermissionClass::Write,
            args_json: "{}".into(),
            paths: vec!["a".into()],
            decision,
        };
        let mut app = App::new(SessionId::from_u128(1));
        timed(
            &mut app,
            vec![(
                1,
                Event::TurnStarted {
                    turn: t,
                    prompt: "p".into(),
                },
            )],
        );
        assert!(status_of(&mut app).starts_with("● pensando"));
        timed(&mut app, vec![(2, proposed(Decision::Ask))]);
        assert!(status_of(&mut app).starts_with("◆ esperando aprobación"));
        timed(
            &mut app,
            vec![(
                3,
                Event::ApprovalResolved {
                    call,
                    approved: true,
                },
            )],
        );
        assert!(status_of(&mut app).starts_with("● corriendo tools"));
        timed(
            &mut app,
            vec![(
                4,
                Event::ToolCallFinished {
                    call,
                    tool_use_id: "u".into(),
                    head: "ok".into(),
                    artifact: None,
                    total_bytes: 2,
                    is_error: false,
                },
            )],
        );
        assert!(status_of(&mut app).starts_with("● pensando"));
        let fin = |state| Event::TurnFinished {
            turn: t,
            state,
            usage: Usage::default(),
        };
        timed(&mut app, vec![(5, fin(TurnState::Cancelled))]);
        assert!(status_of(&mut app).starts_with("○ cancelado"));
        timed(
            &mut app,
            vec![
                (
                    6,
                    Event::TurnStarted {
                        turn: t,
                        prompt: "p".into(),
                    },
                ),
                (7, fin(TurnState::Failed(TurnFailure::StepLimit))),
            ],
        );
        assert!(status_of(&mut app).starts_with("✗ falló"));
        timed(
            &mut app,
            vec![
                (
                    8,
                    Event::TurnStarted {
                        turn: t,
                        prompt: "p".into(),
                    },
                ),
                (9, fin(TurnState::Finished)),
            ],
        );
        assert!(status_of(&mut app).starts_with("○ listo"));
    }

    #[test]
    fn paso_tiempos_y_tokens_del_turno_y_de_la_sesion() {
        let t = TurnId::new(1);
        let mut app = App::new(SessionId::from_u128(1));
        timed(
            &mut app,
            vec![
                (
                    10_000,
                    Event::TurnStarted {
                        turn: t,
                        prompt: "a".into(),
                    },
                ),
                (13_400, responded(1, 1_000, 0, 100)),
                (
                    13_500,
                    Event::TurnFinished {
                        turn: t,
                        state: TurnState::Finished,
                        usage: Usage::default(),
                    },
                ),
                (
                    20_000,
                    Event::TurnStarted {
                        turn: t,
                        prompt: "b".into(),
                    },
                ),
                (21_000, responded(1, 500, 1_500, 50)),
                (22_200, responded(2, 400, 1_600, 40)),
            ],
        );
        app.tick(32_500);
        let s = status_of(&mut app);
        assert!(
            s.contains("● pensando · paso 3 · 12,5 s (modelo 1,2 s)"),
            "{s}"
        );
        assert!(
            s.contains("turno 4,0k entrada (78 % caché) · 90 salida"),
            "{s}"
        );
        assert!(
            s.contains("sesión 5,0k entrada (62 % caché) · 190 salida"),
            "{s}"
        );
        // El primer turno cerró en 3,5 s.
        let all = text_of(&screen(&mut app, 120, 30));
        assert!(all.contains("— terminado en 3,5 s"), "{all}");
    }

    #[test]
    fn la_tool_mide_su_tiempo_sin_la_espera_por_permiso() {
        let t = TurnId::new(1);
        let call = ToolCallId::new(1);
        let mut app = App::new(SessionId::from_u128(1));
        timed(
            &mut app,
            vec![
                (
                    0,
                    Event::TurnStarted {
                        turn: t,
                        prompt: "p".into(),
                    },
                ),
                (
                    100,
                    Event::ToolCallProposed {
                        turn: t,
                        call,
                        tool_use_id: "u".into(),
                        tool: "shell".into(),
                        class: PermissionClass::Write,
                        args_json: r#"{"command":"cargo test"}"#.into(),
                        paths: vec![".".into()],
                        decision: Decision::Ask,
                    },
                ),
                (
                    60_000,
                    Event::ApprovalResolved {
                        call,
                        approved: true,
                    },
                ),
                (
                    62_300,
                    Event::ToolCallFinished {
                        call,
                        tool_use_id: "u".into(),
                        head: "ok".into(),
                        artifact: None,
                        total_bytes: 2,
                        is_error: false,
                    },
                ),
            ],
        );
        let s = text_of(&screen(&mut app, 100, 10));
        // La duración va junto al nombre y no cuenta el minuto de espera.
        assert!(s.contains("✓ shell $ cargo test · 2,3 s"), "{s}");
        assert!(s.contains("└ ok (2 B)"), "{s}");
    }

    /// La línea justo encima de la caja de texto en el instante `now`.
    fn now_line(app: &mut App, now: u64) -> String {
        app.tick(now);
        let s = text_of(&screen(app, 100, 12));
        s.lines().nth(12 - 4).unwrap_or_default().trim().to_owned()
    }

    fn proposed(call: ToolCallId, decision: Decision) -> Event {
        Event::ToolCallProposed {
            turn: TurnId::new(1),
            call,
            tool_use_id: "u".into(),
            tool: "fs.read".into(),
            class: PermissionClass::Read,
            args_json: "{}".into(),
            paths: vec!["src/main.rs".into()],
            decision,
        }
    }

    fn finished(call: ToolCallId) -> Event {
        Event::ToolCallFinished {
            call,
            tool_use_id: "u".into(),
            head: "fn main() {}".into(),
            artifact: None,
            total_bytes: 12,
            is_error: false,
        }
    }

    #[test]
    fn el_indicador_dice_quien_tiene_el_turno_y_desde_cuando() {
        let mut app = App::new(SessionId::from_u128(1));
        let (a, b) = (ToolCallId::new(1), ToolCallId::new(2));
        let t = TurnId::new(1);
        timed(
            &mut app,
            vec![(
                1_000,
                Event::TurnStarted {
                    turn: t,
                    prompt: "p".into(),
                },
            )],
        );
        assert!(app.animating());
        let l = now_line(&mut app, 13_000);
        assert!(l.ends_with("el modelo está pensando · 12,0 s"), "{l}");

        // El modelo pide una lectura: ahora corre la tool, con su reloj.
        timed(
            &mut app,
            vec![
                (21_000, responded(1, 10, 0, 1)),
                (21_000, proposed(a, Decision::Allow)),
            ],
        );
        let l = now_line(&mut app, 21_040);
        assert!(l.ends_with("corriendo fs.read src/main.rs · 40 ms"), "{l}");

        // La tool termina en 3 ms: el modelo vuelve a tener el turno, con
        // su reloj desde el fin de la tool (no desde el inicio del turno).
        timed(&mut app, vec![(21_003, finished(a))]);
        let l = now_line(&mut app, 26_003);
        assert!(l.ends_with("el modelo está pensando · 5,0 s"), "{l}");
        let s = text_of(&screen(&mut app, 100, 12));
        assert!(s.contains("✓ fs.read src/main.rs · 3 ms"), "{s}");

        // Una que pide permiso: espera a la persona.
        timed(
            &mut app,
            vec![
                (30_000, responded(2, 10, 0, 1)),
                (30_000, proposed(b, Decision::Ask)),
            ],
        );
        let l = now_line(&mut app, 35_000);
        assert!(
            l.ends_with("esperando tu aprobación · fs.read (y/n) · 5,0 s"),
            "{l}"
        );

        // Al cerrar, no hay indicador y la última línea reparte el tiempo.
        timed(
            &mut app,
            vec![
                (
                    36_000,
                    Event::ApprovalResolved {
                        call: b,
                        approved: true,
                    },
                ),
                (36_200, finished(b)),
                (45_200, responded(3, 10, 0, 1)),
                (
                    45_200,
                    Event::TurnFinished {
                        turn: t,
                        state: TurnState::Finished,
                        usage: Usage::default(),
                    },
                ),
            ],
        );
        assert!(!app.animating(), "sin turno no se anima ni redibuja");
        let s = text_of(&screen(&mut app, 100, 12));
        assert!(!s.contains("pensando ·"), "{s}");
        // modelo: 20 s + 8,997 s + 9 s; tools: 3 ms + 200 ms.
        assert!(
            s.contains("— terminado en 44,2 s · modelo 37,9 s · tools 203 ms · 3 pasos"),
            "{s}"
        );
    }

    #[test]
    fn sin_agente_vivo_no_hay_indicador() {
        let mut app = App::new(SessionId::from_u128(1));
        timed(
            &mut app,
            vec![(
                1,
                Event::TurnStarted {
                    turn: TurnId::new(1),
                    prompt: "p".into(),
                },
            )],
        );
        app.on_attached(false);
        assert!(!app.animating());
        let s = text_of(&screen(&mut app, 100, 12));
        assert!(!s.contains("pensando"), "{s}");
    }

    #[test]
    fn una_tool_negada_no_muestra_duracion() {
        let mut app = App::new(SessionId::from_u128(1));
        let a = ToolCallId::new(1);
        timed(
            &mut app,
            vec![
                (
                    1,
                    Event::TurnStarted {
                        turn: TurnId::new(1),
                        prompt: "p".into(),
                    },
                ),
                (2, proposed(a, Decision::Ask)),
                (
                    9,
                    Event::ApprovalResolved {
                        call: a,
                        approved: false,
                    },
                ),
                (9, finished(a)),
            ],
        );
        let s = text_of(&screen(&mut app, 100, 12));
        assert!(s.contains("⊘ fs.read src/main.rs  [read · negado]"), "{s}");
    }

    #[test]
    fn la_conexion_se_ve_en_la_linea_de_estado() {
        let mut app = app_with(turn("hola", vec![text("listo")]));
        assert!(status_of(&mut app).contains("conectado"));
        app.on_server(ServerMsg::Lagged {
            session: app.session,
            last: Offset(2),
        });
        assert!(status_of(&mut app).contains("atrasado, poniéndose al día"));
        timed(
            &mut app,
            vec![(
                9,
                Event::TurnStarted {
                    turn: TurnId::new(2),
                    prompt: "x".into(),
                },
            )],
        );
        assert!(status_of(&mut app).contains("conectado"));
        app.conn = Conn::Disconnected;
        assert!(status_of(&mut app).contains("desconectado"));
    }

    #[test]
    fn tras_lagged_se_resuscribe_despues_de_lo_aplicado() {
        let mut app = app_with(turn("hola", vec![text("listo")]));
        let s = SessionId::from_u128(1);
        assert_eq!(
            app.on_server(ServerMsg::Lagged {
                session: s,
                last: Offset(2)
            }),
            Some(ClientMsg::Subscribe {
                session: s,
                from: Offset(4)
            })
        );
    }

    #[test]
    fn dos_aperturas_de_la_misma_sesion_se_ven_igual() {
        let evs = turn("hola", vec![text("una respuesta")]);
        let a = screen(&mut app_with(evs.clone()), 50, 10);
        let b = screen(&mut app_with(evs), 50, 10);
        assert_eq!(a, b);
    }

    fn sesion_larga(n: usize) -> App {
        let mut evs = Vec::with_capacity(n);
        while evs.len() < n {
            evs.extend(turn(
                "arregla el test de pagos",
                vec![text(&"una respuesta mediana del modelo ".repeat(30))],
            ));
        }
        evs.truncate(n);
        app_with(evs)
    }

    #[test]
    fn con_10k_eventos_solo_se_ajusta_lo_visible() {
        let mut app = sesion_larga(10_000);
        assert!(app.transcript.blocks().len() > 9_000);
        screen(&mut app, 120, 40);
        assert!(app.laid_out() < 20, "{}", app.laid_out());
        // El cuadro siguiente reutiliza lo cacheado.
        screen(&mut app, 120, 40);
        assert_eq!(app.laid_out(), 0);
        // Subir una página ajusta solo lo nuevo que entra.
        app.on_key(key(KeyCode::PageUp));
        screen(&mut app, 120, 40);
        assert!(app.laid_out() < 20, "{}", app.laid_out());
    }

    /// `cargo test --release -p merlin bench_ -- --ignored --nocapture`
    #[test]
    #[ignore = "medición, no prueba"]
    #[allow(clippy::print_stderr)]
    fn bench_cuadro_con_10k_eventos() {
        let mut app = sesion_larga(10_000);
        let mut term = Terminal::new(TestBackend::new(200, 60)).expect("terminal");
        let mut worst = 0f64;
        let mut first = 0f64;
        for i in 0..50 {
            // Cada cuadro llega un delta nuevo: el bloque en vivo cambia.
            app.on_server(ServerMsg::Delta {
                session: app.session,
                turn: TurnId::new(1),
                thinking: false,
                text: "más texto ".into(),
            });
            let t = std::time::Instant::now();
            term.draw(|f| app.draw(f)).expect("draw");
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            if i == 0 {
                first = ms;
            } else {
                worst = worst.max(ms);
            }
        }
        eprintln!(
            "10k eventos: primer cuadro {first:.2} ms, peor de los siguientes {worst:.2} ms (presupuesto 16 ms)"
        );
        assert!(first < 16.0 && worst < 16.0);
    }
}
