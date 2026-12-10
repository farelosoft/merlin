//! La paleta con significado (ADR-0016): cada color es un **rol** y cada
//! tema le asigna un color a cada rol. El resto de la TUI pide roles y
//! nunca escribe un código de color.
//!
//! Los colores se resuelven una sola vez al abrir la TUI, según el tema
//! (oscuro o claro) y lo que sabe pintar la terminal (24 bits, 256 colores
//! o nada con `NO_COLOR`).

use merlin_domain::settings::ThemeChoice;
use ratatui::style::{Color, Modifier, Style};
use std::time::Duration;

/// Lo que significa un color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// El modelo, sus mensajes y su tiempo.
    Merlin,
    /// Herramientas corriendo y su tiempo.
    Tool,
    /// Te toca a ti: permiso, mensaje, decisión.
    You,
    /// Destructivo, error, líneas quitadas.
    Danger,
    /// Listo, éxito, líneas nuevas, memoria cómoda.
    Done,
    /// Lecturas y datos.
    Read,
    /// Archivos y consumo.
    Files,
    /// Pausa y advertencias.
    Paused,
}

#[cfg(test)]
pub const ROLES: [Role; 8] = [
    Role::Merlin,
    Role::Tool,
    Role::You,
    Role::Danger,
    Role::Done,
    Role::Read,
    Role::Files,
    Role::Paused,
];

type Rgb = (u8, u8, u8);

/// Oscuro: el mismo color para texto y relleno.
const DARK: [Rgb; 8] = [
    (0xa7, 0x8b, 0xfa),
    (0x2d, 0xd4, 0xbf),
    (0xfb, 0xbf, 0x24),
    (0xfb, 0x71, 0x85),
    (0xa3, 0xe6, 0x35),
    (0x60, 0xa5, 0xfa),
    (0xf4, 0x72, 0xb6),
    (0xfb, 0x92, 0x3c),
];

/// Claro: texto oscuro para leer sobre blanco; el relleno es el de oscuro.
const LIGHT_TEXT: [Rgb; 8] = [
    (0x6d, 0x28, 0xd9),
    (0x0f, 0x76, 0x6e),
    (0x92, 0x40, 0x0e),
    (0xbe, 0x12, 0x3c),
    (0x3f, 0x62, 0x12),
    (0x1d, 0x4e, 0xd8),
    (0xbe, 0x18, 0x5d),
    (0xc2, 0x41, 0x0c),
];

/// Fondo, texto y texto apagado de cada tema.
const DARK_BG: Rgb = (0x14, 0x12, 0x1f);
const DARK_FG: Rgb = (0xe7, 0xe5, 0xf0);
const DARK_MUTED: Rgb = (0x9a, 0x96, 0xad);
const LIGHT_BG: Rgb = (0xfd, 0xfc, 0xff);
const LIGHT_FG: Rgb = (0x1c, 0x19, 0x2b);
const LIGHT_MUTED: Rgb = (0x5f, 0x5a, 0x73);
/// Texto sobre un relleno (siempre oscuro: los rellenos son claros).
const INK: Rgb = (0x14, 0x12, 0x1f);

/// Cuánto del color del rol lleva el tinte de una tarjeta.
const TINT: f64 = 0.16;

/// Cuántos colores sabe pintar la terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    True,
    Ansi256,
    /// `NO_COLOR`: solo negrita, video inverso y símbolos.
    None,
}

impl Depth {
    /// De `NO_COLOR` y `COLORTERM`.
    pub fn from_env(no_color: Option<&str>, colorterm: Option<&str>) -> Self {
        if no_color.is_some_and(|v| !v.is_empty()) {
            return Self::None;
        }
        match colorterm.map(str::to_ascii_lowercase).as_deref() {
            Some("truecolor" | "24bit") => Self::True,
            _ => Self::Ansi256,
        }
    }
}

/// Los colores ya resueltos de un tema. Es `Copy` y se compara barato: va
/// en la clave de la caché de render, así cambiar de tema redibuja una vez.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub dark: bool,
    pub depth: Depth,
    text: [Color; 8],
    fill: [Color; 8],
    tint: [Color; 8],
    bg: Color,
    fg: Color,
    muted: Color,
    ink: Color,
}

