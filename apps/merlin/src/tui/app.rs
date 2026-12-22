//! Estado de la pantalla: la conversación (que viene toda del daemon), lo
//! que se está escribiendo y el desplazamiento. Las teclas y los mensajes
//! del daemon entran aquí; lo que hay que mandar al daemon sale como
//! [`ClientMsg`]. Nada de esto toca la terminal: se prueba con `TestBackend`.

use super::detect::{self, Draw};
use super::editor::Editor;
use super::keys;
use super::kitty::Spot;
use super::manolo;
use super::options::{self, Options};
use super::panel;
use super::picker;
use super::render::{Group, Layout, Opts, View, group_at};
use super::render::{activity_line, duration, tokens, usage};
use super::tabs;
use super::theme::{Role, Theme};
use super::transcript::{Block as Item, PauseCard, Phase, ReviewCard, ToolCard, Transcript, Who};
use merlin_domain::settings::{self, Detail, ManoloMode, ThemeChoice};
use merlin_domain::{MicroUsd, Project, format_usd};
use merlin_domain::{SessionId, TaskState};
use merlin_ports::Offset;
use merlin_protocol::wire::{ClientMsg, ConfigEntry, Overview, ServerMsg, SessionInfo, TaskInfo};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout as Split, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use std::collections::HashSet;

/// Desde este ancho el panel va al lado de la conversación; con menos, encima.
const WIDE: u16 = 100;

/// La nota que manda «explícame más» al negar.
pub const EXPLAIN: &str = "Explícame en palabras simples qué quieres hacer y por qué hace falta, antes de pedirlo otra vez.";

/// Desde este ancho la franja del turno dice «¿Quién tiene el turno?».
const STRIP_LABEL: u16 = 140;

/// Filas de texto que la caja muestra como mucho; más, y se desplaza.
const INPUT_ROWS: usize = 6;

/// Qué tiene que hacer el bucle tras una tecla.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Send(ClientMsg),
    /// Pasar a otra sesión: el bucle cambia la suscripción.
    Switch(SessionId),
    Quit,
}

/// La pestaña que se ve (la 4, Sesiones, es el inicio: `picker`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Conversation,
    Activity,
    Files,
}

#[derive(Debug)]
pub struct App {
    pub session: SessionId,
    pub transcript: Transcript,
    layout: Layout,
    input: Editor,
    /// Recorriendo el historial con ↑/↓: cuántos mensajes atrás (0 = el
    /// último). Se suelta al editar.
    history: Option<usize>,
    /// Bloque de tool con el cursor de tarjetas (`Tab` / `shift-Tab`).
    selected: Option<usize>,
    /// Tarjetas desplegadas con `Enter`.
    expanded: HashSet<usize>,
    /// Hay que llevar la vista a este bloque en el próximo cuadro.
    reveal: Option<usize>,
    /// La ayuda (`?`) está abierta.
    help: bool,
    /// El panel de tiempos, tokens y archivos (`ctrl-p`) está abierto.
    panel: bool,
    /// Manolo entero quedó a la vista en el último cuadro (Inicio o panel):
    /// el bucle lo redibuja a su ritmo; si no, no hay temporizador.
    manolo_shown: bool,
    /// Cómo se dibuja Manolo: lo que pidió la persona y lo que vale `auto`
    /// en esta terminal (se pregunta una vez al arrancar).
    pub manolo_mode: ManoloMode,
    pub auto_manolo: Draw,
    /// Con gráficos: dónde colocar a Manolo después del cuadro.
    manolo_spot: Option<Spot>,
    /// Las sesiones y los proyectos, como los manda el daemon.
    sessions: Vec<SessionInfo>,
    tasks: Vec<TaskInfo>,
    /// Agentes y consumo reciente (inicio).
    overview: Option<Overview>,
    /// La pestaña que se ve y la posición de cada una.
    tab: Tab,
    activity_scroll: usize,
    files_cursor: usize,
    files_open: bool,
    /// Se pidió una sesión nueva desde el inicio: al llegar, se abre.
    awaiting_new: bool,
    /// Se pidió una revisión de Melba: al llegar su sesión, se abre.
    awaiting_review: bool,
    /// La sesión recién creada a la que se pasa: tiene agente vivo aunque
    /// la lista de sesiones todavía no la traiga.
    fresh: Option<SessionId>,
    /// Se pulsó `p` sobre una revisión desactualizada: la siguiente `p`
    /// pasa los hallazgos igual.
    pass_armed: bool,
    /// La sesión a la que hay que pasar (la toma el bucle).
    switch: Option<SessionId>,
    projects: Vec<Project>,
    /// El selector de sesiones (`ctrl-s`) está abierto, con su cursor.
    picker: Option<Option<SessionId>>,
    /// Líneas por encima del final; 0 sigue lo que va llegando.
    scroll: usize,
    max_scroll: Option<usize>,
    /// Alto de la conversación en el último cuadro (para PgUp/PgDn).
    page: usize,
    fold_thinking: bool,
    /// Último error del daemon o de la conexión; se borra al escribir.
    notice: Option<String>,
    /// Respondiendo a `criteria.propose` con texto: el próximo Enter lo
    /// manda como corrección o como motivo para saltar (ADR-0023 §0).
    criteria_reply: Option<CriteriaReply>,
    /// Se pulsó ctrl-c una vez: la siguiente sale.
    quit_armed: bool,
    pub conn: Conn,
    /// Reloj de pared para el tiempo del turno en curso; lo pone el bucle.
    now_ms: u64,
    /// Los colores, resueltos al abrir (ADR-0016).
    pub theme: Theme,
    /// Frases simples o detalle técnico (`⌃D`).
    pub detail: Detail,
    /// Un consejo para la primera vez (en macOS, que ⌃ no es ⌘); se va
    /// con la primera tecla.
    pub tip: Option<String>,
    /// El panel de configuración (`⌃O`) abierto.
    options: Option<Options>,
    /// Si el fondo de la terminal es oscuro, para el tema `auto`.
    pub auto_dark: bool,
    /// Lo que el panel de GitHub pide al bucle (corre en otro hilo).
    github_op: Option<super::github::Op>,
    /// Lo que pidió la sección de la convención git, para el bucle.
    profile_op: Option<super::profile::Op>,
}

