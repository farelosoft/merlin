//! Qué sabe hacer la terminal, preguntado una vez al arrancar (ADR-0016 y
//! ADR-0022 §2): el fondo (OSC 11) para el tema `auto` y el protocolo
//! gráfico Kitty para Manolo `auto`. Las dos preguntas van juntas, seguidas
//! de un DA1 (`ESC [ c`), que casi toda terminal responde: al llegar su
//! respuesta ya no hay nada más que esperar.

use merlin_domain::settings::ManoloMode;
use std::time::Duration;

/// Cuánto se espera como mucho el fondo.
pub const BG_WAIT: Duration = Duration::from_millis(100);
/// Cuánto se espera como mucho la respuesta del protocolo Kitty.
pub const KITTY_WAIT: Duration = Duration::from_millis(50);

/// Id de la imagen de la consulta: no es la de Manolo.
const QUERY_ID: u32 = 31;

/// Cómo se dibuja Manolo entero en esta TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Draw {
    Graphics,
    Blocks,
    Off,
}

/// Lo que se sabe de la terminal sin preguntarle.
#[derive(Debug, Clone, Default)]
pub struct Env {
    pub term: Option<String>,
    pub term_program: Option<String>,
    pub tmux: bool,
    /// La TUI pinta con color (sin `NO_COLOR`).
    pub colored: bool,
}

impl Env {
    pub fn from_process(colored: bool) -> Self {
        Self {
            term: std::env::var("TERM").ok(),
            term_program: std::env::var("TERM_PROGRAM").ok(),
            tmux: std::env::var_os("TMUX").is_some(),
            colored,
        }
    }

    /// Vale la pena preguntar por el protocolo Kitty: con tmux la pregunta
    /// no llega (sin passthrough) y Terminal.app o la consola de Linux no
    /// lo tienen.
    pub fn may_have_kitty(&self) -> bool {
        self.colored
            && !self.tmux
            && self.term_program.as_deref() != Some("Apple_Terminal")
            && !matches!(self.term.as_deref(), Some("linux" | "dumb"))
    }
}

/// Lo que vale `auto` según lo que respondió la terminal.
pub fn auto(env: &Env, kitty: bool) -> Draw {
    if !env.colored {
        Draw::Off
    } else if kitty && env.may_have_kitty() {
        Draw::Graphics
    } else {
        Draw::Blocks
    }
}

/// El nivel de Manolo: lo que pidió la persona o, con `auto`, lo detectado.
pub fn pick(mode: ManoloMode, auto: Draw) -> Draw {
    match mode {
        ManoloMode::Auto => auto,
        ManoloMode::Graphics => Draw::Graphics,
        ManoloMode::Blocks => Draw::Blocks,
        ManoloMode::Off => Draw::Off,
    }
}

/// Lo que respondió la terminal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reply {
    /// Fondo oscuro (`None` si no lo dijo o no se preguntó).
    pub dark: Option<bool>,
    /// Respondió `OK` a la consulta del protocolo Kitty.
    pub kitty: bool,
}

/// Las preguntas, en el orden en que se mandan.
pub fn query(bg: bool, kitty: bool) -> Vec<u8> {
    let mut q = Vec::new();
    if bg {
        q.extend_from_slice(b"\x1b]11;?\x1b\\");
    }
    if kitty {
        // Una imagen de 1×1 RGB que no se guarda (`a=q`): solo pregunta.
        q.extend_from_slice(
            format!("\x1b_Gi={QUERY_ID},s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c").as_bytes(),
        );
    }
    q
}

/// La respuesta de la terminal a la consulta Kitty.
fn kitty_ok(got: &[u8]) -> bool {
    let ok = format!("\x1b_Gi={QUERY_ID};OK");
    got.windows(ok.len()).any(|w| w == ok.as_bytes())
}

/// Llegó la respuesta a DA1 (`ESC [ ? … c`): la terminal ya contestó todo.
fn da1_done(got: &[u8]) -> bool {
    got.windows(3).enumerate().any(|(i, w)| {
        w == b"\x1b[?"
            && got
                .get(i + 3..)
                .and_then(|rest| rest.iter().find(|b| !(b.is_ascii_digit() || **b == b';')))
                == Some(&b'c')
    })
}

/// El fondo ya respondió (termina en BEL o en ST).
fn bg_done(got: &[u8]) -> bool {
    let Some(at) = got.windows(5).position(|w| w == b"\x1b]11;") else {
        return false;
    };
    got.get(at..)
        .is_some_and(|r| r.contains(&0x07) || r.windows(2).any(|w| w == b"\x1b\\"))
}

/// Lee lo que respondió la terminal hasta ahora.
pub fn parse(got: &[u8]) -> Reply {
    Reply {
        dark: bg_done(got)
            .then(|| super::theme::osc11_dark(&String::from_utf8_lossy(got)))
            .flatten(),
        kitty: kitty_ok(got),
    }
}

/// Ya no hay nada más que esperar.
fn finished(got: &[u8], bg: bool, kitty: bool) -> bool {
    if kitty {
        da1_done(got)
    } else {
        !bg || bg_done(got)
    }
}