impl Default for Theme {
    fn default() -> Self {
        Self::new(true, Depth::True)
    }
}

impl Theme {
    pub fn new(dark: bool, depth: Depth) -> Self {
        let (bg, fg, muted, texts) = if dark {
            (DARK_BG, DARK_FG, DARK_MUTED, DARK)
        } else {
            (LIGHT_BG, LIGHT_FG, LIGHT_MUTED, LIGHT_TEXT)
        };
        let c = |rgb: Rgb| color(rgb, depth);
        Self {
            dark,
            depth,
            text: texts.map(c),
            fill: DARK.map(c),
            tint: DARK.map(|rgb| c(mix(rgb, bg, TINT))),
            bg: c(bg),
            fg: c(fg),
            muted: c(muted),
            ink: c(INK),
        }
    }

    pub fn colored(&self) -> bool {
        self.depth != Depth::None
    }

    /// Texto del color del rol.
    pub fn text(&self, r: Role) -> Style {
        if !self.colored() {
            return match r {
                Role::You | Role::Danger | Role::Paused => {
                    Style::new().add_modifier(Modifier::BOLD)
                }
                _ => Style::new(),
            };
        }
        Style::new().fg(self.text[r as usize])
    }

    /// Etiqueta rellena: texto oscuro en negrita sobre el color del rol.
    pub fn fill(&self, r: Role) -> Style {
        if !self.colored() {
            return Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD);
        }
        Style::new()
            .fg(self.ink)
            .bg(self.fill[r as usize])
            .add_modifier(Modifier::BOLD)
    }

    /// Fondo suave de una tarjeta del rol.
    pub fn tint(&self, r: Role) -> Style {
        if !self.colored() {
            return Style::new();
        }
        Style::new().bg(self.tint[r as usize])
    }

    /// El color del rol, para bordes y barras.
    #[cfg(test)]
    pub fn color(&self, r: Role) -> Color {
        if !self.colored() {
            return Color::Reset;
        }
        self.text[r as usize]
    }

    /// Texto de un color fijo (la piedra de Manolo), según lo que pinte la
    /// terminal.
    pub fn rgb(&self, [r, g, b]: [u8; 3]) -> Style {
        match self.depth {
            Depth::True => Style::new().fg(Color::Rgb(r, g, b)),
            Depth::Ansi256 => Style::new().fg(Color::Indexed(ansi256((r, g, b)))),
            Depth::None => Style::new(),
        }
    }

    /// Un color fijo (el arte de Manolo) según lo que pinte la terminal.
    pub fn paint(&self, [r, g, b]: [u8; 3]) -> Color {
        color((r, g, b), self.depth)
    }

    /// El fondo del tema: los píxeles transparentes de Manolo.
    pub fn bg(&self) -> Color {
        self.bg
    }

    /// Texto secundario.
    pub fn muted(&self) -> Style {
        if !self.colored() {
            return Style::new().add_modifier(Modifier::DIM);
        }
        Style::new().fg(self.muted)
    }

    /// Texto normal en negrita.
    pub fn strong(&self) -> Style {
        self.base().add_modifier(Modifier::BOLD)
    }

    /// Fondo y texto de toda la pantalla.
    pub fn base(&self) -> Style {
        if !self.colored() {
            return Style::new();
        }
        Style::new().fg(self.fg).bg(self.bg)
    }

    /// Borde de los bloques que no tienen un rol.
    pub fn border(&self) -> Style {
        self.muted()
    }
}

