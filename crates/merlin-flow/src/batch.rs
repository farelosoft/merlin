//! Sesión de refinamiento por lote (ADR-0023 §0, HU #249): recorre HU de
//! una en una con el ciclo de Definir (#243) y deja refinada cada una al
//! aprobarla (#244), sin esperar el final. No construye nada: la sesión
//! queda en solo lectura de punta a punta.
//!
//! Retomar es volver a pedir el mismo lote: las HU que ya quedaron
//! refinadas (marca válida y etiqueta) se saltan al armarlo, así sigue desde
//! la primera sin refinar.

use merlin_ports::{Issue, IssueTracker, PortError, RepoRef};
use std::collections::VecDeque;

/// Una HU por refinar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub body: String,
}

impl From<Issue> for Pending {
    fn from(i: Issue) -> Self {
        Self {
            number: i.number,
            title: i.title,
            url: i.url,
            body: i.body,
        }
    }
}

/// Cómo terminó una HU del lote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Aprobada: `summary` es lo que dejó el tracker («issue #N refinado…»).
    Refined { summary: String, complete: bool },
    /// La persona la saltó, con su motivo: quedó como estaba.
    Skipped(String),
}

/// El lote de una sesión de refinamiento.
#[derive(Debug, Clone, Default)]
pub struct Batch {
    queue: VecDeque<Pending>,
    current: Option<Pending>,
    done: Vec<(Pending, Outcome)>,
    /// Lo que no entró al lote y por qué (ya refinada, no es una HU…).
    left_out: Vec<String>,
}

impl Batch {
    pub fn new(hu: Vec<Pending>, left_out: Vec<String>) -> Self {
        let mut queue: VecDeque<Pending> = hu.into();
        let current = queue.pop_front();
        Self {
            queue,
            current,
            done: Vec::new(),
            left_out,
        }
    }

    /// La HU que se está refinando; `None` cuando terminó el lote.
    pub fn current(&self) -> Option<&Pending> {
        self.current.as_ref()
    }

    pub fn total(&self) -> usize {
        self.done.len() + usize::from(self.current.is_some()) + self.queue.len()
    }

    /// Cierra la HU actual y pasa a la siguiente. Devuelve qué decirle al
    /// agente: la siguiente HU o, si era la última, el resumen.
    pub fn finish(&mut self, outcome: Outcome) -> String {
        if let Some(cur) = self.current.take() {
            self.done.push((cur, outcome));
        }
        self.current = self.queue.pop_front();
        match &self.current {
            Some(next) => format!(
                "{}\n\n{}",
                progress(self.done.len() + 1, self.total()),
                hu_text(next)
            ),
            None => format!(
                "Terminó el lote. Dile a la persona este resumen y no hagas nada más:\n{}",
                self.summary()
            ),
        }
    }

    /// Una línea por HU: cuáles quedaron refinadas, cuáles no y por qué
    /// (también las que no entraron y las que el corte dejó sin ver).
    pub fn summary(&self) -> String {
        let mut lines: Vec<String> = self
            .done
            .iter()
            .map(|(hu, o)| match o {
                Outcome::Refined { summary, .. } => format!("- #{}: {summary}", hu.number),
                Outcome::Skipped(why) => {
                    format!("- #{}: sin refinar, la saltaste ({why})", hu.number)
                }
            })
            .collect();
        lines.extend(
            self.current
                .iter()
                .chain(&self.queue)
                .map(|hu| format!("- #{}: sin refinar, el lote se cortó antes", hu.number)),
        );
        lines.extend(self.left_out.iter().map(|l| format!("- {l}")));
        lines.join("\n")
    }

    /// Cuántas quedaron refinadas del todo.
    pub fn refined(&self) -> usize {
        self.done
            .iter()
            .filter(|(_, o)| matches!(o, Outcome::Refined { complete: true, .. }))
            .count()
    }
}

fn progress(n: usize, total: usize) -> String {
    format!("HU {n} de {total}.")
}

/// La HU como dato para el agente: título, enlace y cuerpo.
pub fn hu_text(hu: &Pending) -> String {
    let body = hu.body.trim();
    let body = if body.is_empty() {
        "(sin descripción)"
    } else {
        body
    };
    format!(
        "HU #{}: {}\n{}\n\n{body}\n\nLee lo que enlaza (padre, ADR, HLD), contrasta con el código, hazle a la persona preguntas concretas con tu propuesta y llama a criteria.propose.",
        hu.number, hu.title, hu.url
    )
}

/// El primer mensaje de la sesión de refinamiento.
pub fn intro(batch: &Batch) -> String {
    let mut out = String::from(
        "Sesión de refinamiento: vamos a acordar los criterios de aceptación de varias HU, de una en una, para dejarlas listas para que un agente las tome. Aquí no se construye nada: solo puedes leer. Por cada HU, la persona aprueba, corrige o salta lo que propones con criteria.propose; al cerrar una te llega la siguiente. No crees HU nuevas: si falta una, propónla como texto.",
    );
    match batch.current() {
        Some(hu) => {
            out.push_str("\n\n");
            out.push_str(&progress(1, batch.total()));
            out.push_str("\n\n");
            out.push_str(&hu_text(hu));
        }
        None => {
            out.push_str("\n\nNo hay HU por refinar:\n");
            out.push_str(&batch.summary());
        }
    }
    out
}

/// ¿Es una HU? Por el título (`HU: …`): épicas, Features y Spikes no.
fn is_hu(title: &str) -> bool {
    let t = title.trim_start().to_lowercase();
    t.starts_with("hu:") || t.starts_with("hu ")
}

