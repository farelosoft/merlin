//! Reglas puras de Melba que no dependen del diff (ADR-0018 §7 y §9): el
//! riesgo del cambio y el ruteo del modelo. Las calcula el harness, nunca
//! el modelo.

use crate::permission::PathPattern;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Riesgo del cambio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Low,
    Medium,
    High,
}

impl Risk {
    pub const ALL: [Risk; 3] = [Risk::Low, Risk::Medium, Risk::High];

    /// Nombre en las claves de configuración (`melba.route.<riesgo>`).
    pub fn as_str(self) -> &'static str {
        match self {
            Risk::Low => "low",
            Risk::Medium => "medium",
            Risk::High => "high",
        }
    }

    /// Para una persona.
    pub fn label(self) -> &'static str {
        match self {
            Risk::Low => "bajo",
            Risk::Medium => "medio",
            Risk::High => "alto",
        }
    }
}

/// Rutas críticas por defecto: un cambio que las toca es de riesgo alto.
pub const DEFAULT_CRITICAL: &[&str] = &[
    "**/auth/**",
    "**/security/**",
    "**/pagos/**",
    "**/payments/**",
    "**/billing/**",
    "**/migrations/**",
    "**/infra/**",
    "**/deploy/**",
    ".github/workflows/**",
    "Dockerfile*",
    "**/*sandbox*/**",
];

/// Manifiestos de dependencias: cambiarlos es riesgo alto.
pub const MANIFESTS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "requirements.txt",
    "Pipfile",
    "setup.py",
    "go.mod",
    "Gemfile",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "composer.json",
    "mix.exs",
    "pubspec.yaml",
];

pub const DEFAULT_MAX_LINES: u64 = 150;
pub const DEFAULT_MAX_FILES: u64 = 5;

/// Umbrales y rutas del riesgo. Se configuran (`melba.risk.*`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RiskRules {
    pub critical: Vec<String>,
    /// Más líneas cambiadas que esto es riesgo medio.
    pub max_lines: u64,
    /// Más archivos que esto es riesgo medio.
    pub max_files: u64,
}

impl Default for RiskRules {
    fn default() -> Self {
        Self {
            critical: DEFAULT_CRITICAL.iter().map(|s| (*s).to_owned()).collect(),
            max_lines: DEFAULT_MAX_LINES,
            max_files: DEFAULT_MAX_FILES,
        }
    }
}

/// Un archivo del cambio, para clasificarlo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Changed<'a> {
    pub path: &'a str,
    pub added: u32,
    pub removed: u32,
    pub deleted: bool,
}

/// El riesgo y por qué, en una frase («toca `src/auth/session.rs`»).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RiskAssessment {
    pub level: Risk,
    pub reason: String,
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Un patrón sin `/` vale para el nombre del archivo en cualquier carpeta
/// (como en `.gitignore`); con `/`, para la ruta completa.
pub fn path_matches(pattern: &str, path: &str) -> bool {
    let p = PathPattern::new(pattern);
    p.matches(path) || (!pattern.contains('/') && p.matches(basename(path)))
}

/// Archivo de tests, por convención de nombre o de carpeta.
pub fn is_test_path(path: &str) -> bool {
    let name = basename(path);
    path.split('/')
        .any(|seg| matches!(seg, "tests" | "test" | "__tests__" | "spec"))
        || name.starts_with("test_")
        || name.contains("_test.")
        || name.contains(".test.")
        || name.contains("_spec.")
        || name.contains(".spec.")
}