impl App {
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            transcript: Transcript::new(),
            layout: Layout::default(),
            input: Editor::default(),
            history: None,
            selected: None,
            expanded: HashSet::new(),
            reveal: None,
            help: false,
            panel: false,
            manolo_shown: false,
            manolo_mode: ManoloMode::Auto,
            auto_manolo: Draw::Blocks,
            manolo_spot: None,
            sessions: Vec::new(),
            tasks: Vec::new(),
            overview: None,
            awaiting_new: false,
            awaiting_review: false,
            fresh: None,
            pass_armed: false,
            tab: Tab::Conversation,
            activity_scroll: 0,
            files_cursor: 0,
            files_open: false,
            switch: None,
            projects: Vec::new(),
            picker: None,
            scroll: 0,
            max_scroll: None,
            page: 10,
            fold_thinking: true,
            notice: None,
            criteria_reply: None,
            quit_armed: false,
            conn: Conn::Connected,
            now_ms: 0,
            theme: Theme::default(),
            detail: Detail::Simple,
            tip: None,
            options: None,
            auto_dark: true,
            github_op: None,
            profile_op: None,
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
            ServerMsg::Queued { session, waiting } if session == self.session => {
                self.transcript.set_queued(waiting);
            }
            ServerMsg::Spend {
                session,
                cost_micro_usd,
                unpriced,
                cache_pct,
            } if session == self.session => {
                self.transcript.spend = Some((cost_micro_usd, unpriced, cache_pct));
            }
            ServerMsg::Lagged { session, last } if session == self.session => {
                // El replay sigue justo después de lo último que se aplicó.
                let from = Offset(last.0.max(self.transcript.last_offset()) + 1);
                self.conn = Conn::Lagged;
                return Some(ClientMsg::Subscribe { session, from });
            }
            ServerMsg::Sessions {
                sessions,
                overview,
                tasks,
            } => {
                self.sessions = sessions;
                self.tasks = tasks;
                if overview.is_some() {
                    self.overview = overview;
                }
            }
            ServerMsg::Projects { projects } => self.projects = projects,
            ServerMsg::SessionCreated { session } if self.awaiting_new => {
                self.awaiting_new = false;
                self.fresh = Some(session);
                self.switch = Some(session);
            }
            ServerMsg::ReviewCreated { session, note } if self.awaiting_review => {
                self.awaiting_review = false;
                // La revisión se abre en su propia sesión; la nota (sin
                // base, nada que revisar) se ve en la caja.
                self.notice = note;
                if let Some(s) = session {
                    self.fresh = Some(s);
                    self.switch = Some(s);
                }
            }
            ServerMsg::Models { providers, default } => {
                if let Some(o) = self.options.as_mut() {
                    let current = o.current_model(default);
                    if let Some(m) = o.models.as_mut() {
                        m.update(providers, current);
                    }
                }
            }
            ServerMsg::Config { entries } => {
                self.apply_config(&entries);
                if let Some(o) = &mut self.options {
                    o.update(entries);
                }
            }
            ServerMsg::Error { message } => {
                self.awaiting_new = false;
                self.awaiting_review = false;
                if let Some(o) = &mut self.options {
                    // Lo rechazó el daemon: se vuelve a ver lo guardado.
                    o.error = Some(message);
                    return Some(ClientMsg::GetConfig);
                }
                self.notice = Some(message);
            }
            _ => {}
        }
        None
    }

    /// El tema y el detalle se aplican en vivo.
    fn apply_config(&mut self, entries: &[ConfigEntry]) {
        for e in entries {
            match e.key.as_str() {
                settings::THEME => {
                    let dark = match ThemeChoice::parse(&e.value) {
                        Some(ThemeChoice::Dark) => true,
                        Some(ThemeChoice::Light) => false,
                        _ => self.auto_dark,
                    };
                    if dark != self.theme.dark {
                        self.theme = Theme::new(dark, self.theme.depth);
                    }
                }
                settings::TUI_DETAIL => {
                    if let Some(d) = Detail::parse(&e.value) {
                        self.detail = d;
                    }
                }
                settings::TUI_MANOLO => {
                    if let Some(m) = ManoloMode::parse(&e.value) {
                        self.manolo_mode = m;
                    }
                }
                _ => {}
            }
        }
    }

    /// El `proveedor/modelo` de la sesión abierta, si ya empezó.
    fn session_model(&self) -> Option<String> {
        let h = &self.transcript.header;
        (!h.provider.is_empty() && !h.model.is_empty())
            .then(|| format!("{}/{}", h.provider, h.model))
    }

    /// Abre el panel de configuración y le pide las opciones al daemon.
    fn open_options(&mut self) -> Option<Action> {
        let ws = &self.transcript.header.workspace;
        let repo_window = (!ws.is_empty())
            .then(|| {
                merlin_core::repo_work_window(std::path::Path::new(ws))
                    .ok()
                    .flatten()
            })
            .flatten();
        let workspace = (!ws.is_empty()).then(|| std::path::PathBuf::from(ws));
        self.options = Some(
            Options::new(repo_window)
                .with_workspace(workspace)
                .with_session_model(self.session_model())
                .with_github(),
        );
        self.github_op = Some(super::github::Op::Status);
        Some(Action::Send(ClientMsg::GetConfig))
    }

    fn on_options_key(&mut self, code: KeyCode, ctrl: bool, alt: bool) -> Option<Action> {
        let o = self.options.as_mut()?;
        match o.on_key_full(code, ctrl, alt) {
            options::Out::Nothing => None,
            options::Out::Close => {
                self.options = None;
                None
            }
            options::Out::Github(op) => {
                self.github_op = Some(op);
                None
            }
            options::Out::Profile(op) => {
                self.profile_op = Some(op);
                None
            }
            options::Out::ListModels { refresh } => {
                Some(Action::Send(ClientMsg::ListModels { refresh }))
            }
            options::Out::SessionModel(model) => {
                self.options = None;
                Some(Action::Send(ClientMsg::SetSessionModel {
                    session: self.session,
                    model,
                }))
            }
            options::Out::Set { key, value } => {
                let entries = o.entries.clone();
                self.apply_config(&entries);
                Some(Action::Send(ClientMsg::SetConfig { key, value }))
            }
        }
    }

    pub fn on_paste(&mut self, text: &str) {
        if let Some(g) = self.options.as_mut().and_then(Options::pasting_token) {
            g.on_paste(text);
            return;
        }
        // Un pegado no envía: sus saltos de línea quedan en la caja.
        self.edited();
        self.input
            .insert_str(&text.replace("\r\n", "\n").replace('\r', "\n"));
    }

    pub fn on_key(&mut self, k: KeyEvent) -> Option<Action> {
        if k.kind == KeyEventKind::Release {
            return None;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        let armed = std::mem::take(&mut self.quit_armed);
        let pass_armed = std::mem::take(&mut self.pass_armed);
        self.tip = None;
        // Con la ayuda abierta, cualquier tecla la cierra (y nada más).
        if std::mem::take(&mut self.help) && !(ctrl && k.code == KeyCode::Char('c')) {
            return None;
        }
        if self.options.is_some() && !(ctrl && k.code == KeyCode::Char('c')) {
            if ctrl && k.code == KeyCode::Char('o') {
                self.options = None;
                return None;
            }
            return self.on_options_key(k.code, ctrl, alt);
        }
        let empty = self.input.is_empty();
        if self.picker.is_some()
            && !ctrl
            && let Some(a) = self.on_picker_key(k.code)
        {
            return a;
        }
        match k.code {
            KeyCode::Char('c') if ctrl => {
                if armed {
                    return Some(Action::Quit);
                }
                self.quit_armed = true;
                self.notice = Some(format!(
                    "{} otra vez para salir (el agente sigue en el daemon)",
                    keys::CTRL_C
                ));
            }
            KeyCode::Char('d') if ctrl => {
                // Cambia en vivo y queda guardado para la próxima vez.
                self.detail = match self.detail {
                    Detail::Simple => Detail::Detailed,
                    Detail::Detailed => Detail::Simple,
                };
                return Some(Action::Send(ClientMsg::SetConfig {
                    key: settings::TUI_DETAIL.into(),
                    value: self.detail.as_str().into(),
                }));
            }
            KeyCode::Char('o') if ctrl => return self.open_options(),
            KeyCode::Char('r') if ctrl => return self.review_key(),
            KeyCode::Char('g') if ctrl => return self.pass_ci_failure(),
            KeyCode::Char('t') if ctrl => self.fold_thinking = !self.fold_thinking,
            KeyCode::Char('p') if ctrl => self.panel = !self.panel,
            KeyCode::Char('s') if ctrl => {
                self.picker = match self.picker {
                    Some(_) => None,
                    None => Some(Some(self.session)),
                };
                if self.picker.is_some() {
                    return Some(Action::Send(ClientMsg::ListProjects));
                }
            }
            KeyCode::Char(c @ ('s' | 'c' | 'x'))
                if !ctrl
                    && !alt
                    && empty
                    && self
                        .transcript
                        .pending_approval()
                        .is_some_and(|p| p.tool == merlin_flow::PROPOSE) =>
            {
                let call = self.transcript.pending_approval().map(|p| p.call)?;
                let session = self.session;
                match c {
                    's' => {
                        self.notice = None;
                        self.criteria_reply = None;
                        return Some(Action::Send(ClientMsg::Approve { session, call }));
                    }
                    'c' => {
                        self.criteria_reply = Some(CriteriaReply::Correct);
                        self.notice = Some(
                            "Escribe qué cambiar y Enter: le llega al agente (Esc cancela)".into(),
                        );
                    }
                    _ => {
                        self.criteria_reply = Some(CriteriaReply::Skip);
                        self.notice = Some(
                            "Escribe por qué lo saltas y Enter: valdrán los criterios del issue (Esc cancela)"
                                .into(),
                        );
                    }
                }
                return None;
            }
            KeyCode::Char(c @ ('s' | 'y' | 'n' | 'e'))
                if !ctrl
                    && !alt
                    && empty
                    && self
                        .transcript
                        .pending_approval()
                        .is_some_and(|p| p.tool != merlin_flow::PROPOSE) =>
            {
                let call = self.transcript.pending_approval().map(|p| p.call)?;
                self.notice = None;
                let session = self.session;
                return Some(Action::Send(match c {
                    's' | 'y' => ClientMsg::Approve { session, call },
                    'n' => ClientMsg::Deny {
                        session,
                        call,
                        note: None,
                    },
                    // Explícame más: niega y le pide al modelo que explique.
                    _ => ClientMsg::Deny {
                        session,
                        call,
                        note: Some(EXPLAIN.into()),
                    },
                }));
            }
            KeyCode::Char('l')
                if !ctrl && !alt && empty && self.transcript.pending_pause().is_some() =>
            {
                self.notice = None;
                return Some(Action::Send(ClientMsg::ClearContext {
                    session: self.session,
                    all: false,
                }));
            }
            KeyCode::Char(c @ ('a' | 't'))
                if !ctrl && !alt && empty && self.transcript.pending_pause().is_some() =>
            {
                let can_extend = self
                    .transcript
                    .pending_pause()
                    .is_some_and(|p| p.extend_to.is_some());
                if c == 'a' && !can_extend {
                    self.notice = Some("ya es la ventana del modelo: solo quedan l y t".into());
                    return None;
                }
                self.notice = None;
                return Some(Action::Send(ClientMsg::ResolvePause {
                    session: self.session,
                    extend: c == 'a',
                }));
            }
            KeyCode::Char('p') if !ctrl && !alt && empty && self.selected_review().is_some() => {
                return self.pass_findings(pass_armed);
            }
            KeyCode::Char('?') if !ctrl && !alt && empty => self.help = true,
            KeyCode::Char(c @ '1'..='4') if !ctrl && !alt && empty => {
                return self.go_to_tab(c);
            }
            // En Actividad y Archivos, las flechas y las páginas recorren la
            // pestaña (con la caja vacía).
            KeyCode::Up if empty && self.tab == Tab::Files => {
                self.files_cursor = self.files_cursor.saturating_sub(1);
            }
            KeyCode::Down if empty && self.tab == Tab::Files => {
                let n = self.transcript.files.len();
                self.files_cursor = (self.files_cursor + 1).min(n.saturating_sub(1));
            }
            KeyCode::Enter if empty && self.tab == Tab::Files => {
                self.files_open = !self.files_open;
            }
            KeyCode::Up if empty && self.tab == Tab::Activity => {
                self.activity_scroll = self.activity_scroll.saturating_add(1);
            }
            KeyCode::Down if empty && self.tab == Tab::Activity => {
                self.activity_scroll = self.activity_scroll.saturating_sub(1);
            }
            KeyCode::PageUp if self.tab == Tab::Activity => {
                self.activity_scroll = self.activity_scroll.saturating_add(self.page / 2);
            }
            KeyCode::PageDown if self.tab == Tab::Activity => {
                self.activity_scroll = self.activity_scroll.saturating_sub(self.page / 2);
            }
            // Salto de línea sin enviar: alt-Enter, o ctrl-j (lo que mandan
            // muchas terminales con shift-Enter).
            KeyCode::Enter if alt || shift => self.edit(|e| e.insert('\n')),
            KeyCode::Char('j') if ctrl => self.edit(|e| e.insert('\n')),
            KeyCode::Char('u') if ctrl => self.edit(Editor::kill_line),
            KeyCode::Char('w') if ctrl => self.edit(Editor::kill_word),
            KeyCode::Backspace if alt => self.edit(Editor::kill_word),
            // macOS manda alt-←/→ como alt-b / alt-f.
            KeyCode::Left | KeyCode::Char('b') if alt => self.input.word_left(),
            KeyCode::Right | KeyCode::Char('f') if alt => self.input.word_right(),
            KeyCode::Char('a') if ctrl => self.input.home(),
            KeyCode::Char('e') if ctrl => self.input.end(),
            KeyCode::Char(c) if !ctrl => {
                self.notice = None;
                self.edit(|e| e.insert(c));
            }
            KeyCode::Backspace => self.edit(Editor::backspace),
            KeyCode::Delete => self.edit(Editor::delete),
            KeyCode::Left => self.input.left(),
            KeyCode::Right => self.input.right(),
            KeyCode::Home => self.input.home(),
            KeyCode::End if empty => self.scroll = 0,
            KeyCode::End => self.input.end(),
            KeyCode::Tab => self.select(true),
            KeyCode::BackTab => self.select(false),
            KeyCode::Esc if self.criteria_reply.is_some() => {
                self.criteria_reply = None;
                self.notice = None;
            }
            KeyCode::Esc if self.selected.is_some() => self.selected = None,
            KeyCode::Esc
                if (self.transcript.running || self.transcript.queued.is_some())
                    && self.transcript.agent_live =>
            {
                return Some(Action::Send(ClientMsg::Cancel {
                    session: self.session,
                }));
            }
            KeyCode::Enter if empty && self.selected_review().is_some() => {
                return self.open_review();
            }
            KeyCode::Enter if empty => {
                if let Some(i) = self.selected
                    && !self.expanded.remove(&i)
                {
                    self.expanded.insert(i);
                    self.reveal = Some(i);
                }
            }
            KeyCode::Enter
                if !empty
                    && let Some(reply) = self.criteria_reply
                    && let Some(call) = self
                        .transcript
                        .pending_approval()
                        .filter(|p| p.tool == merlin_flow::PROPOSE)
                        .map(|p| p.call) =>
            {
                let text = self.input.take().trim().to_owned();
                self.criteria_reply = None;
                self.notice = None;
                let session = self.session;
                return Some(Action::Send(match reply {
                    CriteriaReply::Correct => ClientMsg::Deny {
                        session,
                        call,
                        note: Some(text),
                    },
                    CriteriaReply::Skip => ClientMsg::SkipCriteria {
                        session,
                        call,
                        reason: text,
                    },
                }));
            }
            KeyCode::Enter => {
                let text = self.input.text().trim().to_owned();
                if text.is_empty() {
                    return None;
                }
                self.input.take();
                self.history = None;
                self.selected = None;
                self.scroll = 0;
                // Un comando de merlin, no un mensaje para el modelo.
                let mut words = text.split_whitespace();
                if words.next() == Some("/clear") {
                    let rest: Vec<&str> = words.collect();
                    let all = match rest[..] {
                        [] => false,
                        ["todo"] => true,
                        _ => {
                            self.notice = Some(
                                "/clear limpia el contexto; /clear todo olvida también el issue"
                                    .into(),
                            );
                            return None;
                        }
                    };
                    self.notice = None;
                    return Some(Action::Send(ClientMsg::ClearContext {
                        session: self.session,
                        all,
                    }));
                }
                return Some(Action::Send(ClientMsg::SendMessage {
                    session: self.session,
                    text,
                }));
            }
            KeyCode::Up if shift => self.scroll_by(1),
            KeyCode::Down if shift => self.scroll_by(-1),
            KeyCode::Up => {
                if (empty || self.history.is_some()) && self.input.lines() == 1 {
                    self.browse(1);
                } else {
                    self.input.up();
                }
            }
            KeyCode::Down => {
                if self.history.is_some() && self.input.lines() == 1 {
                    self.browse(-1);
                } else {
                    self.input.down();
                }
            }
            KeyCode::PageUp => self.scroll_by(self.page as isize / 2),
            KeyCode::PageDown => self.scroll_by(-(self.page as isize / 2)),
            _ => {}
        }
        None
    }

    /// La tarea sin terminar de la fila con esa sesión.
    fn task_at(&self, session: SessionId) -> Option<&TaskInfo> {
        self.tasks
            .iter()
            .find(|t| t.session == Some(session) && !t.status.is_closed())
    }

    /// Las teclas del selector abierto: `↑`/`↓` mueven el cursor, `Enter`
    /// cambia de sesión y `Esc` lo cierra. `None`: la tecla sigue su
    /// camino (las letras escriben en la caja, como siempre).
    fn on_picker_key(&mut self, code: KeyCode) -> Option<Option<Action>> {
        let rows = picker::rows(&self.sessions, &self.projects, &self.tasks);
        let ids = picker::session_ids(&rows);
        let cursor = self.picker.flatten();
        let at = cursor.and_then(|c| ids.iter().position(|s| *s == c));
        let moved = |d: isize| {
            let i = at.map_or(0, |i| i.saturating_add_signed(d));
            ids.get(i.min(ids.len().saturating_sub(1))).copied()
        };
        // `#7` o `7` en la caja y `n`: sesión desde ese issue (ADR-0021 §7).
        let issue = issue_number(self.input.text());
        // `#243 #244` (o `hijas #242`) y `r`: sesión de refinamiento (#249).
        let refine = refine_request(self.input.text());
        match code {
            KeyCode::Char('r') if refine.is_some() => {
                let workspace = self.transcript.header.workspace.clone();
                if workspace.is_empty() {
                    self.notice = Some("no sé en qué carpeta abrir la sesión".into());
                    return Some(None);
                }
                self.picker = None;
                self.awaiting_new = true;
                self.input.take();
                return Some(Some(Action::Send(ClientMsg::NewSession {
                    workspace,
                    model: None,
                    project: None,
                    task: None,
                    issue: None,
                    refine,
                })));
            }
            KeyCode::Char('n') if self.input.is_empty() || issue.is_some() => {
                // En el proyecto de la sesión elegida; si no, en el de ahora.
                let project = cursor
                    .and_then(|c| self.sessions.iter().find(|s| s.session == c))
                    .and_then(|s| s.project.as_deref());
                let workspace = project
                    .and_then(|p| self.projects.iter().find(|x| x.name == p))
                    .map_or_else(
                        || self.transcript.header.workspace.clone(),
                        |p| p.root.clone(),
                    );
                if workspace.is_empty() {
                    self.notice = Some("no sé en qué carpeta abrir la sesión".into());
                    return Some(None);
                }
                self.picker = None;
                self.awaiting_new = true;
                if issue.is_some() {
                    self.input.take();
                }
                return Some(Some(Action::Send(ClientMsg::NewSession {
                    workspace,
                    model: None,
                    project: None,
                    task: None,
                    issue,
                    refine: None,
                })));
            }
            KeyCode::Char(c @ ('h' | 'd'))
                if self.input.is_empty() && cursor.is_some_and(|c| self.task_at(c).is_some()) =>
            {
                let task = cursor.and_then(|c| self.task_at(c))?.task.id.clone();
                let state = if c == 'h' {
                    TaskState::Done
                } else {
                    TaskState::Dropped
                };
                return Some(Some(Action::Send(ClientMsg::SetTaskState { task, state })));
            }
            KeyCode::Up => self.picker = Some(moved(-1)),
            KeyCode::Down => self.picker = Some(moved(1)),
            KeyCode::Esc => self.picker = None,
            KeyCode::Enter => {
                let target = cursor.filter(|c| ids.contains(c))?;
                self.picker = None;
                // Una tarea sin agente: se retoma en una sesión nueva.
                if let Some(t) = self.task_at(target)
                    && !self.sessions.iter().any(|s| s.session == target && s.live)
                {
                    let task = t.task.id.clone();
                    self.awaiting_new = true;
                    return Some(Some(Action::Send(ClientMsg::OpenTask { task })));
                }
                if target == self.session {
                    return Some(None);
                }
                return Some(Some(Action::Switch(target)));
            }
            _ => return None,
        }
        Some(None)
    }

    /// Pasa a ver otra sesión: conversación nueva desde el daemon; la caja
    /// de texto y los paneles quedan como estaban.
    pub fn switch_to(&mut self, session: SessionId) {
        let live = self.fresh.take() == Some(session)
            || self
                .sessions
                .iter()
                .find(|s| s.session == session)
                .is_some_and(|s| s.live);
        self.session = session;
        self.transcript = Transcript::new();
        self.layout = Layout::default();
        self.selected = None;
        self.expanded.clear();
        self.reveal = None;
        self.history = None;
        self.scroll = 0;
        self.max_scroll = None;
        self.notice = None;
        self.on_attached(live);
    }

    /// Un cambio del texto: deja de recorrer el historial.
    fn edit(&mut self, f: impl FnOnce(&mut Editor)) {
        self.edited();
        f(&mut self.input);
    }

    fn edited(&mut self) {
        self.history = None;
    }

    /// ↑ (`1`) o ↓ (`-1`) por los mensajes que se enviaron en la sesión.
    fn browse(&mut self, dir: isize) {
        let next = match (self.history, dir) {
            (None, d) if d > 0 => 0,
            (None, _) => return,
            (Some(0), d) if d < 0 => {
                self.history = None;
                self.input.take();
                return;
            }
            (Some(n), d) => n.saturating_add_signed(d),
        };
        if let Some(p) = self.transcript.prompt(next) {
            self.input.set(p);
            self.history = Some(next);
        }
    }

    /// Mueve el cursor de tarjetas a la tool siguiente (`Tab`) o anterior
    /// (`shift-Tab`). Sin cursor, cualquiera de las dos va a la última;
    /// pasada la última, vuelve a la caja de texto.
    fn select(&mut self, forward: bool) {
        let t = &self.transcript;
        let n = t.blocks().len();
        let tool = |i: &usize| self.is_card(*i);
        if self.selected.is_none() && !(0..n).any(|i| tool(&i)) {
            self.notice =
                Some("todavía no hay tarjetas de tools: aparecen cuando Merlin usa una".into());
            return;
        }
        let found = match self.selected {
            None => (0..n).rev().find(tool),
            Some(i) if forward => (i + 1..n).find(tool),
            Some(i) => (0..i).rev().find(tool).or(Some(i)),
        };
        self.selected = found;
        self.reveal = found;
        if found.is_none() {
            self.scroll = 0;
        }
    }

    /// Si el bloque `i` es una tarjeta que se puede elegir: una tool (en
    /// el modo simple, un grupo de lecturas es una sola) o una revisión.
    fn is_card(&self, i: usize) -> bool {
        let t = &self.transcript;
        match t.blocks().get(i) {
            Some(Item::Tool(_)) => group_at(t, i, self.detail) != Group::Member,
            Some(Item::Review(_)) => true,
            _ => false,
        }
    }

    /// La tarjeta de revisión con el cursor encima, si es una.
    fn selected_review(&self) -> Option<&ReviewCard> {
        match self.transcript.blocks().get(self.selected?) {
            Some(Item::Review(r)) => Some(r),
            _ => None,
        }
    }

    /// `⌃R`: en una sesión de Melba vuelve a la que hizo el cambio; en las
    /// demás, pide una revisión del cambio de la rama (ADR-0018 §10).
    fn review_key(&mut self) -> Option<Action> {
        let h = &self.transcript.header;
        if h.melba {
            return match h.parent {
                Some(p) => Some(Action::Switch(p)),
                None => {
                    self.notice = Some(
                        "esta revisión se lanzó desde la terminal: no tiene sesión de origen"
                            .into(),
                    );
                    None
                }
            };
        }
        if h.workspace.is_empty() {
            self.notice = Some("no sé qué carpeta revisar todavía".into());
            return None;
        }
        self.awaiting_review = true;
        self.notice = Some("Melba arma el paquete de revisión…".into());
        Some(Action::Send(ClientMsg::StartReview {
            workspace: h.workspace.clone(),
            parent: Some(self.session),
            base: None,
            focus: None,
        }))
    }

    /// `Enter` sobre una revisión: la sugerencia la lanza; el veredicto
    /// abre la sesión de Melba; en la de Melba, vuelve a la del cambio.
    fn open_review(&mut self) -> Option<Action> {
        match self.selected_review()? {
            ReviewCard::Suggested { .. } => self.review_key(),
            ReviewCard::Summary {
                review: Some(r), ..
            } => Some(Action::Switch(*r)),
            ReviewCard::Summary { .. } => {
                self.notice = Some("esta revisión no dice en qué sesión quedó".into());
                None
            }
            ReviewCard::Report(_) => self.review_key(),
        }
    }

    /// `p` sobre una revisión: le pasa los hallazgos al agente de la sesión
    /// que hizo el cambio. Si la revisión es de otra versión del cambio,
    /// avisa y pide otra `p`.
    fn pass_findings(&mut self, armed: bool) -> Option<Action> {
        let card = self.selected_review()?;
        let Some(review) = card.passable(self.session) else {
            self.notice = Some("esta tarjeta no tiene hallazgos para pasar".into());
            return None;
        };
        let stale = matches!(card, ReviewCard::Summary { stale: true, .. });
        if stale && !armed {
            self.pass_armed = true;
            self.notice = Some(
                "la revisión es de una versión anterior del cambio: p otra vez para pasarla igual"
                    .into(),
            );
            return None;
        }
        self.notice = Some("hallazgos enviados al agente".into());
        self.selected = None;
        Some(Action::Send(ClientMsg::PassFindings { review }))
    }

    /// `ctrl-g`: le pasa al agente la cola del log del check que falló en
    /// el último `ChecksUpdated`.
    fn pass_ci_failure(&mut self) -> Option<Action> {
        let Some((check_id, name)) = self.transcript.ci_failure().cloned() else {
            self.notice = Some("no hay un check fallido que pasar".into());
            return None;
        };
        self.notice = Some(format!("log de {name} enviado al agente"));
        Some(Action::Send(ClientMsg::PassCiFailure {
            session: self.session,
            check_id,
        }))
    }

    /// Si hay al menos una tarjeta a la que `Tab` pueda ir.
    fn has_cards(&self) -> bool {
        (0..self.transcript.blocks().len()).any(|i| self.is_card(i))
    }

    /// `1`–`4`: cambia de pestaña. Cada una guarda su posición; la 4 es el
    /// inicio.
    fn go_to_tab(&mut self, c: char) -> Option<Action> {
        if c == '4' {
            if self.picker.is_none() {
                self.picker = Some(Some(self.session));
                return Some(Action::Send(ClientMsg::ListProjects));
            }
            return None;
        }
        self.picker = None;
        self.tab = match c {
            '2' => Tab::Activity,
            '3' => Tab::Files,
            _ => Tab::Conversation,
        };
        None
    }

    /// La sesión a la que hay que pasar, si hay una (una nueva que pediste).
    pub fn take_switch(&mut self) -> Option<SessionId> {
        self.switch.take()
    }

    /// Lo que hay que pedirle a GitHub o al llavero fuera de este hilo.
    pub fn take_github(&mut self) -> Option<super::github::Op> {
        self.github_op.take()
    }

    pub fn take_profile(&mut self) -> Option<super::profile::Op> {
        self.profile_op.take()
    }

    /// Volvió lo que pidió la sección de la convención git.
    pub fn on_profile(&mut self, out: super::profile::Outcome) {
        if let Some(p) = self.options.as_mut().and_then(|o| o.profile.as_mut()) {
            p.on_outcome(out);
        }
    }

    /// Volvió lo que pidió el panel de GitHub (si sigue abierto).
    pub fn on_github(&mut self, out: super::github::Outcome) {
        if let Some(g) = self.options.as_mut().and_then(|o| o.github.as_mut()) {
            g.on_outcome(out);
        }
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
        self.transcript.now_ms = now_ms;
        self.transcript.manolo.tick(now_ms);
    }

    /// Hay algo en marcha que se dibuja animado (el bucle redibuja seguido).
    /// También mientras la piedra de Manolo cambia sola (celebrando).
    pub fn animating(&self) -> bool {
        self.transcript.activity().is_some() || self.transcript.manolo.settling()
    }

    /// Con gráficos Kitty, dónde colocar a Manolo tras el último cuadro.
    pub fn manolo_spot(&self) -> Option<Spot> {
        self.manolo_spot
    }

    /// Manolo entero en `at`: en bloques se pinta en el cuadro; con
    /// gráficos queda anotado para colocarlo después (el área queda vacía).
    fn show_manolo(&mut self, f: &mut Frame<'_>, at: Rect, th: &Theme) {
        match detect::pick(self.manolo_mode, self.auto_manolo) {
            Draw::Blocks => {
                self.transcript.manolo.draw_blocks(at, f.buffer_mut(), th);
                self.manolo_shown = th.colored();
            }
            Draw::Graphics => {
                let w = at.width.min(manolo::COLS);
                let area = Rect::new(
                    at.x + (at.width - w) / 2,
                    at.y,
                    w,
                    at.height.min(manolo::ROWS),
                );
                self.manolo_spot = self.transcript.manolo.cell().map(|c| Spot {
                    area,
                    src: manolo_core::term::sheet_rect(&c),
                });
                self.manolo_shown = self.manolo_spot.is_some();
            }
            Draw::Off => return,
        }
        self.transcript.manolo.draw_overlays(at, f.buffer_mut(), th);
    }

    /// Cuánto esperar como mucho antes del próximo cuadro: `None` = hasta
    /// que pase algo.
    pub fn wait(&self) -> Option<std::time::Duration> {
        if self.animating() {
            Some(std::time::Duration::from_millis(super::render::SPIN_MS))
        } else if self.manolo_shown {
            Some(self.transcript.manolo.frame_every())
        } else {
            None
        }
    }

    fn scroll_by(&mut self, n: isize) {
        let s = self.scroll.saturating_add_signed(n);
        self.scroll = self.max_scroll.map_or(s, |m| s.min(m));
    }

    pub fn draw(&mut self, f: &mut Frame<'_>) {
        let th = self.theme;
        let area = f.area();
        f.render_widget(Block::new().style(th.base()), area);
        let width = usize::from(area.width.saturating_sub(2));
        let (rows, (crow, ccol)) = self.input.rows(width);
        let shown_rows = rows.len().clamp(1, INPUT_ROWS);
        let [head, strip, body, input, foot] = Split::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(u16::try_from(shown_rows + 2).unwrap_or(3)),
            Constraint::Length(1),
        ])
        .areas(area);
        f.render_widget(Paragraph::new(self.header(head.width)), head);
        f.render_widget(Paragraph::new(self.strip(strip.width)), strip);
        f.render_widget(Paragraph::new(self.status()), foot);

        // El inicio ocupa todo el cuerpo, encima de la conversación.
        let home_area = self.picker.map(|_| body);
        // El panel: con ancho, al lado y abierto salvo que lo cierres; sin
        // ancho, encima y solo si lo abres.
        let wide = area.width >= WIDE;
        // Manolo entero, solo con lugar de sobra (ADR-0022 §3).
        let big = area.width >= manolo::MIN_W && area.height >= manolo::MIN_H;
        self.manolo_shown = false;
        self.manolo_spot = None;
        let (body, panel_area) = match (wide, self.panel) {
            (true, false) => {
                let [conv, side] =
                    Split::horizontal([Constraint::Min(1), Constraint::Length(panel::WIDTH)])
                        .areas(body);
                (conv, Some(side))
            }
            (false, true) => {
                let w = panel::WIDTH.min(body.width);
                let over = Rect::new(body.x + body.width - w, body.y, w, body.height);
                (body, Some(over))
            }
            _ => (body, None),
        };

        self.page = usize::from(body.height);
        // Una tarjeta que ya no existe (la conversación se rehízo) suelta
        // el cursor.
        let n = self.transcript.blocks().len();
        if self.selected.is_some_and(|i| i >= n) {
            self.selected = None;
        }
        self.expanded.retain(|&i| i < n);
        let view = View {
            opts: Opts {
                width: body.width,
                fold_thinking: self.fold_thinking,
                theme: th,
                detail: self.detail,
            },
            selected: self.selected,
            expanded: &self.expanded,
        };
        let height = usize::from(body.height);
        if let Some(i) = self.reveal.take() {
            self.scroll = self
                .layout
                .reveal(&self.transcript, &view, height, self.scroll, i);
        }
        let (lines, max) = self
            .layout
            .visible(&self.transcript, &view, height, self.scroll);
        self.max_scroll = max;
        if let Some(m) = max {
            self.scroll = self.scroll.min(m);
        }
        match self.tab {
            Tab::Conversation => f.render_widget(Paragraph::new(lines), body),
            Tab::Activity => {
                let (rows, max) = tabs::activity(
                    &self.transcript,
                    body.width,
                    height,
                    self.activity_scroll,
                    self.detail,
                    &th,
                );
                self.activity_scroll = self.activity_scroll.min(max);
                f.render_widget(Paragraph::new(rows), body);
            }
            Tab::Files => {
                self.files_cursor = self
                    .files_cursor
                    .min(self.transcript.files.len().saturating_sub(1));
                let (rows, at) = tabs::files(
                    &self.transcript,
                    self.files_cursor,
                    self.files_open,
                    body.width,
                    &th,
                );
                // Que el archivo elegido quede a la vista.
                let skip = (at + 1).saturating_sub(height);
                f.render_widget(
                    Paragraph::new(rows).scroll((u16::try_from(skip).unwrap_or(0), 0)),
                    body,
                );
            }
        }

        // Se ven las filas alrededor del cursor.
        let first = (crow + 1).saturating_sub(shown_rows);
        let text: Vec<Line<'static>> = rows
            .into_iter()
            .skip(first)
            .take(shown_rows)
            .map(Line::from)
            .collect();
        let mut boxed = rounded(&th)
            .border_style(th.text(Role::You))
            .title(Span::styled(" Tu mensaje ", th.fill(Role::You)));
        if let Some(n) = &self.notice {
            boxed = boxed.title(Span::styled(format!(" {n} "), th.fill(Role::Danger)));
        } else if let Some(t) = &self.tip {
            boxed = boxed.title(Span::styled(format!(" {t} "), th.text(Role::You)));
        }
        f.render_widget(
            Paragraph::new(text).block(boxed.title_bottom(self.hint_line())),
            input,
        );
        let x = input.x + 1 + u16::try_from(ccol).unwrap_or(0);
        let y = input.y + 1 + u16::try_from(crow - first).unwrap_or(0);
        f.set_cursor_position(Position::new(x, y));

        if let Some(r) = panel_area.filter(|_| home_area.is_none()) {
            clear(f, r, &th);
            let block = Block::new()
                .borders(Borders::LEFT)
                .border_type(BorderType::Rounded)
                .border_style(th.border());
            let mut inner = block.inner(r);
            f.render_widget(block, r);
            // Manolo arriba del panel, con una fila de aire debajo.
            if big && wide && inner.height >= manolo::ROWS + 6 {
                let top = Rect::new(inner.x, inner.y, inner.width, manolo::ROWS);
                self.show_manolo(f, top, &th);
                inner.y += manolo::ROWS + 1;
                inner.height -= manolo::ROWS + 1;
            }
            f.render_widget(
                Paragraph::new(panel::lines(&self.transcript, r.width, &th)),
                inner,
            );
        }
        // El permiso, en una ventana encima de la conversación (no tapa la
        // franja del turno). Con texto en la caja se esconde: las letras
        // siguen escribiendo.
        if !self.help
            && self.picker.is_none()
            && self.input.is_empty()
            && let Some(i) = self.transcript.pending_index()
            && let Some(Item::Tool(card)) = self.transcript.blocks().get(i)
        {
            let why = self.transcript.reason_before(i);
            if card.tool == merlin_flow::PROPOSE {
                criteria_window(f, body, card, why, &th);
            } else {
                permission(f, body, card, why, &th);
            }
        } else if !self.help
            && self.picker.is_none()
            && self.input.is_empty()
            && let Some(p) = self.transcript.pending_pause()
        {
            pause(f, body, p, &th);
        }
        if let Some(r) = home_area {
            clear(f, r, &th);
            let block = rounded(&th)
                .title(Span::styled(" Inicio ", th.fill(Role::Files)))
                .title_bottom(Line::styled(
                    format!(
                        " ↑↓ elige · {} abre o retoma · n nueva · #12 n desde el issue 12 · h hecha · d descarta · {} vuelve ",
                        keys::ENTER,
                        keys::ESC
                    ),
                    th.muted(),
                ));
            let mut list = block.inner(r);
            f.render_widget(block, r);
            // Manolo a la derecha, arriba; la lista ocupa el resto del ancho.
            if big {
                let side = manolo::COLS + 2;
                let at = Rect::new(
                    list.x + list.width - side,
                    list.y,
                    side,
                    manolo::ROWS.min(list.height),
                );
                self.show_manolo(f, at, &th);
                list.width -= side;
            }
            f.render_widget(
                Paragraph::new(picker::home(
                    &self.sessions,
                    &self.projects,
                    &self.tasks,
                    self.overview.as_ref(),
                    self.picker.flatten(),
                    self.session,
                    list.width,
                    usize::from(list.height),
                    &th,
                )),
                list,
            );
        }
        if let Some(o) = &self.options {
            let w = body
                .width
                .saturating_sub(8)
                .clamp(options::WIDTH, options::MAX_WIDTH)
                .min(body.width);
            let lines = o.lines(w, body.height.saturating_sub(2), &th);
            let h = u16::try_from(lines.len() + 2)
                .unwrap_or(u16::MAX)
                .min(body.height);
            let r = Rect::new(
                body.x + body.width.saturating_sub(w) / 2,
                body.y + body.height.saturating_sub(h) / 2,
                w,
                h,
            );
            clear(f, r, &th);
            f.render_widget(
                Paragraph::new(lines).block(
                    rounded(&th)
                        .border_style(th.text(Role::Merlin))
                        .padding(ratatui::widgets::Padding::horizontal(1))
                        .title(Span::styled(" Configuración ", th.fill(Role::Merlin)))
                        .title_bottom(Line::styled(o.hint(), th.muted())),
                ),
                r,
            );
        }
        if self.help {
            help(f, body, &th);
        }
    }

    /// Logo, pestañas y etiquetas de proyecto, rama y modelo.
    fn header(&self, width: u16) -> Line<'static> {
        let th = &self.theme;
        let waiting = self
            .sessions
            .iter()
            .filter(|s| s.session != self.session && s.live && (s.approval || s.paused))
            .count();
        let mut left = vec![
            Span::styled(" ◆ merlin ", th.fill(Role::Merlin)),
            Span::raw(" "),
        ];
        for (i, name) in ["Conversación", "Actividad", "Archivos", "Sesiones"]
            .iter()
            .enumerate()
        {
            let active = match (self.picker.is_some(), self.tab) {
                (true, _) => 3,
                (false, Tab::Conversation) => 0,
                (false, Tab::Activity) => 1,
                (false, Tab::Files) => 2,
            };
            let st = if i == active {
                th.strong().add_modifier(Modifier::UNDERLINED)
            } else {
                th.muted()
            };
            left.push(Span::styled(format!(" {} {name} ", i + 1), st));
            if i == 3 && waiting > 0 {
                left.push(Span::styled(
                    format!(
                        " {waiting} te {} ",
                        if waiting == 1 { "espera" } else { "esperan" }
                    ),
                    th.fill(Role::You),
                ));
            }
        }
        let h = &self.transcript.header;
        let info = self.sessions.iter().find(|s| s.session == self.session);
        // Etiquetas en orden de pantalla, con la prioridad con que se quedan
        // si no caben: el modelo siempre (el respaldo puede cambiarlo a
        // mitad de turno), luego Melba, proyecto, rama y tarea.
        let mut tags: Vec<(String, Role, u8)> = Vec::new();
        if let Some(p) = h
            .project
            .clone()
            .or_else(|| info.and_then(|i| i.project.clone()))
        {
            tags.push((p, Role::Files, 2));
        }
        if let Some(b) = info.and_then(|i| i.branch.clone()) {
            tags.push((format!("⎇ {b}"), Role::Read, 1));
        }
        if let Some(task) = &h.task {
            tags.push((task.clone(), Role::Paused, 0));
        }
        if h.melba {
            tags.push(("Melba · revisión".into(), Role::Danger, 3));
        }
        if !h.model.is_empty() {
            tags.push((h.model.clone(), Role::Merlin, u8::MAX));
        }
        let width = usize::from(width);
        let tag_w = |t: &[(String, Role, u8)]| -> usize {
            t.iter()
                .map(|(s, ..)| unicode_width::UnicodeWidthStr::width(s.as_str()) + 3)
                .sum()
        };
        let mut lw: usize = left.iter().map(Span::width).sum();
        while lw + tag_w(&tags) >= width {
            let Some(i) = tags
                .iter()
                .enumerate()
                .filter(|(_, t)| t.2 != u8::MAX)
                .min_by_key(|(_, t)| t.2)
                .map(|(i, _)| i)
            else {
                break;
            };
            tags.remove(i);
        }
        if lw + tag_w(&tags) >= width && !tags.is_empty() {
            // Ni el modelo solo cabe junto a las pestañas: quedan la marca y
            // el modelo, recortado si hace falta.
            left.truncate(2);
            lw = left.iter().map(Span::width).sum();
            if let Some(m) = tags.last_mut() {
                m.0 = super::picker::clip(&m.0, width.saturating_sub(lw + 4).max(1));
            }
        }
        let mut right: Vec<Span<'static>> = Vec::new();
        for (text, role, _) in tags {
            right.push(Span::raw(" "));
            right.push(Span::styled(
                format!(" {text} "),
                th.tint(role).patch(th.text(role)),
            ));
        }
        spread(left, right, width)
    }

    /// «¿Quién tiene el turno?» Merlin → Herramienta → Tú, con la etapa
    /// activa rellena con su color, y qué pasa ahora con su reloj.
    fn strip(&self, width: u16) -> Line<'static> {
        let th = &self.theme;
        let t = &self.transcript;
        let activity = t.activity();
        let active = match activity.map(|a| a.who) {
            Some(Who::Model) => Some(Role::Merlin),
            Some(Who::Tool { .. }) => Some(Role::Tool),
            Some(Who::Approval(_) | Who::Paused(_)) => Some(Role::You),
            Some(Who::Queued(_)) => None,
            None if t.phase() == Phase::Interrupted => None,
            None => Some(Role::You),
        };
        let mut spans = Vec::new();
        if width >= STRIP_LABEL {
            spans.push(Span::styled(" ¿Quién tiene el turno? ", th.muted()));
        } else {
            spans.push(Span::raw(" "));
        }
        for (i, (name, role)) in [
            ("Merlin", Role::Merlin),
            ("Herramienta", Role::Tool),
            ("Tú", Role::You),
        ]
        .into_iter()
        .enumerate()
        {
            if i > 0 {
                spans.push(Span::styled(" → ", th.muted()));
            }
            let st = if active == Some(role) {
                th.fill(role)
            } else {
                th.muted()
            };
            spans.push(Span::styled(format!(" {name} "), st));
        }
        spans.push(Span::raw("  "));
        match activity {
            Some(a) => spans.extend(activity_line(&a, self.now_ms, th, self.detail).spans),
            None if t.phase() == Phase::Interrupted => spans.push(Span::styled(
                "el turno quedó interrumpido: escribe para seguir",
                th.text(Role::Danger),
            )),
            None => spans.push(Span::styled(
                "te toca: escribe un mensaje",
                th.text(Role::You),
            )),
        }
        Line::from(spans)
    }

    /// Las teclas que sirven ahora, con su color según lo que hacen.
    fn hint_line(&self) -> Line<'static> {
        let th = &self.theme;
        let mut spans = vec![Span::raw(" ")];
        for (i, (k, what, role)) in self.hint().into_iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled(" · ", th.muted()));
            }
            spans.push(Span::styled(k, th.text(role).add_modifier(Modifier::BOLD)));
            spans.push(Span::styled(format!(" {what}"), th.muted()));
        }
        spans.push(Span::raw(" "));
        Line::from(spans)
    }

    /// Las 2–4 teclas que sirven ahora: tecla, qué hace y su color.
    fn hint(&self) -> Vec<(String, &'static str, Role)> {
        use keys::{ALT_ENTER, CTRL_O, CTRL_P, CTRL_S, CTRL_U, ENTER, ESC, SHIFT_TAB, TAB};
        let k = |s: &str| s.to_owned();
        let empty = self.input.is_empty();
        let help = (k("?"), "ayuda", Role::Read);
        if self.transcript.pending_pause().is_some() && empty {
            vec![
                (k("l"), "limpia y sigue", Role::Done),
                (k("a"), "amplía", Role::You),
                (k("t"), "termina", Role::Paused),
                (k(ESC), "cancela el turno", Role::Danger),
                help,
            ]
        } else if self.transcript.pending_approval().is_some() && empty {
            vec![
                (k("s"), "sí, esta vez", Role::Done),
                (k("n"), "no", Role::Danger),
                (k("e"), "explícame más", Role::Read),
                (k(ESC), "cancela el turno", Role::Danger),
            ]
        } else if empty && self.picker.is_none() && self.tab == Tab::Files {
            vec![
                (k("↑↓"), "elige", Role::Read),
                (k(ENTER), "muestra o esconde el diff", Role::You),
                (k("1"), "vuelve a la conversación", Role::Merlin),
            ]
        } else if empty && self.picker.is_none() && self.tab == Tab::Activity {
            vec![
                (k("↑↓ PgUp PgDn"), "recorre", Role::Read),
                (k("1"), "vuelve a la conversación", Role::Merlin),
            ]
        } else if let Some(r) = self.selected_review() {
            let mut v = match r {
                ReviewCard::Suggested { .. } => vec![(k(ENTER), "revisa con Melba", Role::You)],
                ReviewCard::Report(_) => {
                    vec![(k(ENTER), "vuelve a la sesión del cambio", Role::Merlin)]
                }
                ReviewCard::Summary { .. } => vec![(k(ENTER), "abre la revisión", Role::Merlin)],
            };
            if r.passable(self.session).is_some() {
                v.push((k("p"), "pasa los hallazgos al agente", Role::You));
            }
            v.extend([
                (format!("{TAB}/{SHIFT_TAB}"), "otra tarjeta", Role::Tool),
                (k(ESC), "vuelve", Role::Read),
            ]);
            v
        } else if self.selected.is_some() {
            vec![
                (k(ENTER), "despliega o pliega", Role::You),
                (format!("{TAB}/{SHIFT_TAB}"), "otra tool", Role::Tool),
                (k(ESC), "vuelve", Role::Read),
            ]
        } else if !empty {
            vec![
                (k(ENTER), "envía", Role::You),
                (k(ALT_ENTER), "nueva línea", Role::Read),
                (k(CTRL_U), "borra la línea", Role::Danger),
            ]
        } else if self.transcript.queued.is_some() {
            vec![(k(ESC), "lo saca de la cola", Role::Danger), help]
        } else if self.transcript.running {
            vec![
                (k(ENTER), "encola", Role::You),
                (k(ESC), "cancela el turno", Role::Danger),
                help,
            ]
        } else {
            let mut v = vec![(k(ENTER), "envía", Role::You)];
            if self.has_cards() {
                let reviews = self
                    .transcript
                    .blocks()
                    .iter()
                    .any(|b| matches!(b, Item::Review(_)));
                v.push((
                    k(TAB),
                    if reviews { "tarjetas" } else { "tools" },
                    Role::Tool,
                ));
            }
            let h = &self.transcript.header;
            if h.melba && h.parent.is_some() {
                v.push((
                    k(keys::CTRL_R),
                    "vuelve a la sesión del cambio",
                    Role::Merlin,
                ));
            } else if !h.melba && !self.transcript.totals.written.is_empty() {
                v.push((k(keys::CTRL_R), "revisa con Melba", Role::Danger));
            }
            if self.transcript.ci_failure().is_some() {
                v.push((k(keys::CTRL_G), "pasa el fallo del CI", Role::Danger));
            }
            v.extend([
                (k(CTRL_S), "sesiones", Role::Files),
                (k(CTRL_P), "panel", Role::Merlin),
                (k(CTRL_O), "configuración", Role::Merlin),
                help,
            ]);
            v
        }
    }

    /// La línea de estado: qué hace el turno, cuánto lleva y gasta, la
    /// conexión y de qué sesión se trata. Todo sale de los eventos.
    fn status(&self) -> Line<'static> {
        let th = &self.theme;
        let dim = th.muted();
        let sep = || Span::styled(" │ ", dim);
        let t = &self.transcript;
        let st = &t.stats;
        let (label, style) = match t.phase() {
            Phase::Ready => ("○ listo", th.text(Role::Done)),
            Phase::Thinking => ("● pensando", th.text(Role::Merlin)),
            Phase::Approval => ("◆ esperando aprobación", th.fill(Role::You)),
            Phase::Tools => ("● corriendo tools", th.text(Role::Tool)),
            Phase::Cancelled => ("○ cancelado", th.text(Role::Paused)),
            Phase::Failed => ("✗ falló", th.text(Role::Danger)),
            Phase::Interrupted => ("⚠ interrumpido", th.text(Role::Danger)),
            Phase::Queued => ("⏸ en espera", th.text(Role::Paused)),
            Phase::Paused => ("◇ pausado: decide", th.fill(Role::You)),
        };
        // La piedra de Manolo (ADR-0022 §3): color del estado y llenado
        // según la ventana de trabajo usada.
        let used = t
            .header
            .work_window
            .filter(|w| *w > 0)
            .map_or(0.0, |w| st.context as f32 / w as f32);
        let gem = t.manolo.gem(used);
        let gem_style = th.rgb(gem.state.rgb()).add_modifier(Modifier::BOLD);
        let mut spans = vec![Span::styled(manolo::gem_glyph(gem.fill), gem_style)];
        if !th.colored() {
            // Sin color, el estado va en palabras.
            spans.push(Span::raw(format!(" {}", manolo::gem_word(gem.state))));
        }
        spans.push(Span::raw(" "));
        spans.push(Span::styled(label, style));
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
        // Lo gastado, siempre (ADR-0019 §6): sin precio no es 0.
        spans.push(sep());
        spans.push(match t.spend {
            // El % de caché ya va con los tokens del turno y de la sesión.
            Some((cost, unpriced, _)) => {
                let money = match (cost, unpriced) {
                    (_, 0) => format_usd(MicroUsd(cost)),
                    (0, n) => format!("US$ ? ({n} sin precio)"),
                    (_, n) => format!("{} + {n} sin precio", format_usd(MicroUsd(cost))),
                };
                Span::styled(money, th.text(Role::Files))
            }
            None => Span::styled("US$ —", dim),
        });
        spans.push(sep());
        spans.push(Span::raw(format!("turno {}", usage(&st.turn))));
        spans.push(Span::styled(
            format!(" · sesión {}", usage(&st.session)),
            dim,
        ));
        // Cuánto de la ventana de trabajo ocupa el contexto: al 85 % el
        // turno se detiene (ADR-0008).
        if let Some(w) = t.header.work_window.filter(|w| *w > 0) {
            let pct = st.context.saturating_mul(100) / u64::from(w);
            let style = match pct {
                0..70 => th.text(Role::Done),
                70..85 => th.text(Role::Paused),
                _ => th.text(Role::Danger),
            };
            spans.push(sep());
            spans.push(Span::styled(
                format!("ventana {pct} % de {}", tokens(u64::from(w))),
                style,
            ));
        }
        spans.push(sep());
        spans.push(match self.conn {
            Conn::Connected => Span::styled("conectado", th.text(Role::Done)),
            Conn::Lagged => Span::styled("atrasado, poniéndose al día", th.text(Role::Paused)),
            Conn::Disconnected => {
                Span::styled("desconectado, reconectando…", th.text(Role::Danger))
            }
        });
        let id = self.session.to_string();
        let short = id
            .get(id.len().saturating_sub(8)..)
            .unwrap_or(&id)
            .to_owned();
        spans.push(Span::styled(format!(" · sesión {short}"), dim));
        if self.scroll > 0 {
            spans.push(Span::styled(
                format!(" · ↑{} (End vuelve)", self.scroll),
                dim,
            ));
        }
        Line::from(spans)
    }
}

