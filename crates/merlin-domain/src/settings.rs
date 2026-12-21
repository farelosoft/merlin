//! Configuración global de merlin (la de `~/.merlin`, no la de un repo).
//! Se guarda como pares clave/valor; aquí están las claves que existen, sus
//! valores por defecto y qué es válido.

use crate::melba::{
    AutoAction, DEFAULT_LONG_TOKENS, DEFAULT_MAX_FILES, DEFAULT_MAX_LINES, ModelRef, Risk,
    RiskRules, Routing,
};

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
/// Cómo se dibuja Manolo en la TUI (ADR-0022): auto, graficos, bloques o apagado.
pub const TUI_MANOLO: &str = "tui.manolo";

/// Modelo de las sesiones nuevas (`proveedor/modelo`, ADR-0020 enmienda 1);
/// vacío: `$MERLIN_MODEL` o el de fábrica.
pub const MODEL_DEFAULT: &str = "model.default";
/// Modelos de respaldo, en orden, separados por comas (#150): si el activo
/// agota su cuota, responde 503 o deja de responder (#258), la sesión sigue
/// con el primero disponible.
pub const MODEL_FALLBACK: &str = "model.fallback";
/// Segundos sin ninguna respuesta del modelo tras los que la llamada se
/// corta y se reintenta (o pasa al respaldo) (#258).
pub const MODEL_STALL: &str = "model.sin_respuesta_s";
/// Valor de fábrica de [`MODEL_STALL`]: los modelos con razonamiento largo
/// pueden tardar en dar el primer evento, así que no menos de un minuto.
pub const DEFAULT_STALL_SECS: u64 = 90;
const STALL_RANGE: std::ops::RangeInclusive<u64> = 10..=600;

/// Modelo de Melba por riesgo y tamaño del diff (ADR-0018 §9):
/// `proveedor/modelo` o vacío (sin celda).
pub const MELBA_ROUTE_LOW: &str = "melba.route.low";
pub const MELBA_ROUTE_LOW_LONG: &str = "melba.route.low.long";
pub const MELBA_ROUTE_MEDIUM: &str = "melba.route.medium";
pub const MELBA_ROUTE_MEDIUM_LONG: &str = "melba.route.medium.long";
pub const MELBA_ROUTE_HIGH: &str = "melba.route.high";
pub const MELBA_ROUTE_HIGH_LONG: &str = "melba.route.high.long";
/// Las celdas en el orden de `Routing::cells`: `[riesgo][largo]`.
pub const MELBA_ROUTES: [[&str; 2]; 3] = [
    [MELBA_ROUTE_LOW, MELBA_ROUTE_LOW_LONG],
    [MELBA_ROUTE_MEDIUM, MELBA_ROUTE_MEDIUM_LONG],
    [MELBA_ROUTE_HIGH, MELBA_ROUTE_HIGH_LONG],
];
/// Qué hace merlin solo al terminar un turno que escribió archivos, por
/// riesgo (ADR-0018 §8): `nada`, `sugerir` o `lanzar`.
pub const MELBA_AUTO_LOW: &str = "melba.auto.low";
pub const MELBA_AUTO_MEDIUM: &str = "melba.auto.medium";
pub const MELBA_AUTO_HIGH: &str = "melba.auto.high";
/// En el orden de [`Risk::ALL`].
pub const MELBA_AUTO: [&str; 3] = [MELBA_AUTO_LOW, MELBA_AUTO_MEDIUM, MELBA_AUTO_HIGH];

/// Tokens a partir de los cuales un diff es largo.
pub const MELBA_LONG_TOKENS: &str = "melba.long_tokens";
/// Umbrales y rutas críticas del riesgo del cambio (ADR-0018 §7).
pub const MELBA_RISK_LINES: &str = "melba.risk.lines";
pub const MELBA_RISK_FILES: &str = "melba.risk.files";
pub const MELBA_RISK_PATHS: &str = "melba.risk.paths";
/// Aviso de gasto por sesión, en US$ (ADR-0019 §7); vacío = apagado.
pub const SPEND_SESSION: &str = "monitor.aviso_sesion_usd";
/// Aviso de gasto por día, en US$; vacío = apagado.
pub const SPEND_DAY: &str = "monitor.aviso_dia_usd";

