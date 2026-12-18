//! Clases de permiso y política por repo.
//!
//! La clase la define el puerto (no el modelo ni el prompt). La política decide
//! `Allow | Ask | Deny`; el sandbox hace cumplir lo que el dominio aprobó.

use serde::{Deserialize, Serialize};

/// Clase de permiso de una operación. El orden importa: `Read < Write < Destructive`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionClass {
    Read,
    Write,
    Destructive,
}

/// Qué hacer con una petición. El orden importa: `Allow < Ask < Deny` (más restrictivo gana).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Allow,
    Ask,
    Deny,
}

/// Lo que se quiere ejecutar, tal como lo ve la política.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRequest<'a> {
    pub tool: &'a str,
    pub class: PermissionClass,
    /// Rutas relativas al workspace que la tool toca (vacío si no aplica).
    pub paths: &'a [&'a str],
    /// La persona ya aceptó esta acción en la sesión (p. ej. publicar la
    /// rama con `pr.open`): una escritura así no vuelve a preguntar, salvo
    /// que una regla lo pida.
    pub granted: bool,
}

/// Patrón tipo glob: `*` no cruza `/`, `**` sí. Sin dependencias.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PathPattern(String);

impl PathPattern {
    pub fn new(p: impl Into<String>) -> Self {
        Self(p.into())
    }

    pub fn matches(&self, text: &str) -> bool {
        glob(self.0.as_bytes(), text.as_bytes())
    }
}

fn glob(p: &[u8], t: &[u8]) -> bool {
    match p {
        [] => t.is_empty(),
        [b'*', b'*', rest @ ..] => {
            // `**/` también puede no consumir ningún directorio.
            let rest_no_slash = rest.strip_prefix(b"/").unwrap_or(rest);
            (0..=t.len()).any(|i| glob(rest, &t[i..]) || glob(rest_no_slash, &t[i..]))
        }
        [b'*', rest @ ..] => {
            let seg = t.iter().position(|&c| c == b'/').unwrap_or(t.len());
            (0..=seg).any(|i| glob(rest, &t[i..]))
        }
        [c, rest @ ..] => t.first() == Some(c) && glob(rest, &t[1..]),
    }
}

/// Una regla de `merlin.toml`. Los campos ausentes no filtran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    #[serde(default)]
    pub class: Option<PermissionClass>,
    /// Patrón sobre el nombre de la tool (p. ej. `fs.*`).
    #[serde(default)]
    pub tool: Option<PathPattern>,
    /// Patrón sobre las rutas tocadas (p. ej. `src/**`).
    #[serde(default)]
    pub path: Option<PathPattern>,
    pub decision: Decision,
}

impl Rule {
    fn applies(&self, req: &ToolRequest<'_>) -> bool {
        if self.class.is_some_and(|c| c != req.class) {
            return false;
        }
        if self.tool.as_ref().is_some_and(|p| !p.matches(req.tool)) {
            return false;
        }
        match &self.path {
            None => true,
            // Permitir exige que TODAS las rutas caigan en el patrón; restringir basta con una.
            Some(p) if self.decision == Decision::Allow => {
                !req.paths.is_empty() && req.paths.iter().all(|x| p.matches(x))
            }
            Some(p) => req.paths.iter().any(|x| p.matches(x)),
        }
    }
}

/// Tools de clase `write` permitidas sin reglas (ADR-0021 §5): son locales y
/// se deshacen con git. Una regla del repo las puede endurecer.
pub const ALLOWED_WRITES: &[&str] = &["git.commit"];

/// Tools que siempre pregunta: las responde un humano, ni una regla del
/// repo ni `--yes` las aprueban solas (ADR-0023 §0: los criterios los
/// aprueba la persona).
pub const HUMAN_ONLY: &[&str] = &["criteria.propose"];

/// Política de permisos de un repo.
///
/// Sin reglas que apliquen: `Read → Allow`, `Write → Ask` (salvo
/// [`ALLOWED_WRITES`]), `Destructive → Ask`.
/// Con varias reglas que aplican gana la más restrictiva (independiente del orden).
/// `Destructive` nunca termina en `Allow`, diga lo que diga una regla.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionPolicy {
    #[serde(default)]
    pub rules: Vec<Rule>,
}

impl PermissionPolicy {
    pub fn new(rules: Vec<Rule>) -> Self {
        Self { rules }
    }

