//! El panel de configuración (`⌃O`, HU #123): las opciones globales que
//! manda el daemon, para cambiarlas sin salir de la TUI ni saberse
//! `merlin config set`. El daemon valida y guarda; aquí solo se elige.
//!
//! Lo que acepta cada opción viene en `ConfigEntry::kind`: una opción nueva
//! en el daemon aparece sola. Sin `kind` (daemon viejo) solo se escribe.

use super::editor::Editor;
use super::github::{self, Github};
use super::models::{self, Models};
use super::picker::clip;
use super::profile::{self, Profile};
use super::render::wrap;
use super::theme::{Role, Theme};
use merlin_domain::settings;
use merlin_protocol::wire::{ConfigEntry, ConfigKind};
use ratatui::crossterm::event::KeyCode;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// Ancho mínimo de la ventana; si la pantalla da, crece hasta [`MAX_WIDTH`].
pub const WIDTH: u16 = 60;
/// Ancho máximo: valores como `groq/openai/gpt-oss-120b` caben enteros.
pub const MAX_WIDTH: u16 = 100;

/// Lo que pide una tecla del panel.
#[derive(Debug, PartialEq, Eq)]
pub enum Out {
    Nothing,
    Close,
    /// Guardar `value` en `key` (el daemon responde `Config` o `Error`).
    Set {
        key: String,
        value: String,
    },
    /// Algo para el hilo de GitHub (llavero, red).
    Github(github::Op),
    /// Pedir el catálogo de modelos al daemon (responde `Models`).
    ListModels {
        refresh: bool,
    },
    /// Algo para la sección de la convención git (modelo, disco).
    Profile(profile::Op),
    /// Usar `proveedor/modelo` en la sesión abierta (#259); el panel se
    /// cierra y el cambio se ve en la conversación.
    SessionModel(String),
}

#[derive(Debug, Default)]
pub struct Options {
    pub entries: Vec<ConfigEntry>,
    cursor: usize,
    /// Escribiendo un número a mano (`Enter` en una opción numérica) o un
    /// texto (`Enter` en una de texto, que empieza con el valor actual).
    typing: Option<Editor>,
    /// Lo que se escribe es texto libre, no un número.
    text: bool,
    /// El último rechazo del daemon.
    pub error: Option<String>,
    /// La ventana que fija el `merlin.toml` del repo de la sesión, que
    /// manda sobre la global.
    pub repo_window: Option<u32>,
    /// La cuenta de GitHub (`g` abre su sección).
    pub github: Option<Github>,
    github_open: bool,
    /// La lista de modelos, abierta (`m`, o `Enter` en el modelo por
    /// defecto).
    pub models: Option<Models>,
    /// La convención git del repo de la sesión, abierta (`p`).
    pub profile: Option<Profile>,
    /// El repo de la sesión, si hay.
    workspace: Option<std::path::PathBuf>,
    /// El modelo de la sesión abierta (`proveedor/modelo`), si ya empezó:
    /// `m` lo cambia a él y no al por defecto (#259).
    session_model: Option<String>,
}

impl Options {
    pub fn new(repo_window: Option<u32>) -> Self {
        Self {
            repo_window,
            ..Self::default()
        }
    }

    /// Con el repo de la sesión (para su convención git).
    pub fn with_workspace(mut self, ws: Option<std::path::PathBuf>) -> Self {
        self.workspace = ws;
        self
    }

    /// Con el modelo de la sesión abierta: `m` elige el de ella.
    pub fn with_session_model(mut self, spec: Option<String>) -> Self {
        self.session_model = spec;
        self
    }

    /// El modelo que la lista marca como actual: el de la sesión si se abrió
    /// para ella; si no, `default`.
    pub fn current_model(&self, default: String) -> String {
        match (&self.models, &self.session_model) {
            (Some(m), Some(spec)) if m.for_session() => spec.clone(),
            _ => default,
        }
    }

    /// Con la fila de GitHub (la TUI pide su estado al abrir).
    pub fn with_github(mut self) -> Self {
        self.github = Some(Github::checking());
        self
    }

    /// Se está escribiendo el token: el pegado va ahí.
    pub fn pasting_token(&mut self) -> Option<&mut Github> {
        self.github
            .as_mut()
            .filter(|g| self.github_open && g.typing())
    }

