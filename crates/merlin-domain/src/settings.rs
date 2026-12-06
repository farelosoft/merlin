//! Configuración global de merlin (la de `~/.merlin`, no la de un repo).
//! Se guarda como pares clave/valor; aquí están las claves que existen, sus
//! valores por defecto y qué es válido.

/// Agentes trabajando a la vez como mucho (ADR-0012).
pub const MAX_AGENTS: &str = "max-agents";

/// Claves que existen, con su valor por defecto y su descripción.
pub const KEYS: &[(&str, &str, &str)] = &[(
    MAX_AGENTS,
    "3",
    "agentes trabajando a la vez (1 a 32); los turnos de más esperan su lugar",
)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub max_agents: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { max_agents: 3 }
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
        if key == MAX_AGENTS
            && let Ok(n) = value.parse()
        {
            self.max_agents = n;
        }
    }

    /// El valor de cada clave, en el orden de [`KEYS`].
    pub fn pairs(&self) -> Vec<(&'static str, String)> {
        vec![(MAX_AGENTS, self.max_agents.to_string())]
    }
}

/// Comprueba un valor para `key` y lo devuelve normalizado.
pub fn validate(key: &str, value: &str) -> Result<String, String> {
    match key {
        MAX_AGENTS => match value.trim().parse::<u32>() {
            Ok(n @ 1..=32) => Ok(n.to_string()),
            _ => Err(format!("{MAX_AGENTS} va de 1 a 32, no {value:?}")),
        },
        other => {
            let known: Vec<&str> = KEYS.iter().map(|(k, _, _)| *k).collect();
            Err(format!(
                "no existe la opción {other:?}; las que hay: {}",
                known.join(", ")
            ))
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
        assert_eq!(s.pairs(), [(MAX_AGENTS, "3".to_owned())]);
    }
}
