//! La convención git del proyecto desde la TUI (HU #63, ADR-0015): dentro
//! del panel `⌃O`, `p` muestra las plantillas listas con su ejemplo o deja
//! describirla para que el modelo la proponga. Se ve cómo queda y nada se
//! guarda sin `Enter`.
//!
//! Aquí solo está el estado, sin I/O: lo que toca la red o el disco sale
//! como [`Op`] y vuelve como [`Outcome`].

use super::render::wrap;
use super::theme::{Role, Theme};
use crate::init::{Sample, show};
use merlin_core::GitSection;
use merlin_domain::git_template::PRESETS;
use ratatui::crossterm::event::KeyCode;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Propose {
        workspace: PathBuf,
        text: String,
    },
    Save {
        workspace: PathBuf,
        section: GitSection,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Proposed(Result<GitSection, String>),
    Saved(Result<PathBuf, String>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Out {
    Nothing,
    Back,
    Run(Op),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    List,
    Describe(String),
    Busy(&'static str),
    Confirm(GitSection),
    Done(String),
    Failed(String),
}

#[derive(Debug)]
pub struct Profile {
    workspace: Option<PathBuf>,
    sample: Sample,
    /// En la lista: las plantillas y, al final, «describirla».
    cursor: usize,
    step: Step,
}

impl Profile {
    pub fn new(workspace: Option<PathBuf>) -> Self {
        Self {
            workspace,
            sample: Sample::fallback(),
            cursor: 0,
            step: Step::List,
        }
    }

    pub fn on_outcome(&mut self, o: Outcome) {
        self.step = match o {
            Outcome::Proposed(Ok(s)) => Step::Confirm(s),
            Outcome::Proposed(Err(e)) | Outcome::Saved(Err(e)) => Step::Failed(e),
            Outcome::Saved(Ok(p)) => Step::Done(format!(
                "Guardado en {}. merlin la usa desde la próxima rama.",
                p.display()
            )),
        };
    }

    pub fn on_key(&mut self, code: KeyCode) -> Out {
        let Some(ws) = self.workspace.clone() else {
            return if code == KeyCode::Esc {
                Out::Back
            } else {
                Out::Nothing
            };
        };
        match &mut self.step {
            Step::Busy(_) => {}
            Step::Done(_) | Step::Failed(_) => {
                if matches!(code, KeyCode::Esc | KeyCode::Enter) {
                    self.step = Step::List;
                }
            }
            Step::Describe(t) => match code {
                KeyCode::Esc => self.step = Step::List,
                KeyCode::Backspace => {
                    t.pop();
                }
                KeyCode::Char(c) if !c.is_control() && t.len() < 400 => t.push(c),
                KeyCode::Enter if !t.trim().is_empty() => {
                    let text = t.trim().to_owned();
                    self.step = Step::Busy("Pidiendo la propuesta al modelo…");
                    return Out::Run(Op::Propose {
                        workspace: ws,
                        text,
                    });
                }
                _ => {}
            },
            Step::Confirm(s) => match code {
                KeyCode::Esc => self.step = Step::List,
                KeyCode::Enter => {
                    let section = s.clone();
                    self.step = Step::Busy("Guardando…");
                    return Out::Run(Op::Save {
                        workspace: ws,
                        section,
                    });
                }
                _ => {}
            },
            Step::List => match code {
                KeyCode::Esc => return Out::Back,
                KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
                KeyCode::Down => self.cursor = (self.cursor + 1).min(PRESETS.len()),
                KeyCode::Char('d') => self.step = Step::Describe(String::new()),
                KeyCode::Enter => {
                    self.step = match PRESETS.get(self.cursor) {
                        Some(p) => Step::Confirm(GitSection::from_preset(p)),
                        None => Step::Describe(String::new()),
                    };
                }
                _ => {}
            },
        }
        Out::Nothing
    }

    pub fn lines(&self, width: u16, th: &Theme) -> Vec<Line<'static>> {
        let inner = usize::from(width.saturating_sub(4));
        let mut out = vec![Line::styled(
            "  Convención de ramas, commits y PR",
            th.base().add_modifier(Modifier::BOLD),
        )];
        out.push(Line::default());
        let Some(ws) = &self.workspace else {
            out.extend(wrap(
                "Abre una sesión dentro del repo para cambiar su convención (o usa `merlin init` en él).",
                inner,
                th.muted(),
            ));
            return out;
        };
        match &self.step {
            Step::List => {
                for (i, p) in PRESETS.iter().enumerate() {
                    let here = i == self.cursor;
                    let style = if here {
                        th.text(Role::You).add_modifier(Modifier::BOLD)
                    } else {
                        th.base()
                    };
                    out.push(Line::from(vec![
                        Span::styled(if here { "▸ " } else { "  " }, th.text(Role::You)),
                        Span::styled(p.name.to_owned(), style),
                    ]));
                    if let Some(e) = GitSection::from_preset(p)
                        .profile(ws)
                        .ok()
                        .and_then(|prof| {
                            prof.example_for(
                                &self.sample.user,
                                self.sample.issue,
                                &self.sample.title,
                                "modulo",
                            )
                            .ok()
                        })
                    {
                        out.push(Line::styled(format!("    {}", e.branch), th.muted()));
                        out.push(Line::styled(format!("    {}", e.pr_title), th.muted()));
                    }
                }
                let here = self.cursor == PRESETS.len();
                out.push(Line::from(vec![
                    Span::styled(if here { "▸ " } else { "  " }, th.text(Role::You)),
                    Span::styled(
                        "Describirla con tus palabras (la propone el modelo)",
                        if here {
                            th.text(Role::You).add_modifier(Modifier::BOLD)
                        } else {
                            th.base()
                        },
                    ),
                ]));
            }
            Step::Describe(t) => {
                out.extend(wrap(
                    "Describe tu convención, p. ej. «las ramas llevan PROJ- y el número del issue, después el tipo».",
                    inner,
                    th.muted(),
                ));
                out.push(Line::default());
                out.extend(wrap(&format!("{t}▏"), inner, th.text(Role::You)));
            }
            Step::Busy(m) => out.push(Line::styled((*m).to_owned(), th.muted())),
            Step::Confirm(s) => {
                for l in show(s, ws, &self.sample).lines() {
                    out.push(Line::styled(l.to_owned(), th.base()));
                }
                out.push(Line::default());
                out.extend(wrap(
                    &format!(
                        "Se guarda en {}/merlin.toml; el resto del archivo no cambia.",
                        ws.display()
                    ),
                    inner,
                    th.muted(),
                ));
            }
            Step::Done(m) => out.extend(wrap(m, inner, th.text(Role::You))),
            Step::Failed(m) => out.extend(wrap(m, inner, th.text(Role::Danger))),
        }
        out
    }

    pub fn hint(&self) -> String {
        let (enter, esc) = (super::keys::ENTER, super::keys::ESC);
        match &self.step {
            _ if self.workspace.is_none() => format!(" {esc} vuelve "),
            Step::List => {
                format!(" ↑↓ elige · {enter} ve cómo queda · d descríbela · {esc} vuelve ")
            }
            Step::Describe(_) => format!(" escribe · {enter} pide la propuesta · {esc} vuelve "),
            Step::Busy(_) => " un momento… ".into(),
            Step::Confirm(_) => format!(" {enter} guarda · {esc} vuelve sin guardar "),
            Step::Done(_) | Step::Failed(_) => format!(" {enter} vuelve "),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(p: &Profile) -> String {
        let th = Theme::new(true, super::super::theme::Depth::None);
        p.lines(80, &th)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn elegir_una_plantilla_muestra_como_queda_y_enter_la_guarda() {
        let dir = tempfile::tempdir().expect("tmp");
        let ws = dir.path().to_path_buf();
        let mut p = Profile::new(Some(ws.clone()));
        assert!(
            text(&p).contains("Conventional Commits sin usuario"),
            "{}",
            text(&p)
        );
        p.on_key(KeyCode::Down);
        assert_eq!(p.on_key(KeyCode::Enter), Out::Nothing);
        let t = text(&p);
        assert!(t.contains("rama    feat/42-exportar-facturas-a-csv"), "{t}");
        assert!(t.contains("[profile.git]"), "{t}");
        assert_eq!(
            p.on_key(KeyCode::Enter),
            Out::Run(Op::Save {
                workspace: ws.clone(),
                section: GitSection::from_preset(&PRESETS[1])
            })
        );
        p.on_outcome(Outcome::Saved(Ok(ws.join("merlin.toml"))));
        assert!(text(&p).contains("Guardado en"));
        p.on_key(KeyCode::Enter);
        assert_eq!(p.on_key(KeyCode::Esc), Out::Back);
    }

    #[test]
    fn describir_pide_la_propuesta_y_el_error_se_ve() {
        let dir = tempfile::tempdir().expect("tmp");
        let ws = dir.path().to_path_buf();
        let mut p = Profile::new(Some(ws.clone()));
        p.on_key(KeyCode::Char('d'));
        for c in "con PROJ".chars() {
            p.on_key(KeyCode::Char(c));
        }
        assert_eq!(
            p.on_key(KeyCode::Enter),
            Out::Run(Op::Propose {
                workspace: ws,
                text: "con PROJ".into()
            })
        );
        assert!(text(&p).contains("Pidiendo"));
        p.on_outcome(Outcome::Proposed(Err("sin key de groq".into())));
        assert!(text(&p).contains("sin key de groq"));
        p.on_key(KeyCode::Esc);
        assert!(text(&p).contains("Describirla"));
    }

    #[test]
    fn sin_sesion_en_un_repo_lo_dice() {
        let mut p = Profile::new(None);
        assert!(text(&p).contains("Abre una sesión"), "{}", text(&p));
        assert_eq!(p.on_key(KeyCode::Enter), Out::Nothing);
        assert_eq!(p.on_key(KeyCode::Esc), Out::Back);
    }
}