    pub fn decide(&self, req: &ToolRequest<'_>) -> Decision {
        let from_rules = self
            .rules
            .iter()
            .filter(|r| r.applies(req))
            .map(|r| r.decision)
            .max();
        let d = from_rules.unwrap_or(match req.class {
            PermissionClass::Read => Decision::Allow,
            PermissionClass::Write if req.granted || ALLOWED_WRITES.contains(&req.tool) => {
                Decision::Allow
            }
            PermissionClass::Write | PermissionClass::Destructive => Decision::Ask,
        });
        if req.class == PermissionClass::Destructive || HUMAN_ONLY.contains(&req.tool) {
            d.max(Decision::Ask)
        } else {
            d
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn los_criterios_siempre_los_aprueba_un_humano() {
        let mut p = PermissionPolicy::default();
        assert_eq!(
            p.decide(&req("criteria.propose", PermissionClass::Write, &[])),
            Decision::Ask
        );
        p.rules.push(Rule {
            tool: Some(PathPattern::new("criteria.propose")),
            path: None,
            class: None,
            decision: Decision::Allow,
        });
        let mut r = req("criteria.propose", PermissionClass::Write, &[]);
        r.granted = true;
        assert_eq!(p.decide(&r), Decision::Ask);
    }

    fn req<'a>(tool: &'a str, class: PermissionClass, paths: &'a [&'a str]) -> ToolRequest<'a> {
        ToolRequest {
            tool,
            class,
            paths,
            granted: false,
        }
    }
    fn rule(
        class: Option<PermissionClass>,
        tool: Option<&str>,
        path: Option<&str>,
        d: Decision,
    ) -> Rule {
        Rule {
            class,
            tool: tool.map(PathPattern::new),
            path: path.map(PathPattern::new),
            decision: d,
        }
    }

    #[test]
    fn defaults_por_clase() {
        let p = PermissionPolicy::default();
        assert_eq!(
            p.decide(&req("fs.read", PermissionClass::Read, &[])),
            Decision::Allow
        );
        assert_eq!(
            p.decide(&req("fs.edit", PermissionClass::Write, &[])),
            Decision::Ask
        );
        assert_eq!(
            p.decide(&req("shell", PermissionClass::Destructive, &[])),
            Decision::Ask
        );
    }

    #[test]
    fn destructive_nunca_se_permite_solo() {
        let p = PermissionPolicy::new(vec![rule(None, None, None, Decision::Allow)]);
        assert_eq!(
            p.decide(&req("git.push", PermissionClass::Destructive, &[])),
            Decision::Ask
        );
        let deny = PermissionPolicy::new(vec![rule(
            Some(PermissionClass::Destructive),
            None,
            None,
            Decision::Deny,
        )]);
        assert_eq!(
            deny.decide(&req("git.push", PermissionClass::Destructive, &[])),
            Decision::Deny
        );
    }

    #[test]
    fn gana_la_regla_mas_restrictiva_sin_importar_el_orden() {
        let a = rule(None, Some("fs.*"), None, Decision::Allow);
        let d = rule(None, None, Some("secrets/**"), Decision::Deny);
        let r = req("fs.write", PermissionClass::Write, &["secrets/key.pem"]);
        assert_eq!(
            PermissionPolicy::new(vec![a.clone(), d.clone()]).decide(&r),
            Decision::Deny
        );
        assert_eq!(PermissionPolicy::new(vec![d, a]).decide(&r), Decision::Deny);
    }

    #[test]
    fn allow_por_ruta_exige_todas_las_rutas() {
        let p = PermissionPolicy::new(vec![rule(
            Some(PermissionClass::Write),
            None,
            Some("src/**"),
            Decision::Allow,
        )]);
        assert_eq!(
            p.decide(&req(
                "fs.edit",
                PermissionClass::Write,
                &["src/a.rs", "src/b/c.rs"]
            )),
            Decision::Allow
        );
        // Una ruta fuera de src: la regla no aplica → default Ask.
        assert_eq!(
            p.decide(&req(
                "fs.edit",
                PermissionClass::Write,
                &["src/a.rs", "Cargo.toml"]
            )),
            Decision::Ask
        );
        // Sin rutas, un Allow por ruta no aplica.
        assert_eq!(
            p.decide(&req("fs.edit", PermissionClass::Write, &[])),
            Decision::Ask
        );
    }

    #[test]
    fn glob() {
        let p = PathPattern::new;
        assert!(p("src/*.rs").matches("src/main.rs"));
        assert!(!p("src/*.rs").matches("src/a/main.rs"));
        assert!(p("src/**/*.rs").matches("src/main.rs"));
        assert!(p("src/**/*.rs").matches("src/a/b/main.rs"));
        assert!(p("**").matches("cualquier/cosa"));
        assert!(p("fs.*").matches("fs.read"));
        assert!(!p("fs.*").matches("shell"));
        assert!(!p("src/**").matches("srcx/a"));
    }

    #[test]
    fn regla_desde_toml_compatible_con_serde() {
        let json = r#"{"rules":[{"class":"write","path":"src/**","decision":"allow"}]}"#;
        let p: PermissionPolicy = serde_json::from_str(json).expect("json válido");
        assert_eq!(p.rules[0].decision, Decision::Allow);
    }

    #[test]
    fn git_commit_permitido_salvo_que_el_repo_lo_endurezca() {
        let p = PermissionPolicy::default();
        assert_eq!(
            p.decide(&req("git.commit", PermissionClass::Write, &[])),
            Decision::Allow
        );
        assert_eq!(
            p.decide(&req("fs.write", PermissionClass::Write, &["a"])),
            Decision::Ask
        );
        let strict = PermissionPolicy::new(vec![Rule {
            class: Some(PermissionClass::Write),
            tool: None,
            path: None,
            decision: Decision::Ask,
        }]);
        assert_eq!(
            strict.decide(&req("git.commit", PermissionClass::Write, &[])),
            Decision::Ask
        );
    }

    #[test]
    fn una_escritura_concedida_no_vuelve_a_preguntar() {
        let mut r = req("pr.open", PermissionClass::Write, &[]);
        assert_eq!(PermissionPolicy::default().decide(&r), Decision::Ask);
        r.granted = true;
        assert_eq!(PermissionPolicy::default().decide(&r), Decision::Allow);
        // Una regla la endurece; lo destructive nunca se concede.
        let strict = PermissionPolicy::new(vec![Rule {
            class: None,
            tool: Some(PathPattern::new("pr.*")),
            path: None,
            decision: Decision::Ask,
        }]);
        assert_eq!(strict.decide(&r), Decision::Ask);
        r.class = PermissionClass::Destructive;
        assert_eq!(PermissionPolicy::default().decide(&r), Decision::Ask);
    }
}
