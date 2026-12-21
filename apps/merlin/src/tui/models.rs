//! Elegir el modelo desde la TUI (HU #149, ADR-0020 enmienda 1): la lista
//! de modelos de cada proveedor dentro del panel `⌃O`. Escribir filtra,
//! `Enter` lo deja como modelo por defecto (lo usan las sesiones nuevas) o,
//! abierta con `m` (#259), como el de la sesión abierta, y `⌃R` pregunta de
//! nuevo a los proveedores. El catálogo lo guarda el daemon:
//! abrir la lista no toca la red.
//!
//! Aquí solo está el estado, sin I/O.

use super::theme::{Role, Theme};
use merlin_protocol::wire::ProviderModels;
use ratatui::crossterm::event::KeyCode;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

/// Lo que pide una tecla de la lista.
#[derive(Debug, PartialEq, Eq)]
pub enum Out {
    Nothing,
    /// Volver a las opciones.
    Back,
    /// Dejar `proveedor/modelo` como el modelo por defecto o el de la
    /// sesión, según para qué se abrió la lista.
    Choose(String),
    /// Preguntar de nuevo a todos los proveedores.
    Refresh,
}

/// Una fila: un proveedor (título) o uno de sus modelos.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Provider {
        name: String,
        problem: Option<String>,
    },
    Model {
        spec: String,
        ctx: Option<u32>,
    },
}

#[derive(Debug, Default)]
pub struct Models {
    providers: Vec<ProviderModels>,
    /// El modelo por defecto ahora (o el de la sesión), `proveedor/modelo`.
    current: String,
    /// Se elige el modelo de la sesión abierta, no el por defecto (#259).
    session: bool,
    filter: String,
    /// Índice entre los modelos visibles (no entre las filas).
    cursor: usize,
    /// Esperando la respuesta del daemon.
    loading: bool,
}

impl Models {
    pub fn loading() -> Self {
        Self {
            loading: true,
            ..Self::default()
        }
    }

    /// Para elegir el modelo de la sesión abierta (#259).
    pub fn loading_for_session() -> Self {
        Self {
            session: true,
            ..Self::loading()
        }
    }

    pub fn for_session(&self) -> bool {
        self.session
    }

    /// Llegó el catálogo; el cursor va al modelo actual.
    pub fn update(&mut self, providers: Vec<ProviderModels>, current: String) {
        self.providers = providers;
        self.current = current;
        self.loading = false;
        self.cursor = self
            .specs()
            .iter()
            .position(|s| *s == self.current)
            .unwrap_or(0);
    }

    fn rows(&self) -> Vec<Row> {
        let f = self.filter.to_lowercase();
        let mut out = Vec::new();
        for p in &self.providers {
            let models: Vec<Row> = p
                .models
                .iter()
                .map(|m| (format!("{}/{}", p.provider, m.id), m.ctx_window))
                .filter(|(spec, _)| f.is_empty() || spec.to_lowercase().contains(&f))
                .map(|(spec, ctx)| Row::Model { spec, ctx })
                .collect();
            // Con filtro, solo los proveedores que tienen algo.
            if !f.is_empty() && models.is_empty() {
                continue;
            }
            out.push(Row::Provider {
                name: p.provider.clone(),
                problem: p.problem.clone(),
            });
            out.extend(models);
        }
        out
    }

    fn specs(&self) -> Vec<String> {
        self.rows()
            .into_iter()
            .filter_map(|r| match r {
                Row::Model { spec, .. } => Some(spec),
                Row::Provider { .. } => None,
            })
            .collect()
    }