    /// Llegó la configuración del daemon; el cursor se queda en su lugar.
    pub fn update(&mut self, entries: Vec<ConfigEntry>) {
        self.cursor = self.cursor.min(entries.len().saturating_sub(1));
        self.entries = entries;
    }

    pub fn on_key(&mut self, code: KeyCode) -> Out {
        self.on_key_mod(code, false)
    }

    /// Como [`Self::on_key`], sabiendo si se tiene `⌃` (la lista de modelos
    /// usa `⌃R`).
    pub fn on_key_mod(&mut self, code: KeyCode, ctrl: bool) -> Out {
        self.on_key_full(code, ctrl, false)
    }

    /// Como [`Options::on_key_mod`], con alt: el campo de texto acepta las
    /// teclas de la caja de mensaje (#212).
    pub fn on_key_full(&mut self, code: KeyCode, ctrl: bool, alt: bool) -> Out {
        if let Some(p) = &mut self.profile {
            return match p.on_key(code) {
                profile::Out::Nothing => Out::Nothing,
                profile::Out::Back => {
                    self.profile = None;
                    Out::Nothing
                }
                profile::Out::Run(op) => Out::Profile(op),
            };
        }
        if let Some(m) = &mut self.models {
            return match m.on_key(code, ctrl) {
                models::Out::Nothing => Out::Nothing,
                models::Out::Back => {
                    self.models = None;
                    Out::Nothing
                }
                models::Out::Refresh => Out::ListModels { refresh: true },
                models::Out::Choose(spec) if m.for_session() => {
                    self.models = None;
                    Out::SessionModel(spec)
                }
                models::Out::Choose(spec) => {
                    self.models = None;
                    match self
                        .entries
                        .iter()
                        .position(|e| e.key == settings::MODEL_DEFAULT)
                    {
                        Some(i) => {
                            self.cursor = i;
                            self.set(spec)
                        }
                        // Daemon sin la opción: igual se pide guardarla.
                        None => Out::Set {
                            key: settings::MODEL_DEFAULT.into(),
                            value: spec,
                        },
                    }
                }
            };
        }
        if self.github_open
            && let Some(g) = &mut self.github
        {
            return match g.on_key(code) {
                github::Out::Nothing => Out::Nothing,
                github::Out::Back => {
                    self.github_open = false;
                    Out::Nothing
                }
                github::Out::Run(op) => Out::Github(op),
            };
        }
        if let Some(t) = &mut self.typing {
            let len = t.text().chars().count();
            match code {
                KeyCode::Char('u') if ctrl => t.kill_line(),
                KeyCode::Char('w') if ctrl => t.kill_word(),
                KeyCode::Char('a') if ctrl => t.home(),
                KeyCode::Char('e') if ctrl => t.end(),
                KeyCode::Backspace if alt => t.kill_word(),
                KeyCode::Left | KeyCode::Char('b') if alt => t.word_left(),
                KeyCode::Right | KeyCode::Char('f') if alt => t.word_right(),
                KeyCode::Char(_) if ctrl => {}
                KeyCode::Char(c) if !self.text && c.is_ascii_digit() && len < 9 => t.insert(c),
                KeyCode::Char(c) if self.text && !c.is_control() && len < MAX_TEXT => {
                    t.insert(c);
                }
                KeyCode::Backspace => t.backspace(),
                KeyCode::Delete => t.delete(),
                KeyCode::Left => t.left(),
                KeyCode::Right => t.right(),
                KeyCode::Home => t.home(),
                KeyCode::End => t.end(),
                KeyCode::Enter => {
                    let typed = self.typing.take().map(|mut e| e.take()).unwrap_or_default();
                    // Un texto vacío vale: deja la opción sin elegir.
                    if !typed.is_empty() || self.text {
                        return self.set(typed.trim().to_owned());
                    }
                }
                KeyCode::Esc => self.typing = None,
                _ => {}
            }
            return Out::Nothing;
        }
        let n = self.entries.len();
        match code {
            KeyCode::Esc => return Out::Close,
            KeyCode::Char('g') if self.github.is_some() => self.github_open = true,
            KeyCode::Char('m') => return self.open_models(self.session_model.is_some()),
            KeyCode::Char('p') => self.profile = Some(Profile::new(self.workspace.clone())),
            KeyCode::Enter
                if self
                    .entries
                    .get(self.cursor)
                    .is_some_and(|e| e.key == settings::MODEL_DEFAULT) =>
            {
                return self.open_models(false);
            }
            KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down => self.cursor = (self.cursor + 1).min(n.saturating_sub(1)),
            KeyCode::Left | KeyCode::Right => {
                let forward = code == KeyCode::Right;
                if let Some(v) = self.entries.get(self.cursor).and_then(|e| step(e, forward)) {
                    return self.set(v);
                }
            }
            KeyCode::Enter => match self.entries.get(self.cursor).map(|e| &e.kind) {
                Some(Some(ConfigKind::Choice { .. })) => return self.on_key(KeyCode::Right),
                Some(Some(ConfigKind::Text { .. })) => {
                    self.text = true;
                    self.typing = self.entries.get(self.cursor).map(|e| {
                        let mut ed = Editor::default();
                        ed.set(&e.value);
                        ed
                    });
                }
                Some(_) => {
                    self.text = false;
                    self.typing = Some(Editor::default());
                }
                None => {}
            },
            _ => {}
        }
        Out::Nothing
    }