/// Todas las teclas, en una caja sobre la conversación.
fn help_rows() -> Vec<(String, String)> {
    use keys::*;
    vec![
        (
            ENTER.into(),
            "envía (con el agente trabajando, queda en cola)".into(),
        ),
        (
            "1 2 3 4".into(),
            "pestañas: conversación, actividad, archivos, sesiones (caja vacía)".into(),
        ),
        (
            format!("{ALT_ENTER} · {CTRL_J}"),
            "nueva línea sin enviar".into(),
        ),
        ("← → · Home End".into(), "mueve el cursor".into()),
        (
            format!("{CTRL_A} · {CTRL_E}"),
            "al principio · al final de la línea".into(),
        ),
        (
            format!("{CTRL_U} · {CTRL_W} · {ALT_BACKSPACE}"),
            "borra hasta el principio de la línea · la palabra".into(),
        ),
        (
            "↑ ↓".into(),
            "historial de mensajes (con la caja vacía)".into(),
        ),
        (
            format!("{TAB} · {SHIFT_TAB}"),
            "recorre las tarjetas de tools".into(),
        ),
        (
            format!("{ENTER} (en una tarjeta)"),
            "la despliega o la pliega".into(),
        ),
        (
            "s · n · e".into(),
            "permiso: sí, no o explícame más (caja vacía)".into(),
        ),
        (ESC.into(), "suelta la tarjeta · cancela el turno".into()),
        (
            format!("PgUp PgDn · {SHIFT_UP_DOWN}"),
            "sube o baja por la conversación".into(),
        ),
        ("End".into(), "vuelve al final (con la caja vacía)".into()),
        (CTRL_T.into(), "despliega o pliega el pensamiento".into()),
        (
            CTRL_P.into(),
            "abre o cierra el panel de tiempos, tokens y archivos".into(),
        ),
        (
            CTRL_O.into(),
            "configuración: agentes, contexto, tema y detalle".into(),
        ),
        (
            CTRL_R.into(),
            "revisa el cambio con Melba · en su revisión, vuelve a la sesión".into(),
        ),
        (
            keys::CTRL_G.into(),
            "le pasa al agente el log del check que falló en el CI".into(),
        ),
        (
            "p (en una revisión)".into(),
            "le pasa los hallazgos al agente".into(),
        ),
        (
            "l · a · t".into(),
            "en pausa por la ventana: limpia y sigue, amplía o termina (caja vacía)".into(),
        ),
        (
            "/clear · /clear todo".into(),
            "limpia el contexto y sigue con la tarea · olvida también el issue".into(),
        ),
        (
            CTRL_S.into(),
            format!("proyectos y sesiones: ↑↓ elige, {ENTER} abre, {ESC} cierra"),
        ),
        (
            CTRL_D.into(),
            "frases simples o detalle técnico (queda guardado)".into(),
        ),
        (
            format!("{CTRL_C} {CTRL_C}"),
            "sale (el agente sigue en el daemon)".into(),
        ),
    ]
}