/// `a` mezclado con `b`: `t` de `a` y el resto de `b`.
fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let m = |x: u8, y: u8| (f64::from(x) * t + f64::from(y) * (1.0 - t)).round() as u8;
    (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

fn color(rgb: Rgb, depth: Depth) -> Color {
    match depth {
        Depth::True => Color::Rgb(rgb.0, rgb.1, rgb.2),
        Depth::Ansi256 => Color::Indexed(ansi256(rgb)),
        Depth::None => Color::Reset,
    }
}

/// Niveles del cubo de 6×6×6 de la paleta de 256 colores.
const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// El índice de 256 colores más cercano: del cubo de color o de la rampa
/// de grises, el que quede a menor distancia.
pub fn ansi256(rgb: Rgb) -> u8 {
    let near = |v: u8| -> usize {
        CUBE.iter()
            .enumerate()
            .min_by_key(|(_, c)| (i32::from(**c) - i32::from(v)).abs())
            .map_or(0, |(i, _)| i)
    };
    let (r, g, b) = (near(rgb.0), near(rgb.1), near(rgb.2));
    let level = |i: usize| CUBE.get(i).copied().unwrap_or(0);
    let cube = (level(r), level(g), level(b));
    let gray_i = ((u32::from(rgb.0) + u32::from(rgb.1) + u32::from(rgb.2)) / 3)
        .saturating_sub(8)
        .div_ceil(10)
        .min(23);
    let gv = u8::try_from(8 + gray_i * 10).unwrap_or(238);
    let dist = |c: Rgb| {
        let d = |x: u8, y: u8| (i32::from(x) - i32::from(y)).pow(2);
        d(c.0, rgb.0) + d(c.1, rgb.1) + d(c.2, rgb.2)
    };
    if dist((gv, gv, gv)) < dist(cube) {
        232 + u8::try_from(gray_i).unwrap_or(0)
    } else {
        16 + u8::try_from(36 * r + 6 * g + b).unwrap_or(0)
    }
}

/// Oscuro o claro según la configuración y, con `auto`, la terminal.
pub fn resolve(choice: ThemeChoice, ask: impl FnOnce() -> Option<bool>) -> bool {
    match choice {
        ThemeChoice::Dark => true,
        ThemeChoice::Light => false,
        ThemeChoice::Auto => ask()
            .or_else(|| colorfgbg(std::env::var("COLORFGBG").ok().as_deref()))
            .unwrap_or(true),
    }
}

/// `COLORFGBG` = `"15;0"`: el último número es el fondo, en la paleta de 16.
pub fn colorfgbg(v: Option<&str>) -> Option<bool> {
    let bg: u8 = v?.rsplit(';').next()?.trim().parse().ok()?;
    Some(!matches!(bg, 7 | 9..=15))
}

/// Lo que responde la terminal a OSC 11: `…rgb:RRRR/GGGG/BBBB…`. Fondo
/// oscuro si su luminancia queda por debajo de la mitad.
pub fn osc11_dark(reply: &str) -> Option<bool> {
    let rest = reply.split("rgb:").nth(1)?;
    let mut parts = rest.split('/').map(|p| {
        let hex: String = p.chars().take_while(char::is_ascii_hexdigit).collect();
        let max = 16f64.powi(i32::try_from(hex.len()).ok()?) - 1.0;
        let v = u32::from_str_radix(&hex, 16).ok()?;
        (max > 0.0).then(|| f64::from(v) / max)
    });
    let (r, g, b) = (parts.next()??, parts.next()??, parts.next()??);
    Some(0.2126 * r + 0.7152 * g + 0.0722 * b < 0.5)
}

/// Cuánto se espera la respuesta de la terminal.
pub const ASK_WAIT: Duration = Duration::from_millis(100);

/// Pregunta el fondo a la terminal (OSC 11) y espera como mucho
/// [`ASK_WAIT`]. `None` si no es una terminal o no respondió.
pub fn ask_terminal() -> Option<bool> {
    use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use std::io::{IsTerminal, Write};
    use std::time::Instant;

    let stdin = std::io::stdin();
    if !stdin.is_terminal() || !std::io::stdout().is_terminal() {
        return None;
    }
    enable_raw_mode().ok()?;
    let reply = (|| {
        let mut out = std::io::stdout();
        out.write_all(b"\x1b]11;?\x1b\\").ok()?;
        out.flush().ok()?;
        let start = Instant::now();
        let mut got = Vec::new();
        loop {
            let left = ASK_WAIT.checked_sub(start.elapsed())?;
            let ts = Timespec::try_from(left).ok()?;
            let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
            if poll(&mut fds, Some(&ts)).ok()? == 0 {
                return None;
            }
            let mut buf = [0u8; 64];
            let n = rustix::io::read(&stdin, &mut buf).ok()?;
            if n == 0 {
                return None;
            }
            got.extend_from_slice(buf.get(..n)?);
            // Termina en BEL o en ST (ESC \).
            if got.ends_with(b"\x07") || got.ends_with(b"\x1b\\") {
                return Some(String::from_utf8_lossy(&got).into_owned());
            }
        }
    })();
    let _ = disable_raw_mode();
    osc11_dark(&reply?)
}

/// Contraste WCAG entre dos colores.
#[cfg(test)]
fn contrast(a: Rgb, b: Rgb) -> f64 {
    let lum = |c: Rgb| {
        let ch = |v: u8| {
            let s = f64::from(v) / 255.0;
            if s <= 0.039_28 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(c.0) + 0.7152 * ch(c.1) + 0.0722 * ch(c.2)
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_texto_de_cada_rol_se_lee_sobre_su_fondo() {
        for (i, r) in ROLES.iter().enumerate() {
            let (dark, light) = (DARK[i], LIGHT_TEXT[i]);
            let c = contrast(dark, DARK_BG);
            assert!(c >= 4.5, "{r:?} oscuro: {c:.2}");
            let c = contrast(light, LIGHT_BG);
            assert!(c >= 4.5, "{r:?} claro: {c:.2}");
            // Y el texto de las etiquetas, sobre su relleno.
            let c = contrast(INK, dark);
            assert!(c >= 4.5, "{r:?} etiqueta: {c:.2}");
        }
        assert!(contrast(DARK_FG, DARK_BG) >= 4.5);
        assert!(contrast(DARK_MUTED, DARK_BG) >= 4.5);
        assert!(contrast(LIGHT_FG, LIGHT_BG) >= 4.5);
        assert!(contrast(LIGHT_MUTED, LIGHT_BG) >= 4.5);
    }

    #[test]
    fn profundidad_de_color_segun_el_entorno() {
        assert_eq!(Depth::from_env(None, Some("truecolor")), Depth::True);
        assert_eq!(Depth::from_env(None, Some("24bit")), Depth::True);
        assert_eq!(Depth::from_env(None, None), Depth::Ansi256);
        assert_eq!(Depth::from_env(Some("1"), Some("truecolor")), Depth::None);
        // NO_COLOR vacío no cuenta (así lo dice no-color.org).
        assert_eq!(Depth::from_env(Some(""), None), Depth::Ansi256);
    }

    #[test]
    fn el_indice_de_256_mas_cercano() {
        assert_eq!(ansi256((0, 0, 0)), 16);
        assert_eq!(ansi256((255, 255, 255)), 231);
        assert_eq!(ansi256((255, 0, 0)), 196);
        // Un gris cae en la rampa de grises.
        assert_eq!(ansi256((0x80, 0x80, 0x80)), 244);
        let t = Theme::new(true, Depth::Ansi256);
        assert!(matches!(t.text(Role::Merlin).fg, Some(Color::Indexed(_))));
    }

    #[test]
    fn sin_color_quedan_negrita_e_inverso() {
        let t = Theme::new(true, Depth::None);
        assert_eq!(t.text(Role::Tool), Style::new());
        assert!(t.fill(Role::You).add_modifier.contains(Modifier::REVERSED));
        assert_eq!(t.base(), Style::new());
        assert_eq!(t.tint(Role::Danger), Style::new());
    }

    #[test]
    fn claro_u_oscuro() {
        assert_eq!(colorfgbg(Some("15;0")), Some(true));
        assert_eq!(colorfgbg(Some("0;15")), Some(false));
        assert_eq!(colorfgbg(Some("0;default;7")), Some(false));
        assert_eq!(colorfgbg(Some("x")), None);
        assert_eq!(osc11_dark("\x1b]11;rgb:0000/0000/0000\x07"), Some(true));
        assert_eq!(osc11_dark("\x1b]11;rgb:ffff/ffff/ffff\x1b\\"), Some(false));
        assert_eq!(osc11_dark("\x1b]11;rgb:fd/fc/ff\x07"), Some(false));
        assert_eq!(osc11_dark("basura"), None);
        assert!(resolve(ThemeChoice::Dark, || Some(false)));
        assert!(!resolve(ThemeChoice::Light, || Some(true)));
        assert!(!resolve(ThemeChoice::Auto, || Some(false)));
        // El texto del claro no es el del oscuro.
        let (d, l) = (
            Theme::new(true, Depth::True),
            Theme::new(false, Depth::True),
        );
        assert_ne!(d.text(Role::You), l.text(Role::You));
        assert_eq!(d.fill(Role::You), l.fill(Role::You));
    }
}
