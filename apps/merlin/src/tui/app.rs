//! Estado de la pantalla: la conversación (que viene toda del daemon), lo
//! que se está escribiendo y el desplazamiento. Las teclas y los mensajes
//! del daemon entran aquí; lo que hay que mandar al daemon sale como
//! [`ClientMsg`]. Nada de esto toca la terminal: se prueba con `TestBackend`.

use super::render::{Layout, Opts};
use super::transcript::Transcript;
use merlin_domain::SessionId;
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
}

impl App {
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            transcript: Transcript::default(),
            layout: Layout::default(),
            input: String::new(),
            scroll: 0,
            max_scroll: None,
            page: 10,
            fold_thinking: true,
            notice: None,
            quit_armed: false,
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
            ServerMsg::Event(f) if f.session == self.session => self.transcript.apply(&f),
            ServerMsg::Delta {
                session,
                thinking,
                text,
                ..
            } if session == self.session => self.transcript.delta(thinking, &text),
            ServerMsg::Lagged { session, last } if session == self.session => {
                // El replay sigue justo después de lo último que se aplicó.
                let from = Offset(last.0.max(self.transcript.last_offset()) + 1);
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
            KeyCode::Esc if self.transcript.running => {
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
        f.render_widget(Paragraph::new(self.header()), head);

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
        f.render_widget(
            Paragraph::new(shown.to_owned()).block(
                Block::new()
                    .borders(Borders::ALL)
                    .title_bottom(Line::styled(hint, Style::new().add_modifier(Modifier::DIM))),
            ),
            input,
        );
        f.set_cursor_position(Position::new(cursor_x, input.y + 1));
    }

    fn header(&self) -> Line<'static> {
        let dim = Style::new().add_modifier(Modifier::DIM);
        let h = &self.transcript.header;
        let mut spans = vec![
            Span::styled("merlin ", Style::new().add_modifier(Modifier::BOLD)),
            Span::styled(format!("· {} · {} ", self.session, h.model), dim),
        ];
        if self.transcript.running {
            spans.push(Span::styled("● en curso", Style::new().fg(Color::Yellow)));
        } else {
            spans.push(Span::styled("○ esperando mensaje", dim));
        }
        if self.scroll > 0 {
            spans.push(Span::styled(
                format!(" · ↑{} (End vuelve)", self.scroll),
                dim,
            ));
        }
        if let Some(n) = &self.notice {
            spans.push(Span::styled(format!(" · {n}"), Style::new().fg(Color::Red)));
        }
        Line::from(spans)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tui::transcript::tests::{frames, text, turn};
    use merlin_domain::{Decision, PermissionClass, ToolCallId, TurnId};
    use merlin_ports::Content;
    use merlin_protocol::Event;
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
            s.contains("▸ shell $ cargo test  [write · permitido]"),
            "{s}"
        );
        assert!(s.contains("✗ línea 1"), "{s}");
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
