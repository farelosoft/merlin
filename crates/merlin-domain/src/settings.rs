//! Configuración global de merlin (la de `~/.merlin`, no la de un repo).
//! Se guarda como pares clave/valor; aquí están las claves que existen, sus
//! valores por defecto y qué es válido.

/// Agentes trabajando a la vez como mucho (ADR-0012).
pub const MAX_AGENTS: &str = "max-agents";

/// Tokens de contexto que usa merlin como máximo (ADR-0008), aunque el
/// modelo acepte más. El `merlin.toml` del repo puede fijar otro.
pub const WORK_WINDOW: &str = "work-window";

/// Tema de la TUI (ADR-0016): `auto`, `oscuro` o `claro`.
pub const THEME: &str = "theme";

/// Cómo cuenta la TUI lo que hace el agente (ADR-0016): `simple` o
/// `detallado`.
pub const TUI_DETAIL: &str = "tui-detail";

/// Tema de la TUI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    /// Según el fondo de la terminal; oscuro si no lo informa.
    #[default]
    Auto,
    Dark,
    Light,
}

impl ThemeChoice {
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "oscuro" => Some(Self::Dark),
            "claro" => Some(Self::Light),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Dark => "oscuro",
            Self::Light => "claro",
        }
    }
}

/// Cuánto detalle muestra la TUI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Detail {
    /// Frases en español, sin comandos.
    #[default]
    Simple,
    /// Nombre de la tool, argumentos, diff y comando.
    Detailed,
}

impl Detail {
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_lowercase().as_str() {
            "simple" => Some(Self::Simple),
            "detallado" => Some(Self::Detailed),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Simple => "simple",
            Self::Detailed => "detallado",
        }
    }
}

/// Ventana de trabajo por defecto. Provisional: se ajusta con los datos
/// del simulador de costo (#28).
pub const DEFAULT_WORK_WINDOW: u32 = 200_000;
/// Rango válido de la ventana de trabajo.
pub const WORK_WINDOW_RANGE: std::ops::RangeInclusive<u32> = 8_000..=10_000_000;

/// Claves que existen, con su valor por defecto y su descripción.
pub const KEYS: &[(&str, &str, &str)] = &[
    (
        MAX_AGENTS,
        "3",
        "agentes trabajando a la vez (1 a 32); los turnos de más esperan su lugar",
    ),
    (
        WORK_WINDOW,
        "200000",
        "tokens de contexto como máximo (8000 a 10000000); el merlin.toml del repo manda",
    ),
    (
        THEME,
        "auto",
        "tema de la TUI: auto (según la terminal), oscuro o claro",
    ),
    (
        TUI_DETAIL,
        "simple",
        "la TUI cuenta lo que hace en frases simples o en detalle (simple, detallado)",
    ),
];

/// Qué valores acepta una opción, para que una interfaz los ofrezca sin
/// adivinarlos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Uno de estos valores.
    Choice(&'static [&'static str]),
    /// Un número entre `min` y `max`. `steps`: los valores redondos por los
    /// que se avanza de a uno; vacío, de uno en uno.
    Number {
        min: u32,
        max: u32,
        steps: &'static [u32],
    },
}

/// Valores redondos de la ventana de trabajo.
const WORK_WINDOW_STEPS: &[u32] = &[
    8_000, 16_000, 32_000, 64_000, 128_000, 200_000, 256_000, 400_000, 500_000, 1_000_000,
    2_000_000, 5_000_000, 10_000_000,
];