/// Clasifica el cambio (de la rama completa, no del turno).
pub fn classify(files: &[Changed<'_>], rules: &RiskRules) -> RiskAssessment {
    let high = |reason: String| RiskAssessment {
        level: Risk::High,
        reason,
    };
    for f in files {
        if let Some(p) = rules.critical.iter().find(|p| path_matches(p, f.path)) {
            return high(format!("toca `{}` (ruta crítica `{p}`)", f.path));
        }
    }
    if let Some(f) = files.iter().find(|f| MANIFESTS.contains(&basename(f.path))) {
        return high(format!("cambia dependencias (`{}`)", f.path));
    }
    let lines: u64 = files
        .iter()
        .map(|f| u64::from(f.added) + u64::from(f.removed))
        .sum();
    let medium = |reason: String| RiskAssessment {
        level: Risk::Medium,
        reason,
    };
    if lines > rules.max_lines {
        return medium(format!(
            "{lines} líneas cambiadas (más de {})",
            rules.max_lines
        ));
    }
    if files.len() as u64 > rules.max_files {
        return medium(format!(
            "{} archivos (más de {})",
            files.len(),
            rules.max_files
        ));
    }
    if let Some(f) = files.iter().find(|f| f.deleted && is_test_path(f.path)) {
        return medium(format!("borra tests (`{}`)", f.path));
    }
    RiskAssessment {
        level: Risk::Low,
        reason: format!("{} archivos, {lines} líneas", files.len()),
    }
}

/// Proveedores que merlin conoce (con adaptador o planeados).
pub const KNOWN_PROVIDERS: &[&str] = &[
    "gemini",
    "anthropic",
    "openai",
    "groq",
    "cerebras",
    "openrouter",
    "claude-cli",
];

/// Un modelo de un proveedor: `proveedor/modelo`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
}

impl ModelRef {
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let Some((provider, model)) = s.split_once('/') else {
            return Err(format!("se espera proveedor/modelo, no {s:?}"));
        };
        if !KNOWN_PROVIDERS.contains(&provider) {
            return Err(format!(
                "proveedor desconocido {provider:?}; los que hay: {}",
                KNOWN_PROVIDERS.join(", ")
            ));
        }
        if model.is_empty() || model.chars().any(char::is_whitespace) {
            return Err(format!("modelo inválido en {s:?}"));
        }
        Ok(Self {
            provider: provider.to_owned(),
            model: model.to_owned(),
        })
    }
}

impl fmt::Display for ModelRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.provider, self.model)
    }
}

pub const DEFAULT_LONG_TOKENS: u64 = 60_000;

/// Tabla de ruteo: 3 riesgos × 2 tamaños, cada celda opcional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Routing {
    /// `[riesgo][largo]`, en el orden de [`Risk::ALL`].
    pub cells: [[Option<ModelRef>; 2]; 3],
    /// Un diff de más tokens que esto es largo.
    pub long_tokens: u64,
}

impl Routing {
    pub fn cell(&self, risk: Risk, long: bool) -> Option<&ModelRef> {
        self.cells[risk as usize][usize::from(long)].as_ref()
    }
}

/// Qué modelo usa Melba y cómo se llegó a él.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Routed {
    /// La primera celda que aplicaba, si había alguna.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested: Option<String>,
    /// El modelo que se usa: `proveedor/modelo`, o el de la sesión tal cual.
    pub used: String,
    /// Por qué no se usó lo pedido (proveedor sin adaptador o sin key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Elige el modelo. Respaldo: (riesgo, largo) → (riesgo, normal) → el de la
/// sesión. Una celda cuyo proveedor no está disponible (`available` da el
/// motivo) se salta y queda dicho en `note`.
pub fn route(
    routing: &Routing,
    risk: Risk,
    diff_tokens: u64,
    session_model: &str,
    available: impl Fn(&ModelRef) -> Result<(), String>,
) -> Routed {
    let long = diff_tokens > routing.long_tokens;
    let mut candidates = Vec::with_capacity(2);
    if long {
        candidates.extend(routing.cell(risk, true));
    }
    candidates.extend(routing.cell(risk, false));
    let requested = candidates.first().map(ToString::to_string);
    let mut skipped = Vec::new();
    for m in candidates {
        match available(m) {
            Ok(()) => {
                return Routed {
                    requested,
                    used: m.to_string(),
                    note: (!skipped.is_empty()).then(|| skipped.join("; ")),
                };
            }
            Err(why) => skipped.push(format!("{m}: {why}")),
        }
    }
    Routed {
        requested,
        used: session_model.to_owned(),
        note: (!skipped.is_empty())
            .then(|| format!("{}; se usa el modelo de la sesión", skipped.join("; "))),
    }
}

/// Qué hacer, sin que nadie lo pida, al terminar un turno que escribió
/// archivos (ADR-0018 §8): `melba.auto.<riesgo>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoAction {
    Nothing,
    Suggest,
    Launch,
}