/// Cómo se responde con texto a `criteria.propose`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CriteriaReply {
    Correct,
    Skip,
}

/// La propuesta de criterios (ADR-0023 §0): qué entra, qué se decidió y
/// qué pregunta el agente, con aprobar, corregir o saltar.
fn criteria_window(f: &mut Frame<'_>, area: Rect, c: &ToolCard, why: Option<&str>, th: &Theme) {
    use super::render::wrap;
    let w = area.width.saturating_sub(4).clamp(20, 90);
    let inner = usize::from(w.saturating_sub(4));
    let v: serde_json::Value = serde_json::from_str(&c.args_json).unwrap_or_default();
    let list = |k: &str| -> Vec<String> {
        v[k].as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(why) = why.map(str::trim).filter(|w| !w.is_empty()) {
        let mut said = wrap(why, inner, th.muted());
        said.truncate(3);
        lines.extend(said);
        lines.push(Line::default());
    }
    lines.push(Line::styled("Criterios de aceptación", th.strong()));
    for (i, crit) in list("criteria").iter().enumerate() {
        lines.extend(wrap(
            &format!("C{}. {crit}", i + 1),
            inner,
            Style::default(),
        ));
    }
    let mut section = |title: &str, items: Vec<String>| {
        if items.is_empty() {
            return;
        }
        lines.push(Line::default());
        lines.push(Line::styled(
            title.to_owned(),
            th.muted().add_modifier(Modifier::BOLD),
        ));
        for it in items {
            lines.extend(wrap(&format!("• {it}"), inner, Style::default()));
        }
    };
    section(
        "Alcance",
        v["scope"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .into_iter()
            .collect(),
    );
    section("Decisiones", list("decisions"));
    section("Te pregunta", list("questions"));
    lines.push(Line::default());
    lines.push(Line::from(vec![
        Span::styled(" s  Aprobar ", th.fill(Role::Done)),
        Span::raw("  "),
        Span::styled(" c  Corregir ", th.fill(Role::Read)),
        Span::raw("  "),
        Span::styled(" x  Saltar ", th.fill(Role::Paused)),
    ]));
    let h = u16::try_from(lines.len() + 2)
        .unwrap_or(u16::MAX)
        .min(area.height);
    let r = Rect::new(
        area.x + (area.width.saturating_sub(w)) / 2,
        area.y + area.height.saturating_sub(h),
        w.min(area.width),
        h,
    );
    clear(f, r, th);
    f.render_widget(
        Paragraph::new(lines).block(
            rounded(th)
                .border_style(th.text(Role::You))
                .padding(ratatui::widgets::Padding::horizontal(1))
                .title(Span::styled(
                    " Acordemos los criterios ",
                    th.fill(Role::You),
                )),
        ),
        r,
    );
}

/// La ventana de permiso: qué quiere hacer, el riesgo, por qué y lo
/// técnico aparte, con tres respuestas grandes.
fn permission(f: &mut Frame<'_>, area: Rect, c: &ToolCard, why: Option<&str>, th: &Theme) {
    use super::phrases::{Form, phrase};
    use super::render::wrap;
    use merlin_domain::PermissionClass;
    let w = area.width.saturating_sub(4).clamp(20, 76);
    let inner = usize::from(w.saturating_sub(4));
    let mut lines: Vec<Line<'static>> = Vec::new();
    let what = phrase(c, Form::Want).map_or_else(
        || format!("Quiere usar {}", c.tool),
        |p| format!("Quiere {p}"),
    );
    lines.extend(wrap(&what, inner, th.strong()));
    // Etiquetas de riesgo: la clase y hasta dónde llega.
    let mut tags = Vec::new();
    let mut tag = |text: &str, st: ratatui::style::Style| {
        tags.push(Span::styled(format!(" {text} "), st));
        tags.push(Span::raw(" "));
    };
    match c.class {
        PermissionClass::Read => tag("◦ solo lee", th.tint(Role::Read).patch(th.text(Role::Read))),
        PermissionClass::Write => {
            tag(
                "✎ cambia archivos",
                th.tint(Role::Files).patch(th.text(Role::Files)),
            );
        }
        PermissionClass::Destructive => tag("⚠ Peligroso", th.fill(Role::Danger)),
    }
    if c.tool == "shell.net" {
        tag(
            "con internet",
            th.tint(Role::Danger).patch(th.text(Role::Danger)),
        );
    } else {
        tag(
            "solo dentro del proyecto",
            th.tint(Role::Done).patch(th.text(Role::Done)),
        );
    }
    lines.push(Line::default());
    lines.push(Line::from(tags));
    if let Some(why) = why.map(str::trim).filter(|w| !w.is_empty()) {
        lines.push(Line::default());
        lines.push(Line::styled(
            "Por qué",
            th.muted().add_modifier(Modifier::BOLD),
        ));
        let mut said = wrap(why, inner, Style::default());
        if said.len() > 4 {
            said.truncate(4);
            said.push(Line::styled("…", th.muted()));
        }
        lines.extend(said);
    }
    lines.push(Line::default());
    lines.push(Line::styled(
        "Lo técnico",
        th.muted().add_modifier(Modifier::BOLD),
    ));
    lines.extend(wrap(&format!("{} {}", c.tool, c.target), inner, th.muted()));
    lines.push(Line::default());
    lines.push(Line::from(vec![
        Span::styled(" s  Sí, esta vez ", th.fill(Role::Done)),
        Span::raw("  "),
        Span::styled(" n  No ", th.fill(Role::Danger)),
        Span::raw("  "),
        Span::styled(" e  Explícame más ", th.fill(Role::Read)),
    ]));
    let h = u16::try_from(lines.len() + 2)
        .unwrap_or(u16::MAX)
        .min(area.height);
    let r = Rect::new(
        area.x + (area.width.saturating_sub(w)) / 2,
        area.y + area.height.saturating_sub(h),
        w.min(area.width),
        h,
    );
    clear(f, r, th);
    f.render_widget(
        Paragraph::new(lines).block(
            rounded(th)
                .border_style(th.text(Role::You))
                .padding(ratatui::widgets::Padding::horizontal(1))
                .title(Span::styled(" Merlin te pide permiso ", th.fill(Role::You))),
        ),
        r,
    );
}

/// La pausa al 85 %: en qué se fue la memoria y qué cuesta cada opción.
fn pause(f: &mut Frame<'_>, area: Rect, p: &PauseCard, th: &Theme) {
    use super::render::wrap;
    let w = area.width.saturating_sub(4).clamp(20, 76);
    let inner = usize::from(w.saturating_sub(4));
    let pct = p.used.saturating_mul(100) / u64::from(p.window.max(1));
    let mut lines: Vec<Line<'static>> = wrap(
        &format!("La memoria de trabajo llegó al {pct} %: Merlin se detuvo para preguntarte."),
        inner,
        th.strong(),
    );
    lines.push(Line::default());
    lines.push(panel::memory_bar(p.parts, p.used, p.window, inner, th));
    lines.push(Line::styled(
        format!(
            "{} de {} tokens",
            tokens(p.used),
            tokens(u64::from(p.window))
        ),
        th.muted(),
    ));
    if let Some(parts) = &p.parts {
        lines.extend(panel::legend(parts, th));
    }
    lines.push(Line::default());
    let option = |key: &'static str, role: Role, what: String| {
        let mut out = vec![Line::from(Span::styled(key, th.fill(role)))];
        out.extend(wrap(&what, inner, th.muted()));
        out
    };
    lines.extend(option(
        " l  Limpiar y seguir ",
        Role::Done,
        "Olvida lo hablado y las salidas viejas; sigue con la tarea, la rama y los cambios.".into(),
    ));
    lines.push(Line::default());
    match p.extend_to {
        Some(n) => lines.extend(option(
            " a  Ampliar ",
            Role::You,
            format!(
                "Sigue con una ventana de {}. Cada paso más reenvía {} tokens o más: cuesta más.",
                tokens(u64::from(n)),
                tokens(p.used)
            ),
        )),
        None => lines.extend(wrap(
            "Ampliar no se puede: ya es la ventana del modelo.",
            inner,
            th.muted(),
        )),
    }
    lines.push(Line::default());
    lines.extend(option(
        " t  Terminar ",
        Role::Paused,
        "Los cambios quedan. Para seguir, abre una sesión nueva.".into(),
    ));
    // En una terminal baja, primero que se vean todas las opciones.
    if lines.len() + 2 > usize::from(area.height) {
        lines.retain(|l| l.width() > 0);
    }
    let h = u16::try_from(lines.len() + 2)
        .unwrap_or(u16::MAX)
        .min(area.height);
    let r = Rect::new(
        area.x + (area.width.saturating_sub(w)) / 2,
        area.y + area.height.saturating_sub(h),
        w.min(area.width),
        h,
    );
    clear(f, r, th);
    f.render_widget(
        Paragraph::new(lines).block(
            rounded(th)
                .border_style(th.text(Role::Paused))
                .padding(ratatui::widgets::Padding::horizontal(1))
                .title(Span::styled(
                    " ⏸ Pausa: decide cómo seguir ",
                    th.fill(Role::Paused),
                )),
        ),
        r,
    );
}

/// Un bloque con borde redondeado.
fn rounded(th: &Theme) -> Block<'static> {
    Block::new()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(th.border())
}

/// `left` y, si cabe, `right` pegado al borde derecho.
fn spread(mut left: Vec<Span<'static>>, right: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let lw: usize = left.iter().map(Span::width).sum();
    let rw: usize = right.iter().map(Span::width).sum();
    if lw + rw < width {
        left.push(Span::raw(" ".repeat(width - lw - rw)));
        left.extend(right);
    }
    Line::from(left)
}

/// Borra un área para dibujar encima, con el fondo del tema.
fn clear(f: &mut Frame<'_>, r: Rect, th: &Theme) {
    f.render_widget(Clear, r);
    f.render_widget(Block::new().style(th.base()), r);
}

fn help(f: &mut Frame<'_>, area: Rect, th: &Theme) {
    let rows = help_rows();
    let key_w = rows
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0);
    let mut lines: Vec<Line<'static>> = rows
        .iter()
        .map(|(k, what)| {
            Line::from(vec![
                Span::styled(
                    format!(" {k:<key_w$}  "),
                    th.text(Role::You).add_modifier(Modifier::BOLD),
                ),
                Span::raw(what.clone()),
            ])
        })
        .collect();
    if keys::MAC {
        lines.push(Line::default());
        lines.push(Line::styled(format!(" {}", keys::CTRL_NOTE), th.muted()));
    }
    let what_w = rows
        .iter()
        .map(|(_, w)| w.chars().count())
        .max()
        .unwrap_or(0);
    let w = u16::try_from(key_w + what_w + 5)
        .unwrap_or(u16::MAX)
        .min(area.width);
    let h = u16::try_from(lines.len() + 2)
        .unwrap_or(u16::MAX)
        .min(area.height);
    let r = Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    );
    clear(f, r, th);
    f.render_widget(
        Paragraph::new(lines).block(
            rounded(th)
                .title(Span::styled(" Teclas ", th.fill(Role::Read)))
                .title_bottom(Line::styled(" cualquier tecla cierra ", th.muted())),
        ),
        r,
    );
}

/// Estado de la conexión con el daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conn {
    Connected,
    /// Llegó `Lagged`: se pidió el replay y aún no llegó nada nuevo.
    Lagged,
    Disconnected,
}

/// `#243 #244` → refinar esas HU; `hijas #242` → las hijas sin refinar de
/// #242. `None` si no es eso.
fn refine_request(text: &str) -> Option<merlin_protocol::wire::Refine> {
    let mut r = merlin_protocol::wire::Refine::default();
    let mut words = text.split_whitespace();
    while let Some(w) = words.next() {
        if w == "hijas" {
            r.parent = Some(issue_number(words.next()?)?);
        } else {
            r.issues.push(issue_number(w)?);
        }
    }
    (!r.issues.is_empty() || r.parent.is_some()).then_some(r)
}