/// El nombre de la opción para una persona y los valores que acepta.
pub fn spec(key: &str) -> Option<(&'static str, Kind)> {
    Some(match key {
        MAX_AGENTS => (
            "Agentes a la vez",
            Kind::Number {
                min: 1,
                max: 32,
                steps: &[],
            },
        ),
        WORK_WINDOW => (
            "Ventana de contexto",
            Kind::Number {
                min: *WORK_WINDOW_RANGE.start(),
                max: *WORK_WINDOW_RANGE.end(),
                steps: WORK_WINDOW_STEPS,
            },
        ),
        THEME => ("Tema", Kind::Choice(&["auto", "oscuro", "claro"])),
        TUI_DETAIL => ("Detalle de la TUI", Kind::Choice(&["simple", "detallado"])),
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub max_agents: u32,
    pub work_window: u32,
    pub theme: ThemeChoice,
    pub detail: Detail,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_agents: 3,
            work_window: DEFAULT_WORK_WINDOW,
            theme: ThemeChoice::Auto,
            detail: Detail::Simple,
        }
    }
}

impl Settings {
    /// A partir de lo guardado. Lo que no es válido (de una versión más
    /// nueva, o tocado a mano) se ignora y vale el valor por defecto.
    pub fn from_pairs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut s = Self::default();
        for (k, v) in pairs {
            if let Ok(v) = validate(k, v) {
                s.set(k, &v);
            }
        }
        s
    }

    fn set(&mut self, key: &str, value: &str) {
        match key {
            THEME => self.theme = ThemeChoice::parse(value).unwrap_or_default(),
            TUI_DETAIL => self.detail = Detail::parse(value).unwrap_or_default(),
            _ => {}
        }
        let Ok(n) = value.parse() else { return };
        match key {
            MAX_AGENTS => self.max_agents = n,
            WORK_WINDOW => self.work_window = n,
            _ => {}
        }
    }

    /// El valor de cada clave, en el orden de [`KEYS`].
    pub fn pairs(&self) -> Vec<(&'static str, String)> {
        vec![
            (MAX_AGENTS, self.max_agents.to_string()),
            (WORK_WINDOW, self.work_window.to_string()),
            (THEME, self.theme.as_str().to_owned()),
            (TUI_DETAIL, self.detail.as_str().to_owned()),
        ]
    }
}

/// Comprueba un valor para `key` y lo devuelve normalizado.
pub fn validate(key: &str, value: &str) -> Result<String, String> {
    match key {
        MAX_AGENTS => match value.trim().parse::<u32>() {
            Ok(n @ 1..=32) => Ok(n.to_string()),
            _ => Err(format!("{MAX_AGENTS} va de 1 a 32, no {value:?}")),
        },
        WORK_WINDOW => match value.trim().replace(['_', '.'], "").parse::<u32>() {
            Ok(n) if WORK_WINDOW_RANGE.contains(&n) => Ok(n.to_string()),
            _ => Err(format!(
                "{WORK_WINDOW} va de {} a {} tokens, no {value:?}",
                WORK_WINDOW_RANGE.start(),
                WORK_WINDOW_RANGE.end()
            )),
        },
        THEME => ThemeChoice::parse(value)
            .map(|t| t.as_str().to_owned())
            .ok_or_else(|| format!("{THEME} es auto, oscuro o claro, no {value:?}")),
        TUI_DETAIL => Detail::parse(value)
            .map(|d| d.as_str().to_owned())
            .ok_or_else(|| format!("{TUI_DETAIL} es simple o detallado, no {value:?}")),
        other => {
            let known: Vec<&str> = KEYS.iter().map(|(k, _, _)| *k).collect();
            Err(format!(
                "no existe la opción {other:?}; las que hay: {}",
                known.join(", ")
            ))
        }
    }
}

/// La ventana de trabajo de una sesión: la del proyecto si la fija, si no
/// la global; nunca más que la del modelo (`model` = 0: desconocida).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkWindow {
    pub tokens: u32,
    /// Lo que se pidió, si superaba la ventana del modelo y se recortó.
    pub clamped_from: Option<u32>,
}

