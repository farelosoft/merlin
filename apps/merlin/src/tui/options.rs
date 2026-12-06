//! El panel de configuración (`⌃O`, HU #123): las opciones globales que
//! manda el daemon, para cambiarlas sin salir de la TUI ni saberse
//! `merlin config set`. El daemon valida y guarda; aquí solo se elige.
//!
//! Lo que acepta cada opción viene en `ConfigEntry::kind`: una opción nueva
//! en el daemon aparece sola. Sin `kind` (daemon viejo) solo se escribe.

use super::render::wrap;
use super::theme::{Role, Theme};
use merlin_domain::settings;
use merlin_protocol::wire::{ConfigEntry, ConfigKind};
use ratatui::crossterm::event::KeyCode;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

/// Ancho de la ventana.
pub const WIDTH: u16 = 60;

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
}

#[derive(Debug, Default)]
pub struct Options {
    pub entries: Vec<ConfigEntry>,
    cursor: usize,
    /// Escribiendo un número a mano (`Enter` en una opción numérica).
    typing: Option<String>,
    /// El último rechazo del daemon.
    pub error: Option<String>,
    /// La ventana que fija el `merlin.toml` del repo de la sesión, que
    /// manda sobre la global.
    pub repo_window: Option<u32>,
}

impl Options {
    pub fn new(repo_window: Option<u32>) -> Self {
        Self {
            repo_window,
            ..Self::default()
        }
    }

    /// Llegó la configuración del daemon; el cursor se queda en su lugar.
    pub fn update(&mut self, entries: Vec<ConfigEntry>) {
        self.cursor = self.cursor.min(entries.len().saturating_sub(1));
        self.entries = entries;
    }

    pub fn on_key(&mut self, code: KeyCode) -> Out {
        if let Some(t) = &mut self.typing {
            match code {
                KeyCode::Char(c) if c.is_ascii_digit() && t.len() < 9 => t.push(c),
                KeyCode::Backspace => {
                    t.pop();
                }
                KeyCode::Enter => {
                    let typed = self.typing.take().unwrap_or_default();
                    if !typed.is_empty() {
                        return self.set(typed);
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
                Some(_) => self.typing = Some(String::new()),
                None => {}
            },
            _ => {}
        }
        Out::Nothing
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

    pub fn lines(&self, width: u16, th: &Theme) -> Vec<Line<'static>> {
        let inner = usize::from(width.saturating_sub(4));
        if self.entries.is_empty() {
            return vec![Line::styled("Pidiendo la configuración…", th.muted())];
        }
        let names: Vec<String> = self.entries.iter().map(name).collect();
        let name_w = names.iter().map(|n| n.chars().count()).max().unwrap_or(0);
        let mut lines: Vec<Line<'static>> = Vec::new();
        for (i, (e, n)) in self.entries.iter().zip(&names).enumerate() {
            let here = i == self.cursor;
            let value = match (&self.typing, here) {
                (Some(t), true) => format!("[ {t}▏]"),
                (_, true) if e.kind.is_some() => format!("◂ {} ▸", shown(e)),
                _ => format!("  {}", shown(e)),
            };
            let style = if here {
                th.text(Role::You).add_modifier(Modifier::BOLD)
            } else {
                th.base()
            };
            lines.push(Line::from(vec![
                Span::styled(if here { "▸ " } else { "  " }, th.text(Role::You)),
                Span::styled(format!("{n:<name_w$}   "), style),
                Span::styled(value, style),
            ]));
        }
        lines.push(Line::default());
        if let Some(e) = self.entries.get(self.cursor) {
            lines.extend(wrap(&capitalized(&e.about), inner, th.muted()));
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
        lines
    }

    /// Las teclas, para el borde de abajo.
    pub fn hint(&self) -> String {
        if self.typing.is_some() {
            format!(
                " escribe el número · {} guarda · {} deja como estaba ",
                super::keys::ENTER,
                super::keys::ESC
            )
        } else {
            format!(
                " ↑↓ elige · ←→ cambia · {} escribe · {} cierra ",
                super::keys::ENTER,
                super::keys::ESC
            )
        }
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

fn name(e: &ConfigEntry) -> String {
    e.label.clone().unwrap_or_else(|| e.key.clone())
}

/// Los números largos con espacios de miles: `200 000`.
fn shown(e: &ConfigEntry) -> String {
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
    fn miles_con_espacio() {
        assert_eq!(grouped("200000"), "200 000");
        assert_eq!(grouped("10000000"), "10 000 000");
        assert_eq!(grouped("8000"), "8000");
        assert_eq!(grouped("auto"), "auto");
    }
}
