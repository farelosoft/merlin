//! Tools de Melba: `melba.report` y `melba.done` (clase `read`, ADR-0018 §3).
//!
//! No escriben en el disco: validan contra el workspace (con el sandbox) y
//! registran en la [`Review`] compartida.

use crate::review::{CriterionAnswer, Report, Review};
use merlin_domain::{PermissionClass, Severity};
use merlin_ports::{Access, PortError, Sandbox, ToolContext, ToolOutput, ToolPort, ToolSpec};
use merlin_protocol::{CriterionStatus, Verdict};
use serde::Deserialize;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

pub const REPORT: &str = "melba.report";
pub const DONE: &str = "melba.done";
pub const CRITERION: &str = "melba.criterion";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MelbaToolKind {
    Report,
    Done,
    /// Solo cuando la sesión de origen tiene criterios (ADR-0023 §2).
    Criterion,
}

impl MelbaToolKind {
    pub fn spec(self) -> ToolSpec {
        let (name, description, schema) = match self {
            MelbaToolKind::Report => (
                REPORT,
                "Reporta un hallazgo: dónde se rompe el cambio (archivo:línea del workspace), qué input o escenario lo dispara y qué falla se ve. Un hallazgo por llamada. El harness lo valida: si el archivo o la línea no existen, o está fuera del cambio sin ser crítico, recibes el motivo.",
                r#"{"type":"object","properties":{"file":{"type":"string","description":"Ruta relativa al workspace"},"line":{"type":"integer","minimum":1},"severity":{"type":"string","enum":["critical","high","medium","low"]},"trigger":{"type":"string","description":"Input o escenario que lo dispara"},"failure":{"type":"string","description":"Falla observable: error, dato corrupto, caída…"},"repro":{"type":"string","description":"Comando o test que lo reproduciría (no se ejecuta)"}},"required":["file","line","severity","trigger","failure"],"additionalProperties":false}"#,
            ),
            MelbaToolKind::Criterion => (
                CRITERION,
                "Responde un criterio de aceptación por su número: met (se cumple, con evidence = archivo:línea dentro del cambio donde se ve), unmet (no se cumple) o unclear (no se puede saber desde el cambio). Uno por llamada; repetir un número reemplaza la respuesta. El harness valida la evidencia: sin ella, un met se rechaza.",
                r#"{"type":"object","properties":{"n":{"type":"integer","minimum":1},"status":{"type":"string","enum":["met","unmet","unclear"]},"evidence":{"type":"string","description":"archivo:línea del workspace; obligatoria para met"},"why":{"type":"string","description":"Una línea: por qué se cumple o qué falta"}},"required":["n","status","why"],"additionalProperties":false}"#,
            ),
            MelbaToolKind::Done => (
                DONE,
                "Termina la revisión con un resumen corto. El veredicto lo calcula el harness a partir de los hallazgos.",
                r#"{"type":"object","properties":{"summary":{"type":"string"}},"required":["summary"],"additionalProperties":false}"#,
            ),
        };
        ToolSpec {
            name: name.into(),
            description: description.into(),
            input_schema_json: schema.into(),
            class: PermissionClass::Read,
        }
    }
}

/// Una tool de Melba sobre la revisión compartida.
#[derive(Debug)]
pub struct MelbaTool<S> {
    kind: MelbaToolKind,
    spec: ToolSpec,
    review: Arc<Mutex<Review>>,
    sandbox: Arc<S>,
}

impl<S> MelbaTool<S> {
    pub fn new(kind: MelbaToolKind, review: Arc<Mutex<Review>>, sandbox: Arc<S>) -> Self {
        Self {
            kind,
            spec: kind.spec(),
            review,
            sandbox,
        }
    }

    /// `melba.report` y `melba.done` sobre la misma revisión.
    pub fn both(review: Arc<Mutex<Review>>, sandbox: Arc<S>) -> [Self; 2] {
        [
            Self::new(MelbaToolKind::Report, review.clone(), sandbox.clone()),
            Self::new(MelbaToolKind::Done, review, sandbox),
        ]
    }