/// [`crate::melba::DEFAULT_CRITICAL`] separado por comas (un test lo vigila).
const DEFAULT_RISK_PATHS: &str = "**/auth/**, **/security/**, **/pagos/**, **/payments/**, **/billing/**, **/migrations/**, **/infra/**, **/deploy/**, .github/workflows/**, Dockerfile*, **/*sandbox*/**";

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

/// Cómo se dibuja Manolo entero en la TUI (ADR-0022 §2). La piedra de la
/// línea de estado va siempre.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ManoloMode {
    /// Lo decide la TUI al arrancar, preguntándole a la terminal.
    #[default]
    Auto,
    /// Protocolo gráfico Kitty (Kitty, Ghostty, WezTerm).
    Graphics,
    /// Medios bloques con color.
    Blocks,
    /// Solo la piedra.
    Off,
}

impl ManoloMode {
    pub const VALUES: &'static [&'static str] = &["auto", "graficos", "bloques", "apagado"];

    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "graficos" | "gráficos" => Some(Self::Graphics),
            "bloques" => Some(Self::Blocks),
            "apagado" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Graphics => "graficos",
            Self::Blocks => "bloques",
            Self::Off => "apagado",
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
    (
        TUI_MANOLO,
        "auto",
        "cómo se dibuja Manolo: auto (según la terminal), graficos, bloques o apagado (solo la piedra)",
    ),
    (
        MODEL_DEFAULT,
        "",
        "modelo de las sesiones nuevas (proveedor/modelo; vacío: $MERLIN_MODEL o gemini/gemini-4-hydrogen); elígelo con `merlin model`",
    ),
    (
        MODEL_FALLBACK,
        "",
        "modelos de respaldo, en orden y separados por comas (proveedor/modelo); si el activo agota su cuota, está caído (503) o deja de responder, la sesión sigue con el primero disponible y vuelve al preferido cuando recupera la cuota",
    ),
    (
        MODEL_STALL,
        "90",
        "segundos sin ninguna respuesta del modelo tras los que la llamada se corta y se reintenta, o sigue con el respaldo (10 a 600)",
    ),
    (
        MELBA_AUTO_LOW,
        "nada",
        "al terminar un turno que escribió archivos, con riesgo bajo: nada, sugerir revisar con Melba o lanzarla",
    ),
    (
        MELBA_AUTO_MEDIUM,
        "sugerir",
        "al terminar un turno que escribió archivos, con riesgo medio: nada, sugerir revisar con Melba o lanzarla",
    ),
    (
        MELBA_AUTO_HIGH,
        "lanzar",
        "al terminar un turno que escribió archivos, con riesgo alto: nada, sugerir revisar con Melba o lanzarla",
    ),
    (
        MELBA_ROUTE_LOW,
        "",
        "modelo de Melba para cambios de riesgo bajo (proveedor/modelo; vacío: el de la sesión)",
    ),
    (
        MELBA_ROUTE_LOW_LONG,
        "",
        "modelo de Melba para cambios de riesgo bajo con diff largo (vacío: el de riesgo bajo)",
    ),
    (
        MELBA_ROUTE_MEDIUM,
        "",
        "modelo de Melba para cambios de riesgo medio (proveedor/modelo; vacío: el de la sesión)",
    ),
    (
        MELBA_ROUTE_MEDIUM_LONG,
        "",
        "modelo de Melba para cambios de riesgo medio con diff largo (vacío: el de riesgo medio)",
    ),
    (
        MELBA_ROUTE_HIGH,
        "",
        "modelo de Melba para cambios de riesgo alto (proveedor/modelo; vacío: el de la sesión)",
    ),
    (
        MELBA_ROUTE_HIGH_LONG,
        "",
        "modelo de Melba para cambios de riesgo alto con diff largo (vacío: el de riesgo alto)",
    ),
    (
        MELBA_LONG_TOKENS,
        "60000",
        "tokens a partir de los cuales el diff es largo para elegir el modelo de Melba (1000 a 10000000)",
    ),
    (
        MELBA_RISK_LINES,
        "150",
        "un cambio con más líneas que esto es de riesgo medio (1 a 1000000)",
    ),
    (
        MELBA_RISK_FILES,
        "5",
        "un cambio con más archivos que esto es de riesgo medio (1 a 10000)",
    ),
    (
        MELBA_RISK_PATHS,
        DEFAULT_RISK_PATHS,
        "rutas críticas, separadas por comas: un cambio que las toca es de riesgo alto",
    ),
    (
        SPEND_SESSION,
        "2",
        "avisa una vez cuando una sesión gasta más de estos US$ (vacío: sin aviso); no pausa nada",
    ),
    (
        SPEND_DAY,
        "10",
        "avisa una vez cuando el día gasta más de estos US$ (vacío: sin aviso); no pausa nada",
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
    /// Texto libre (vacío vale); `hint` dice qué forma lleva.
    Text { hint: &'static str },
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
        MODEL_DEFAULT => ("Modelo por defecto", ROUTE),
        MODEL_FALLBACK => ("Modelos de respaldo", FALLBACK),
        MODEL_STALL => (
            "Sin respuesta del modelo (s)",
            Kind::Number {
                min: 10,
                max: 600,
                steps: &[30, 60, 90, 120, 180, 300, 600],
            },
        ),
        THEME => ("Tema", Kind::Choice(&["auto", "oscuro", "claro"])),
        TUI_DETAIL => ("Detalle de la TUI", Kind::Choice(&["simple", "detallado"])),
        TUI_MANOLO => ("Manolo", Kind::Choice(ManoloMode::VALUES)),
        MELBA_AUTO_LOW => ("Melba sola · riesgo bajo", Kind::Choice(AutoAction::VALUES)),
        MELBA_AUTO_MEDIUM => (
            "Melba sola · riesgo medio",
            Kind::Choice(AutoAction::VALUES),
        ),
        MELBA_AUTO_HIGH => ("Melba sola · riesgo alto", Kind::Choice(AutoAction::VALUES)),
        MELBA_ROUTE_LOW => ("Melba · riesgo bajo", ROUTE),
        MELBA_ROUTE_LOW_LONG => ("Melba · riesgo bajo, diff largo", ROUTE),
        MELBA_ROUTE_MEDIUM => ("Melba · riesgo medio", ROUTE),
        MELBA_ROUTE_MEDIUM_LONG => ("Melba · riesgo medio, diff largo", ROUTE),
        MELBA_ROUTE_HIGH => ("Melba · riesgo alto", ROUTE),
        MELBA_ROUTE_HIGH_LONG => ("Melba · riesgo alto, diff largo", ROUTE),
        MELBA_LONG_TOKENS => (
            "Melba · diff largo desde",
            Kind::Number {
                min: 1_000,
                max: 10_000_000,
                steps: &[20_000, 40_000, 60_000, 100_000, 200_000, 500_000],
            },
        ),
        MELBA_RISK_LINES => (
            "Riesgo medio · líneas",
            Kind::Number {
                min: 1,
                max: 1_000_000,
                steps: &[50, 100, 150, 300, 500, 1_000],
            },
        ),
        MELBA_RISK_FILES => (
            "Riesgo medio · archivos",
            Kind::Number {
                min: 1,
                max: 10_000,
                steps: &[],
            },
        ),
        MELBA_RISK_PATHS => (
            "Riesgo alto · rutas",
            Kind::Text {
                hint: "patrones separados por comas, p. ej. **/auth/**, Dockerfile*",
            },
        ),
        SPEND_SESSION => (
            "Aviso de gasto · sesión (US$)",
            Kind::Text {
                hint: "US$, p. ej. 2 o 0,50; vacío: sin aviso",
            },
        ),
        SPEND_DAY => (
            "Aviso de gasto · día (US$)",
            Kind::Text {
                hint: "US$, p. ej. 10; vacío: sin aviso",
            },
        ),
        _ => return None,
    })
}