    pub fn on_key(&mut self, code: KeyCode, ctrl: bool) -> Out {
        let n = self.specs().len();
        match code {
            KeyCode::Char('r') if ctrl => {
                self.loading = true;
                return Out::Refresh;
            }
            KeyCode::Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.cursor = 0;
            }
            KeyCode::Esc => return Out::Back,
            KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down => self.cursor = (self.cursor + 1).min(n.saturating_sub(1)),
            KeyCode::Enter => {
                if let Some(spec) = self.specs().into_iter().nth(self.cursor) {
                    return Out::Choose(spec);
                }
            }
            KeyCode::Backspace => {
                self.filter.pop();
                self.cursor = 0;
            }
            KeyCode::Char(c) if !ctrl && !c.is_control() && self.filter.len() < 60 => {
                self.filter.push(c);
                self.cursor = 0;
            }
            _ => {}
        }
        Out::Nothing
    }

    pub fn lines(&self, width: u16, height: u16, th: &Theme) -> Vec<Line<'static>> {
        let inner = usize::from(width.saturating_sub(4));
        let mut head = vec![
            Line::from(vec![
                Span::styled(
                    if self.session {
                        "  Modelo de esta sesión  "
                    } else {
                        "  Modelo por defecto  "
                    },
                    th.base(),
                ),
                Span::styled(
                    if self.current.is_empty() {
                        "—".to_owned()
                    } else {
                        self.current.clone()
                    },
                    th.text(Role::You).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::styled(
                format!("  Buscar: {}▏", self.filter),
                if self.filter.is_empty() {
                    th.muted()
                } else {
                    th.base()
                },
            ),
            Line::default(),
        ];
        if self.loading {
            head.push(Line::styled("Preguntando a los proveedores…", th.muted()));
            return head;
        }
        let rows = self.rows();
        if rows.is_empty() {
            head.push(Line::styled("Ningún modelo coincide.", th.muted()));
            return head;
        }
        let mut out = Vec::with_capacity(rows.len());
        let mut model_i = 0;
        let mut cursor_row = 0;
        for r in rows {
            match r {
                Row::Provider { name, problem } => {
                    let mut spans =
                        vec![Span::styled(name, th.muted().add_modifier(Modifier::BOLD))];
                    if let Some(p) = problem {
                        let first = p.lines().next().unwrap_or_default().to_owned();
                        spans.push(Span::styled(format!("  {first}"), th.text(Role::Paused)));
                    }
                    out.push(Line::from(spans));
                }
                Row::Model { spec, ctx } => {
                    let here = model_i == self.cursor;
                    if here {
                        cursor_row = out.len();
                    }
                    model_i += 1;
                    let mark = if spec == self.current { "● " } else { "  " };
                    let style = if here {
                        th.text(Role::You).add_modifier(Modifier::BOLD)
                    } else {
                        th.base()
                    };
                    let ctx = ctx.map(window).unwrap_or_default();
                    let w = inner.saturating_sub(10);
                    let shown: String = spec.chars().take(w).collect();
                    out.push(Line::from(vec![
                        Span::styled(if here { "▸ " } else { "  " }, th.text(Role::You)),
                        Span::styled(mark, th.text(Role::You)),
                        Span::styled(format!("{shown:<w$}"), style),
                        Span::styled(format!("{ctx:>5}"), th.muted()),
                    ]));
                }
            }
        }
        let room = usize::from(height).saturating_sub(head.len()).max(1);
        let start = cursor_row
            .saturating_sub(room / 2)
            .min(out.len().saturating_sub(room));
        head.extend(out.into_iter().skip(start).take(room));
        head
    }

    pub fn hint(&self) -> String {
        format!(
            " escribe para buscar · ↑↓ elige · {} {} · ⌃R actualiza · {} vuelve ",
            super::keys::ENTER,
            if self.session {
                "lo usa en esta sesión"
            } else {
                "lo deja por defecto"
            },
            super::keys::ESC
        )
    }
}

/// 131072 → «131K», 1048576 → «1M».
fn window(tokens: u32) -> String {
    if tokens >= 1_000_000 {
        format!("{}M", tokens / 1_000_000)
    } else {
        format!("{}K", tokens / 1_000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_protocol::wire::ModelEntry;

    fn catalog() -> Vec<ProviderModels> {
        let p = |name: &str, ids: &[&str], problem: Option<&str>| ProviderModels {
            provider: name.into(),
            models: ids
                .iter()
                .map(|id| ModelEntry {
                    id: (*id).into(),
                    owner: None,
                    ctx_window: Some(131_072),
                })
                .collect(),
            fetched_at: Some(1),
            problem: problem.map(Into::into),
        };
        vec![
            p("gemini", &["gemini-4-hydrogen", "gemini-4-neon"], None),
            p("groq", &["openai/gpt-oss-120b", "qwen/qwen3.8-27b"], None),
            p("openai", &[], Some("no hay API key de openai")),
        ]
    }

    fn models() -> Models {
        let mut m = Models::loading();
        m.update(catalog(), "groq/openai/gpt-oss-120b".into());
        m
    }

    #[test]
    fn abre_en_el_actual_y_enter_lo_elige() {
        let mut m = models();
        assert_eq!(m.cursor, 2);
        m.on_key(KeyCode::Down, false);
        assert_eq!(
            m.on_key(KeyCode::Enter, false),
            Out::Choose("groq/qwen/qwen3.8-27b".into())
        );
    }

    #[test]
    fn escribir_filtra_y_esc_limpia_y_despues_vuelve() {
        let mut m = models();
        for c in "neon".chars() {
            m.on_key(KeyCode::Char(c), false);
        }
        assert_eq!(m.specs(), ["gemini/gemini-4-neon"]);
        assert_eq!(
            m.on_key(KeyCode::Enter, false),
            Out::Choose("gemini/gemini-4-neon".into())
        );
        assert_eq!(m.on_key(KeyCode::Esc, false), Out::Nothing);
        assert_eq!(m.specs().len(), 4);
        assert_eq!(m.on_key(KeyCode::Esc, false), Out::Back);
    }

    #[test]
    fn ctrl_r_pide_actualizar_y_espera() {
        let mut m = models();
        assert_eq!(m.on_key(KeyCode::Char('r'), true), Out::Refresh);
        let th = Theme::new(true, super::super::theme::Depth::None);
        let text: String = m
            .lines(60, 20, &th)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Preguntando"), "{text}");
    }

    #[test]
    fn dibuja_proveedores_problema_y_marca() {
        let m = models();
        let th = Theme::new(true, super::super::theme::Depth::None);
        let text: String = m
            .lines(60, 30, &th)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("openai  no hay API key de openai"), "{text}");
        assert!(text.contains("▸ ● groq/openai/gpt-oss-120b"), "{text}");
        assert!(text.contains("131K"), "{text}");
    }
}