/// `#7` o `7` (con espacios alrededor) → 7.
fn issue_number(text: &str) -> Option<u64> {
    text.trim()
        .trim_start_matches('#')
        .parse()
        .ok()
        .filter(|n| *n > 0)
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
    use ratatui::style::Color;

    /// El color de un rol en el tema por defecto (el de los tests).
    fn role(r: Role) -> Color {
        Theme::default().color(r)
    }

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

    fn detailed() -> App {
        let mut app = App::new(SessionId::from_u128(1));
        app.detail = Detail::Detailed;
        app
    }

    /// Con el detalle técnico: la mayoría de las pruebas miran nombres de
    /// tools y argumentos. El modo simple tiene las suyas.
    fn app_with(events: Vec<Event>) -> App {
        let mut app = detailed();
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
        let s = text_of(&screen(&mut app, 60, 16));
        assert!(s.contains("▸ pensamiento · 1 líneas"), "{s}");
        assert!(!s.contains("primero miro"), "{s}");
        assert!(s.contains("listo"));

        app.on_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
        let buf = screen(&mut app, 60, 16);
        let s = text_of(&buf);
        assert!(s.contains("primero miro el test"), "{s}");
        // Atenuado: la celda del pensamiento lleva el color apagado y la
        // del texto no.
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
        let muted = Theme::default().muted().fg;
        assert_eq!(Some(cell(x, row).fg), muted);
        let row = s.lines().position(|l| l.trim() == "listo").expect("fila");
        assert_ne!(Some(cell(0, row).fg), muted);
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
            s.contains("✗ shell $ cargo test · 1 ms  [✎ write · permitido]"),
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
            Some(role(Role::Danger))
        );
    }

    #[test]
    fn enter_envia_el_mensaje_y_limpia_la_entrada() {
        let mut app = detailed();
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
        // Un pegado con saltos de línea no envía: quedan en la caja.
        app.on_paste("a\r\nb");
        assert_eq!(app.input.text(), "a\nb");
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
            Some(Action::Send(ClientMsg::Deny {
                session: s,
                call,
                note: None
            }))
        );
        // Escribiendo un mensaje, la y es una letra más.
        app.on_key(key(KeyCode::Char('h')));
        assert_eq!(app.on_key(key(KeyCode::Char('y'))), None);
        assert_eq!(app.input.text(), "hy");
        // Sin pregunta pendiente, también.
        let mut app = App::new(s);
        assert_eq!(app.on_key(key(KeyCode::Char('y'))), None);
        assert_eq!(app.input.text(), "y");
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
        assert!(
            s.contains(&format!("{} otra vez para salir", keys::CTRL_C)),
            "{s}"
        );
        assert_eq!(app.on_key(ctrl('c')), Some(Action::Quit));
        // Otra tecla en medio desarma.
        let mut app = pidiendo_aprobacion();
        app.on_key(ctrl('c'));
        app.on_key(key(KeyCode::PageUp));
        assert_eq!(app.on_key(ctrl('c')), None);
        // ctrl-d ya no sale: cambia el modo simple o detallado.
        assert_ne!(app.on_key(ctrl('d')), Some(Action::Quit));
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

    /// La línea de estado sin la piedra de Manolo (sus pruebas van aparte).
    fn status_of(app: &mut App) -> String {
        let s = text_of(&screen(app, 220, 8));
        let line = s.lines().last().unwrap_or_default().trim_end();
        line.strip_prefix(['◇', '◈', '◆'])
            .map_or(line, str::trim_start)
            .to_owned()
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
            parts: None,
            latency_ms: None,
            ttft_ms: None,
            provider: None,
            model: None,
        }
    }

    #[test]
    fn la_linea_de_estado_muestra_modelo_sesion_proyecto_y_tarea() {
        let mut app = detailed();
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
                    work_window: None,
                    window_clamped_from: None,
                    role: None,
                    parent: None,
                },
            )],
        );
        let id = app.session.to_string();
        let s = status_of(&mut app);
        assert!(s.starts_with("○ listo"), "{s}");
        assert!(
            s.contains(&format!("sesión {}", &id[id.len() - 8..])),
            "{s}"
        );
        assert!(s.contains("conectado"), "{s}");
        // Proyecto, tarea y modelo, como etiquetas en la cabecera.
        let screen_text = text_of(&screen(&mut app, 120, 10));
        let head = screen_text.lines().next().unwrap_or_default();
        assert!(head.contains("1 Conversación"), "{head}");
        assert!(
            head.contains(" pagos   HU-12   gemini-4-hydrogen "),
            "{head}"
        );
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
        let mut app = detailed();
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
                    note: None,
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
        let mut app = detailed();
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
        let mut app = detailed();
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
                        note: None,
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
        let s = text_of(&screen(app, 139, 12));
        s.lines().nth(1).unwrap_or_default().trim().to_owned()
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
        let mut app = detailed();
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
            l.ends_with("esperando tu aprobación · fs.read (s/n/e) · 5,0 s"),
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
                        note: None,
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
        let s = text_of(&screen(&mut app, 99, 20));
        assert!(!s.contains("pensando ·"), "{s}");
        // modelo: 20 s + 8,997 s + 9 s; tools: 3 ms + 200 ms.
        assert!(
            s.contains("— terminado en 44,2 s · modelo 37,9 s · tools 203 ms · 3 pasos"),
            "{s}"
        );
    }

    #[test]
    fn sin_agente_vivo_no_hay_indicador() {
        let mut app = detailed();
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
        let mut app = detailed();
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
                        note: None,
                    },
                ),
                (9, finished(a)),
            ],
        );
        let s = text_of(&screen(&mut app, 100, 12));
        assert!(
            s.contains("⊘ fs.read src/main.rs  [◦ read · negado]"),
            "{s}"
        );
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

    fn mods(c: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(c, m)
    }

    fn typed(app: &mut App, s: &str) {
        for c in s.chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
    }

    fn tool(call: u32, tool: &str, args: &str, head: &str) -> [Event; 2] {
        let call = ToolCallId::new(call);
        [
            Event::ToolCallProposed {
                turn: TurnId::new(1),
                call,
                tool_use_id: "u".into(),
                tool: tool.into(),
                class: PermissionClass::Write,
                args_json: args.into(),
                paths: vec!["src/a.rs".into()],
                decision: Decision::Allow,
            },
            Event::ToolCallFinished {
                call,
                tool_use_id: "u".into(),
                head: head.into(),
                artifact: None,
                total_bytes: head.len() as u64,
                is_error: false,
            },
        ]
    }

    /// Un turno con una edición, una escritura y un comando largo.
    fn con_tres_tools() -> App {
        let mut evs = vec![Event::TurnStarted {
            turn: TurnId::new(1),
            prompt: "arregla".into(),
        }];
        evs.extend(tool(
            1,
            "fs.edit",
            r#"{"path":"src/a.rs","old_string":"let x = 1;","new_string":"let x = 2;"}"#,
            "editado",
        ));
        evs.extend(tool(
            2,
            "fs.write",
            r#"{"path":"src/b.rs","content":"fn b() {}\nfn c() {}"}"#,
            "escrito",
        ));
        let salida: String = (1..=10).map(|i| format!("test {i} ok\n")).collect();
        evs.extend(tool(3, "shell", r#"{"command":"cargo test"}"#, &salida));
        evs.push(Event::TurnFinished {
            turn: TurnId::new(1),
            state: TurnState::Finished,
            usage: Usage::default(),
        });
        app_with(evs)
    }

    #[test]
    fn sin_tarjetas_tab_avisa_y_no_se_anuncia() {
        let mut app = app_with(vec![]);
        let s = text_of(&screen(&mut app, 80, 20));
        assert!(!s.contains("Tab tools"), "{s}");
        app.on_key(key(KeyCode::Tab));
        let s = text_of(&screen(&mut app, 80, 20));
        assert!(s.contains("todavía no hay tarjetas de tools"), "{s}");
        assert!(app.selected.is_none());

        let mut app = con_tres_tools();
        let s = text_of(&screen(&mut app, 80, 40));
        assert!(s.contains("Tab tools"), "{s}");
    }

    #[test]
    fn tab_recorre_las_tarjetas_y_enter_las_despliega() {
        let mut app = con_tres_tools();
        let s = text_of(&screen(&mut app, 80, 40));
        assert!(!s.contains("test 10 ok"), "plegada: {s}");
        assert!(!s.contains(&format!("{} despliega", keys::ENTER)), "{s}");

        // Sin cursor, Tab va a la última.
        app.on_key(key(KeyCode::Tab));
        let s = text_of(&screen(&mut app, 80, 40));
        assert!(s.contains("✓ shell $ cargo test"), "{s}");
        assert!(s.contains(&format!("◂ {} despliega", keys::ENTER)), "{s}");
        assert!(
            s.contains(&format!(
                "{} despliega o pliega · Tab/{}",
                keys::ENTER,
                keys::SHIFT_TAB
            )),
            "{s}"
        );
        app.on_key(key(KeyCode::Enter));
        let s = text_of(&screen(&mut app, 80, 40));
        assert!(s.contains("test 10 ok"), "resultado completo: {s}");
        assert!(s.contains("$ cargo test"), "{s}");

        // shift-Tab va a la anterior: la escritura muestra lo que escribió.
        app.on_key(key(KeyCode::BackTab));
        app.on_key(key(KeyCode::Enter));
        let s = text_of(&screen(&mut app, 80, 40));
        assert!(s.contains("+ fn b() {}"), "{s}");
        assert!(s.contains("+ fn c() {}"), "{s}");
        // La edición, su diff.
        app.on_key(key(KeyCode::BackTab));
        app.on_key(key(KeyCode::Enter));
        let buf = screen(&mut app, 80, 40);
        let s = text_of(&buf);
        assert!(s.contains("- let x = 1;"), "{s}");
        assert!(s.contains("+ let x = 2;"), "{s}");
        let row = s.lines().position(|l| l.contains("- let x")).expect("fila");
        assert_eq!(
            buf.cell((2, row as u16)).map(|c| c.fg),
            Some(role(Role::Danger))
        );
        // Ya en la primera, shift-Tab se queda; Enter otra vez pliega.
        app.on_key(key(KeyCode::BackTab));
        app.on_key(key(KeyCode::Enter));
        let s = text_of(&screen(&mut app, 80, 40));
        assert!(!s.contains("- let x = 1;"), "{s}");
        // Esc suelta la tarjeta y no cancela nada.
        assert_eq!(app.on_key(key(KeyCode::Esc)), None);
        let s = text_of(&screen(&mut app, 80, 40));
        assert!(!s.contains(&format!("◂ {}", keys::ENTER)), "{s}");
        assert!(s.contains("test 10 ok"), "lo desplegado sigue: {s}");
    }

    #[test]
    fn tab_lleva_la_vista_a_la_tarjeta() {
        let mut app = con_tres_tools();
        // Mucha conversación después: la tarjeta queda fuera de la vista.
        let mut evs = Vec::new();
        for _ in 0..20 {
            evs.extend(turn("otra cosa", vec![text("respuesta")]));
        }
        let from = app.transcript.last_offset();
        for (i, f) in frames(evs).into_iter().enumerate() {
            app.on_server(ServerMsg::Event(EventFrame {
                offset: Offset(from + i as u64 + 1),
                ..f
            }));
        }
        let s = text_of(&screen(&mut app, 80, 20));
        assert!(!s.contains("cargo test"), "{s}");
        app.on_key(key(KeyCode::Tab));
        let s = text_of(&screen(&mut app, 80, 20));
        assert!(s.contains("✓ shell $ cargo test"), "{s}");
        // Pasada la última, vuelve a la caja y al final.
        app.on_key(key(KeyCode::Tab));
        let s = text_of(&screen(&mut app, 80, 20));
        assert!(!s.contains("cargo test"), "{s}");
    }

    #[test]
    fn la_caja_edita_con_las_teclas_de_siempre() {
        let s = SessionId::from_u128(1);
        let mut app = App::new(s);
        typed(&mut app, "cargo tst");
        app.on_key(key(KeyCode::Left));
        app.on_key(key(KeyCode::Left));
        typed(&mut app, "e");
        assert_eq!(app.input.text(), "cargo test");
        app.on_key(key(KeyCode::Home));
        typed(&mut app, "> ");
        app.on_key(key(KeyCode::End));
        typed(&mut app, " --all");
        assert_eq!(app.input.text(), "> cargo test --all");
        let ctrl = |c| mods(KeyCode::Char(c), KeyModifiers::CONTROL);
        app.on_key(ctrl('w'));
        assert_eq!(app.input.text(), "> cargo test ");
        // Varias líneas con alt-Enter (o ctrl-j); se envían juntas.
        app.on_key(mods(KeyCode::Enter, KeyModifiers::ALT));
        typed(&mut app, "y después");
        app.on_key(ctrl('j'));
        typed(&mut app, "basura");
        app.on_key(ctrl('u'));
        app.on_key(key(KeyCode::Backspace));
        let s2 = text_of(&screen(&mut app, 60, 12));
        assert!(s2.contains("│> cargo test"), "{s2}");
        assert!(s2.contains("│y después"), "{s2}");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Some(Action::Send(ClientMsg::SendMessage {
                session: s,
                text: "> cargo test \ny después".into()
            }))
        );
    }

    #[test]
    fn la_caja_crece_y_sigue_al_cursor() {
        let mut app = detailed();
        for i in 0..10 {
            typed(&mut app, &format!("línea {i}"));
            app.on_key(mods(KeyCode::Enter, KeyModifiers::ALT));
        }
        typed(&mut app, "última");
        let s = text_of(&screen(&mut app, 40, 20));
        assert!(s.contains("│última"), "{s}");
        assert!(s.contains("│línea 9"), "{s}");
        assert!(!s.contains("línea 4"), "solo caben {INPUT_ROWS}: {s}");
    }

    #[test]
    fn flechas_recorren_los_mensajes_enviados_con_la_caja_vacia() {
        let mut evs = turn("primero", vec![text("a")]);
        evs.extend(turn("segundo", vec![text("b")]));
        let mut app = app_with(evs);
        app.on_key(key(KeyCode::Up));
        assert_eq!(app.input.text(), "segundo");
        app.on_key(key(KeyCode::Up));
        assert_eq!(app.input.text(), "primero");
        app.on_key(key(KeyCode::Up));
        assert_eq!(app.input.text(), "primero", "no hay más atrás");
        app.on_key(key(KeyCode::Down));
        assert_eq!(app.input.text(), "segundo");
        app.on_key(key(KeyCode::Down));
        assert_eq!(app.input.text(), "", "pasado el último, vacía");
        // Con texto propio, ↑ no lo pisa.
        typed(&mut app, "mío");
        app.on_key(key(KeyCode::Up));
        assert_eq!(app.input.text(), "mío");
        // Editar un mensaje del historial lo vuelve propio.
        app.on_key(mods(KeyCode::Char('u'), KeyModifiers::CONTROL));
        app.on_key(key(KeyCode::Up));
        typed(&mut app, "!");
        app.on_key(key(KeyCode::Up));
        assert_eq!(app.input.text(), "segundo!");
    }

    #[test]
    fn interrogacion_abre_la_ayuda_y_cualquier_tecla_la_cierra() {
        let mut app = detailed();
        app.on_key(key(KeyCode::Char('?')));
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(s.contains("Teclas"), "{s}");
        assert!(
            s.contains(&format!("{} · {}", keys::CTRL_U, keys::CTRL_W)),
            "{s}"
        );
        assert!(s.contains(&format!("Tab · {}", keys::SHIFT_TAB)), "{s}");
        // La tecla que cierra no escribe.
        app.on_key(key(KeyCode::Char('x')));
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(
            !s.contains(&format!("{} · {}", keys::CTRL_U, keys::CTRL_W)),
            "{s}"
        );
        assert!(app.input.is_empty());
        // Con texto, `?` es una letra más.
        typed(&mut app, "¿qué?");
        assert_eq!(app.input.text(), "¿qué?");
        assert!(!app.help);
    }

    #[test]
    fn las_letras_sueltas_siempre_escriben() {
        let mut app = con_tres_tools();
        app.on_key(key(KeyCode::Tab));
        typed(&mut app, "y n ? q");
        assert_eq!(app.input.text(), "y n ? q");
    }

    #[test]
    fn el_borde_cambia_segun_el_momento() {
        let hint = |app: &mut App| {
            let s = text_of(&screen(app, 120, 10));
            s.lines().rev().nth(1).unwrap_or_default().to_owned()
        };
        let mut app = pidiendo_aprobacion();
        assert!(hint(&mut app).contains("s sí, esta vez · n no · e explícame más · Esc cancela"));
        typed(&mut app, "h");
        assert!(hint(&mut app).contains(&format!("{} nueva línea", keys::ALT_ENTER)));
        let mut app = con_tres_tools();
        // Escribió archivos: ofrece revisar con Melba.
        assert!(hint(&mut app).contains(&format!(
            "Tab tools · {} revisa con Melba · {} sesiones · {} panel",
            keys::CTRL_R,
            keys::CTRL_S,
            keys::CTRL_P
        )));
    }

    #[test]
    fn con_10k_eventos_y_una_tarjeta_abierta_solo_se_ajusta_lo_visible() {
        let mut app = sesion_larga(10_000);
        let mut evs = vec![Event::TurnStarted {
            turn: TurnId::new(1),
            prompt: "p".into(),
        }];
        evs.extend(tool(1, "shell", r#"{"command":"ls"}"#, "a\nb\nc\nd\ne\nf"));
        let from = app.transcript.last_offset();
        for (i, f) in frames(evs).into_iter().enumerate() {
            app.on_server(ServerMsg::Event(EventFrame {
                offset: Offset(from + i as u64 + 1),
                ..f
            }));
        }
        screen(&mut app, 120, 40);
        app.on_key(key(KeyCode::Tab));
        app.on_key(key(KeyCode::Enter));
        screen(&mut app, 120, 40);
        assert!(app.laid_out() <= 2, "{}", app.laid_out());
    }

    /// Un turno de dos pasos: el modelo tarda 20 s, `fs.read` 2 s y
    /// `fs.write` 1 s; luego el modelo tarda 9 s y cierra.
    fn turno_medido() -> App {
        let t = TurnId::new(1);
        let (a, b) = (ToolCallId::new(1), ToolCallId::new(2));
        let mut app = detailed();
        let write = Event::ToolCallProposed {
            turn: t,
            call: b,
            tool_use_id: "u".into(),
            tool: "fs.write".into(),
            class: PermissionClass::Write,
            args_json: "{}".into(),
            paths: vec!["src/pagos/cobro.rs".into()],
            decision: Decision::Allow,
        };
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
                (20_000, responded(1, 1_000, 0, 10)),
                (20_000, proposed(a, Decision::Allow)),
                (22_000, finished(a)),
                (22_000, write),
                (23_000, finished(b)),
                (32_000, responded(2, 200, 1_800, 20)),
                (
                    32_000,
                    Event::TurnFinished {
                        turn: t,
                        state: TurnState::Finished,
                        usage: Usage::default(),
                    },
                ),
            ],
        );
        app
    }

    /// Cuántas celdas de la fila `row` tienen `sym` con color `fg`.
    fn cells(buf: &Buffer, row: usize, sym: &str, fg: Color) -> usize {
        (0..buf.area.width)
            .filter_map(|x| buf.cell((x, row as u16)))
            .filter(|c| c.symbol() == sym && c.fg == fg)
            .count()
    }

    fn row_of(s: &str, needle: &str) -> usize {
        s.lines().position(|l| l.contains(needle)).expect(needle)
    }

    #[test]
    fn cada_paso_tiene_su_barra_modelo_contra_tools() {
        let mut app = turno_medido();
        let buf = screen(&mut app, 99, 30);
        let s = text_of(&buf);
        assert!(
            s.contains("— terminado en 32,0 s · modelo 29,0 s · tools 3,0 s"),
            "{s}"
        );
        let uno = row_of(&s, "paso 1");
        let dos = row_of(&s, "paso 2");
        assert!(
            s.lines()
                .nth(uno)
                .is_some_and(|l| l.contains("23,0 s · tools 3,0 s")),
            "{s}"
        );
        assert!(
            s.lines()
                .nth(dos)
                .is_some_and(|l| l.trim_end().ends_with("9,0 s")),
            "{s}"
        );
        // El paso más largo ocupa las 20 celdas: 17 de modelo, 3 de tools.
        assert_eq!(cells(&buf, uno, "█", role(Role::Merlin)), 17);
        assert_eq!(cells(&buf, uno, "▓", role(Role::Tool)), 3);
        // El otro, proporcional y sin tools.
        assert_eq!(cells(&buf, dos, "█", role(Role::Merlin)), 8);
        assert_eq!(cells(&buf, dos, "▓", role(Role::Tool)), 0);
    }

    #[test]
    fn un_turno_de_un_paso_sin_tools_no_tiene_barras() {
        let mut app = app_with(turn("hola", vec![text("listo")]));
        let s = text_of(&screen(&mut app, 100, 12));
        assert!(!s.contains("paso 1"), "{s}");
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn checks(failed: &[(u64, &str)], pending: u32) -> Event {
        Event::ChecksUpdated {
            sha: "abcdef0123456789".into(),
            passed: 3,
            failed: failed.len() as u32,
            pending,
            failed_names: failed.iter().map(|(_, n)| (*n).to_owned()).collect(),
            failed_ids: failed.iter().map(|(id, _)| *id).collect(),
            timed_out: false,
        }
    }

    #[test]
    fn un_check_fallido_se_anuncia_y_ctrl_g_le_pasa_el_log_al_agente() {
        let mut app = app_with(vec![]);
        assert!(app.on_key(ctrl('g')).is_none());
        assert!(text_of(&screen(&mut app, 100, 20)).contains("no hay un check fallido"));

        let mut app = app_with(vec![checks(&[(42, "clippy")], 1)]);
        let s = text_of(&screen(&mut app, 120, 20));
        assert!(
            s.contains("Checks de abcdef0: 3 ok · 1 fallaron (clippy) · 1 en curso"),
            "{s}"
        );
        assert!(s.contains("pasa el fallo del CI"), "{s}");
        let session = app.session;
        assert!(matches!(
            app.on_key(ctrl('g')),
            Some(Action::Send(ClientMsg::PassCiFailure { session: s, check_id: 42 })) if s == session
        ));

        // Un empuje nuevo que pasa limpia el fallo.
        let mut app = app_with(vec![checks(&[(42, "clippy")], 0), checks(&[], 0)]);
        assert!(app.on_key(ctrl('g')).is_none());
    }

    #[test]
    fn lo_que_solo_informa_no_lleva_el_icono_de_advertencia() {
        let mut app = app_with(vec![
            Event::BranchCreated {
                name: "feat/1-lineas".into(),
                base: "main".into(),
                existed: false,
            },
            Event::Committed {
                sha: "1234567abc".into(),
                title: "feat: líneas".into(),
                files: 2,
            },
            checks(&[], 1),
            checks(&[], 0),
            checks(&[(7, "test")], 0),
        ]);
        let s = text_of(&screen(&mut app, 120, 30));
        let line = |needle: &str| {
            s.lines()
                .find(|l| l.contains(needle))
                .unwrap_or_default()
                .trim_start()
                .to_owned()
        };
        assert!(line("Rama feat/1-lineas").starts_with("· "), "{s}");
        assert!(line("Commit 1234567").starts_with("· "), "{s}");
        assert!(
            line("3 ok · 0 fallaron · 1 en curso").starts_with("· "),
            "{s}"
        );
        assert!(
            line("3 ok · 0 fallaron · 0 en curso").starts_with("✓ "),
            "{s}"
        );
        assert!(line("1 fallaron (test)").starts_with("⚠ "), "{s}");
    }

    /// La configuración como la manda el daemon de ahora.
    fn config(theme: &str) -> ServerMsg {
        let entries = settings::KEYS
            .iter()
            .map(|(key, default, about)| ConfigEntry {
                key: (*key).into(),
                value: if *key == settings::THEME {
                    theme
                } else {
                    default
                }
                .into(),
                default: (*default).into(),
                about: (*about).into(),
                label: settings::spec(key).map(|(l, _)| l.into()),
                kind: settings::spec(key).map(|(_, k)| k.into()),
            })
            .collect();
        ServerMsg::Config { entries }
    }

    #[test]
    fn github_se_conecta_desde_el_panel_sin_que_el_token_toque_la_caja() {
        use super::super::github::{Op, Outcome};
        let mut app = app_with(vec![]);
        app.on_key(ctrl('o'));
        assert_eq!(
            app.take_github(),
            Some(Op::Status),
            "al abrir pide el estado"
        );
        app.on_server(config("oscuro"));
        app.on_github(Outcome::Status {
            account: None,
            problem: Some("No hay token de GitHub".into()),
            gh: false,
        });
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(s.contains("GitHub   sin conectar   g conecta"), "{s}");

        app.on_key(key(KeyCode::Char('g')));
        app.on_key(key(KeyCode::Enter));
        app.on_paste("ghp_SECRETO123456789012345");
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(!s.contains("SECRETO"), "{s}");
        assert!(app.input.is_empty(), "el pegado no va a la caja");
        assert_eq!(app.on_key(key(KeyCode::Enter)), None);
        assert_eq!(
            app.take_github(),
            Some(Op::Store("ghp_SECRETO123456789012345".into()))
        );
        app.on_github(Outcome::Connected {
            login: "fabio".into(),
            warning: None,
        });
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(s.contains("Conectado como fabio."), "{s}");
        // Esc vuelve a la lista, que ya dice la cuenta.
        app.on_key(key(KeyCode::Esc));
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(s.contains("GitHub   fabio (llavero)"), "{s}");
        assert!(s.contains("Agentes a la vez"), "{s}");
    }

    #[test]
    fn el_modelo_por_defecto_se_elige_de_la_lista() {
        use merlin_protocol::wire::{ModelEntry, ProviderModels};
        let mut app = app_with(vec![]);
        app.on_key(ctrl('o'));
        app.on_server(config("oscuro"));
        assert!(matches!(
            app.on_key(key(KeyCode::Char('m'))),
            Some(Action::Send(ClientMsg::ListModels { refresh: false }))
        ));
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(s.contains("Preguntando a los proveedores"), "{s}");
        let entry = |id: &str| ModelEntry {
            id: id.into(),
            owner: None,
            ctx_window: Some(131_072),
        };
        app.on_server(ServerMsg::Models {
            providers: vec![ProviderModels {
                provider: "cerebras".into(),
                models: vec![entry("gpt-oss-120b"), entry("qwen-3.8-27b")],
                fetched_at: Some(1),
                problem: None,
            }],
            default: "gemini/gemini-4-hydrogen".into(),
        });
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(s.contains("cerebras/qwen-3.8-27b"), "{s}");
        for c in "qwen".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        let sent = app.on_key(key(KeyCode::Enter));
        assert!(
            matches!(
                &sent,
                Some(Action::Send(ClientMsg::SetConfig { key, value }))
                    if key == settings::MODEL_DEFAULT && value == "cerebras/qwen-3.8-27b"
            ),
            "{sent:?}"
        );
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(
            s.contains("Modelo por defecto"),
            "vuelve a las opciones: {s}"
        );
    }

    /// El catálogo de prueba: dos modelos de cerebras.
    fn cerebras_models() -> ServerMsg {
        use merlin_protocol::wire::{ModelEntry, ProviderModels};
        let entry = |id: &str| ModelEntry {
            id: id.into(),
            owner: None,
            ctx_window: Some(131_072),
        };
        ServerMsg::Models {
            providers: vec![ProviderModels {
                provider: "cerebras".into(),
                models: vec![entry("gpt-oss-120b"), entry("qwen-3.8-27b")],
                fetched_at: Some(1),
                problem: None,
            }],
            default: "gemini/gemini-4-hydrogen".into(),
        }
    }

    #[test]
    fn con_una_sesion_abierta_m_elige_el_modelo_de_la_sesion() {
        let mut app = app_with(vec![started(None, None)]);
        app.on_key(ctrl('o'));
        app.on_server(config("oscuro"));
        // Ancho: en Linux la pista dice «Enter» y no «⏎».
        let s = text_of(&screen(&mut app, 160, 30));
        assert!(s.contains("m modelo de la sesión"), "{s}");
        assert!(matches!(
            app.on_key(key(KeyCode::Char('m'))),
            Some(Action::Send(ClientMsg::ListModels { refresh: false }))
        ));
        app.on_server(cerebras_models());
        let s = text_of(&screen(&mut app, 160, 30));
        assert!(s.contains("Modelo de esta sesión  gemini/m"), "{s}");
        assert!(s.contains("lo usa en esta sesión"), "{s}");
        for c in "qwen".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        let sent = app.on_key(key(KeyCode::Enter));
        assert!(
            matches!(
                &sent,
                Some(Action::Send(ClientMsg::SetSessionModel { session, model }))
                    if *session == app.session && model == "cerebras/qwen-3.8-27b"
            ),
            "no toca el modelo por defecto: {sent:?}"
        );
        assert!(app.options.is_none(), "el cambio se ve en la conversación");
        // Si el daemon lo niega, se dice por qué.
        app.on_server(ServerMsg::Error {
            message: "hay un turno en curso: espera a que termine o córtalo con ctrl-c".into(),
        });
        let s = text_of(&screen(&mut app, 120, 30));
        assert!(s.contains("hay un turno en curso"), "{s}");
    }

    #[test]
    fn con_una_sesion_abierta_el_por_defecto_sigue_en_su_fila() {
        let mut app = app_with(vec![started(None, None)]);
        app.on_key(ctrl('o'));
        app.on_server(config("oscuro"));
        let row = settings::KEYS
            .iter()
            .position(|(k, ..)| *k == settings::MODEL_DEFAULT)
            .expect("fila del modelo por defecto");
        for _ in 0..row {
            app.on_key(key(KeyCode::Down));
        }
        app.on_key(key(KeyCode::Enter));
        app.on_server(cerebras_models());
        let s = text_of(&screen(&mut app, 160, 30));
        assert!(
            s.contains("Modelo por defecto  gemini/gemini-4-hydrogen"),
            "{s}"
        );
        for c in "qwen".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        let sent = app.on_key(key(KeyCode::Enter));
        assert!(
            matches!(
                &sent,
                Some(Action::Send(ClientMsg::SetConfig { key, value }))
                    if key == settings::MODEL_DEFAULT && value == "cerebras/qwen-3.8-27b"
            ),
            "{sent:?}"
        );
    }

    #[test]
    fn tras_elegirlo_la_sesion_muestra_su_modelo_nuevo_al_volver() {
        // Lo que ve quien abre la sesión después (también tras reiniciar el
        // daemon): el replay trae el cambio.
        let mut app = app_with(vec![
            started(None, None),
            Event::ModelSwitched {
                turn: TurnId::new(0),
                from: "gemini/m".into(),
                to: "cerebras/qwen-3.8-27b".into(),
                reason: merlin_core::CHOSEN.into(),
                until: None,
            },
        ]);
        let s = text_of(&screen(&mut app, 160, 30));
        assert!(
            s.contains("gemini/m → cerebras/qwen-3.8-27b (lo eligió la persona)"),
            "{s}"
        );
        app.on_key(ctrl('o'));
        app.on_server(config("oscuro"));
        app.on_key(key(KeyCode::Char('m')));
        app.on_server(cerebras_models());
        let s = text_of(&screen(&mut app, 160, 30));
        assert!(
            s.contains("Modelo de esta sesión  cerebras/qwen-3.8-27b"),
            "{s}"
        );
    }

    #[test]
    fn el_panel_de_configuracion_cambia_el_tema_en_vivo() {
        let mut app = app_with(vec![]);
        let s = text_of(&screen(&mut app, 100, 24));
        assert!(
            s.contains(&format!("{} configuración", keys::CTRL_O)),
            "{s}"
        );

        assert!(matches!(
            app.on_key(ctrl('o')),
            Some(Action::Send(ClientMsg::GetConfig))
        ));
        assert_eq!(app.on_server(config("oscuro")), None);
        let s = text_of(&screen(&mut app, 100, 24));
        assert!(s.contains("Configuración"), "{s}");
        assert!(s.contains("▸ Agentes a la vez"), "{s}");
        assert!(s.contains("200 000"), "{s}");
        assert!(s.contains("Agentes trabajando a la vez"), "{s}");

        // Al tema: → pasa a claro y se ve de una vez.
        app.on_key(key(KeyCode::Down));
        app.on_key(key(KeyCode::Down));
        assert!(app.theme.dark);
        let sent = app.on_key(key(KeyCode::Right));
        assert!(
            matches!(
                &sent,
                Some(Action::Send(ClientMsg::SetConfig { key, value }))
                    if key == "theme" && value == "claro"
            ),
            "{sent:?}"
        );
        assert!(!app.theme.dark);

        // Si el daemon lo rechaza, el panel lo dice y pide lo guardado.
        assert_eq!(
            app.on_server(ServerMsg::Error {
                message: "theme es auto, oscuro o claro".into()
            }),
            Some(ClientMsg::GetConfig)
        );
        app.on_server(config("oscuro"));
        assert!(app.theme.dark);
        let s = text_of(&screen(&mut app, 100, 24));
        assert!(s.contains("theme es auto, oscuro o claro"), "{s}");

        // Las letras no escriben en la caja con el panel abierto; Esc cierra.
        app.on_key(key(KeyCode::Char('x')));
        assert!(app.input.is_empty());
        assert_eq!(app.on_key(key(KeyCode::Esc)), None);
        let s = text_of(&screen(&mut app, 100, 24));
        assert!(!s.contains("Configuración"), "{s}");
    }

    /// Las líneas del panel: lo que hay a la derecha de su borde (debajo
    /// de la línea de estado, que también usa `│`), sin Manolo arriba.
    fn panel_of(s: &str) -> Vec<String> {
        s.lines()
            .skip(1)
            .filter_map(|l| l.split_once('│').map(|(_, r)| r.trim().to_owned()))
            .skip_while(|l| l.chars().all(|c| c == '▀'))
            .collect()
    }

    #[test]
    fn con_ancho_el_panel_va_al_lado_y_ctrl_p_lo_cierra() {
        let mut app = turno_medido();
        let buf = screen(&mut app, 120, 40);
        let s = text_of(&buf);
        let panel = panel_of(&s);
        assert_eq!(
            panel.get(..3).unwrap_or_default(),
            ["Memoria de trabajo", "sin ventana de trabajo", ""],
            "{s}"
        );
        for want in [
            "Último turno",
            "▓ herramientas 3,0 s",
            "Sesión",
            "1 turno · 2 pasos",
            "Merlin 29,0 s",
            "herramientas 3,0 s",
            "Escritos (1)",
            "✎ src/pagos/cobro.rs",
            "Leídos (1)",
            "◦ src/main.rs",
        ] {
            assert!(panel.iter().any(|l| l.contains(want)), "{want}: {panel:?}");
        }
        // Los pasos, como una línea que sube y baja.
        assert!(panel.iter().any(|l| l.starts_with("pasos █")), "{panel:?}");
        // Al lado: la conversación se ajusta al ancho que le queda.
        let x = s
            .lines()
            .nth(3)
            .and_then(|l| l.find('│').map(|b| l[..b].chars().count()))
            .expect("borde");
        assert_eq!(x, 120 - usize::from(panel::WIDTH));
        assert!(s.contains("✓ fs.read src/main.rs · 2,0 s"), "{s}");
        assert_eq!(app.on_key(ctrl('p')), None);
        let s = text_of(&screen(&mut app, 120, 40));
        assert!(!s.contains("Último turno"), "cerrado: {s}");
        app.on_key(ctrl('p'));
        let s = text_of(&screen(&mut app, 120, 40));
        assert!(s.contains("Último turno"), "{s}");
    }

    #[test]
    fn la_memoria_de_trabajo_cambia_de_color_cerca_del_corte() {
        assert_eq!(panel::memory_role(30), Role::Done);
        assert_eq!(panel::memory_role(75), Role::Paused);
        assert_eq!(panel::memory_role(85), Role::Danger);
    }

    #[test]
    fn con_la_terminal_angosta_el_panel_va_encima_sin_reajustar_el_texto() {
        let largo = "palabra ".repeat(12);
        let mut app = app_with(turn("hola", vec![text(&largo)]));
        let antes = text_of(&screen(&mut app, 80, 20));
        app.on_key(ctrl('p'));
        let s = text_of(&screen(&mut app, 80, 20));
        assert!(s.contains("Último turno"), "{s}");
        // El texto de debajo no se reajusta: lo que asoma a la izquierda
        // del panel es igual que antes.
        let izq = 80 - usize::from(panel::WIDTH);
        let cut = |s: &str| -> Vec<String> {
            s.lines()
                .skip(1)
                .take(16)
                .map(|l| l.chars().take(izq).collect())
                .collect()
        };
        assert_eq!(cut(&s), cut(&antes));
        assert!(s.contains("palabra palabra"), "{s}");
    }

    #[test]
    fn las_tarjetas_llevan_icono_y_color_por_clase() {
        let mut app = detailed();
        let t = TurnId::new(1);
        let card = |n: u32, tool: &str, class| Event::ToolCallProposed {
            turn: t,
            call: ToolCallId::new(n),
            tool_use_id: "u".into(),
            tool: tool.into(),
            class,
            args_json: "{}".into(),
            paths: vec![".".into()],
            decision: Decision::Allow,
        };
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
                (1, card(1, "grep", PermissionClass::Read)),
                (2, card(2, "fs.write", PermissionClass::Write)),
                (3, card(3, "shell.rm", PermissionClass::Destructive)),
                (
                    4,
                    Event::ToolCallFinished {
                        call: ToolCallId::new(3),
                        tool_use_id: "u".into(),
                        head: "falló".into(),
                        artifact: None,
                        total_bytes: 6,
                        is_error: true,
                    },
                ),
            ],
        );
        let buf = screen(&mut app, 100, 20);
        let s = text_of(&buf);
        let color_of = |needle: &str| {
            let row = row_of(&s, needle);
            let line = s.lines().nth(row).unwrap_or_default();
            let x = line
                .find(needle)
                .map(|b| line[..b].chars().count())
                .expect("x");
            buf.cell((x as u16, row as u16)).map(|c| c.fg)
        };
        assert_eq!(color_of("◦ read"), Some(role(Role::Read)));
        assert_eq!(color_of("✎ write"), Some(role(Role::Files)));
        assert_eq!(color_of("⚠ destructive"), Some(role(Role::Danger)));
        // El error, en rojo también en el nombre.
        assert_eq!(color_of("shell.rm"), Some(role(Role::Danger)));
        // Lo normal, con el texto del tema.
        assert_ne!(color_of("grep"), Some(role(Role::Danger)));
    }

    #[test]
    fn un_mensaje_en_espera_se_ve_y_esc_lo_saca() {
        let s = SessionId::from_u128(1);
        let mut app = app_with(turn("hola", vec![text("listo")]));
        app.on_server(ServerMsg::Queued {
            session: s,
            waiting: Some(merlin_protocol::wire::Waiting {
                prompt: "arregla el test de pagos".into(),
                since: UnixMillis(10_000),
                max_agents: 3,
            }),
        });
        assert!(app.animating());
        assert!(status_of(&mut app).starts_with("⏸ en espera"));
        let l = now_line(&mut app, 22_000);
        assert!(
            l.contains(
                "en espera de lugar: 3 de 3 agentes trabajando · «arregla el test de pagos»"
            ),
            "{l}"
        );
        assert!(l.ends_with("12,0 s"), "{l}");
        let all = text_of(&screen(&mut app, 100, 12));
        assert!(all.contains("Esc lo saca de la cola"), "{all}");
        assert_eq!(
            app.on_key(key(KeyCode::Esc)),
            Some(Action::Send(ClientMsg::Cancel { session: s }))
        );
        // Otra sesión no cuenta.
        app.on_server(ServerMsg::Queued {
            session: SessionId::from_u128(2),
            waiting: None,
        });
        assert!(status_of(&mut app).starts_with("⏸ en espera"));
        app.on_server(ServerMsg::Queued {
            session: s,
            waiting: None,
        });
        assert!(status_of(&mut app).starts_with("○ listo"));
        assert!(!app.animating());
        assert_eq!(app.on_key(key(KeyCode::Esc)), None);
    }

    fn started(work_window: Option<u32>, clamped: Option<u32>) -> Event {
        Event::SessionStarted {
            protocol: 1,
            workspace: "/ws".into(),
            provider: "gemini".into(),
            model: "m".into(),
            project: None,
            task: None,
            work_window,
            window_clamped_from: clamped,
            role: None,
            parent: None,
        }
    }

    #[test]
    fn la_linea_de_estado_muestra_cuanto_de_la_ventana_se_usa() {
        let mut app = detailed();
        timed(
            &mut app,
            vec![
                (1, started(Some(200_000), None)),
                (
                    2,
                    Event::TurnStarted {
                        turn: TurnId::new(1),
                        prompt: "p".into(),
                    },
                ),
                (3, responded(1, 20_000, 48_000, 10)),
            ],
        );
        let s = status_of(&mut app);
        assert!(s.contains("ventana 34 % de 200,0k"), "{s}");
        // Cerca del corte, en rojo.
        timed(&mut app, vec![(4, responded(2, 10_000, 160_000, 10))]);
        let buf = screen(&mut app, 220, 8);
        let line = text_of(&buf).lines().last().unwrap_or_default().to_owned();
        assert!(line.contains("ventana 85 %"), "{line}");
        let x = line
            .find("ventana 85")
            .map(|b| line[..b].chars().count())
            .expect("x");
        assert_eq!(
            buf.cell((x as u16, 7)).map(|c| c.fg),
            Some(role(Role::Danger))
        );
        // Una sesión vieja, sin ventana: no se muestra.
        let mut app = detailed();
        timed(&mut app, vec![(1, started(None, None))]);
        assert!(!status_of(&mut app).contains("ventana"));
    }

    #[test]
    fn si_la_ventana_se_recorto_se_avisa_en_la_conversacion() {
        let mut app = detailed();
        timed(
            &mut app,
            vec![(1, started(Some(1_000_000), Some(2_000_000)))],
        );
        let s = text_of(&screen(&mut app, 120, 10));
        assert!(
            s.contains("⚠ la ventana de trabajo pedida (2000000 tokens) supera la del modelo"),
            "{s}"
        );
    }

    fn paused_app(extend_to: Option<u32>) -> App {
        let mut app = detailed();
        timed(
            &mut app,
            vec![
                (1, started(Some(200_000), None)),
                (
                    2,
                    Event::TurnStarted {
                        turn: TurnId::new(1),
                        prompt: "p".into(),
                    },
                ),
                (3, responded(1, 180_000, 0, 10)),
                (
                    3,
                    Event::TurnPaused {
                        turn: TurnId::new(1),
                        used: 180_000,
                        window: 200_000,
                        extend_to,
                        parts: None,
                    },
                ),
            ],
        );
        app
    }

    #[test]
    fn la_pausa_se_ve_y_a_amplia_o_t_termina() {
        let s = SessionId::from_u128(1);
        let mut app = paused_app(Some(400_000));
        assert!(status_of(&mut app).starts_with("◇ pausado: decide"));
        // La ventana de la pausa, encima.
        let all = text_of(&screen(&mut app, 99, 30));
        assert!(all.contains("⏸ Pausa: decide cómo seguir"), "{all}");
        assert!(all.contains("llegó al 90 %"), "{all}");
        assert!(all.contains("180,0k de 200,0k tokens"), "{all}");
        assert!(
            all.contains("l  Limpiar y seguir")
                && all.contains("a  Ampliar")
                && all.contains("t  Terminar"),
            "{all}"
        );
        assert!(all.contains("Sigue con una ventana de 400,0k"), "{all}");
        // Un evento viejo, sin desglose: la barra va entera y sin leyenda.
        assert!(all.contains("████") && !all.contains("■ archivos"), "{all}");
        // Escribiendo, se aparta y queda la tarjeta de siempre.
        typed(&mut app, "x");
        let all = text_of(&screen(&mut app, 99, 16));
        assert!(
            all.contains("⏸ pausa: el contexto llegó al 90 % de la ventana de trabajo (180,0k de 200,0k tokens)"),
            "{all}"
        );
        assert!(
            all.contains("a amplía a 400,0k: cada paso más reenvía 180,0k tokens o más"),
            "{all}"
        );
        app.on_key(key(KeyCode::Backspace));
        let all = text_of(&screen(&mut app, 99, 30));
        assert!(
            all.contains("l limpia y sigue · a amplía · t termina"),
            "{all}"
        );
        assert!(
            now_line(&mut app, 5)
                .contains("ventana al 90 %: l limpia · a amplía a 400,0k · t termina")
        );
        assert_eq!(
            app.on_key(key(KeyCode::Char('a'))),
            Some(Action::Send(ClientMsg::ResolvePause {
                session: s,
                extend: true
            }))
        );
        assert_eq!(
            app.on_key(key(KeyCode::Char('t'))),
            Some(Action::Send(ClientMsg::ResolvePause {
                session: s,
                extend: false
            }))
        );
        // Escribiendo, son letras.
        typed(&mut app, "esta");
        assert_eq!(app.input.text(), "esta");
    }

    fn limpiado(turn: u32, kept_task: bool) -> Event {
        Event::ContextCleared {
            turn: TurnId::new(turn),
            before: 84_000,
            after: 6_000,
            kept_task,
        }
    }

    #[test]
    fn l_limpia_y_el_turno_en_pausa_sigue() {
        let session = SessionId::from_u128(1);
        for extend_to in [Some(400_000), None] {
            let mut app = paused_app(extend_to);
            assert_eq!(
                app.on_key(key(KeyCode::Char('l'))),
                Some(Action::Send(ClientMsg::ClearContext {
                    session,
                    all: false
                }))
            );
            timed(&mut app, vec![(9, limpiado(1, true))]);
            assert!(app.transcript.pending_pause().is_none());
            let all = text_of(&screen(&mut app, 120, 30));
            assert!(all.contains("└ contexto limpiado: el turno sigue"), "{all}");
            assert!(status_of(&mut app).starts_with("● "));
        }
    }

    #[test]
    fn clear_es_un_comando_y_la_conversacion_sigue_a_la_vista() {
        let session = SessionId::from_u128(1);
        let mut app = detailed();
        timed(
            &mut app,
            vec![
                (1, started(Some(200_000), None)),
                (
                    2,
                    Event::TurnStarted {
                        turn: TurnId::new(1),
                        prompt: "arregla el parser".into(),
                    },
                ),
                (3, responded(1, 84_000, 0, 10)),
                (
                    4,
                    Event::TurnFinished {
                        turn: TurnId::new(1),
                        state: TurnState::Finished,
                        usage: merlin_domain::Usage::default(),
                    },
                ),
            ],
        );
        for (text, all) in [("/clear", false), (" /clear  todo ", true)] {
            typed(&mut app, text);
            assert_eq!(
                app.on_key(key(KeyCode::Enter)),
                Some(Action::Send(ClientMsg::ClearContext { session, all }))
            );
        }
        typed(&mut app, "/clear tod");
        assert_eq!(app.on_key(key(KeyCode::Enter)), None, "no va al modelo");
        timed(&mut app, vec![(5, limpiado(1, true))]);
        let all = text_of(&screen(&mut app, 120, 30));
        assert!(all.contains("arregla el parser"), "{all}");
        assert!(
            all.contains("Contexto limpiado: de 84,0k a 6,0k tokens"),
            "{all}"
        );
        assert!(status_of(&mut app).contains("ventana 3 %"));
        // Una ruta que empieza igual es un mensaje.
        typed(&mut app, "/clearance qué es");
        assert!(matches!(
            app.on_key(key(KeyCode::Enter)),
            Some(Action::Send(ClientMsg::SendMessage { .. }))
        ));
    }

    #[test]
    fn la_decision_cierra_la_pausa_y_sube_la_ventana() {
        let mut app = paused_app(Some(400_000));
        timed(
            &mut app,
            vec![(
                9,
                Event::PauseResolved {
                    turn: TurnId::new(1),
                    extend_to: Some(400_000),
                },
            )],
        );
        assert!(app.transcript.pending_pause().is_none());
        let s = status_of(&mut app);
        assert!(s.starts_with("● "), "{s}");
        assert!(s.contains("ventana 45 % de 400,0k"), "{s}");
        let all = text_of(&screen(&mut app, 120, 16));
        assert!(all.contains("└ ampliada a 400,0k"), "{all}");
        assert_eq!(app.on_key(key(KeyCode::Char('a'))), None);
        assert_eq!(app.input.text(), "a", "sin pausa, a es una letra");
    }

    #[test]
    fn con_la_ventana_del_modelo_a_no_amplia() {
        let mut app = paused_app(None);
        let all = text_of(&screen(&mut app, 120, 16));
        assert!(all.contains("ya es la ventana del modelo"), "{all}");
        assert_eq!(app.on_key(key(KeyCode::Char('a'))), None);
        assert!(app.input.is_empty());
        let all = text_of(&screen(&mut app, 120, 16));
        assert!(all.contains("solo quedan l y t"), "{all}");
    }

    /// `cargo test --release -p merlin bench_ -- --ignored --nocapture`
    #[test]
    #[ignore = "medición, no prueba"]
    #[allow(clippy::print_stderr)]
    fn bench_cuadro_con_10k_eventos() {
        let mut app = sesion_larga(10_000);
        // Con el panel al lado (abierto por defecto con 200 columnas) y
        // Manolo arriba: es el caso más caro.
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
        assert!(app.manolo_shown, "Manolo a la vista");
        eprintln!(
            "10k eventos con Manolo: primer cuadro {first:.2} ms, peor de los siguientes {worst:.2} ms (presupuesto 16 ms)"
        );
        assert!(first < 16.0 && worst < 16.0);
    }

    #[test]
    fn los_dos_temas_y_sin_color_se_dibujan_y_cambiar_redibuja_una_vez() {
        use crate::tui::theme::Depth;
        let mut app = app_with(turn("hola", vec![text("listo")]));
        let bg = |app: &mut App| screen(app, 60, 10).cell((30, 3)).map(|c| c.bg);
        let dark = bg(&mut app);
        app.theme = Theme::new(false, Depth::True);
        let light = bg(&mut app);
        assert_ne!(dark, light, "cada tema pinta su fondo");
        // Cambiar de tema redibuja cada bloque una vez y nada más.
        assert!(app.laid_out() > 0);
        screen(&mut app, 60, 10);
        assert_eq!(app.laid_out(), 0);
        // Sin color: ninguna celda lleva color y los símbolos siguen.
        app.theme = Theme::new(true, Depth::None);
        let buf = screen(&mut app, 60, 20);
        assert!(
            buf.content
                .iter()
                .all(|c| c.fg == Color::Reset && c.bg == Color::Reset)
        );
        let s = text_of(&buf);
        assert!(s.contains("○ listo") && s.contains("Tú  hola"), "{s}");
    }

    fn info(n: u128, approval: bool) -> SessionInfo {
        SessionInfo {
            session: SessionId::from_u128(n),
            last_offset: Offset(1),
            live: true,
            queued: false,
            running: approval,
            approval,
            paused: false,
            title: None,
            project: Some("pagos".into()),
            task: None,
            branch: Some("feat/12".into()),
        }
    }

    #[test]
    fn enter_retoma_una_tarea_sin_agente_y_h_la_cierra() {
        let mut app = detailed();
        let mut dead = info(7, false);
        dead.live = false;
        dead.task = Some("o/r#7".into());
        let task = |session| TaskInfo {
            task: merlin_domain::Task {
                id: "o/r#7".into(),
                project: Some("pagos".into()),
                issue: 7,
                title: "exportar".into(),
                url: String::new(),
                branch: "feat/7".into(),
                workspace: "/r".into(),
                state: TaskState::Open,
                pr: None,
                updated: 0,
            },
            status: merlin_domain::TaskStatus::Paused,
            session: Some(SessionId::from_u128(session)),
            sessions: 1,
        };
        app.on_server(ServerMsg::Sessions {
            sessions: vec![dead.clone()],
            overview: None,
            tasks: vec![task(7)],
        });
        let ctrl_s = || mods(KeyCode::Char('s'), KeyModifiers::CONTROL);
        app.on_key(ctrl_s());
        app.on_key(key(KeyCode::Down));
        assert_eq!(
            app.on_key(key(KeyCode::Char('h'))),
            Some(Action::Send(ClientMsg::SetTaskState {
                task: "o/r#7".into(),
                state: TaskState::Done
            }))
        );
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Some(Action::Send(ClientMsg::OpenTask {
                task: "o/r#7".into()
            }))
        );
        // Con agente vivo, solo se pasa a su sesión.
        dead.live = true;
        app.on_server(ServerMsg::Sessions {
            sessions: vec![dead],
            overview: None,
            tasks: vec![task(7)],
        });
        app.on_key(ctrl_s());
        app.on_key(key(KeyCode::Down));
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Some(Action::Switch(SessionId::from_u128(7)))
        );
    }

    #[test]
    fn la_pantalla_de_trabajo_cuenta_quien_tiene_el_turno_y_que_te_espera() {
        for dark in [true, false] {
            let mut app = pidiendo_aprobacion();
            app.theme = Theme::new(dark, crate::tui::theme::Depth::True);
            app.on_server(ServerMsg::Sessions {
                sessions: vec![info(1, true), info(2, true), info(3, false)],
                overview: None,
                tasks: vec![],
            });
            let buf = screen(&mut app, 140, 30);
            let s = text_of(&buf);
            let mut rows = s.lines();
            let head = rows.next().unwrap_or_default();
            // Pestañas y la otra sesión que te espera (la actual no cuenta).
            assert!(head.contains("1 Conversación"), "{head}");
            assert!(head.contains("4 Sesiones  1 te espera"), "{head}");
            assert!(head.contains("⎇ feat/12"), "{head}");
            // La franja: te toca a ti, con la etapa rellena.
            let strip = rows.next().unwrap_or_default();
            assert!(strip.contains("¿Quién tiene el turno?"), "{strip}");
            let x = strip
                .find(" Tú ")
                .map(|b| strip[..b].chars().count())
                .expect("Tú");
            let cell = buf.cell(((x + 1) as u16, 1)).expect("celda");
            assert_eq!(Some(cell.bg), app.theme.fill(Role::You).bg, "Tú relleno");
            // Bordes redondeados y la caja con su etiqueta.
            assert!(s.contains("╭ Tu mensaje"), "{s}");
            // La tarjeta que espera lleva el tinte de «te toca».
            let row = s
                .lines()
                .position(|l| l.contains("¿Permitir?"))
                .expect("fila");
            let cell = buf.cell((0, row as u16)).expect("celda");
            assert_eq!(cell.symbol(), "▌");
            assert_eq!(Some(cell.bg), app.theme.tint(Role::You).bg);
        }
    }

    #[test]
    fn la_cabecera_siempre_muestra_el_modelo_aunque_no_quepa_todo() {
        let mut app = pidiendo_aprobacion();
        app.transcript.header.model = "gemini-3.8-flash".into();
        app.transcript.header.task =
            Some("#1 contar líneas con --lineas y algo más de texto largo".into());
        let mut long = info(1, true);
        long.branch = Some("victorfrl/feat/1-contar-lineas-con-lineas".into());
        app.on_server(ServerMsg::Sessions {
            sessions: vec![long],
            overview: None,
            tasks: vec![],
        });
        for w in [200, 120, 90, 60, 40] {
            let buf = screen(&mut app, w, 20);
            let s = text_of(&buf);
            let head = s.lines().next().unwrap_or_default();
            assert!(head.contains("gemini-3"), "{w}: {head}");
        }
        // Con espacio, sigue todo.
        let buf = screen(&mut app, 200, 20);
        let s = text_of(&buf);
        let head = s.lines().next().unwrap_or_default();
        assert!(
            head.contains("⎇ victorfrl") && head.contains("#1 contar"),
            "{head}"
        );
        // El respaldo cambia el modelo a mitad de turno y la cabecera lo dice.
        app.transcript.header.model = "gemini-flash-latest".into();
        let buf = screen(&mut app, 120, 20);
        let s = text_of(&buf);
        assert!(
            s.lines()
                .next()
                .unwrap_or_default()
                .contains("gemini-flash-latest")
        );
    }

    /// Celdas con `▀` (Manolo en medios bloques) dentro de `r`.
    fn manolo_cells(b: &Buffer, r: Rect) -> usize {
        r.positions()
            .filter(|&p| b.cell(p).is_some_and(|c| c.symbol() == "▀"))
            .count()
    }

    #[test]
    fn manolo_entero_arriba_del_panel_con_100x30() {
        let mut app = App::new(SessionId::from_u128(1));
        let b = screen(&mut app, 100, 30);
        // El panel ocupa las últimas 40 columnas, debajo de la cabecera.
        let side = Rect::new(100 - panel::WIDTH, 2, panel::WIDTH, manolo::ROWS);
        assert!(manolo_cells(&b, side) > 50, "{}", text_of(&b));
        assert_eq!(manolo_cells(&b, b.area), manolo_cells(&b, side));
        assert!(app.manolo_shown);
        // Abre dormido: 2 cuadros por segundo (despierto, 10: lo prueba
        // `manolo::tests`).
        assert_eq!(app.wait(), Some(std::time::Duration::from_millis(500)));
        // El panel sigue debajo.
        let s = text_of(&b);
        assert!(s.lines().skip(2 + 13).any(|l| l.contains('│')), "{s}");
    }

    #[test]
    fn manolo_entero_en_el_inicio_a_la_derecha() {
        let mut app = App::new(SessionId::from_u128(1));
        app.on_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        let b = screen(&mut app, 120, 30);
        let right = Rect::new(
            120 - 1 - manolo::COLS - 2,
            3,
            manolo::COLS + 2,
            manolo::ROWS,
        );
        assert!(manolo_cells(&b, right) > 50, "{}", text_of(&b));
        assert_eq!(manolo_cells(&b, b.area), manolo_cells(&b, right));
        assert!(app.manolo_shown);
    }

    #[test]
    fn sin_lugar_o_sin_color_solo_la_piedra_y_sin_timer() {
        use crate::tui::theme::Depth;
        for (w, h) in [(99, 40), (140, 29)] {
            let mut app = App::new(SessionId::from_u128(1));
            let b = screen(&mut app, w, h);
            assert_eq!(manolo_cells(&b, b.area), 0, "{w}x{h}");
            app.on_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
            let b = screen(&mut app, w, h);
            assert_eq!(manolo_cells(&b, b.area), 0, "inicio {w}x{h}");
            assert!(!app.manolo_shown);
            assert_eq!(app.wait(), None, "sin Manolo ni turno no hay timer");
        }
        let mut app = App::new(SessionId::from_u128(1));
        app.theme = Theme::new(true, Depth::None);
        let b = screen(&mut app, 120, 40);
        assert_eq!(manolo_cells(&b, b.area), 0);
        assert_eq!(app.wait(), None);
    }

    #[test]
    fn con_graficos_manolo_se_coloca_despues_y_su_lugar_queda_vacio() {
        let mut app = App::new(SessionId::from_u128(1));
        app.auto_manolo = Draw::Graphics;
        let b = screen(&mut app, 120, 40);
        assert_eq!(manolo_cells(&b, b.area), 0, "sin medios bloques");
        let spot = app.manolo_spot().expect("lugar para la imagen");
        // Arriba del panel, centrado en su ancho y con la celda de la hoja.
        assert_eq!(spot.area.y, 2);
        assert_eq!(spot.area.width, manolo::COLS);
        assert!(spot.area.x > 120 - panel::WIDTH);
        assert_eq!((spot.src.2, spot.src.3), (160, 113));
        assert!(app.manolo_shown);
        // Sin lugar, ni imagen ni temporizador.
        screen(&mut app, 90, 40);
        assert_eq!(app.manolo_spot(), None);
        assert_eq!(app.wait(), None);
    }

    #[test]
    fn tui_manolo_cambia_en_vivo() {
        let mut app = App::new(SessionId::from_u128(1));
        app.auto_manolo = Draw::Graphics;
        let set = |app: &mut App, v: &str| {
            app.on_server(ServerMsg::Config {
                entries: vec![ConfigEntry {
                    key: settings::TUI_MANOLO.into(),
                    value: v.into(),
                    default: "auto".into(),
                    about: String::new(),
                    label: None,
                    kind: None,
                }],
            });
        };
        set(&mut app, "apagado");
        let b = screen(&mut app, 120, 40);
        assert_eq!(manolo_cells(&b, b.area), 0);
        assert_eq!(app.manolo_spot(), None);
        assert!(!app.manolo_shown, "apagado: solo la piedra");
        set(&mut app, "bloques");
        let b = screen(&mut app, 120, 40);
        assert!(manolo_cells(&b, b.area) > 50);
        assert_eq!(app.manolo_spot(), None);
        set(&mut app, "auto");
        screen(&mut app, 120, 40);
        assert!(app.manolo_spot().is_some(), "auto vuelve a lo detectado");
    }

    #[test]
    fn los_pixeles_transparentes_llevan_el_fondo_del_tema() {
        for dark in [true, false] {
            let mut app = App::new(SessionId::from_u128(1));
            app.theme = Theme::new(dark, crate::tui::theme::Depth::True);
            let b = screen(&mut app, 120, 40);
            let bg = app.theme.bg();
            let cells: Vec<_> = b.content.iter().filter(|c| c.symbol() == "▀").collect();
            assert!(!cells.is_empty());
            // Los bordes del dibujo mezclan arte y fondo del tema; ninguno
            // queda con el negro de un píxel transparente.
            assert!(cells.iter().any(|c| c.bg == bg || c.fg == bg));
            assert!(cells.iter().all(|c| c.fg != c.bg || c.fg != bg));
            assert!(cells.iter().all(|c| matches!(c.fg, Color::Rgb(..))));
        }
    }

    /// `cargo test --release -p merlin bench_ -- --ignored --nocapture`
    #[test]
    #[ignore = "medición, no prueba"]
    #[allow(clippy::print_stderr)]
    fn bench_cuadro_de_manolo_en_bloques() {
        let app = App::new(SessionId::from_u128(1));
        let area = Rect::new(0, 0, manolo::COLS, manolo::ROWS);
        let mut buf = Buffer::empty(area);
        let n = 1_000;
        let t = std::time::Instant::now();
        for _ in 0..n {
            app.transcript
                .manolo
                .draw_blocks(area, std::hint::black_box(&mut buf), &app.theme);
        }
        let us = t.elapsed().as_secs_f64() * 1e6 / f64::from(n);
        eprintln!("cuadro de Manolo en bloques: {us:.1} µs (presupuesto 1 ms)");
        assert!(us < 1_000.0);
    }

    #[test]
    fn la_piedra_de_manolo_va_en_la_linea_de_estado() {
        use manolo_core::GemState;
        let started = Event::SessionStarted {
            protocol: 1,
            workspace: "/w".into(),
            provider: "gemini".into(),
            model: "m".into(),
            project: None,
            task: None,
            work_window: Some(1_000),
            window_clamped_from: None,
            role: None,
            parent: None,
        };
        let gem_cell = |app: &mut App| {
            let b = screen(app, 220, 8);
            let y = b.area.height - 1;
            b[(0, y)].clone()
        };
        let rgb = |st: GemState| {
            let [r, g, b] = st.rgb();
            Color::Rgb(r, g, b)
        };
        for detail in [Detail::Detailed, Detail::Simple] {
            let mut app = app_with(vec![started.clone()]);
            app.detail = detail;
            let c = gem_cell(&mut app);
            assert_eq!((c.symbol(), c.fg), ("◇", rgb(GemState::Idle)), "{detail:?}");
            // 600 de 1000 tokens: a medias; y pide permiso: azul.
            timed(
                &mut app,
                vec![
                    (1, responded(1, 600, 0, 10)),
                    (2, proposed(ToolCallId::new(1), Decision::Ask)),
                ],
            );
            let c = gem_cell(&mut app);
            assert_eq!(
                (c.symbol(), c.fg),
                ("◈", rgb(GemState::Waiting)),
                "{detail:?}"
            );
        }
        // Sin color (NO_COLOR) el estado va en palabras.
        let mut app = app_with(vec![started]);
        app.theme = Theme::new(true, super::super::theme::Depth::None);
        timed(
            &mut app,
            vec![(1, proposed(ToolCallId::new(1), Decision::Ask))],
        );
        let s = text_of(&screen(&mut app, 220, 8));
        let last = s.lines().last().unwrap_or_default();
        assert!(last.starts_with("◇ esperándote "), "{last}");
    }

    #[test]
    fn el_panel_avisa_donde_para_merlin() {
        let mut app = app_with(vec![Event::SessionStarted {
            protocol: 1,
            workspace: "/w".into(),
            provider: "gemini".into(),
            model: "m".into(),
            project: None,
            task: None,
            work_window: Some(200_000),
            window_clamped_from: None,
            role: None,
            parent: None,
        }]);
        let s = text_of(&screen(&mut app, 120, 30));
        assert!(s.contains("0 de 200,0k tokens"), "{s}");
        assert!(s.contains("al 85 % Merlin para y te pregunta"), "{s}");
    }

    #[test]
    fn el_cambio_de_modelo_se_anuncia_y_cambia_la_cabecera() {
        let mut app = app_with(vec![
            Event::SessionStarted {
                protocol: 1,
                workspace: "/w".into(),
                provider: "gemini".into(),
                model: "gemini-4-hydrogen".into(),
                project: None,
                task: None,
                work_window: None,
                window_clamped_from: None,
                role: None,
                parent: None,
            },
            Event::TurnStarted {
                turn: TurnId::new(1),
                prompt: "arregla".into(),
            },
            Event::ModelSwitched {
                turn: TurnId::new(1),
                from: "gemini/gemini-4-hydrogen".into(),
                to: "groq/openai/gpt-oss-120b".into(),
                reason: "gemini/gemini-4-hydrogen agotó su cuota".into(),
                until: None,
            },
        ]);
        let s = text_of(&screen(&mut app, 160, 30));
        assert!(
            s.contains("gemini/gemini-4-hydrogen → groq/openai/gpt-oss-120b"),
            "{s}"
        );
        assert!(s.contains("openai/gpt-oss-120b"), "{s}");
        assert!(
            !s.lines().take(2).any(|l| l.contains("gemini-4-hydrogen ")),
            "{s}"
        );
    }

    fn simple_tool(
        n: u32,
        name: &str,
        class: PermissionClass,
        args: &str,
        path: &str,
    ) -> [Event; 2] {
        let call = ToolCallId::new(n);
        [
            Event::ToolCallProposed {
                turn: TurnId::new(1),
                call,
                tool_use_id: format!("u{n}"),
                tool: name.into(),
                class,
                args_json: args.into(),
                paths: vec![path.into()],
                decision: Decision::Allow,
            },
            Event::ToolCallFinished {
                call,
                tool_use_id: format!("u{n}"),
                head: "ok".into(),
                artifact: None,
                total_bytes: 2,
                is_error: false,
            },
        ]
    }

    fn simple_app() -> App {
        let mut events = vec![Event::TurnStarted {
            turn: TurnId::new(1),
            prompt: "arregla".into(),
        }];
        for (n, p) in [(1, "a.rs"), (2, "b.rs"), (3, "c.rs")] {
            events.extend(simple_tool(n, "fs.read", PermissionClass::Read, "{}", p));
        }
        events.extend(simple_tool(
            4,
            "fs.write",
            PermissionClass::Write,
            r#"{"content":"x\ny"}"#,
            "src/auth.rs",
        ));
        events.extend(simple_tool(
            5,
            "shell",
            PermissionClass::Write,
            r#"{"command":"cargo test"}"#,
            "",
        ));
        let mut app = App::new(SessionId::from_u128(1));
        for f in frames(events) {
            app.on_server(ServerMsg::Event(f));
        }
        app
    }

    #[test]
    fn el_modo_simple_cuenta_con_frases_y_agrupa_las_lecturas() {
        let mut app = simple_app();
        assert_eq!(app.detail, Detail::Simple, "por defecto, simple");
        let s = text_of(&screen(&mut app, 99, 30));
        assert!(s.contains("✓ Leyó 3 archivos"), "{s}");
        assert!(!s.contains("a.rs"), "agrupadas: {s}");
        assert!(s.contains("✓ Creó src/auth.rs (+2 líneas)"), "{s}");
        assert!(s.contains("✓ Corrió: cargo test"), "{s}");
        assert!(!s.contains("fs.read") && !s.contains("[◦ read"), "{s}");
        // Tab recorre las tarjetas que se ven: el grupo cuenta como una.
        app.on_key(key(KeyCode::Tab));
        app.on_key(key(KeyCode::BackTab));
        app.on_key(key(KeyCode::BackTab));
        app.on_key(key(KeyCode::Enter));
        let s = text_of(&screen(&mut app, 99, 30));
        for p in ["✓ a.rs", "✓ b.rs", "✓ c.rs"] {
            assert!(s.contains(p), "{p}: {s}");
        }
        app.on_key(key(KeyCode::BackTab));
        assert_eq!(app.selected, Some(1), "el grupo es la primera tarjeta");
    }

    #[test]
    fn ctrl_d_cambia_al_detalle_en_vivo_y_lo_guarda() {
        let mut app = simple_app();
        screen(&mut app, 99, 30);
        assert_eq!(
            app.on_key(ctrl('d')),
            Some(Action::Send(ClientMsg::SetConfig {
                key: "tui-detail".into(),
                value: "detallado".into()
            }))
        );
        let s = text_of(&screen(&mut app, 99, 40));
        assert!(s.contains("✓ fs.read a.rs"), "{s}");
        assert!(s.contains("$ cargo test"), "{s}");
        // Se redibuja una vez y nada más.
        screen(&mut app, 99, 40);
        assert_eq!(app.laid_out(), 0);
        app.on_key(ctrl('d'));
        assert_eq!(app.detail, Detail::Simple);
    }

    #[test]
    fn una_tool_sin_frase_muestra_su_nombre() {
        let mut events = vec![Event::TurnStarted {
            turn: TurnId::new(1),
            prompt: "p".into(),
        }];
        events.extend(simple_tool(
            1,
            "jira.crear",
            PermissionClass::Write,
            "{}",
            "",
        ));
        let mut app = App::new(SessionId::from_u128(1));
        for f in frames(events) {
            app.on_server(ServerMsg::Event(f));
        }
        let s = text_of(&screen(&mut app, 99, 20));
        assert!(s.contains("✓ jira.crear"), "{s}");
    }

    fn asking(class: PermissionClass, tool: &str, args: &str) -> App {
        let mut app = App::new(SessionId::from_u128(1));
        let events = vec![
            Event::TurnStarted {
                turn: TurnId::new(1),
                prompt: "limpia".into(),
            },
            Event::ModelResponded {
                turn: TurnId::new(1),
                step: 1,
                content: vec![text("Hay archivos viejos en target que ocupan 3 GB.")],
                stop: StopReason::ToolUse,
                usage: Usage::default(),
                parts: None,
                latency_ms: None,
                ttft_ms: None,
                provider: None,
                model: None,
            },
            Event::ToolCallProposed {
                turn: TurnId::new(1),
                call: ToolCallId::new(1),
                tool_use_id: "u".into(),
                tool: tool.into(),
                class,
                args_json: args.into(),
                paths: vec![],
                decision: Decision::Ask,
            },
        ];
        for f in frames(events) {
            app.on_server(ServerMsg::Event(f));
        }
        app
    }

    #[test]
    fn la_ventana_de_permiso_dice_que_por_que_y_el_riesgo() {
        let mut app = asking(
            PermissionClass::Destructive,
            "shell.net",
            r#"{"command":"rm -rf target"}"#,
        );
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(s.contains("Merlin te pide permiso"), "{s}");
        assert!(
            s.contains("Quiere correr con internet: rm -rf target"),
            "{s}"
        );
        assert!(
            s.contains("⚠ Peligroso") && s.contains("con internet"),
            "{s}"
        );
        assert!(s.contains("Por qué"), "{s}");
        assert!(s.contains("Hay archivos viejos en target"), "{s}");
        assert!(
            s.contains("Lo técnico") && s.contains("shell.net $ rm -rf target"),
            "{s}"
        );
        assert!(
            s.contains("s  Sí, esta vez") && s.contains("e  Explícame más"),
            "{s}"
        );
        // La franja del turno sigue a la vista.
        assert!(s.lines().nth(1).is_some_and(|l| l.contains("Tú")), "{s}");
        // Escribiendo, la ventana se aparta.
        typed(&mut app, "x");
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(!s.contains("Merlin te pide permiso"), "{s}");
    }

    const PROPUESTA: &str = r#"{"criteria":["Exporta a CSV.","Con encabezados."],"scope":"solo CSV","questions":["¿Separador coma?"]}"#;

    #[test]
    fn la_propuesta_de_criterios_se_aprueba_corrige_o_salta() {
        let session = SessionId::from_u128(1);
        let call = ToolCallId::new(1);
        let mut app = asking(PermissionClass::Write, "criteria.propose", PROPUESTA);
        let s = text_of(&screen(&mut app, 100, 40));
        assert!(s.contains("Acordemos los criterios"), "{s}");
        assert!(s.contains("C1. Exporta a CSV."), "{s}");
        assert!(s.contains("C2. Con encabezados."), "{s}");
        assert!(
            s.contains("solo CSV") && s.contains("¿Separador coma?"),
            "{s}"
        );
        assert!(s.contains("s  Aprobar") && s.contains("x  Saltar"), "{s}");
        // `n` y `e` no responden: los criterios se aprueban, corrigen o saltan.
        assert_eq!(app.on_key(key(KeyCode::Char('n'))), None);
        app.input.take();
        assert_eq!(
            app.on_key(key(KeyCode::Char('s'))),
            Some(Action::Send(ClientMsg::Approve { session, call }))
        );
        // Corregir: el texto que se escribe le llega al agente.
        assert_eq!(app.on_key(key(KeyCode::Char('c'))), None);
        typed(&mut app, "falta el caso vacío");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Some(Action::Send(ClientMsg::Deny {
                session,
                call,
                note: Some("falta el caso vacío".into())
            }))
        );
        // Saltar, con el motivo.
        assert_eq!(app.on_key(key(KeyCode::Char('x'))), None);
        typed(&mut app, "arreglo chico");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Some(Action::Send(ClientMsg::SkipCriteria {
                session,
                call,
                reason: "arreglo chico".into()
            }))
        );
        // Esc suelta el modo: Enter vuelve a mandar un mensaje común.
        app.on_key(key(KeyCode::Char('x')));
        app.on_key(key(KeyCode::Esc));
        typed(&mut app, "hola");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Some(Action::Send(ClientMsg::SendMessage {
                session,
                text: "hola".into()
            }))
        );
    }

    #[test]
    fn s_aprueba_n_niega_y_e_pide_que_explique() {
        let session = SessionId::from_u128(1);
        let call = ToolCallId::new(1);
        let mut app = asking(
            PermissionClass::Write,
            "shell",
            r#"{"command":"cargo test"}"#,
        );
        assert_eq!(
            app.on_key(key(KeyCode::Char('s'))),
            Some(Action::Send(ClientMsg::Approve { session, call }))
        );
        assert_eq!(
            app.on_key(key(KeyCode::Char('n'))),
            Some(Action::Send(ClientMsg::Deny {
                session,
                call,
                note: None
            }))
        );
        assert_eq!(
            app.on_key(key(KeyCode::Char('e'))),
            Some(Action::Send(ClientMsg::Deny {
                session,
                call,
                note: Some(EXPLAIN.into())
            }))
        );
        // La negación con nota queda en la tarjeta.
        app.on_server(ServerMsg::Event(EventFrame {
            session,
            offset: Offset(10),
            ts: UnixMillis(10),
            kind: "ApprovalResolved".into(),
            payload: Event::ApprovalResolved {
                call,
                approved: false,
                note: Some(EXPLAIN.into()),
            }
            .encode()
            .expect("encode"),
        }));
        let s = text_of(&screen(&mut app, 99, 30));
        assert!(
            s.contains("No le diste permiso para correr: cargo test"),
            "{s}"
        );
        assert!(s.contains("Le dijiste: Explícame"), "{s}");
    }

    #[test]
    fn n_abre_una_sesion_nueva_en_el_proyecto_elegido_y_pasa_a_ella() {
        let mut app = detailed();
        app.on_server(ServerMsg::Sessions {
            sessions: vec![info(1, false), info(2, true)],
            overview: Some(Overview {
                max_agents: 3,
                ..Overview::default()
            }),
            tasks: vec![],
        });
        app.on_server(ServerMsg::Projects {
            projects: vec![Project {
                name: "pagos".into(),
                root: "/repos/pagos".into(),
            }],
        });
        app.on_key(ctrl('s'));
        let s = text_of(&screen(&mut app, 100, 30));
        assert!(s.contains("╭ Inicio"), "{s}");
        assert!(
            s.lines().next().is_some_and(|h| h.contains("4 Sesiones")),
            "{s}"
        );
        assert_eq!(
            app.on_key(key(KeyCode::Char('n'))),
            Some(Action::Send(ClientMsg::NewSession {
                workspace: "/repos/pagos".into(),
                model: None,
                project: None,
                task: None,
                issue: None,
                refine: None,
            }))
        );
        assert!(app.picker.is_none(), "el inicio se cierra");
        // Una respuesta que no es la nuestra no cambia nada.
        assert_eq!(app.take_switch(), None);
        app.on_server(ServerMsg::SessionCreated {
            session: SessionId::from_u128(9),
        });
        assert_eq!(app.take_switch(), Some(SessionId::from_u128(9)));
        assert_eq!(app.take_switch(), None);
    }

    #[test]
    fn numero_de_issue_y_n_abre_la_sesion_desde_el_issue() {
        assert_eq!(issue_number(" #12 "), Some(12));
        assert_eq!(issue_number("7"), Some(7));
        assert_eq!(issue_number("#0"), None);
        assert_eq!(issue_number("nuevo"), None);
        let r = refine_request(" #243 244 hijas #242 ").expect("lote");
        assert_eq!((r.issues, r.parent), (vec![243, 244], Some(242)));
        assert_eq!(refine_request("hijas"), None);
        assert_eq!(refine_request("arregla esto"), None);
        assert_eq!(refine_request(""), None);
        let mut app = detailed();
        app.on_server(ServerMsg::Sessions {
            sessions: vec![info(1, false)],
            overview: Some(Overview::default()),
            tasks: vec![],
        });
        app.on_server(ServerMsg::Projects {
            projects: vec![Project {
                name: "pagos".into(),
                root: "/repos/pagos".into(),
            }],
        });
        app.on_key(ctrl('s'));
        for c in "#12".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        let got = app.on_key(key(KeyCode::Char('n')));
        assert!(
            matches!(
                got,
                Some(Action::Send(ClientMsg::NewSession {
                    issue: Some(12),
                    ..
                }))
            ),
            "{got:?}"
        );
        assert!(app.input.is_empty(), "la caja queda limpia");
        // Con texto que no es un número, `n` escribe.
        app.on_key(ctrl('s'));
        for c in "hola".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        assert_eq!(app.on_key(key(KeyCode::Char('n'))), None);
        assert_eq!(app.input.text(), "holan");
    }

    fn finish(app: &mut App, state: TurnState) {
        let at = app.transcript.last_offset();
        let events = vec![
            Event::ModelResponded {
                turn: TurnId::new(1),
                step: 2,
                content: vec![text("Arreglé la autenticación y corrí los tests.")],
                stop: StopReason::EndTurn,
                usage: Usage::default(),
                parts: None,
                latency_ms: None,
                ttft_ms: None,
                provider: None,
                model: None,
            },
            Event::TurnFinished {
                turn: TurnId::new(1),
                state,
                usage: Usage::default(),
            },
        ];
        timed(
            app,
            events
                .into_iter()
                .enumerate()
                .map(|(i, e)| (at + 1_000 * (i as u64 + 1), e))
                .collect(),
        );
    }

    #[test]
    fn al_terminar_el_turno_un_resumen_cuenta_que_hizo_y_que_cambio() {
        let mut app = simple_app();
        // Una edición más sobre otro archivo.
        let events = simple_tool(
            6,
            "fs.edit",
            PermissionClass::Write,
            r#"{"old_string":"a","new_string":"b\nc"}"#,
            "src/main.rs",
        );
        let at = app.transcript.last_offset();
        timed(&mut app, events.into_iter().map(|e| (at, e)).collect());
        finish(&mut app, TurnState::Finished);
        let s = text_of(&screen(&mut app, 99, 60));
        assert!(s.contains(" ✓ Listo en"), "{s}");
        assert!(s.contains("2 archivos cambiados   1 paso"), "{s}");
        assert!(s.contains("Qué hizo Merlin"), "{s}");
        assert!(
            s.contains("│ Arreglé la autenticación y corrí los tests."),
            "{s}"
        );
        assert!(s.contains("Qué cambió"), "{s}");
        assert!(s.contains("✎ src/auth.rs  +2 −0"), "{s}");
        assert!(s.contains("✎ src/main.rs  +2 −1"), "{s}");
    }

    #[test]
    fn un_turno_cancelado_o_con_error_no_dice_listo() {
        let mut app = simple_app();
        finish(&mut app, TurnState::Cancelled);
        let s = text_of(&screen(&mut app, 99, 60));
        assert!(s.contains("⊘ Cancelado a los"), "{s}");
        assert!(!s.contains("Listo"), "{s}");
        let mut app = simple_app();
        finish(
            &mut app,
            TurnState::Failed(TurnFailure::Error("503".into())),
        );
        let s = text_of(&screen(&mut app, 99, 60));
        assert!(s.contains("✗ Falló a los") && s.contains("│ 503"), "{s}");
    }

    #[test]
    fn la_pestana_actividad_cuenta_la_sesion_paso_a_paso() {
        let mut app = simple_app();
        finish(&mut app, TurnState::Finished);
        assert_eq!(app.on_key(key(KeyCode::Char('2'))), None);
        let s = text_of(&screen(&mut app, 120, 30));
        let head = s.lines().next().unwrap_or_default();
        assert!(head.contains("2 Actividad"), "{head}");
        assert!(s.contains("a los") && s.contains("quién"), "{s}");
        for want in [
            "Tú           pediste: arregla",
            "Herramienta  Leyó a.rs",
            "Herramienta  Creó src/auth.rs (+2 líneas)",
            "Herramienta  Corrió: cargo test",
            "Merlin       pensó (paso 1)",
            "Merlin       terminó el turno",
        ] {
            assert!(s.contains(want), "{want}: {s}");
        }
        assert!(s.contains(" ✓"), "{s}");
        // En detallado, los nombres técnicos.
        app.detail = Detail::Detailed;
        let s = text_of(&screen(&mut app, 120, 30));
        assert!(s.contains("Herramienta  fs.read a.rs"), "{s}");
    }

    #[test]
    fn la_pestana_archivos_muestra_cada_archivo_y_su_diff() {
        let mut app = simple_app();
        app.on_key(key(KeyCode::Char('3')));
        let s = text_of(&screen(&mut app, 120, 30));
        assert!(s.contains("◦ a.rs") && s.contains("leído 1 vez"), "{s}");
        assert!(s.contains("✎ src/auth.rs  +2 −0  cambiado 1 vez"), "{s}");
        // ↓ hasta src/auth.rs (a.rs, b.rs, c.rs, src/auth.rs) y Enter: su diff.
        for _ in 0..3 {
            app.on_key(key(KeyCode::Down));
        }
        app.on_key(key(KeyCode::Enter));
        let s = text_of(&screen(&mut app, 120, 30));
        assert!(s.contains("+ x") && s.contains("+ y"), "{s}");
        app.on_key(key(KeyCode::Enter));
        let s = text_of(&screen(&mut app, 120, 30));
        assert!(!s.contains("+ x"), "{s}");
    }

    #[test]
    fn cambiar_de_pestana_no_pierde_la_posicion_de_cada_una() {
        let mut app = simple_app();
        app.on_key(key(KeyCode::Char('3')));
        app.on_key(key(KeyCode::Down));
        app.on_key(key(KeyCode::Char('1')));
        assert_eq!(app.tab, Tab::Conversation);
        app.on_key(key(KeyCode::Char('3')));
        assert_eq!(app.files_cursor, 1, "Archivos recuerda su cursor");
        // La 4 es el inicio; 1 vuelve a la conversación.
        assert_eq!(
            app.on_key(key(KeyCode::Char('4'))),
            Some(Action::Send(ClientMsg::ListProjects))
        );
        assert!(app.picker.is_some());
        app.on_key(key(KeyCode::Char('1')));
        assert!(app.picker.is_none());
        // Con texto en la caja, los números escriben.
        typed(&mut app, "x2");
        assert_eq!(app.input.text(), "x2");
        assert_eq!(app.tab, Tab::Conversation);
    }

    #[test]
    fn en_simple_la_franja_dice_que_merlin_piensa() {
        let mut app = App::new(SessionId::from_u128(1));
        for f in frames(vec![Event::TurnStarted {
            turn: TurnId::new(1),
            prompt: "p".into(),
        }]) {
            app.on_server(ServerMsg::Event(f));
        }
        let l = now_line(&mut app, 3_000);
        assert!(l.contains("Merlin está pensando"), "{l}");
    }
}