const FALLBACK: Kind = Kind::Text {
    hint: "proveedor/modelo separados por comas, p. ej. groq/openai/gpt-oss-120b, cerebras/gpt-oss-120b",
};

const ROUTE: Kind = Kind::Text {
    hint: "proveedor/modelo, p. ej. gemini/gemini-4-neon; vacío: sin elegir",
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub max_agents: u32,
    pub work_window: u32,
    pub theme: ThemeChoice,
    pub detail: Detail,
    pub manolo: ManoloMode,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_agents: 3,
            work_window: DEFAULT_WORK_WINDOW,
            theme: ThemeChoice::Auto,
            detail: Detail::Simple,
            manolo: ManoloMode::Auto,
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
            TUI_MANOLO => self.manolo = ManoloMode::parse(value).unwrap_or_default(),
            _ => {}
        }
        let Ok(n) = value.parse() else { return };
        match key {
            MAX_AGENTS => self.max_agents = n,
            WORK_WINDOW => self.work_window = n,
            _ => {}
        }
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
        TUI_MANOLO => ManoloMode::parse(value)
            .map(|m| m.as_str().to_owned())
            .ok_or_else(|| {
                format!("{TUI_MANOLO} es auto, graficos, bloques o apagado, no {value:?}")
            }),
        MODEL_FALLBACK => fallback_list(value)
            .map(|l| l.join(", "))
            .map_err(|e| format!("{MODEL_FALLBACK}: {e}")),
        k if k == MODEL_DEFAULT || MELBA_ROUTES.iter().flatten().any(|r| *r == k) => {
            let v = value.trim();
            if v.is_empty() {
                Ok(String::new())
            } else {
                ModelRef::parse(v)
                    .map(|m| m.to_string())
                    .map_err(|e| format!("{k}: {e}"))
            }
        }
        k if MELBA_AUTO.contains(&k) => AutoAction::parse(value)
            .map(|a| a.as_str().to_owned())
            .ok_or_else(|| format!("{k} es nada, sugerir o lanzar, no {value:?}")),
        MODEL_STALL => number(MODEL_STALL, value, *STALL_RANGE.start(), *STALL_RANGE.end()),
        MELBA_LONG_TOKENS => number(MELBA_LONG_TOKENS, value, 1_000, 10_000_000),
        MELBA_RISK_LINES => number(MELBA_RISK_LINES, value, 1, 1_000_000),
        MELBA_RISK_FILES => number(MELBA_RISK_FILES, value, 1, 10_000),
        MELBA_RISK_PATHS => {
            let parts: Vec<&str> = value.split(',').map(str::trim).collect();
            if parts.iter().any(|p| p.is_empty()) {
                Err(format!(
                    "{MELBA_RISK_PATHS}: patrones separados por comas, sin vacíos: {value:?}"
                ))
            } else {
                Ok(parts.join(", "))
            }
        }
        SPEND_SESSION | SPEND_DAY => {
            let v = value.trim();
            if v.is_empty() {
                return Ok(String::new());
            }
            crate::usage::parse_usd_per_mtok(v)
                .map(|m| (m.0 as f64 / 1e6).to_string())
                .map_err(|_| format!("{key}: un monto en US$ ≥ 0 o vacío, no {value:?}"))
        }
        other => {
            let known: Vec<&str> = KEYS.iter().map(|(k, _, _)| *k).collect();
            Err(format!(
                "no existe la opción {other:?}; las que hay: {}",
                known.join(", ")
            ))
        }
    }
}

