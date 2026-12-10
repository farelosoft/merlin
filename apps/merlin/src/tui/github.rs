//! Conectar GitHub desde la TUI (HU #163, ADR-0021): la misma conexión que
//! `merlin github connect`, dentro del panel `⌃O`. Importar el token de `gh`
//! o pegar uno; se comprueba con GitHub antes de guardarlo en el llavero.
//!
//! Aquí solo está el estado del diálogo, sin I/O: lo que hay que hacer
//! (llavero, red, `gh`) sale como [`Op`], lo corre un hilo del bucle y su
//! resultado vuelve como [`Outcome`]. El token nunca pasa por el daemon.

use super::render::wrap;
use super::theme::{Role, Theme};
use ratatui::crossterm::event::KeyCode;
use ratatui::text::Line;

/// Lo que el bucle hace fuera del hilo de la pantalla.
#[derive(Clone, PartialEq, Eq)]
pub enum Op {
    /// ¿Hay token, de quién es y hay sesión de `gh` para importar?
    Status,
    /// Importar el token de `gh auth token`.
    ImportGh,
    /// Comprobar el token pegado y guardarlo.
    Store(String),
}

impl std::fmt::Debug for Op {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Status => f.write_str("Status"),
            Self::ImportGh => f.write_str("ImportGh"),
            Self::Store(_) => f.write_str("Store(***)"),
        }
    }
}

/// El resultado de un [`Op`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Status {
        /// «fabio (llavero)», si hay token y GitHub lo acepta.
        account: Option<String>,
        /// Por qué no hay cuenta (sin token, o GitHub no lo aceptó).
        problem: Option<String>,
        /// `gh` tiene sesión y se puede importar su token.
        gh: bool,
    },
    Connected {
        login: String,
        /// Un aviso sobre los permisos del token.
        warning: Option<String>,
    },
    Failed(String),
}

#[derive(Clone, PartialEq, Eq)]
enum Step {
    /// Esperando el resultado de un [`Op`].
    Busy(&'static str),
    /// Las opciones: importar de `gh` (si hay) o pegar.
    Choose,
    /// Escribiendo o pegando el token; no se ve.
    Typing(String),
}

impl std::fmt::Debug for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy(w) => write!(f, "Busy({w:?})"),
            Self::Choose => f.write_str("Choose"),
            Self::Typing(_) => f.write_str("Typing(***)"),
        }
    }
}

/// La sección de GitHub del panel de configuración.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Github {
    step: Step,
    account: Option<String>,
    problem: Option<String>,
    gh: bool,
    /// Lo último que pasó (conectado, o el error), para mostrarlo.
    note: Option<(bool, String)>,
}

/// Lo que pide una tecla.
#[derive(Debug, PartialEq, Eq)]
pub enum Out {
    Nothing,
    /// Volver a la lista de opciones.
    Back,
    Run(Op),
}

const MAX_TOKEN: usize = 255;

impl Github {
    /// Recién abierto: pidiendo el estado.
    pub fn checking() -> Self {
        Self {
            step: Step::Busy("Mirando si hay una cuenta conectada…"),
            account: None,
            problem: None,
            gh: false,
            note: None,
        }
    }

    /// La línea corta de la lista de opciones.
    pub fn summary(&self) -> String {
        match (&self.step, &self.account) {
            (Step::Busy(_), None) => "…".into(),
            (_, Some(a)) => a.clone(),
            (_, None) => "sin conectar".into(),
        }
    }

    pub fn connected(&self) -> bool {
        self.account.is_some()
    }

    /// Escribiendo el token: el pegado va aquí y no a la caja.
    pub fn typing(&self) -> bool {
        matches!(self.step, Step::Typing(_))
    }

    pub fn on_outcome(&mut self, out: Outcome) {
        match out {
            Outcome::Status {
                account,
                problem,
                gh,
            } => {
                self.account = account;
                self.problem = problem;
                self.gh = gh;
            }
            Outcome::Connected { login, warning } => {
                self.account = Some(format!("{login} (llavero)"));
                self.problem = None;
                let mut msg = format!("Conectado como {login}.");
                if let Some(w) = warning {
                    msg.push(' ');
                    msg.push_str(&w);
                }
                self.note = Some((true, msg));
            }
            Outcome::Failed(e) => self.note = Some((false, e)),
        }
        if matches!(self.step, Step::Busy(_)) {
            self.step = Step::Choose;
        }
    }

    pub fn on_paste(&mut self, text: &str) {
        if let Step::Typing(t) = &mut self.step {
            for c in text.chars().filter(|c| !c.is_whitespace()) {
                if t.len() < MAX_TOKEN {
                    t.push(c);
                }
            }
        }
    }

    pub fn on_key(&mut self, code: KeyCode) -> Out {
        match &mut self.step {
            Step::Busy(_) => {
                if code == KeyCode::Esc {
                    return Out::Back;
                }
            }
            Step::Typing(t) => match code {
                KeyCode::Char(c) if !c.is_whitespace() && t.len() < MAX_TOKEN => t.push(c),
                KeyCode::Backspace => {
                    t.pop();
                }
                KeyCode::Enter if !t.is_empty() => {
                    let token = std::mem::take(t);
                    self.note = None;
                    self.step = Step::Busy("Comprobando el token con GitHub…");
                    return Out::Run(Op::Store(token));
                }
                KeyCode::Esc => self.step = Step::Choose,
                _ => {}
            },
            Step::Choose => match code {
                KeyCode::Esc => return Out::Back,
                KeyCode::Enter if self.gh => {
                    self.note = None;
                    self.step = Step::Busy("Importando el token de gh…");
                    return Out::Run(Op::ImportGh);
                }
                KeyCode::Enter | KeyCode::Char('p') => {
                    self.note = None;
                    self.step = Step::Typing(String::new());
                }
                _ => {}
            },
        }
        Out::Nothing
    }

