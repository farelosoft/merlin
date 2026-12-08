//! Estado de una revisión: valida cada `melba.report`, fusiona duplicados,
//! aplica el tope y calcula el veredicto por regla (ADR-0018 §4 y §5).
//!
//! Puro: el conteo de líneas del archivo entra como argumento (lo hace la tool
//! con el sandbox). Los eventos que produce quedan en una bandeja que el
//! daemon vacía y guarda.

use crate::diff::FileStatus;
use crate::package::{OmitReason, ReviewPackage};
use merlin_domain::melba::{RiskAssessment, Routed};
use merlin_domain::{Finding, Location, Severity, Usage};
use merlin_ports::ChangeBase;
use merlin_protocol::{Event, FindingFlag, OmittedFile, Verdict};
use std::collections::BTreeSet;

/// Margen de relevancia alrededor de cada hunk, en líneas.
pub const RELEVANCE_MARGIN: u32 = 20;
/// Distancia en líneas para considerar dos hallazgos el mismo.
pub const DUPLICATE_MARGIN: u32 = 3;
/// Hallazgos por revisión como mucho.
pub const MAX_FINDINGS: usize = 20;

/// Lo que llega en un `melba.report`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report<'a> {
    pub file: &'a str,
    pub line: u32,
    pub severity: Severity,
    pub trigger: &'a str,
    pub failure: &'a str,
    pub repro: Option<&'a str>,
}

/// Qué pasó con un reporte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Aceptado con este id; `outside_diff` si entra como sugerencia.
    Accepted { id: u32, outside_diff: bool },
    /// Fusionado con un hallazgo anterior.
    Merged { id: u32 },
    /// Inválido: el modelo puede corregirlo. Cuenta como rechazado.
    Rejected(String),
    /// Válido pero no entra (fuera del cambio sin ser crítico, o pasado el
    /// tope). Cuenta como descartado.
    Discarded(String),
}

impl Outcome {
    /// Texto que recibe el modelo como resultado de la tool.
    pub fn message(&self) -> String {
        match self {
            Outcome::Accepted {
                id,
                outside_diff: false,
            } => format!("hallazgo #{id} registrado"),
            Outcome::Accepted {
                id,
                outside_diff: true,
            } => format!(
                "hallazgo #{id} registrado como sugerencia: está fuera del cambio y no cuenta para el veredicto"
            ),
            Outcome::Merged { id } => {
                format!("ya estaba reportado: fusionado con el hallazgo #{id}")
            }
            Outcome::Rejected(why) | Outcome::Discarded(why) => why.clone(),
        }
    }