fn number(key: &str, value: &str, min: u64, max: u64) -> Result<String, String> {
    match value.trim().replace(['_', '.'], "").parse::<u64>() {
        Ok(n) if (min..=max).contains(&n) => Ok(n.to_string()),
        _ => Err(format!("{key} va de {min} a {max}, no {value:?}")),
    }
}

/// El valor guardado de `key` si es válido; si no, el de por defecto.
/// La lista de respaldo (`model.fallback`): `proveedor/modelo` separados por
/// comas, sin vacíos ni repetidos.
pub fn fallback_list(value: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for part in value.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let spec = ModelRef::parse(part)?.to_string();
        if !out.contains(&spec) {
            out.push(spec);
        }
    }
    Ok(out)
}

pub fn value_of<'a>(pairs: &'a [(&'a str, &'a str)], key: &str) -> String {
    pairs
        .iter()
        .rev()
        .find(|(k, _)| *k == key)
        .and_then(|(_, v)| validate(key, v).ok())
        .or_else(|| {
            KEYS.iter()
                .find(|(k, _, _)| *k == key)
                .map(|(_, d, _)| (*d).to_owned())
        })
        .unwrap_or_default()
}

/// Milisegundos sin respuesta del modelo antes de cortar la llamada (#258).
pub fn stall_ms(pairs: &[(&str, &str)]) -> u64 {
    value_of(pairs, MODEL_STALL)
        .parse::<u64>()
        .unwrap_or(DEFAULT_STALL_SECS)
        .saturating_mul(1000)
}

