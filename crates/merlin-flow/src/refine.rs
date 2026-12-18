//! Dejar refinada una HU en su tracker (ADR-0023 §0, HU #244): el harness
//! arma el cuerpo con lo que aprobó el humano, lo sube con la etiqueta
//! `refinada` y la pasa a *Lista* en su tablero. El modelo no manda ni
//! recibe el cuerpo.
//!
//! Nada de esto decide si los criterios valen: valen desde `CriteriaAgreed`
//! en la sesión. Lo que no se pudo hacer (sin permiso, sin red, fuera del
//! tablero) vuelve como aviso.

use merlin_domain::refine::{self, Agreement};
use merlin_ports::{IssueTracker, IssueUpdate, PortError, RepoRef};

/// Lo que quedó en el tracker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refined {
    pub number: u64,
    /// El hash de la marca.
    pub hash: String,
    /// Lo que quedó sin hacer, en palabras.
    pub pending: Vec<String>,
}

impl Refined {
    /// La respuesta para el agente o la persona: «issue #N refinado» y,
    /// si algo faltó, qué.
    pub fn summary(&self) -> String {
        let mut s = format!("issue #{} refinado", self.number);
        if !self.pending.is_empty() {
            s.push_str("; quedó sin hacer: ");
            s.push_str(&self.pending.join("; "));
        }
        s
    }
}

/// El cuerpo refinado de `current`, sin subir nada (para `--dry-run`).
pub fn preview(current: &str, a: &Agreement<'_>) -> (String, String) {
    refine::body(current, a)
}

/// Deja refinado el issue `number`. Nunca falla: lo que no se pudo hacer
/// queda en [`Refined::pending`].
pub async fn refine_issue<T: IssueTracker>(
    tracker: &T,
    repo: &RepoRef,
    number: u64,
    a: &Agreement<'_>,
) -> Refined {
    let mut pending = Vec::new();
    let hash = refine::hash(&refine::section(a.criteria));
    let current = match tracker.issue(repo, number).await {
        Ok(i) => i.body,
        Err(e) => {
            pending.push(format!("escribir el issue (no pude leerlo: {})", why(&e)));
            return Refined {
                number,
                hash,
                pending,
            };
        }
    };
    let (body, hash) = refine::body(&current, a);
    let update = IssueUpdate {
        body: Some(body),
        add_labels: vec![refine::LABEL.to_owned()],
    };
    if let Err(e) = tracker.update_issue(repo, number, &update).await {
        pending.push(format!(
            "escribir los criterios y la etiqueta `{}` ({})",
            refine::LABEL,
            why(&e)
        ));
    }
    if let Err(e) = tracker.set_status(repo, number, refine::READY).await {
        pending.push(format!("pasarlo a *{}* ({})", refine::READY, why(&e)));
    }
    Refined {
        number,
        hash,
        pending,
    }
}

fn why(e: &PortError) -> String {
    match e {
        PortError::Unauthorized(_) => {
            "el token no tiene permiso: necesita `issues: write` y, para el tablero, `project`"
                .into()
        }
        PortError::NotFound(m) => m.clone(),
        PortError::Unavailable(_) | PortError::Timeout(_) => "sin conexión con el tracker".into(),
        other => other.to_string(),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use merlin_ports::Issue;
    use merlin_ports::fakes::FakeIssues;
    use pollster::block_on;

    fn repo() -> RepoRef {
        RepoRef {
            owner: "o".into(),
            name: "r".into(),
        }
    }

    fn tracker() -> FakeIssues {
        let t = FakeIssues::default();
        t.issues.lock().expect("lock").insert(
            7,
            Issue {
                number: 7,
                title: "HU: exportar".into(),
                body: "**Como** persona, **quiero** exportar.\n\n## Criterios de aceptación\n- [ ] Que exporte.\n".into(),
                labels: vec!["hu".into()],
                open: true,
                url: "https://example.invalid/o/r/issues/7".into(),
                parent: None,
            },
        );
        t.board.lock().expect("lock").insert(7, "Borrador".into());
        t
    }

    fn agreement(criteria: &[String]) -> Agreement<'_> {
        Agreement {
            criteria,
            scope: "solo CSV",
            decisions: &[],
            by: "fabio",
            date: "2026-12-18",
        }
    }

    #[test]
    fn deja_el_issue_refinado_etiquetado_y_en_lista() {
        let t = tracker();
        let crit = vec!["Exporta a CSV.".to_owned()];
        let r = block_on(refine_issue(&t, &repo(), 7, &agreement(&crit)));
        assert_eq!(r.summary(), "issue #7 refinado");
        let issue = t.issues.lock().expect("lock")[&7].clone();
        assert_eq!(
            refine::agreed(&issue.body).map(|m| m.hash),
            Some(r.hash.clone())
        );
        assert!(issue.body.contains("- Alcance: solo CSV"), "{}", issue.body);
        assert_eq!(issue.labels, ["hu", "refinada"]);
        assert_eq!(t.board.lock().expect("lock")[&7], "Lista");
    }

    #[test]
    fn sin_permiso_o_fuera_del_tablero_lo_dice() {
        let t = tracker();
        *t.update_error.lock().expect("lock") = Some(PortError::Unauthorized("403".into()));
        t.board.lock().expect("lock").clear();
        let crit = vec!["Exporta a CSV.".to_owned()];
        let r = block_on(refine_issue(&t, &repo(), 7, &agreement(&crit)));
        let s = r.summary();
        assert!(s.starts_with("issue #7 refinado; quedó sin hacer: "), "{s}");
        assert!(s.contains("`issues: write`"), "{s}");
        assert!(s.contains("no está en un tablero"), "{s}");
        // El hash es el de los criterios aunque no se haya escrito.
        assert_eq!(r.hash, refine::hash(&refine::section(&crit)));
    }

    #[test]
    fn sin_red_no_escribe_nada_y_lo_dice() {
        let t = tracker();
        t.issues.lock().expect("lock").clear();
        let crit = vec!["Exporta a CSV.".to_owned()];
        let r = block_on(refine_issue(&t, &repo(), 7, &agreement(&crit)));
        assert_eq!(r.pending.len(), 1, "{:?}", r.pending);
        assert!(r.pending[0].starts_with("escribir el issue (no pude leerlo"));
        assert_eq!(t.board.lock().expect("lock")[&7], "Borrador");
    }
}
