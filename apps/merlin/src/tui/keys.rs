//! Cómo se nombran las teclas en pantalla (ADR-0016): en macOS con los
//! símbolos del teclado del Mac (`⌃S`, `⌥⏎`, `⇧Tab`); en Linux con el texto
//! de siempre (`ctrl-s`, `alt-Enter`, `shift-Tab`). Se elige al compilar:
//! sin configuración ni costo al arrancar.
//!
//! Nunca ⌘: la app de terminal se queda con esa tecla y no llega a merlin.

/// Se compila para macOS.
pub const MAC: bool = cfg!(target_os = "macos");

const fn pick(mac: &'static str, other: &'static str) -> &'static str {
    if MAC { mac } else { other }
}

pub const ENTER: &str = pick("⏎", "Enter");
pub const ALT_ENTER: &str = pick("⌥⏎", "alt-Enter");
pub const TAB: &str = "Tab";
pub const SHIFT_TAB: &str = pick("⇧Tab", "shift-Tab");
pub const SHIFT_UP_DOWN: &str = pick("⇧↑ ↓", "shift-↑ ↓");
pub const ALT_BACKSPACE: &str = pick("⌥⌫", "alt-Backspace");
pub const ESC: &str = "Esc";

pub const CTRL_A: &str = pick("⌃A", "ctrl-a");
pub const CTRL_C: &str = pick("⌃C", "ctrl-c");
pub const CTRL_D: &str = pick("⌃D", "ctrl-d");
pub const CTRL_E: &str = pick("⌃E", "ctrl-e");
pub const CTRL_G: &str = pick("⌃G", "ctrl-g");
pub const CTRL_J: &str = pick("⌃J", "ctrl-j");
pub const CTRL_O: &str = pick("⌃O", "ctrl-o");
pub const CTRL_P: &str = pick("⌃P", "ctrl-p");
pub const CTRL_R: &str = pick("⌃R", "ctrl-r");
pub const CTRL_S: &str = pick("⌃S", "ctrl-s");
pub const CTRL_T: &str = pick("⌃T", "ctrl-t");
pub const CTRL_U: &str = pick("⌃U", "ctrl-u");
pub const CTRL_W: &str = pick("⌃W", "ctrl-w");

/// En macOS, para no confundir ⌃ con ⌘ (en la ayuda y la primera vez).
pub const CTRL_NOTE: &str = "⌃ es la tecla control, no ⌘";

/// Todas las etiquetas, para los tests.
#[cfg(test)]
pub const ALL: &[&str] = &[
    ENTER,
    ALT_ENTER,
    TAB,
    SHIFT_TAB,
    SHIFT_UP_DOWN,
    ALT_BACKSPACE,
    ESC,
    CTRL_A,
    CTRL_C,
    CTRL_D,
    CTRL_E,
    CTRL_J,
    CTRL_O,
    CTRL_P,
    CTRL_R,
    CTRL_S,
    CTRL_T,
    CTRL_U,
    CTRL_W,
];

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthChar;

    #[test]
    fn los_simbolos_del_mac_ocupan_una_columna() {
        for c in ['⌃', '⌥', '⏎', '⇧', '⌫'] {
            assert_eq!(c.width(), Some(1), "{c}");
        }
    }

    #[test]
    fn ninguna_tecla_usa_comando() {
        for k in ALL {
            assert!(!k.contains('⌘'), "{k}");
        }
    }

    #[test]
    fn cada_sistema_con_sus_nombres() {
        if MAC {
            assert_eq!(
                (CTRL_S, ALT_ENTER, ENTER, SHIFT_TAB),
                ("⌃S", "⌥⏎", "⏎", "⇧Tab")
            );
        } else {
            assert_eq!(
                (CTRL_S, ALT_ENTER, ENTER, SHIFT_TAB),
                ("ctrl-s", "alt-Enter", "Enter", "shift-Tab")
            );
        }
    }
}