pub fn work_window(global: u32, project: Option<u32>, model: u32) -> WorkWindow {
    let wanted = project.unwrap_or(global);
    if model > 0 && wanted > model {
        WorkWindow {
            tokens: model,
            clamped_from: Some(wanted),
        }
    } else {
        WorkWindow {
            tokens: wanted,
            clamped_from: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn por_defecto_tres_agentes() {
        assert_eq!(Settings::default().max_agents, 3);
        assert_eq!(Settings::from_pairs([]).max_agents, 3);
        assert_eq!(
            KEYS.iter().find(|k| k.0 == MAX_AGENTS).map(|k| k.1),
            Some("3")
        );
    }

    #[test]
    fn valida_y_normaliza() {
        assert_eq!(validate(MAX_AGENTS, " 05 "), Ok("5".into()));
        assert!(validate(MAX_AGENTS, "0").is_err());
        assert!(validate(MAX_AGENTS, "33").is_err());
        assert!(validate(MAX_AGENTS, "muchos").is_err());
        let e = validate("max-agentes", "3").expect_err("no existe");
        assert!(e.contains("max-agents"), "{e}");
    }

    #[test]
    fn lo_guardado_invalido_se_ignora() {
        let s = Settings::from_pairs([(MAX_AGENTS, "7"), ("otra", "x")]);
        assert_eq!(s.max_agents, 7);
        let s = Settings::from_pairs([(MAX_AGENTS, "0")]);
        assert_eq!(s.max_agents, 3);
        assert_eq!(s.pairs()[0], (MAX_AGENTS, "3".to_owned()));
    }

    #[test]
    fn tema_y_detalle_de_la_tui() {
        let s = Settings::default();
        assert_eq!((s.theme, s.detail), (ThemeChoice::Auto, Detail::Simple));
        assert_eq!(validate(THEME, " Claro "), Ok("claro".into()));
        assert!(validate(THEME, "rosa").is_err());
        assert_eq!(validate(TUI_DETAIL, "detallado"), Ok("detallado".into()));
        assert!(validate(TUI_DETAIL, "mucho").is_err());
        let s = Settings::from_pairs([(THEME, "oscuro"), (TUI_DETAIL, "detallado")]);
        assert_eq!((s.theme, s.detail), (ThemeChoice::Dark, Detail::Detailed));
        assert_eq!(s.pairs().len(), KEYS.len());
    }

    #[test]
    fn cada_opcion_dice_que_acepta() {
        for (key, default, _) in KEYS {
            let (label, kind) = spec(key).expect(key);
            assert!(!label.is_empty());
            match kind {
                Kind::Choice(values) => {
                    assert!(values.contains(default), "{key}");
                    for v in values {
                        assert_eq!(validate(key, v).as_deref(), Ok(*v), "{key}");
                    }
                }
                Kind::Number { min, max, steps } => {
                    assert!(validate(key, &min.to_string()).is_ok(), "{key}");
                    assert!(validate(key, &max.to_string()).is_ok(), "{key}");
                    assert!(validate(key, &(max + 1).to_string()).is_err(), "{key}");
                    assert!(steps.windows(2).all(|w| w[0] < w[1]), "{key}");
                    assert!(steps.iter().all(|n| (min..=max).contains(n)), "{key}");
                }
            }
        }
        assert_eq!(spec("otra"), None);
    }

    #[test]
    fn la_ventana_de_trabajo() {
        assert_eq!(Settings::default().work_window, 200_000);
        assert_eq!(validate(WORK_WINDOW, "128_000"), Ok("128000".into()));
        assert!(validate(WORK_WINDOW, "1000").is_err());
        // Manda el proyecto.
        assert_eq!(work_window(200_000, Some(64_000), 1_000_000).tokens, 64_000);
        assert_eq!(work_window(200_000, None, 1_000_000).tokens, 200_000);
        // Nunca más que el modelo, y se dice cuánto se pidió.
        assert_eq!(
            work_window(200_000, Some(2_000_000), 1_000_000),
            WorkWindow {
                tokens: 1_000_000,
                clamped_from: Some(2_000_000)
            }
        );
        assert_eq!(work_window(200_000, None, 0).tokens, 200_000);
    }
}