/// Pregunta a la terminal y espera como mucho [`BG_WAIT`] (o
/// [`KITTY_WAIT`] si solo se pregunta por Kitty). La respuesta Kitty solo
/// vale si llega dentro de [`KITTY_WAIT`]. Sin terminal, no pregunta.
pub fn ask(bg: bool, kitty: bool) -> Reply {
    use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use std::io::{IsTerminal, Write};
    use std::time::Instant;

    let stdin = std::io::stdin();
    if !(bg || kitty)
        || !stdin.is_terminal()
        || !std::io::stdout().is_terminal()
        || enable_raw_mode().is_err()
    {
        return Reply::default();
    }
    let wait = if bg { BG_WAIT } else { KITTY_WAIT };
    let mut got = Vec::new();
    let mut kitty_late = false;
    (|| -> Option<()> {
        let mut out = std::io::stdout();
        out.write_all(&query(bg, kitty)).ok()?;
        out.flush().ok()?;
        let start = Instant::now();
        while !finished(&got, bg, kitty) {
            let left = wait.checked_sub(start.elapsed())?;
            let ts = Timespec::try_from(left).ok()?;
            let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
            if poll(&mut fds, Some(&ts)).ok()? == 0 {
                return None;
            }
            let mut buf = [0u8; 256];
            let n = rustix::io::read(&stdin, &mut buf).ok()?;
            if n == 0 {
                return None;
            }
            let had = kitty_ok(&got);
            got.extend_from_slice(buf.get(..n)?);
            if !had && kitty_ok(&got) && start.elapsed() > KITTY_WAIT {
                kitty_late = true;
            }
        }
        Some(())
    })();
    let _ = disable_raw_mode();
    let mut r = parse(&got);
    r.kitty &= !kitty_late;
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(term: &str, program: Option<&str>, tmux: bool) -> Env {
        Env {
            term: Some(term.into()),
            term_program: program.map(Into::into),
            tmux,
            colored: true,
        }
    }

    #[test]
    fn auto_elige_por_la_terminal() {
        let ghostty = env("xterm-ghostty", Some("ghostty"), false);
        assert_eq!(auto(&ghostty, true), Draw::Graphics);
        // Sin respuesta OK, bloques.
        assert_eq!(auto(&ghostty, false), Draw::Blocks);
        // tmux sin passthrough: bloques aunque algo haya dicho OK.
        let tmux = env("tmux-256color", Some("tmux"), true);
        assert!(!tmux.may_have_kitty());
        assert_eq!(auto(&tmux, true), Draw::Blocks);
        // Terminal.app: ni se pregunta.
        let apple = env("xterm-256color", Some("Apple_Terminal"), false);
        assert!(!apple.may_have_kitty());
        assert_eq!(auto(&apple, false), Draw::Blocks);
        // Sin color: solo la piedra.
        let mut plain = ghostty.clone();
        plain.colored = false;
        assert_eq!(auto(&plain, true), Draw::Off);
    }

    #[test]
    fn lo_que_pide_la_persona_manda() {
        let tmux = env("tmux-256color", None, true);
        assert_eq!(
            pick(ManoloMode::Graphics, auto(&tmux, false)),
            Draw::Graphics
        );
        assert_eq!(pick(ManoloMode::Blocks, auto(&tmux, true)), Draw::Blocks);
        assert_eq!(pick(ManoloMode::Off, auto(&tmux, true)), Draw::Off);
    }

    #[test]
    fn lee_la_respuesta_de_ghostty_y_de_terminal_app() {
        // Ghostty: fondo, OK de Kitty y DA1.
        let ghostty = b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\\x1b_Gi=31;OK\x1b\\\x1b[?62;22c";
        assert!(finished(ghostty, true, true));
        assert_eq!(
            parse(ghostty),
            Reply {
                dark: Some(true),
                kitty: true
            }
        );
        // Una terminal sin gráficos: solo fondo y DA1.
        let plain = b"\x1b]11;rgb:ffff/ffff/ffff\x07\x1b[?1;2c";
        assert!(finished(plain, true, true));
        assert_eq!(
            parse(plain),
            Reply {
                dark: Some(false),
                kitty: false
            }
        );
        // Un error de Kitty no es OK.
        assert!(!parse(b"\x1b_Gi=31;ENOTSUPPORTED\x1b\\\x1b[?62c").kitty);
        // A medias, se sigue esperando.
        assert!(!finished(
            b"\x1b]11;rgb:0/0/0\x1b\\\x1b_Gi=31;OK",
            true,
            true
        ));
        assert!(!finished(b"\x1b[?62;", true, true));
        assert!(finished(b"\x1b]11;rgb:0/0/0\x07", true, false));
    }

    #[test]
    fn la_pregunta_lleva_lo_pedido_y_el_da1_solo_con_kitty() {
        assert_eq!(query(true, false), b"\x1b]11;?\x1b\\");
        let q = String::from_utf8(query(false, true)).expect("ascii");
        assert!(q.starts_with("\x1b_Gi=31,") && q.contains("a=q") && q.ends_with("\x1b[c"));
        assert!(query(false, false).is_empty());
    }
}