impl AutoAction {
    pub const VALUES: &[&str] = &["nada", "sugerir", "lanzar"];

    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_lowercase().as_str() {
            "nada" => Some(Self::Nothing),
            "sugerir" => Some(Self::Suggest),
            "lanzar" => Some(Self::Launch),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nothing => "nada",
            Self::Suggest => "sugerir",
            Self::Launch => "lanzar",
        }
    }

    /// Por defecto: bajo → nada, medio → sugerir, alto → lanzar.
    pub fn default_for(risk: Risk) -> Self {
        match risk {
            Risk::Low => Self::Nothing,
            Risk::Medium => Self::Suggest,
            Risk::High => Self::Launch,
        }
    }
}

/// Rondas agente ↔ Melba como mucho en modo autónomo antes de escalar.
pub const MAX_AUTONOMOUS_ROUNDS: u32 = 3;

/// Qué sigue después de un veredicto en modo autónomo (cuando exista, con
/// Bob). Punto de extensión: el daemon todavía no lo usa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterVerdict {
    /// Nada que corregir.
    Done,
    /// Los hallazgos van al agente para la ronda `round` (desde 1).
    PassToAgent { round: u32 },
    /// Pasaron las rondas: decide la persona.
    Escalate,
}

/// `rejected`: el veredicto fue «rechaza». `rounds`: rondas ya hechas.
pub fn after_verdict(rejected: bool, rounds: u32) -> AfterVerdict {
    if !rejected {
        AfterVerdict::Done
    } else if rounds < MAX_AUTONOMOUS_ROUNDS {
        AfterVerdict::PassToAgent { round: rounds + 1 }
    } else {
        AfterVerdict::Escalate
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(path: &str, added: u32) -> Changed<'_> {
        Changed {
            path,
            added,
            removed: 0,
            deleted: false,
        }
    }

    #[test]
    fn rutas_criticas_y_manifiestos_son_alto() {
        let r = RiskRules::default();
        for p in [
            "src/auth/session.rs",
            "auth/x.go",
            "crates/merlin-sandbox/src/lib.rs",
            ".github/workflows/ci.yml",
            "Dockerfile",
            "docker/Dockerfile.dev",
            "db/migrations/001.sql",
        ] {
            let a = classify(&[ch(p, 1)], &r);
            assert_eq!(a.level, Risk::High, "{p}");
            assert!(a.reason.contains(p), "{}", a.reason);
        }
        let a = classify(&[ch("apps/web/package.json", 1)], &r);
        assert_eq!(a.level, Risk::High);
        assert!(a.reason.contains("dependencias"));
        assert_eq!(classify(&[ch("src/authors.rs", 1)], &r).level, Risk::Low);
    }

    #[test]
    fn umbrales_y_tests_borrados_son_medio() {
        let r = RiskRules::default();
        assert_eq!(classify(&[ch("src/a.rs", 150)], &r).level, Risk::Low);
        assert_eq!(classify(&[ch("src/a.rs", 151)], &r).level, Risk::Medium);
        let six: Vec<String> = (0..6).map(|i| format!("src/{i}.rs")).collect();
        let files: Vec<_> = six.iter().map(|p| ch(p, 1)).collect();
        assert_eq!(classify(&files[..5], &r).level, Risk::Low);
        assert!(classify(&files, &r).reason.contains("6 archivos"));
        let del = Changed {
            path: "tests/cobro.rs",
            added: 0,
            removed: 3,
            deleted: true,
        };
        let a = classify(&[del], &r);
        assert_eq!(
            (a.level, a.reason.contains("borra tests")),
            (Risk::Medium, true)
        );
        // Configurables.
        let strict = RiskRules {
            critical: vec!["src/**".into()],
            max_lines: 10,
            max_files: 1,
        };
        assert_eq!(classify(&[ch("src/a.rs", 1)], &strict).level, Risk::High);
        assert_eq!(classify(&[ch("lib/a.rs", 11)], &strict).level, Risk::Medium);
    }

    #[test]
    fn nombres_de_tests() {
        for p in [
            "tests/a.rs",
            "src/a_test.go",
            "web/a.test.ts",
            "test_a.py",
            "spec/a_spec.rb",
        ] {
            assert!(is_test_path(p), "{p}");
        }
        assert!(!is_test_path("src/testing.rs"));
    }

    #[test]
    fn model_ref_valida_formato_y_proveedor() {
        let m = ModelRef::parse(" groq/llama-4 ").expect("ok");
        assert_eq!(m.to_string(), "groq/llama-4");
        assert!(ModelRef::parse("llama").is_err());
        assert!(ModelRef::parse("acme/x").is_err());
        assert!(ModelRef::parse("gemini/").is_err());
        assert!(ModelRef::parse("gemini/a b").is_err());
    }

    fn table() -> Routing {
        let m = |s: &str| Some(ModelRef::parse(s).expect("m"));
        Routing {
            cells: [
                [m("gemini/low"), m("gemini/low-long")],
                [m("gemini/medium"), None],
                [m("anthropic/high"), m("anthropic/high-long")],
            ],
            long_tokens: DEFAULT_LONG_TOKENS,
        }
    }

    fn only_gemini(m: &ModelRef) -> Result<(), String> {
        if m.provider == "gemini" {
            Ok(())
        } else {
            Err("sin adaptador".into())
        }
    }

    #[test]
    fn cada_celda_y_el_respaldo() {
        let t = table();
        let ok = |_: &ModelRef| Ok(());
        let cases = [
            (Risk::Low, 10, "gemini/low"),
            (Risk::Low, 60_001, "gemini/low-long"),
            (Risk::Medium, 10, "gemini/medium"),
            // Sin celda larga: baja a la normal.
            (Risk::Medium, 60_001, "gemini/medium"),
            (Risk::High, 10, "anthropic/high"),
            (Risk::High, 60_001, "anthropic/high-long"),
        ];
        for (risk, tokens, want) in cases {
            let r = route(&t, risk, tokens, "sesion", ok);
            assert_eq!((r.used.as_str(), r.note), (want, None), "{risk:?} {tokens}");
        }
        // Sin tabla: el modelo de la sesión, sin pedir nada.
        let r = route(&Routing::default(), Risk::High, 10, "sesion", ok);
        assert_eq!(
            r,
            Routed {
                requested: None,
                used: "sesion".into(),
                note: None
            }
        );
    }

    #[test]
    fn proveedor_no_disponible_baja_al_siguiente_y_lo_dice() {
        let mut t = table();
        // Largo y normal sin disponibilidad: la sesión.
        let r = route(&t, Risk::High, 60_001, "sesion", only_gemini);
        assert_eq!(r.requested.as_deref(), Some("anthropic/high-long"));
        assert_eq!(r.used, "sesion");
        let note = r.note.expect("nota");
        assert!(
            note.contains("anthropic/high-long: sin adaptador"),
            "{note}"
        );
        assert!(note.contains("anthropic/high: sin adaptador"), "{note}");
        assert!(note.contains("modelo de la sesión"), "{note}");
        // Largo no disponible, normal sí.
        t.cells[2][0] = Some(ModelRef::parse("gemini/high").expect("m"));
        let r = route(&t, Risk::High, 60_001, "sesion", only_gemini);
        assert_eq!(r.used, "gemini/high");
        assert!(r.note.is_some_and(|n| n.starts_with("anthropic/high-long")));
    }

    #[test]
    fn acciones_automaticas_y_rondas_autonomas() {
        assert_eq!(AutoAction::default_for(Risk::Low), AutoAction::Nothing);
        assert_eq!(AutoAction::default_for(Risk::Medium), AutoAction::Suggest);
        assert_eq!(AutoAction::default_for(Risk::High), AutoAction::Launch);
        for v in AutoAction::VALUES {
            assert_eq!(AutoAction::parse(v).map(AutoAction::as_str), Some(*v));
        }
        assert_eq!(AutoAction::parse(" Lanzar "), Some(AutoAction::Launch));
        assert_eq!(AutoAction::parse("siempre"), None);

        assert_eq!(after_verdict(false, 0), AfterVerdict::Done);
        assert_eq!(
            after_verdict(true, 0),
            AfterVerdict::PassToAgent { round: 1 }
        );
        assert_eq!(
            after_verdict(true, 2),
            AfterVerdict::PassToAgent { round: 3 }
        );
        assert_eq!(after_verdict(true, 3), AfterVerdict::Escalate);
    }
}