    fn open_models(&mut self, for_session: bool) -> Out {
        self.models = Some(if for_session {
            Models::loading_for_session()
        } else {
            Models::loading()
        });
        Out::ListModels { refresh: false }
    }

    /// Cambia el valor a la vista de una vez (sin esperar al daemon) y pide
    /// guardarlo. Si el daemon lo rechaza, la TUI vuelve a pedir la
    /// configuración y se ve el valor de antes.
    fn set(&mut self, value: String) -> Out {
        let Some(e) = self.entries.get_mut(self.cursor) else {
            return Out::Nothing;
        };
        self.error = None;
        e.value.clone_from(&value);
        Out::Set {
            key: e.key.clone(),
            value,
        }
    }

    /// Las líneas del panel. Si las opciones no caben en `height`, se ve
    /// una ventana alrededor del cursor y lo de abajo (descripción y error)
    /// siempre queda a la vista.
    pub fn lines(&self, width: u16, height: u16, th: &Theme) -> Vec<Line<'static>> {
        let inner = usize::from(width.saturating_sub(4));
        if let Some(p) = &self.profile {
            return p.lines(width, th);
        }
        if let Some(m) = &self.models {
            return m.lines(width, height, th);
        }
        if self.github_open
            && let Some(g) = &self.github
        {
            return g.lines(width, th);
        }
        let head: Vec<Line<'static>> = match &self.github {
            Some(g) => vec![
                Line::from(vec![
                    Span::styled("  GitHub   ", th.base()),
                    Span::styled(
                        g.summary(),
                        if g.connected() {
                            th.base()
                        } else {
                            th.text(Role::Paused)
                        },
                    ),
                    Span::styled("   g conecta", th.muted()),
                ]),
                Line::default(),
            ],
            None => Vec::new(),
        };
        if self.entries.is_empty() {
            return head
                .into_iter()
                .chain([Line::styled("Pidiendo la configuración…", th.muted())])
                .collect();
        }
        let names: Vec<String> = self.entries.iter().map(name).collect();
        // Marca, separación y flechas: `▸ ` + `   ` + `◂ ` … ` ▸`.
        let room = inner.saturating_sub(2 + 3 + 4);
        // Los nombres no se comen el valor (#212): los valores toman lo que
        // necesitan y los nombres, el resto (al menos 2/5 del ancho).
        let max_name = names.iter().map(|n| n.width()).max().unwrap_or(0);
        let max_value = self
            .entries
            .iter()
            .map(|e| shown(e).width())
            .max()
            .unwrap_or(0);
        let name_w = max_name
            .min(room.saturating_sub(max_value))
            .max(max_name.min(room * 2 / 5));
        let value_w = room.saturating_sub(name_w).max(4);
        let mut rows: Vec<Line<'static>> = Vec::new();
        for (i, (e, n)) in self.entries.iter().zip(&names).enumerate() {
            let here = i == self.cursor;
            let value = match (&self.typing, here) {
                (Some(t), true) => {
                    let (before, after) = t.parts();
                    let before = tail(before, value_w.saturating_sub(1));
                    let after = clip(after, value_w.saturating_sub(before.width() + 1).max(1));
                    format!("[ {before}▏{after}]")
                }
                (_, true) if e.kind.is_some() => format!("◂ {} ▸", clip(&shown(e), value_w)),
                _ => format!("  {}", clip(&shown(e), value_w)),
            };
            let n = clip(n, name_w);
            let pad = " ".repeat(name_w.saturating_sub(n.width()));
            let style = if here {
                th.text(Role::You).add_modifier(Modifier::BOLD)
            } else {
                th.base()
            };
            rows.push(Line::from(vec![
                Span::styled(if here { "▸ " } else { "  " }, th.text(Role::You)),
                Span::styled(format!("{n}{pad}   "), style),
                Span::styled(value, style),
            ]));
        }
        let mut lines: Vec<Line<'static>> = vec![Line::default()];
        if let Some(e) = self.entries.get(self.cursor) {
            lines.extend(wrap(&capitalized(&e.about), inner, th.muted()));
            if let Some(ConfigKind::Text { hint }) = &e.kind {
                lines.extend(wrap(&format!("Forma: {hint}"), inner, th.muted()));
                if e.value.chars().count() > SHOWN_TEXT {
                    lines.extend(wrap(&format!("Ahora: {}", e.value), inner, th.muted()));
                }
            }
            if e.value != e.default {
                lines.push(Line::styled(
                    format!("Por defecto: {}", grouped(&e.default)),
                    th.muted(),
                ));
            }
            if e.key == settings::WORK_WINDOW
                && let Some(n) = self.repo_window
            {
                lines.push(Line::default());
                lines.extend(wrap(
                    &format!(
                        "Este proyecto usa {}: manda el merlin.toml del repo, no este valor.",
                        grouped(&n.to_string())
                    ),
                    inner,
                    th.text(Role::Paused),
                ));
            }
        }
        if let Some(err) = &self.error {
            lines.push(Line::default());
            lines.extend(wrap(err, inner, th.text(Role::Danger)));
        }
        // Lo que queda para las opciones (al menos una).
        let room = usize::from(height)
            .saturating_sub(lines.len() + head.len())
            .max(1);
        let rows = window(rows, self.cursor, room, th);
        head.into_iter().chain(rows).chain(lines).collect()
    }

    /// Las teclas, para el borde de abajo.
    pub fn hint(&self) -> String {
        if let Some(p) = &self.profile {
            return p.hint();
        }
        if let Some(m) = &self.models {
            return m.hint();
        }
        if self.github_open
            && let Some(g) = &self.github
        {
            return g.hint();
        }
        if self.typing.is_some() {
            format!(
                " escribe {} · {} guarda · {} deja como estaba ",
                if self.text { "el valor" } else { "el número" },
                super::keys::ENTER,
                super::keys::ESC
            )
        } else {
            format!(
                " ↑↓ elige · ←→ cambia · {} escribe · m {} · p git{} · {} cierra ",
                super::keys::ENTER,
                if self.session_model.is_some() {
                    "modelo de la sesión"
                } else {
                    "modelo"
                },
                if self.github.is_some() {
                    " · g GitHub"
                } else {
                    ""
                },
                super::keys::ESC
            )
        }
    }
}