    /// Las tools sobre la misma revisión: `melba.report` y `melba.done`, y
    /// `melba.criterion` si la revisión tiene criterios.
    pub fn all(review: Arc<Mutex<Review>>, sandbox: Arc<S>) -> Vec<Self> {
        let criteria = review
            .lock()
            .map(|r| !r.criteria().is_empty())
            .unwrap_or(false);
        let mut out = vec![Self::new(
            MelbaToolKind::Report,
            review.clone(),
            sandbox.clone(),
        )];
        if criteria {
            out.push(Self::new(
                MelbaToolKind::Criterion,
                review.clone(),
                sandbox.clone(),
            ));
        }
        out.push(Self::new(MelbaToolKind::Done, review, sandbox));
        out
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportArgs {
    file: String,
    line: u32,
    severity: Severity,
    trigger: String,
    failure: String,
    #[serde(default)]
    repro: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CriterionArgs {
    n: u32,
    status: CriterionStatus,
    #[serde(default)]
    evidence: Option<String>,
    why: String,
}

/// `archivo:línea` → (archivo, línea).
fn split_evidence(e: &str) -> Result<(&str, u32), PortError> {
    let e = e.trim();
    let bad = || {
        PortError::Invalid(format!(
            "{CRITERION}: evidence debe ser archivo:línea, llegó {e:?}"
        ))
    };
    let (file, line) = e.rsplit_once(':').ok_or_else(bad)?;
    let line = line.trim().parse().map_err(|_| bad())?;
    Ok((file.trim(), line))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DoneArgs {
    summary: String,
}

fn parse<'a, T: Deserialize<'a>>(name: &str, json: &'a str) -> Result<T, PortError> {
    serde_json::from_str(json).map_err(|e| PortError::Invalid(format!("{name}: {e}")))
}

fn lock(m: &Mutex<Review>) -> Result<MutexGuard<'_, Review>, PortError> {
    m.lock()
        .map_err(|_| PortError::Other("revisión envenenada".into()))
}

fn output(text: String, is_error: bool) -> ToolOutput {
    ToolOutput {
        total_bytes: text.len() as u64,
        head: text,
        artifact: None,
        is_error,
    }
}

/// Líneas del archivo con la regla de `fs.read`: una última sin salto
/// también cuenta. `None` si no es un archivo legible.
pub fn count_lines(path: &Path) -> Option<u32> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut r = BufReader::new(file);
    let mut count = 0usize;
    let mut ends_with_newline = true;
    loop {
        let buf = r.fill_buf().ok()?;
        if buf.is_empty() {
            break;
        }
        count += buf.iter().filter(|&&b| b == b'\n').count();
        ends_with_newline = buf.last() == Some(&b'\n');
        let len = buf.len();
        r.consume(len);
    }
    u32::try_from(count + usize::from(!ends_with_newline)).ok()
}

fn verdict_text(v: Verdict) -> &'static str {
    match v {
        Verdict::Rejected => "rechaza",
        Verdict::WithObservations => "con observaciones",
        Verdict::NoFindings => "sin hallazgos",
        Verdict::Superficial => "revisión superficial (no leíste ningún archivo cambiado)",
        _ => "desconocido",
    }
}

impl<S: Sandbox> ToolPort for MelbaTool<S> {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn paths(&self, args_json: &str) -> Result<Vec<String>, PortError> {
        Ok(match self.kind {
            MelbaToolKind::Report => vec![parse::<ReportArgs>(REPORT, args_json)?.file],
            MelbaToolKind::Criterion => parse::<CriterionArgs>(CRITERION, args_json)?
                .evidence
                .map(|e| split_evidence(&e).map(|(f, _)| vec![f.to_owned()]))
                .transpose()?
                .unwrap_or_default(),
            MelbaToolKind::Done => Vec::new(),
        })
    }