/// Ruteo y reglas de riesgo de Melba, de lo guardado.
pub fn melba(pairs: &[(&str, &str)]) -> (Routing, RiskRules) {
    let num = |k: &str, d: u64| value_of(pairs, k).parse().unwrap_or(d);
    let mut routing = Routing {
        long_tokens: num(MELBA_LONG_TOKENS, DEFAULT_LONG_TOKENS),
        ..Routing::default()
    };
    for (r, row) in MELBA_ROUTES.iter().enumerate() {
        for (l, key) in row.iter().enumerate() {
            routing.cells[r][l] = ModelRef::parse(&value_of(pairs, key)).ok();
        }
    }
    let rules = RiskRules {
        critical: value_of(pairs, MELBA_RISK_PATHS)
            .split(',')
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty())
            .collect(),
        max_lines: num(MELBA_RISK_LINES, DEFAULT_MAX_LINES),
        max_files: num(MELBA_RISK_FILES, DEFAULT_MAX_FILES),
    };
    (routing, rules)
}

/// Los umbrales de aviso de gasto `(sesión, día)` en micro-USD; `None`:
/// apagado.
pub fn spend_limits(pairs: &[(&str, &str)]) -> (Option<crate::MicroUsd>, Option<crate::MicroUsd>) {
    let get = |k| {
        let v = value_of(pairs, k);
        (!v.is_empty())
            .then(|| crate::usage::parse_usd_per_mtok(&v).ok())
            .flatten()
    };
    (get(SPEND_SESSION), get(SPEND_DAY))
}