/// Arma el lote: las HU nombradas, en ese orden, o las hijas de `parent`.
/// Lo que no es una HU sin refinar queda afuera con su motivo.
pub async fn select<T: IssueTracker>(
    tracker: &T,
    repo: &RepoRef,
    named: &[u64],
    parent: Option<u64>,
) -> Result<Batch, PortError> {
    let mut candidates = Vec::new();
    let mut left_out = Vec::new();
    if let Some(p) = parent {
        candidates = tracker.sub_issues(repo, p).await?;
    }
    for &n in named {
        match tracker.issue(repo, n).await {
            Ok(i) => candidates.push(i),
            Err(e) => left_out.push(format!("#{n}: no pude leerlo ({e})")),
        }
    }
    let mut hu = Vec::new();
    for i in candidates {
        let why = if !i.open {
            Some("está cerrado")
        } else if !is_hu(&i.title) {
            Some("no es una HU (épica, Feature o Spike)")
        } else if i.parent.is_none() {
            Some("no cuelga de una Feature o Spike")
        } else if i.labels.iter().any(|l| l == merlin_domain::refine::LABEL)
            && merlin_domain::refine::agreed(&i.body).is_some()
        {
            Some("ya está refinada")
        } else {
            None
        };
        match why {
            Some(w) => left_out.push(format!("#{}: {w}", i.number)),
            None if hu.iter().any(|h: &Pending| h.number == i.number) => {}
            None => hu.push(Pending::from(i)),
        }
    }
    Ok(Batch::new(hu, left_out))
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use merlin_ports::fakes::FakeIssues;
    use pollster::block_on;

    fn issue(n: u64, title: &str, parent: Option<u64>) -> Issue {
        Issue {
            number: n,
            title: title.into(),
            body: format!("cuerpo de {n}"),
            labels: Vec::new(),
            open: true,
            url: format!("https://example.invalid/{n}"),
            parent,
        }
    }

    fn tracker() -> FakeIssues {
        let t = FakeIssues::default();
        for i in [
            issue(1, "Feature: datos", None),
            issue(2, "HU: exportar", Some(1)),
            issue(3, "HU: importar", Some(1)),
            issue(4, "Spike: formatos", Some(1)),
            issue(5, "HU: suelta", None),
        ] {
            t.issues.lock().expect("lock").insert(i.number, i);
        }
        t
    }

    fn repo() -> RepoRef {
        RepoRef {
            owner: "o".into(),
            name: "r".into(),
        }
    }

    #[test]
    fn por_padre_entran_las_hu_sin_refinar_y_lo_demas_se_explica() {
        let t = tracker();
        // #3 ya refinada: queda afuera (así se retoma un lote cortado).
        let crit = vec!["Importa.".to_owned()];
        let (body, _) = merlin_domain::refine::body(
            "x",
            &merlin_domain::refine::Agreement {
                criteria: &crit,
                scope: "",
                decisions: &[],
                by: "fabio",
                date: "2026-12-18",
            },
        );
        if let Some(i) = t.issues.lock().expect("lock").get_mut(&3) {
            i.body = body;
            i.labels.push("refinada".into());
        }
        let b = block_on(select(&t, &repo(), &[], Some(1))).expect("lote");
        assert_eq!(b.current().map(|h| h.number), Some(2));
        assert_eq!(b.total(), 1);
        let s = b.summary();
        assert!(s.contains("#3: ya está refinada"), "{s}");
        assert!(s.contains("#4: no es una HU"), "{s}");
    }

    #[test]
    fn por_nombre_en_ese_orden_y_sin_padre_no_entra() {
        let t = tracker();
        let b = block_on(select(&t, &repo(), &[3, 2, 5, 99], None)).expect("lote");
        assert_eq!(b.total(), 2);
        assert_eq!(b.current().map(|h| h.number), Some(3));
        let s = b.summary();
        assert!(s.contains("#5: no cuelga de una Feature"), "{s}");
        assert!(s.contains("#99: no pude leerlo"), "{s}");
    }

    #[test]
    fn avanza_de_una_en_una_y_resume_al_final() {
        let mut b = Batch::new(
            vec![
                issue(2, "HU: a", Some(1)).into(),
                issue(3, "HU: b", Some(1)).into(),
                issue(4, "HU: c", Some(1)).into(),
            ],
            vec!["#9: no es una HU".into()],
        );
        assert!(intro(&b).contains("HU 1 de 3.\n\nHU #2: HU: a"));
        let next = b.finish(Outcome::Refined {
            summary: "issue #2 refinado".into(),
            complete: true,
        });
        assert!(next.starts_with("HU 2 de 3.\n\nHU #3"), "{next}");
        // Cortado aquí: #3 y #4 quedan sin ver.
        let s = b.summary();
        assert!(s.contains("#3: sin refinar, el lote se cortó antes"), "{s}");
        b.finish(Outcome::Skipped("chica".into()));
        let end = b.finish(Outcome::Refined {
            summary: "issue #4 refinado; quedó sin hacer: pasarlo a *Lista*".into(),
            complete: false,
        });
        assert!(end.starts_with("Terminó el lote."), "{end}");
        assert!(end.contains("- #2: issue #2 refinado"), "{end}");
        assert!(
            end.contains("- #3: sin refinar, la saltaste (chica)"),
            "{end}"
        );
        assert!(end.contains("- #9: no es una HU"), "{end}");
        assert_eq!(b.refined(), 1);
        assert!(b.current().is_none());
    }
}