    pub fn lines(&self, width: u16, th: &Theme) -> Vec<Line<'static>> {
        let inner = usize::from(width.saturating_sub(4));
        let mut lines = Vec::new();
        let state = match &self.account {
            Some(a) => format!("Conectado como {a}."),
            None => "Sin conectar.".to_owned(),
        };
        lines.extend(wrap(&state, inner, th.text(Role::You)));
        if let Some(p) = self.problem.as_ref().filter(|_| self.account.is_none()) {
            lines.extend(wrap(p, inner, th.muted()));
        }
        lines.push(Line::default());
        match &self.step {
            Step::Busy(what) => lines.push(Line::styled((*what).to_owned(), th.muted())),
            Step::Choose => {
                let again = if self.connected() { " otra vez" } else { "" };
                if self.gh {
                    lines.extend(wrap(
                        &format!(
                            "Encontré tu sesión de `gh`. {} importa su token{again}; p pega otro.",
                            super::keys::ENTER
                        ),
                        inner,
                        th.base(),
                    ));
                } else {
                    lines.extend(wrap(
                        &format!("{} pega un token.", super::keys::ENTER),
                        inner,
                        th.base(),
                    ));
                }
                lines.push(Line::default());
                lines.extend(wrap(
                    "Un fine-grained token se crea en github.com/settings/personal-access-tokens, \
                     con acceso a tus repos y permisos de lectura y escritura en Contents, \
                     Pull requests, Issues y Actions.",
                    inner,
                    th.muted(),
                ));
            }
            Step::Typing(t) => {
                let dots = "•".repeat(t.chars().count().min(inner.saturating_sub(12)));
                lines.push(Line::styled(format!("Token: {dots}▏"), th.text(Role::You)));
                lines.extend(wrap(
                    "Pégalo o escríbelo; no se ve. Se comprueba con GitHub y se guarda en el llavero, nunca en merlin.db.",
                    inner,
                    th.muted(),
                ));
            }
        }
        if let Some((ok, msg)) = &self.note {
            lines.push(Line::default());
            let role = if *ok { Role::Merlin } else { Role::Danger };
            lines.extend(wrap(msg, inner, th.text(role)));
        }
        lines
    }

    pub fn hint(&self) -> String {
        use super::keys::{ENTER, ESC};
        match self.step {
            Step::Busy(_) => format!(" {ESC} vuelve "),
            Step::Typing(_) => format!(" {ENTER} comprueba y guarda · {ESC} deja como estaba "),
            Step::Choose if self.gh => format!(" {ENTER} importa de gh · p pega · {ESC} vuelve "),
            Step::Choose => format!(" {ENTER} pega un token · {ESC} vuelve "),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(gh: bool) -> Github {
        let mut g = Github::checking();
        g.on_outcome(Outcome::Status {
            account: None,
            problem: Some("no hay token de GitHub".into()),
            gh,
        });
        g
    }

    fn text(g: &Github) -> String {
        g.lines(60, &Theme::default())
            .iter()
            .map(|l| l.to_string() + "\n")
            .collect()
    }

    #[test]
    fn con_gh_enter_importa_y_p_pega() {
        let mut g = ready(true);
        assert_eq!(g.summary(), "sin conectar");
        assert!(text(&g).contains("sesión de `gh`"), "{}", text(&g));
        assert_eq!(g.on_key(KeyCode::Enter), Out::Run(Op::ImportGh));
        assert!(text(&g).contains("Importando"));
        g.on_outcome(Outcome::Connected {
            login: "fabio".into(),
            warning: None,
        });
        assert!(g.connected());
        assert_eq!(g.summary(), "fabio (llavero)");
        assert!(text(&g).contains("Conectado como fabio."));
        assert_eq!(g.on_key(KeyCode::Char('p')), Out::Nothing);
        assert!(g.typing());
    }

    #[test]
    fn el_token_pegado_no_se_ve_y_se_manda_al_guardar() {
        let mut g = ready(false);
        assert_eq!(g.on_key(KeyCode::Enter), Out::Nothing);
        g.on_paste("ghp_SECRETO123456789012345\n");
        g.on_key(KeyCode::Char('x'));
        g.on_key(KeyCode::Backspace);
        let shown = text(&g);
        assert!(!shown.contains("SECRETO"), "{shown}");
        assert!(shown.contains("•••"), "{shown}");
        assert!(!format!("{g:?}").contains("SECRETO"), "{g:?}");
        let out = g.on_key(KeyCode::Enter);
        assert_eq!(
            out,
            Out::Run(Op::Store("ghp_SECRETO123456789012345".into()))
        );
        assert_eq!(format!("{out:?}"), "Run(Store(***))");
        assert!(!g.typing(), "el token sale del estado al mandarlo");
    }

    #[test]
    fn un_rechazo_se_ve_y_esc_vuelve() {
        let mut g = ready(false);
        g.on_key(KeyCode::Enter);
        g.on_paste("malo");
        g.on_key(KeyCode::Enter);
        g.on_outcome(Outcome::Failed("GitHub no aceptó el token".into()));
        assert!(text(&g).contains("no aceptó"));
        assert!(!g.connected());
        assert_eq!(g.on_key(KeyCode::Esc), Out::Back);
        // Esc mientras se escribe solo suelta lo escrito.
        let mut g = ready(false);
        g.on_key(KeyCode::Enter);
        g.on_key(KeyCode::Char('a'));
        assert_eq!(g.on_key(KeyCode::Esc), Out::Nothing);
        assert!(!g.typing());
    }
}
