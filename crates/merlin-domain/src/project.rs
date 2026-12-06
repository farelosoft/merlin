//! Proyectos: un repo git que merlin recuerda (ADR-0012). Se identifican
//! por su raíz; el nombre es para las personas y no se repite.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Project {
    /// Único entre los proyectos registrados.
    pub name: String,
    /// Raíz del repo, absoluta y canónica. Es la identidad del proyecto.
    pub root: String,
}

/// Nombre para un repo nuevo: la última parte de su raíz, con `-2`, `-3`…
/// si ese nombre ya lo usa otro (`taken`).
pub fn project_name(root: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = root
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("proyecto");
    if !taken(base) {
        return base.to_owned();
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|name| !taken(name))
        .unwrap_or_else(|| base.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_nombre_es_la_carpeta_del_repo() {
        assert_eq!(project_name("/home/ana/pagos", |_| false), "pagos");
        assert_eq!(project_name("/home/ana/pagos/", |_| false), "pagos");
        assert_eq!(project_name("/", |_| false), "proyecto");
    }

    #[test]
    fn si_el_nombre_esta_tomado_se_numera() {
        let taken = ["pagos", "pagos-2"];
        assert_eq!(
            project_name("/otro/pagos", |n| taken.contains(&n)),
            "pagos-3"
        );
    }
}