/// Las filas que caben en `room`, alrededor de `cursor`; las primera y
/// última visibles dicen cuántas quedan fuera.
fn window(rows: Vec<Line<'static>>, cursor: usize, room: usize, th: &Theme) -> Vec<Line<'static>> {
    let n = rows.len();
    if n <= room {
        return rows;
    }
    // Una línea arriba y otra abajo para avisar (si hay lugar).
    let marks = if room >= 3 { 2 } else { 0 };
    let shown = room - marks;
    let start = cursor.saturating_sub(shown / 2).min(n - shown);
    let mut out = Vec::with_capacity(room);
    if marks > 0 {
        out.push(more(start, "↑", th));
    }
    out.extend(rows.into_iter().skip(start).take(shown));
    if marks > 0 {
        out.push(more(n - start - shown, "↓", th));
    }
    out
}

fn more(n: usize, arrow: &str, th: &Theme) -> Line<'static> {
    if n == 0 {
        Line::default()
    } else {
        Line::styled(format!("  {arrow} {n} más"), th.muted())
    }
}

/// El valor siguiente (`forward`) o anterior; `None` si no hay o no se
/// sabe cuál es.
fn step(e: &ConfigEntry, forward: bool) -> Option<String> {
    match e.kind.as_ref()? {
        ConfigKind::Choice { values } => {
            let n = values.len();
            let at = values.iter().position(|v| *v == e.value).unwrap_or(0);
            let to = if forward {
                (at + 1) % n
            } else {
                (at + n - 1) % n
            };
            values.get(to).filter(|v| **v != e.value).cloned()
        }
        ConfigKind::Number { min, max, steps } => {
            let v: u64 = e.value.parse().unwrap_or(*min);
            let to = match (steps.is_empty(), forward) {
                (true, true) => v.saturating_add(1).min(*max),
                (true, false) => v.saturating_sub(1).max(*min),
                (false, true) => *steps.iter().find(|s| **s > v)?,
                (false, false) => *steps.iter().rev().find(|s| **s < v)?,
            };
            (to != v).then(|| to.to_string())
        }
        _ => None,
    }
}