    pub fn is_error(&self) -> bool {
        matches!(self, Outcome::Rejected(_) | Outcome::Discarded(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Accepted {
    id: u32,
    finding: Finding,
    outside_diff: bool,
}

/// Una revisión en curso.
#[derive(Debug)]
pub struct Review {
    package: ReviewPackage,
    accepted: Vec<Accepted>,
    rejected: u32,
    discarded: u32,
    files_read: BTreeSet<String>,
    summary: Option<String>,
    /// `melba.done` o cerrada: no acepta más reportes.
    finished: bool,
    /// Ya emitió `ReviewFinished`.
    closed: bool,
    /// Tokens que gastó el modelo en la revisión.
    usage: Usage,
    /// Su costo en micro-USD, si lo calculó el monitor.
    cost: Option<u64>,
    events: Vec<Event>,
}

impl Review {
    /// Empieza la revisión y deja `ReviewStarted` en la bandeja.
    pub fn new(package: ReviewPackage) -> Self {
        Self::with(package, None, None, false)
    }

    /// Como [`Review::new`], con el riesgo, el modelo elegido y si la lanzó
    /// el harness solo, en el `ReviewStarted`.
    pub fn with(
        package: ReviewPackage,
        risk: Option<RiskAssessment>,
        model: Option<Routed>,
        auto: bool,
    ) -> Self {
        let base = match &package.base {
            ChangeBase::MergeBase { sha, .. } => sha.clone(),
            ChangeBase::EmptyTree { reason } => format!("vacío ({reason:?})"),
        };
        let started = Event::ReviewStarted {
            base,
            head: package.fingerprint.head.clone(),
            diff_hash: package.fingerprint.diff_hash.clone(),
            files: package.files.iter().map(|f| f.path.clone()).collect(),
            omitted: package
                .omitted
                .iter()
                .map(|o| OmittedFile {
                    path: o.path.clone(),
                    reason: omit_reason(o.reason).to_owned(),
                })
                .collect(),
            risk: risk.map(Box::new),
            model: model.map(Box::new),
            auto,
        };
        Self {
            package,
            accepted: Vec::new(),
            rejected: 0,
            discarded: 0,
            files_read: BTreeSet::new(),
            summary: None,
            finished: false,
            closed: false,
            usage: Usage::default(),
            cost: None,
            events: vec![started],
        }
    }

    pub fn package(&self) -> &ReviewPackage {
        &self.package
    }

    /// Eventos pendientes de guardar, en orden.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Melba leyó `path` (con `fs.read`). Solo cuentan los archivos cambiados.
    pub fn note_read(&mut self, path: &str) {
        let path = path.trim_start_matches("./");
        if self.package.file(path).is_some() {
            self.files_read.insert(path.to_owned());
        }
    }

    /// Suma lo que gastó un paso del modelo (va en `ReviewFinished`).
    pub fn add_usage(&mut self, u: Usage) {
        self.usage += u;
    }

    /// El costo de la revisión (va en `ReviewFinished`).
    pub fn set_cost(&mut self, micro_usd: Option<u64>) {
        self.cost = micro_usd;
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn summary(&self) -> Option<&str> {
        self.summary.as_deref()
    }

    /// Valida un reporte. `lines` es cuántas líneas tiene el archivo en el
    /// workspace (`None` si no existe), contadas con la regla de `fs.read`.
    pub fn report(&mut self, r: &Report<'_>, lines: Option<u32>) -> Outcome {
        let out = self.validate(r, lines);
        match &out {
            Outcome::Rejected(_) => self.rejected += 1,
            Outcome::Discarded(_) => self.discarded += 1,
            Outcome::Accepted { .. } | Outcome::Merged { .. } => {}
        }
        out
    }

    fn validate(&mut self, r: &Report<'_>, lines: Option<u32>) -> Outcome {
        if self.finished {
            return Outcome::Rejected("la revisión ya terminó (melba.done)".into());
        }
        // 1. Bien formado.
        let finding = match Location::new(r.file, r.line)
            .and_then(|loc| Finding::new(loc, r.severity, r.trigger, r.failure, r.repro))
        {
            Ok(f) => f,
            Err(e) => return Outcome::Rejected(format!("hallazgo inválido: {e}")),
        };
        let path = finding
            .location()
            .file()
            .trim_start_matches("./")
            .to_owned();
        let line = finding.location().line();

        // 2. El archivo existe y no está omitido ni borrado.
        if let Some(o) = self.package.omitted.iter().find(|o| o.path == path) {
            return Outcome::Rejected(format!(
                "`{path}` está fuera de la revisión ({})",
                omit_reason(o.reason)
            ));
        }
        let changed = self.package.file(&path);
        if changed.is_some_and(|f| f.status == FileStatus::Deleted) {
            return Outcome::Rejected(format!(
                "`{path}` fue borrado en este cambio; reporta el hallazgo donde se usaba lo borrado"
            ));
        }
        let Some(total) = lines else {
            return Outcome::Rejected(format!("`{path}` no existe en el workspace"));
        };

        // 3. La línea existe.
        if line > total {
            return Outcome::Rejected(format!(
                "`{path}` tiene {total} líneas; la línea {line} no existe"
            ));
        }

        // 4. Relevancia.
        let in_diff = changed.is_some_and(|f| {
            f.hunks.iter().any(|h| {
                let first = h.start.saturating_sub(RELEVANCE_MARGIN);
                let last = h.start + h.lines.max(1) - 1 + RELEVANCE_MARGIN;
                (first..=last).contains(&line)
            })
        });
        if !in_diff && finding.severity() != Severity::Critical {
            return Outcome::Discarded("fuera del cambio; repórtalo solo si es crítico".into());
        }

        // 5. Duplicados.
        if let Some(prev) = self.accepted.iter().find(|a| {
            let loc = a.finding.location();
            loc.file().trim_start_matches("./") == path
                && loc.line().abs_diff(line) <= DUPLICATE_MARGIN
                && a.finding.severity() == finding.severity()
        }) {
            let id = prev.id;
            let mut flags = vec![FindingFlag::Merged];
            if prev.outside_diff {
                flags.insert(0, FindingFlag::OutsideDiff);
            }
            self.events.push(Event::MelbaFinding {
                id,
                finding: prev.finding.clone(),
                flags,
            });
            return Outcome::Merged { id };
        }

        // Tope.
        if self.accepted.len() >= MAX_FINDINGS {
            return Outcome::Discarded(format!(
                "ya hay {MAX_FINDINGS} hallazgos, el tope: prioriza los más graves"
            ));
        }

        let id = self.accepted.len() as u32 + 1;
        let outside_diff = !in_diff;
        self.events.push(Event::MelbaFinding {
            id,
            finding: finding.clone(),
            flags: if outside_diff {
                vec![FindingFlag::OutsideDiff]
            } else {
                Vec::new()
            },
        });
        self.accepted.push(Accepted {
            id,
            finding,
            outside_diff,
        });
        Outcome::Accepted { id, outside_diff }
    }

    /// `melba.done`: guarda el resumen y no acepta más reportes. Devuelve
    /// el veredicto.
    pub fn done(&mut self, summary: &str) -> Verdict {
        self.summary = Some(summary.trim().to_owned());
        self.finished = true;
        self.verdict()
    }

    /// Veredicto por regla, con lo aceptado hasta ahora.
    pub fn verdict(&self) -> Verdict {
        let mut counted = self.accepted.iter().filter(|a| !a.outside_diff).peekable();
        if counted.peek().is_none() {
            return if self.files_read.is_empty() {
                Verdict::Superficial
            } else {
                Verdict::NoFindings
            };
        }
        if counted.any(|a| a.finding.severity() >= Severity::High) {
            Verdict::Rejected
        } else {
            Verdict::WithObservations
        }
    }

    /// Cierra la revisión y deja `ReviewFinished` en la bandeja. Sin
    /// `melba.done` antes, queda marcada incompleta. La segunda vez no hace
    /// nada y devuelve `None`.
    pub fn finish(&mut self) -> Option<Event> {
        if self.closed {
            return None;
        }
        self.closed = true;
        self.finished = true;
        let outside = self.accepted.iter().filter(|a| a.outside_diff).count() as u32;
        let ev = Event::ReviewFinished {
            verdict: self.verdict(),
            findings: self.accepted.len() as u32 - outside,
            suggestions: outside,
            files_read: self.files_read.len() as u32,
            files_changed: self.package.files.len() as u32,
            rejected: self.rejected,
            discarded: self.discarded,
            incomplete: self.summary.is_none(),
            cost_micro_usd: self.cost,
            review_session: None,
            diff_hash: Some(self.package.fingerprint.diff_hash.clone()),
            usage: Some(self.usage),
        };
        self.events.push(ev.clone());
        Some(ev)
    }

    /// Hallazgos aceptados, en orden: `(id, hallazgo, fuera del cambio)`.
    pub fn findings(&self) -> impl Iterator<Item = (u32, &Finding, bool)> {
        self.accepted
            .iter()
            .map(|a| (a.id, &a.finding, a.outside_diff))
    }
}

pub(crate) fn omit_reason(r: OmitReason) -> &'static str {
    match r {
        OmitReason::Binary => "binary",
        OmitReason::Lockfile => "lockfile",
        OmitReason::Generated => "generated",
        OmitReason::TooBig => "too_big",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{PackageOptions, Prepared, build};
    use merlin_ports::UntrackedFile;
    use merlin_ports::fakes::FakeChangeSource;

    /// `src/a.rs` cambia en las líneas 50–52; `src/viejo.rs` se borra;
    /// `Cargo.lock` queda omitido.
    fn package() -> ReviewPackage {
        let diff = "\
diff --git a/src/a.rs b/src/a.rs
--- a/src/a.rs
+++ b/src/a.rs
@@ -50,2 +50,3 @@
 x
+y
 z
diff --git a/src/viejo.rs b/src/viejo.rs
deleted file mode 100644
--- a/src/viejo.rs
+++ /dev/null
@@ -1 +0,0 @@
-adiós
diff --git a/Cargo.lock b/Cargo.lock
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -1 +1 @@
-a
+b
";
        let mut snap = FakeChangeSource::with_diff(diff).snapshot;
        snap.untracked.push(UntrackedFile {
            path: "src/nuevo.rs".into(),
            size: 4,
            bytes: Some(b"a\nb\n".to_vec()),
        });
        match build(
            &snap,
            PackageOptions {
                window_tokens: 200_000,
            },
        ) {
            Prepared::Ready(p) => Some(p),
            Prepared::NoChanges { .. } => None,
        }
        .expect("paquete")
    }

    fn rep(file: &str, line: u32, severity: Severity) -> Report<'_> {
        Report {
            file,
            line,
            severity,
            trigger: "n = 0",
            failure: "pánico por división por cero",
            repro: None,
        }
    }

    fn review() -> Review {
        let mut r = Review::new(package());
        let started = r.take_events();
        assert!(
            matches!(&started[..], [Event::ReviewStarted { files, omitted, .. }]
            if files.len() == 3 && omitted.len() == 1 && omitted[0].reason == "lockfile")
        );
        r
    }

    fn rejected(o: &Outcome, needle: &str) -> bool {
        matches!(o, Outcome::Rejected(m) if m.contains(needle))
    }

    #[test]
    fn cada_rechazo_con_su_motivo() {
        let mut r = review();
        let mut empty = rep("src/a.rs", 50, Severity::High);
        empty.failure = "  ";
        assert!(rejected(&r.report(&empty, Some(100)), "falla observable"));
        assert!(rejected(
            &r.report(&rep("../x.rs", 1, Severity::High), Some(1)),
            "ubicación inválida"
        ));
        assert!(rejected(
            &r.report(&rep("src/a.rs", 0, Severity::High), Some(100)),
            "ubicación inválida"
        ));
        assert!(rejected(
            &r.report(&rep("Cargo.lock", 1, Severity::High), Some(3)),
            "fuera de la revisión"
        ));
        assert!(rejected(
            &r.report(&rep("src/viejo.rs", 1, Severity::High), None),
            "fue borrado"
        ));
        assert!(rejected(
            &r.report(&rep("src/inventado.rs", 1, Severity::High), None),
            "no existe"
        ));
        assert!(rejected(
            &r.report(&rep("src/a.rs", 120, Severity::High), Some(100)),
            "tiene 100 líneas"
        ));
        assert!(r.take_events().is_empty(), "nada rechazado se emite");
        assert_eq!(r.rejected, 7);
    }

    #[test]
    fn relevancia_margen_de_20_y_criticos_fuera_del_diff() {
        let mut r = review();
        // Hunk 50..=52: entra de 30 a 72.
        assert_eq!(
            r.report(&rep("src/a.rs", 30, Severity::Low), Some(200)),
            Outcome::Accepted {
                id: 1,
                outside_diff: false
            }
        );
        assert_eq!(
            r.report(&rep("src/a.rs", 72, Severity::Low), Some(200)),
            Outcome::Accepted {
                id: 2,
                outside_diff: false
            }
        );
        let fuera = r.report(&rep("src/a.rs", 73, Severity::High), Some(200));
        assert!(matches!(&fuera, Outcome::Discarded(m) if m.contains("solo si es crítico")));
        // Archivo sin cambios: también fuera del diff.
        assert!(matches!(
            r.report(&rep("src/otro.rs", 5, Severity::Medium), Some(10)),
            Outcome::Discarded(_)
        ));
        assert_eq!(
            r.report(&rep("src/otro.rs", 5, Severity::Critical), Some(10)),
            Outcome::Accepted {
                id: 3,
                outside_diff: true
            }
        );
        // Archivo nuevo sin rastrear: todo su contenido es cambio.
        assert_eq!(
            r.report(&rep("src/nuevo.rs", 2, Severity::Medium), Some(2)),
            Outcome::Accepted {
                id: 4,
                outside_diff: false
            }
        );
        assert_eq!(r.discarded, 2);
        let flags: Vec<_> = r
            .take_events()
            .into_iter()
            .filter_map(|e| match e {
                Event::MelbaFinding { id, flags, .. } => Some((id, flags)),
                _ => None,
            })
            .collect();
        assert_eq!(flags[2], (3, vec![FindingFlag::OutsideDiff]));
        assert!(flags[0].1.is_empty());
    }

    #[test]
    fn duplicados_se_fusionan_y_el_tope_es_20() {
        let mut r = review();
        assert!(matches!(
            r.report(&rep("src/a.rs", 50, Severity::High), Some(100)),
            Outcome::Accepted { id: 1, .. }
        ));
        assert_eq!(
            r.report(&rep("./src/a.rs", 53, Severity::High), Some(100)),
            Outcome::Merged { id: 1 }
        );
        // Otra severidad o más lejos: es otro hallazgo.
        assert!(matches!(
            r.report(&rep("src/a.rs", 51, Severity::Low), Some(100)),
            Outcome::Accepted { id: 2, .. }
        ));
        assert!(matches!(
            r.report(&rep("src/a.rs", 54, Severity::High), Some(100)),
            Outcome::Accepted { id: 3, .. }
        ));
        let ev = r.take_events();
        assert!(
            matches!(&ev[1], Event::MelbaFinding { id: 1, flags, .. } if flags == &[FindingFlag::Merged])
        );
    }

    #[test]
    fn tope_de_20_hallazgos() {
        let mut r = review();
        // Líneas separadas por 4 dentro del hunk (30..=72): 11 por severidad.
        let mut n = 0;
        'llenar: for sev in [Severity::Low, Severity::Medium] {
            for i in 0..11 {
                if n == MAX_FINDINGS {
                    break 'llenar;
                }
                let o = r.report(&rep("src/a.rs", 30 + i * 4, sev), Some(200));
                assert!(matches!(o, Outcome::Accepted { .. }), "{o:?}");
                n += 1;
            }
        }
        let extra = r.report(&rep("src/nuevo.rs", 1, Severity::Critical), Some(2));
        assert!(matches!(&extra, Outcome::Discarded(m) if m.contains("prioriza")));
        // Un duplicado no ocupa lugar: se sigue fusionando.
        assert_eq!(
            r.report(&rep("src/a.rs", 31, Severity::Low), Some(200)),
            Outcome::Merged { id: 1 }
        );
        assert_eq!(r.findings().count(), MAX_FINDINGS);
    }

    #[test]
    fn veredictos_por_regla() {
        // Sin hallazgos y sin leer: superficial.
        let mut r = review();
        assert_eq!(r.done("nada"), Verdict::Superficial);
        // Leyó un archivo cambiado: sin hallazgos. Leer uno sin cambios no cuenta.
        let mut r = review();
        r.note_read("src/no-cambiado.rs");
        assert_eq!(r.verdict(), Verdict::Superficial);
        r.note_read("./src/a.rs");
        assert_eq!(r.done("ok"), Verdict::NoFindings);
        // Solo medium/low: con observaciones.
        let mut r = review();
        r.report(&rep("src/a.rs", 50, Severity::Medium), Some(100));
        assert_eq!(r.verdict(), Verdict::WithObservations);
        // Un high: rechaza.
        r.report(&rep("src/a.rs", 60, Severity::High), Some(100));
        assert_eq!(r.verdict(), Verdict::Rejected);
        // Un crítico fuera del diff no cuenta: sigue sin hallazgos.
        let mut r = review();
        r.note_read("src/a.rs");
        r.report(&rep("src/otro.rs", 1, Severity::Critical), Some(5));
        assert_eq!(r.verdict(), Verdict::NoFindings);
    }

    #[test]
    fn finish_resume_y_es_idempotente() {
        let mut r = review();
        r.note_read("src/a.rs");
        r.report(&rep("src/a.rs", 50, Severity::Critical), Some(100));
        r.report(&rep("src/otro.rs", 1, Severity::Critical), Some(5));
        r.report(&rep("nada.rs", 1, Severity::Low), None);
        r.report(&rep("src/otro.rs", 1, Severity::Low), Some(5));
        r.done("encontré dos");
        assert!(rejected(
            &r.report(&rep("src/a.rs", 51, Severity::Low), Some(100)),
            "ya terminó"
        ));
        let ev = r.finish().expect("fin");
        assert_eq!(
            ev,
            Event::ReviewFinished {
                verdict: Verdict::Rejected,
                findings: 1,
                suggestions: 1,
                files_read: 1,
                files_changed: 3,
                rejected: 2,
                discarded: 1,
                incomplete: false,
                cost_micro_usd: None,
                review_session: None,
                diff_hash: Some(r.package().fingerprint.diff_hash.clone()),
                usage: Some(Usage::default()),
            }
        );
        assert_eq!(r.finish(), None);
        assert!(matches!(
            r.take_events().last(),
            Some(Event::ReviewFinished { .. })
        ));

        let mut r = review();
        assert!(matches!(
            r.finish(),
            Some(Event::ReviewFinished {
                incomplete: true,
                ..
            })
        ));
    }
}