/// Qué hacer solo con un cambio de riesgo `risk`.
pub fn melba_auto(pairs: &[(&str, &str)], risk: Risk) -> AutoAction {
    AutoAction::parse(&value_of(pairs, MELBA_AUTO[risk as usize]))
        .unwrap_or_else(|| AutoAction::default_for(risk))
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
        assert_eq!(Settings::from_pairs([]).manolo, ManoloMode::Auto);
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
        assert_eq!(value_of(&[(MAX_AGENTS, "0")], MAX_AGENTS), "3");
        assert_eq!(value_of(&[(MAX_AGENTS, "7")], MAX_AGENTS), "7");
    }

    #[test]
    fn como_se_dibuja_manolo() {
        assert_eq!(validate(TUI_MANOLO, " Gráficos "), Ok("graficos".into()));
        assert_eq!(validate(TUI_MANOLO, "apagado"), Ok("apagado".into()));
        assert!(validate(TUI_MANOLO, "sixel").is_err());
        let s = Settings::from_pairs([(TUI_MANOLO, "bloques")]);
        assert_eq!(s.manolo, ManoloMode::Blocks);
        for v in ManoloMode::VALUES {
            assert_eq!(ManoloMode::parse(v).map(ManoloMode::as_str), Some(*v));
        }
        assert!(spec(TUI_MANOLO).is_some());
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
                Kind::Text { hint } => {
                    assert!(!hint.is_empty(), "{key}");
                    assert_eq!(validate(key, default).as_deref(), Ok(*default), "{key}");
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

    #[test]
    fn ruteo_y_riesgo_de_melba() {
        assert_eq!(
            DEFAULT_RISK_PATHS.split(", ").collect::<Vec<_>>(),
            crate::melba::DEFAULT_CRITICAL
        );
        // Por defecto: sin celdas, 60.000 tokens y las reglas de siempre.
        let (routing, rules) = melba(&[]);
        assert_eq!(
            routing,
            Routing {
                long_tokens: 60_000,
                ..Routing::default()
            }
        );
        assert_eq!(rules, RiskRules::default());

        assert_eq!(
            validate(MELBA_ROUTE_HIGH, " groq/llama-4 "),
            Ok("groq/llama-4".into())
        );
        assert_eq!(validate(MELBA_ROUTE_HIGH, "  "), Ok(String::new()));
        assert!(validate(MELBA_ROUTE_HIGH, "acme/x").is_err());
        assert!(validate(MELBA_ROUTE_LOW_LONG, "sin-barra").is_err());
        assert_eq!(
            validate(MELBA_RISK_PATHS, "src/**,  infra/**"),
            Ok("src/**, infra/**".into())
        );
        assert!(validate(MELBA_RISK_PATHS, "a,,b").is_err());
        assert!(validate(MELBA_LONG_TOKENS, "999").is_err());

        let (routing, rules) = melba(&[
            (MELBA_ROUTE_HIGH, "anthropic/opus"),
            (MELBA_ROUTE_LOW_LONG, "gemini/flash"),
            (MELBA_LONG_TOKENS, "80000"),
            (MELBA_RISK_PATHS, "src/**"),
            (MELBA_RISK_LINES, "10"),
            // Lo inválido guardado a mano se ignora.
            (MELBA_RISK_FILES, "0"),
        ]);
        assert_eq!(routing.long_tokens, 80_000);
        assert_eq!(
            routing
                .cell(crate::melba::Risk::High, false)
                .map(ToString::to_string),
            Some("anthropic/opus".into())
        );
        assert_eq!(
            routing
                .cell(crate::melba::Risk::Low, true)
                .map(ToString::to_string),
            Some("gemini/flash".into())
        );
        assert!(routing.cell(crate::melba::Risk::Medium, false).is_none());
        // Melba sola: por defecto nada / sugerir / lanzar; configurable.
        let acts: Vec<_> = Risk::ALL.iter().map(|r| melba_auto(&[], *r)).collect();
        assert_eq!(
            acts,
            [AutoAction::Nothing, AutoAction::Suggest, AutoAction::Launch]
        );
        assert_eq!(
            melba_auto(&[(MELBA_AUTO_LOW, "lanzar")], Risk::Low),
            AutoAction::Launch
        );
        assert!(validate(MELBA_AUTO_HIGH, "siempre").is_err());
        assert_eq!(
            rules,
            RiskRules {
                critical: vec!["src/**".into()],
                max_lines: 10,
                max_files: 5
            }
        );
    }

    #[test]
    fn la_lista_de_respaldo_se_normaliza() {
        assert_eq!(
            validate(
                MODEL_FALLBACK,
                " groq/openai/gpt-oss-120b ,cerebras/gpt-oss-120b,, groq/openai/gpt-oss-120b"
            ),
            Ok("groq/openai/gpt-oss-120b, cerebras/gpt-oss-120b".to_owned())
        );
        assert_eq!(validate(MODEL_FALLBACK, " "), Ok(String::new()));
        assert!(validate(MODEL_FALLBACK, "groq/x, sin-barra").is_err());
    }
}