/// El final de `s` que cabe en `room`: lo que se está escribiendo.
fn tail(s: &str, room: usize) -> String {
    if s.width() <= room {
        return s.to_owned();
    }
    let mut out: Vec<char> = Vec::new();
    let mut w = 1;
    for c in s.chars().rev() {
        let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if w + cw > room {
            break;
        }
        out.push(c);
        w += cw;
    }
    std::iter::once('…').chain(out.into_iter().rev()).collect()
}

fn name(e: &ConfigEntry) -> String {
    e.label.clone().unwrap_or_else(|| e.key.clone())
}

/// Largo de un texto que entra en el valor de una opción.
const MAX_TEXT: usize = 400;
/// Lo que se ve de un texto largo en la fila; entero va abajo.
const SHOWN_TEXT: usize = 24;

/// Los números largos con espacios de miles (`200 000`); un texto vacío,
/// «—»; uno largo, recortado.
fn shown(e: &ConfigEntry) -> String {
    if let Some(ConfigKind::Text { .. }) = &e.kind {
        if e.value.is_empty() {
            return "—".to_owned();
        }
        if e.value.chars().count() > SHOWN_TEXT {
            let cut: String = e.value.chars().take(SHOWN_TEXT - 1).collect();
            return format!("{cut}…");
        }
        return e.value.clone();
    }
    grouped(&e.value)
}