    async fn run(&self, _ctx: ToolContext<'_>, args_json: &str) -> Result<ToolOutput, PortError> {
        match self.kind {
            MelbaToolKind::Report => {
                let a: ReportArgs = parse(REPORT, args_json)?;
                // Fuera del lock: leer el archivo puede tardar.
                let lines = self
                    .sandbox
                    .resolve(a.file.trim(), Access::Read)
                    .ok()
                    .and_then(|p| count_lines(&p));
                let outcome = lock(&self.review)?.report(
                    &Report {
                        file: &a.file,
                        line: a.line,
                        severity: a.severity,
                        trigger: &a.trigger,
                        failure: &a.failure,
                        repro: a.repro.as_deref(),
                    },
                    lines,
                );
                Ok(output(outcome.message(), outcome.is_error()))
            }
            MelbaToolKind::Criterion => {
                let a: CriterionArgs = parse(CRITERION, args_json)?;
                let evidence = a.evidence.as_deref().map(split_evidence).transpose()?;
                let lines = evidence.and_then(|(f, _)| {
                    self.sandbox
                        .resolve(f, Access::Read)
                        .ok()
                        .and_then(|p| count_lines(&p))
                });
                let res = lock(&self.review)?.criterion(
                    &CriterionAnswer {
                        n: a.n,
                        status: a.status,
                        evidence,
                        why: &a.why,
                    },
                    lines,
                );
                Ok(match res {
                    Ok(msg) => output(msg, false),
                    Err(why) => output(why, true),
                })
            }
            MelbaToolKind::Done => {
                let a: DoneArgs = parse(DONE, args_json)?;
                let verdict = lock(&self.review)?.done(&a.summary);
                Ok(output(
                    format!("revisión terminada; veredicto: {}", verdict_text(verdict)),
                    false,
                ))
            }
        }
    }
}

/// Las tools de una sesión del daemon: las del backend y, en una revisión,
/// las de Melba. Un solo tipo para que el agente sea el mismo en ambos casos.
#[derive(Debug)]
pub enum SessionTool<T, S> {
    Base(T),
    Melba(MelbaTool<S>),
}

impl<T: ToolPort, S: Sandbox> ToolPort for SessionTool<T, S> {
    fn spec(&self) -> &ToolSpec {
        match self {
            SessionTool::Base(t) => t.spec(),
            SessionTool::Melba(t) => t.spec(),
        }
    }

    fn paths(&self, args_json: &str) -> Result<Vec<String>, PortError> {
        match self {
            SessionTool::Base(t) => t.paths(args_json),
            SessionTool::Melba(t) => t.paths(args_json),
        }
    }

    async fn run(&self, ctx: ToolContext<'_>, args_json: &str) -> Result<ToolOutput, PortError> {
        match self {
            SessionTool::Base(t) => t.run(ctx, args_json).await,
            SessionTool::Melba(t) => t.run(ctx, args_json).await,
        }
    }

    fn granted(&self, args_json: &str) -> bool {
        match self {
            SessionTool::Base(t) => t.granted(args_json),
            SessionTool::Melba(t) => t.granted(args_json),
        }
    }
}

/// Las tools de una revisión: solo las de clase `read` de `base` (las
/// demás se descartan, aunque el sandbox ya sea de solo lectura) y las dos
/// de Melba sobre `review`.
pub fn review_tools<T: ToolPort, S>(
    base: Vec<T>,
    review: Arc<Mutex<Review>>,
    sandbox: Arc<S>,
) -> Vec<SessionTool<T, S>> {
    let mut tools: Vec<_> = base
        .into_iter()
        .filter(|t| t.spec().class == PermissionClass::Read)
        .map(SessionTool::Base)
        .collect();
    tools.extend(
        MelbaTool::all(review, sandbox)
            .into_iter()
            .map(SessionTool::Melba),
    );
    tools
}