fn grouped(v: &str) -> String {
    if v.len() <= 4 || !v.bytes().all(|b| b.is_ascii_digit()) {
        return v.to_owned();
    }
    let mut out = String::new();
    for (i, c) in v.chars().enumerate() {
        if i > 0 && (v.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(key: &str, value: &str, kind: Option<ConfigKind>) -> ConfigEntry {
        ConfigEntry {
            key: key.into(),
            value: value.into(),
            default: value.into(),
            about: "qué hace".into(),
            label: None,
            kind,
        }
    }

    fn number(min: u64, max: u64, steps: &[u64]) -> Option<ConfigKind> {
        Some(ConfigKind::Number {
            min,
            max,
            steps: steps.to_vec(),
        })
    }

    #[test]
    fn los_numeros_avanzan_de_uno_o_por_valores_redondos() {
        let agents = entry("max-agents", "3", number(1, 32, &[]));
        assert_eq!(step(&agents, true).as_deref(), Some("4"));
        assert_eq!(step(&agents, false).as_deref(), Some("2"));
        assert_eq!(step(&entry("a", "32", number(1, 32, &[])), true), None);
        assert_eq!(step(&entry("a", "1", number(1, 32, &[])), false), None);

        let w = number(8_000, 10_000_000, &[8_000, 128_000, 200_000, 1_000_000]);
        assert_eq!(
            step(&entry("w", "200000", w.clone()), true).as_deref(),
            Some("1000000")
        );
        assert_eq!(
            step(&entry("w", "150000", w.clone()), false).as_deref(),
            Some("128000")
        );
        assert_eq!(step(&entry("w", "8000", w), false), None);
    }

    #[test]
    fn las_listas_dan_la_vuelta() {
        let theme = |v| {
            entry(
                "theme",
                v,
                Some(ConfigKind::Choice {
                    values: vec!["auto".into(), "oscuro".into(), "claro".into()],
                }),
            )
        };
        assert_eq!(step(&theme("auto"), true).as_deref(), Some("oscuro"));
        assert_eq!(step(&theme("claro"), true).as_deref(), Some("auto"));
        assert_eq!(step(&theme("auto"), false).as_deref(), Some("claro"));
        // Sin `kind` (daemon viejo) no hay a dónde ir.
        assert_eq!(step(&entry("x", "1", None), true), None);
    }

    #[test]
    fn escribir_un_numero_lo_guarda_y_esc_lo_descarta() {
        let mut o = Options::new(None);
        o.update(vec![entry(
            "work-window",
            "200000",
            number(8_000, 10_000_000, &[]),
        )]);
        assert_eq!(o.on_key(KeyCode::Enter), Out::Nothing);
        for c in "64000".chars() {
            o.on_key(KeyCode::Char(c));
        }
        o.on_key(KeyCode::Char('x'));
        assert_eq!(
            o.on_key(KeyCode::Enter),
            Out::Set {
                key: "work-window".into(),
                value: "64000".into()
            }
        );
        assert_eq!(o.entries[0].value, "64000");

        o.on_key(KeyCode::Enter);
        o.on_key(KeyCode::Char('9'));
        assert_eq!(o.on_key(KeyCode::Esc), Out::Nothing, "Esc suelta el número");
        assert_eq!(o.entries[0].value, "64000");
        assert_eq!(o.on_key(KeyCode::Esc), Out::Close);
    }

    #[test]
    fn un_texto_se_edita_desde_su_valor_y_vacio_vale() {
        let text = Some(ConfigKind::Text {
            hint: "proveedor/modelo".into(),
        });
        let mut o = Options::new(None);
        o.update(vec![entry("melba.route.high", "gemini/a", text.clone())]);
        // ←→ no cambian un texto.
        assert_eq!(o.on_key(KeyCode::Right), Out::Nothing);
        o.on_key(KeyCode::Enter);
        o.on_key(KeyCode::Backspace);
        for c in "b-2".chars() {
            o.on_key(KeyCode::Char(c));
        }
        assert_eq!(
            o.on_key(KeyCode::Enter),
            Out::Set {
                key: "melba.route.high".into(),
                value: "gemini/b-2".into()
            }
        );
        o.on_key(KeyCode::Enter);
        for _ in 0..20 {
            o.on_key(KeyCode::Backspace);
        }
        assert_eq!(
            o.on_key(KeyCode::Enter),
            Out::Set {
                key: "melba.route.high".into(),
                value: String::new()
            }
        );
        assert_eq!(shown(&o.entries[0]), "—");
        let long = entry("melba.risk.paths", &"x".repeat(40), text);
        assert_eq!(shown(&long).chars().count(), SHOWN_TEXT);
    }

    #[test]
    fn muchas_opciones_se_desplazan_con_el_cursor() {
        let th = Theme::new(true, super::super::theme::Depth::None);
        let mut o = Options::new(None);
        o.update(
            (0..14)
                .map(|i| entry(&format!("op{i}"), "1", number(1, 9, &[])))
                .collect(),
        );
        let text = |o: &Options| -> Vec<String> {
            o.lines(60, 10, &th)
                .iter()
                .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
                .collect()
        };
        let t = text(&o);
        assert_eq!(t.len(), 10, "{t:?}");
        assert!(t.iter().any(|l| l.contains("▸ op0")), "{t:?}");
        assert!(
            t.iter().any(|l| l.contains("↓") && l.contains("más")),
            "{t:?}"
        );
        assert!(
            t.iter().any(|l| l.contains("Qué hace")),
            "la descripción se ve"
        );
        for _ in 0..13 {
            o.on_key(KeyCode::Down);
        }
        let t = text(&o);
        assert!(t.iter().any(|l| l.contains("▸ op13")), "{t:?}");
        assert!(t.iter().any(|l| l.contains("↑")), "{t:?}");
    }

    #[test]
    fn miles_con_espacio() {
        assert_eq!(grouped("200000"), "200 000");
        assert_eq!(grouped("10000000"), "10 000 000");
        assert_eq!(grouped("8000"), "8000");
        assert_eq!(grouped("auto"), "auto");
    }
    #[test]
    fn los_precios_son_filas_del_panel_y_guardar_manda_la_version_nueva() {
        let text = Some(ConfigKind::Text {
            hint: "p. ej. 1,5 7,5 0,075".into(),
        });
        let mut base = entry(
            "price:gemini/gemini-4-hydrogen",
            "1,5 7,5 0,075 1,5",
            text.clone(),
        );
        base.label = Some("Precio · gemini/gemini-4-hydrogen".into());
        let mut missing = entry("price:gemini/nuevo", "", text);
        missing.label = Some("Precio · gemini/nuevo (sin precio)".into());
        let mut o = Options::new(None);
        o.update(vec![base, missing]);
        let th = Theme::default();
        let all: String = o
            .lines(MAX_WIDTH, 30, &th)
            .iter()
            .map(|l| l.to_string() + "\n")
            .collect();
        assert!(all.contains("Precio · gemini/gemini-4-hydrogen"), "{all}");
        assert!(all.contains("1,5 7,5 0,075 1,5"), "{all}");
        assert!(all.contains("(sin precio)"), "{all}");
        // El que no tiene precio: se escribe y se manda con su clave.
        o.on_key(KeyCode::Down);
        o.on_key(KeyCode::Enter);
        for c in "2 8".chars() {
            o.on_key(KeyCode::Char(c));
        }
        assert_eq!(
            o.on_key(KeyCode::Enter),
            Out::Set {
                key: "price:gemini/nuevo".into(),
                value: "2 8".into()
            }
        );
    }

    #[test]
    fn los_valores_se_ven_enteros_aunque_las_etiquetas_sean_largas() {
        // #212: con etiquetas de precio largas, el modelo salía como «gro».
        let text = Some(ConfigKind::Text {
            hint: "proveedor/modelo".into(),
        });
        let mut model = entry(
            settings::MODEL_DEFAULT,
            "groq/openai/gpt-oss-120b",
            text.clone(),
        );
        model.label = Some("Modelo por defecto".into());
        let mut price = entry("price:x", "", text);
        price.label = Some("Precio · openrouter/nvidia/nemotron-3.5-lightning:free".into());
        let mut o = Options::new(None);
        o.update(vec![model, price]);
        let th = Theme::default();
        let all: String = o
            .lines(WIDTH, 30, &th)
            .iter()
            .map(|l| l.to_string() + "\n")
            .collect();
        assert!(all.contains("groq/openai/gpt-oss-120b"), "{all}");
        // La etiqueta larga se recorta al final, con «…».
        assert!(all.contains("Precio · openrouter/"), "{all}");
        assert!(all.contains('…'), "{all}");
        for l in o.lines(WIDTH, 30, &th) {
            assert!(l.width() <= usize::from(WIDTH - 4), "{l}");
        }
    }

    #[test]
    fn el_campo_de_texto_acepta_las_teclas_de_la_caja() {
        // #212: ⌃U escribía una «u».
        let text = Some(ConfigKind::Text {
            hint: "proveedor/modelo".into(),
        });
        let mut o = Options::new(None);
        o.update(vec![entry("price:x", "groq/openai/gpt-oss-120b", text)]);
        o.on_key(KeyCode::Enter);
        o.on_key_full(KeyCode::Char('u'), true, false);
        for c in "uno dos".chars() {
            o.on_key(KeyCode::Char(c));
        }
        // alt-← al principio de «dos», ⌃W borra «uno ».
        o.on_key_full(KeyCode::Left, false, true);
        o.on_key_full(KeyCode::Char('w'), true, false);
        o.on_key_full(KeyCode::Right, false, true);
        o.on_key(KeyCode::Char('!'));
        assert_eq!(
            o.on_key(KeyCode::Enter),
            Out::Set {
                key: "price:x".into(),
                value: "dos!".into()
            }
        );
    }
}
