//! Eventos v1 de merlin.
//!
//! Son la fuente de verdad de una sesión: el store los guarda en orden y
//! cualquier frontend (CLI, TUI, web) puede reconstruir la sesión desde ellos.
//!
//! - **Persistencia:** JSON (legible con `sqlite3`).
//! - **Socket del daemon:** ver [`wire`]. Los mensajes de control van en
//!   MessagePack y los eventos viajan con los mismos bytes JSON del store.
//! - **Deltas compactados:** los `TextDelta` del streaming no se guardan; se
//!   guarda la respuesta completa de cada paso (`ModelResponded`).
//! - **Evolución:** `#[non_exhaustive]` y campos nuevos siempre opcionales
//!   (`#[serde(default)]`), para que un binario viejo lea eventos nuevos.

pub mod wire;

use merlin_domain::criteria::Criterion;
use merlin_domain::melba::{RiskAssessment, Routed};
use merlin_domain::{Decision, Finding, PermissionClass, ToolCallId, TurnId, TurnState, Usage};
use merlin_ports::{ArtifactId, Content, StopReason};
use serde::{Deserialize, Serialize};

/// Versión mayor del protocolo. Cambia solo con cambios incompatibles.
pub const PROTOCOL_VERSION: u32 = 1;

/// Cuánta memoria ocupa cada parte del contexto, en tokens (ADR-0016).
/// Suma lo que el modelo informó como entrada del paso.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextParts {
    /// Lo que devolvieron las tools que leen (archivos, búsquedas).
    pub files: u64,
    /// Los mensajes de la persona y del modelo, y lo que pidió.
    pub conversation: u64,
    /// Lo que devolvieron los comandos (`shell`).
    pub commands: u64,
    /// Las instrucciones de merlin, la guía del repo y las tools.
    pub instructions: u64,
}

/// Veredicto de una revisión de Melba. Lo calcula el harness por regla,
/// nunca el modelo (ADR-0018 §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Verdict {
    /// Hay al menos un hallazgo `critical` o `high` dentro del cambio.
    Rejected,
    /// Hay hallazgos, todos `medium` o `low`.
    WithObservations,
    /// Sin hallazgos, después de leer algún archivo cambiado.
    NoFindings,
    /// Sin hallazgos y sin haber leído ningún archivo cambiado.
    Superficial,
}

/// Para qué es una sesión.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionRole {
    /// El agente que trabaja en el repo.
    Agent,
    /// Melba: revisión aislada y de solo lectura (ADR-0018).
    Melba,
}

/// Marcas de un hallazgo aceptado.
/// Cómo quedó un criterio en la revisión de Melba (ADR-0023 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CriterionStatus {
    /// Se cumple, con evidencia (`archivo:línea`) dentro del cambio.
    Met,
    /// No se cumple: la revisión rechaza.
    Unmet,
    /// No se puede saber desde el cambio, o quedó sin responder.
    Unclear,
}

/// Un criterio en el resumen de `ReviewFinished`. `evidence` y `why` los
/// usa `pr.open` para escribir las casillas del PR (ADR-0023 §5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CriterionResult {
    pub n: u32,
    pub status: CriterionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<merlin_domain::Location>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

impl CriterionResult {
    /// Sin evidencia ni motivo.
    pub fn new(n: u32, status: CriterionStatus) -> Self {
        Self {
            n,
            status,
            evidence: None,
            why: String::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FindingFlag {
    /// Fuera del cambio y crítico: se muestra como sugerencia y no cuenta
    /// para el veredicto.
    OutsideDiff,
    /// Se reportó de nuevo (mismo archivo, ±3 líneas, misma severidad) y se
    /// fusionó con este.
    Merged,
}

/// Archivo cambiado que no entra en la revisión, y por qué
/// (`binary`, `lockfile`, `generated`, `too_big`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmittedFile {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Event {
    SessionStarted {
        protocol: u32,
        workspace: String,
        provider: String,
        model: String,
        /// Proyecto al que pertenece la sesión (ADR-0012). Opcional: una
        /// sesión suelta (`merlin run`) no lo lleva.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        /// Tarea que trabaja la sesión; agrupa sesiones para retomar
        /// (ADR-0009).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        /// Ventana de trabajo de la sesión en tokens (ADR-0008): el turno se
        /// detiene al 85 % de ella. Falta en sesiones de antes de #51.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        work_window: Option<u32>,
        /// Lo que se pidió, si superaba la ventana del modelo y se recortó.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window_clamped_from: Option<u32>,
        /// Para qué es la sesión (ADR-0018 §6). Sin él, la del agente.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<SessionRole>,
        /// Sesión de origen: la que pidió esta revisión, si la hay.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
    },
    TurnStarted {
        turn: TurnId,
        prompt: String,
    },
    /// Un paso del modelo terminado (respuesta completa, con firmas).
    ModelResponded {
        turn: TurnId,
        step: u32,
        content: Vec<Content>,
        stop: StopReason,
        usage: Usage,
        /// En qué se fue la entrada de este paso (v1, opcional).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parts: Option<ContextParts>,
        /// Cuánto tardó la llamada que respondió, sin reintentos (v1,
        /// opcional; ADR-0019).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        latency_ms: Option<u64>,
        /// Tiempo hasta el primer trozo de la respuesta (v1, opcional).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ttft_ms: Option<u64>,
        /// Proveedor y modelo que respondieron, si no son los de
        /// `SessionStarted` (después de un `ModelSwitched`; #150). El costo
        /// del paso se cuenta con ellos.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// La sesión cambió de modelo (`proveedor/modelo`) entre dos pasos, sin
    /// tools pendientes (#150, ADR-0020): `from` agotó su cuota (vuelve en
    /// `until`, ms Unix, si se sabe) o volvió el preferido.
    ModelSwitched {
        turn: TurnId,
        from: String,
        to: String,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<u64>,
    },
    /// Error reintentable del modelo: se espera `wait_ms` y se repite el paso.
    ModelRetry {
        turn: TurnId,
        attempt: u32,
        error: String,
        wait_ms: u64,
    },
    ToolCallProposed {
        turn: TurnId,
        call: ToolCallId,
        /// Id que asignó el proveedor; enlaza con el `ToolUse` de la respuesta.
        tool_use_id: String,
        tool: String,
        class: PermissionClass,
        args_json: String,
        paths: Vec<String>,
        decision: Decision,
    },
    ApprovalResolved {
        call: ToolCallId,
        approved: bool,
        /// Lo que la persona le dice al modelo al negar («explícame más»).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    ToolCallFinished {
        call: ToolCallId,
        tool_use_id: String,
        /// Lo que vio el modelo (la salida o el motivo del rechazo).
        head: String,
        #[serde(default)]
        artifact: Option<ArtifactId>,
        total_bytes: u64,
        is_error: bool,
    },
    TurnFinished {
        turn: TurnId,
        state: TurnState,
        usage: Usage,
    },
    /// Lo que el texto final del turno afirma sin respaldo en la sesión
    /// (#211): «hice el commit» sin `git.commit`, «los tests pasan» sin
    /// ningún comando de tests. Va antes de su `TurnFinished`.
    ClaimsUnbacked {
        turn: TurnId,
        claims: Vec<String>,
    },
    /// El contexto llegó al 85 % de la ventana de trabajo (ADR-0008): el
    /// turno se detiene y ofrece seguir o terminar. Sin su
    /// `PauseResolved`, la oferta sigue pendiente (un cliente que llega
    /// tarde la ve en el replay).
    TurnPaused {
        turn: TurnId,
        /// Tokens de entrada del último paso.
        used: u64,
        /// La ventana de trabajo en ese momento.
        window: u32,
        /// A cuánto subiría con Ampliar; `None` si ya es la del modelo y
        /// solo queda Terminar.
        extend_to: Option<u32>,
        /// En qué se fue la memoria (v1, opcional).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parts: Option<ContextParts>,
    },
    /// La decisión: con `extend_to` el turno sigue con esa ventana; sin él,
    /// termina (sin error) y conviene abrir una sesión nueva.
    PauseResolved {
        turn: TurnId,
        extend_to: Option<u32>,
    },
    /// La sesión retoma la tarea `task` (ADR-0009) sin la conversación
    /// vieja: `brief` es lo que el modelo recibe en su lugar.
    TaskResumed {
        task: String,
        brief: String,
    },
    /// La persona limpió el contexto (ADR-0008, enmienda 1): el modelo ya no
    /// recibe lo anterior. Nada se borra de la sesión. En un turno en pausa
    /// también es la decisión: el turno sigue, sin `PauseResolved`.
    ContextCleared {
        /// El turno en pausa o, entre turnos, el último (0 si no hubo).
        turn: TurnId,
        /// Tokens que se mandaban y los que quedan (aproximados).
        before: u64,
        after: u64,
        /// `false`: también olvidó el issue y sus criterios (`/clear todo`).
        kept_task: bool,
    },
    /// Empieza una revisión de Melba (ADR-0018 §6): qué se revisa y la huella.
    ReviewStarted {
        /// Sha del `merge-base`, o `vacío (motivo)` si se compara contra el
        /// árbol vacío.
        base: String,
        /// Sha de `HEAD`; `None` si el repo no tiene commits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<String>,
        diff_hash: String,
        /// Archivos que se revisan.
        files: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        omitted: Vec<OmittedFile>,
        /// Riesgo del cambio y por qué (ADR-0018 §7).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        risk: Option<Box<RiskAssessment>>,
        /// Modelo pedido por la tabla de ruteo, el usado y por qué (§9).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<Box<Routed>>,
        /// La lanzó el harness solo, por el riesgo del cambio (§8): su
        /// costo se ve aparte en el monitor.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        auto: bool,
    },
    /// El harness sugiere revisar con Melba (`melba.auto.<riesgo>` =
    /// `sugerir`), en la sesión que hizo el cambio. Una por huella.
    ReviewSuggested {
        risk: Box<RiskAssessment>,
        diff_hash: String,
    },
    /// Un `melba.report` pasó la validación del harness. Con la marca
    /// `merged`, reemplaza al hallazgo con el mismo `id`.
    MelbaFinding {
        id: u32,
        finding: Finding,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        flags: Vec<FindingFlag>,
    },
    /// Melba respondió un criterio y el harness lo validó (ADR-0023 §2).
    /// Al cerrar la revisión, los que quedaron sin responder llegan como
    /// `unclear` con «sin verificar». Una respuesta nueva del mismo `n`
    /// reemplaza a la anterior.
    CriterionChecked {
        n: u32,
        text: String,
        status: CriterionStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        evidence: Option<merlin_domain::Location>,
        why: String,
    },
    /// Fin de la revisión, en la sesión de Melba y, si hay, en la de origen.
    ReviewFinished {
        verdict: Verdict,
        /// Hallazgos dentro del cambio (los que cuentan para el veredicto).
        findings: u32,
        /// Críticos fuera del cambio, mostrados como sugerencias.
        #[serde(default)]
        suggestions: u32,
        /// Archivos cambiados que Melba leyó, de `files_changed`.
        files_read: u32,
        files_changed: u32,
        /// Reportes inválidos (archivo o línea inexistentes, campos vacíos).
        #[serde(default)]
        rejected: u32,
        /// Reportes válidos que no entraron (fuera del cambio sin ser
        /// críticos, o pasado el tope).
        #[serde(default)]
        discarded: u32,
        /// Terminó sin `melba.done` (límite de pasos, cancelación).
        #[serde(default)]
        incomplete: bool,
        /// Costo en micro-USD, cuando exista el monitor (ADR-0019).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_micro_usd: Option<u64>,
        /// Sesión de Melba, en el resumen que llega a la sesión de origen.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review_session: Option<String>,
        /// Huella del cambio revisado (`diff_hash` de `ReviewStarted`): si
        /// la de ahora es otra, los hallazgos están desactualizados (v1,
        /// opcional).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff_hash: Option<String>,
        /// Tokens de la revisión, mientras el monitor no ponga el costo en
        /// US$ (v1, opcional).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<Usage>,
        /// Cómo quedó cada criterio de la sesión de origen (ADR-0023 §4).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        criteria: Vec<CriterionResult>,
    },
    /// Huella del cambio de la rama, medida al terminar un turno que
    /// escribió archivos (ADR-0018 §6). `None`: ya no hay cambios que
    /// revisar. Con ella la TUI sabe si una revisión quedó desactualizada.
    ChangeMeasured {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff_hash: Option<String>,
    },
    /// El gasto pasó un umbral de aviso (ADR-0019 §7). Una vez por sesión o
    /// por día; no pausa nada. `unpriced`: llamadas sin precio, así que el
    /// gasto real puede ser mayor.
    SpendWarning {
        scope: SpendScope,
        limit_micro_usd: u64,
        spent_micro_usd: u64,
        #[serde(default)]
        unpriced: u64,
    },
    /// La sesión empezó desde un issue (ADR-0021 §6). Su cuerpo va como
    /// primer mensaje y, como dato, en `body` (ADR-0023 §1): de ahí salen
    /// los criterios. Sesiones viejas: sin `body`.
    IssueLoaded {
        /// `owner/nombre`.
        repo: String,
        number: u64,
        title: String,
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
    },
    /// El humano aprobó los criterios de la HU (ADR-0023 §0). El último de
    /// la sesión manda sobre los del issue.
    CriteriaAgreed {
        criteria: Vec<String>,
        #[serde(default)]
        scope: String,
        /// Lo que se decidió al refinar; va al cuerpo del issue (#244).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        decisions: Vec<String>,
        /// De qué HU, en una sesión de refinamiento por lote (#249); en una
        /// sesión desde un issue, la de la sesión.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        issue: Option<u64>,
        approved_by: String,
        /// ms Unix.
        at: u64,
    },
    /// El humano saltó el refinamiento de la HU (ADR-0023 §0): valen los
    /// criterios del issue tal como están.
    CriteriaSkipped {
        reason: String,
        /// De qué HU, en una sesión de refinamiento por lote (#249).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        issue: Option<u64>,
    },
    /// El harness dejó la carpeta en la rama del issue: la creó desde
    /// `base` o, con `existed`, cambió a la que ya había.
    BranchCreated {
        name: String,
        base: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        existed: bool,
    },
    /// El harness hizo un commit con `git.commit` (ADR-0021 §3).
    Committed {
        sha: String,
        title: String,
        /// Archivos que entraron.
        #[serde(default)]
        files: u32,
    },
    /// El harness empujó la rama con `pr.open` (nunca forzado).
    Pushed {
        branch: String,
        sha: String,
    },
    /// `pr.open` abrió el PR o, con `updated`, encontró el que ya había y le
    /// sumó el push.
    PullRequestOpened {
        number: u64,
        url: String,
        #[serde(default)]
        draft: bool,
        #[serde(default)]
        updated: bool,
    },
    /// Cambió el estado de los checks de un push (ADR-0021 §4). Lo consulta
    /// el daemon, sin modelo; el último de un `sha` es el vigente.
    ChecksUpdated {
        sha: String,
        passed: u32,
        failed: u32,
        pending: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        failed_names: Vec<String>,
        /// Ids de los fallidos, en el orden de `failed_names`: el de
        /// `PassCiFailure`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        failed_ids: Vec<u64>,
        /// Se dejó de consultar sin que terminaran (45 min).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        timed_out: bool,
    },
}

/// De qué es un aviso de gasto.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SpendScope {
    Session,
    Day,
}

impl Event {
    /// Nombre estable del evento: columna `kind` del store, para filtrar sin
    /// deserializar.
    pub fn kind(&self) -> &'static str {
        match self {
            Event::SessionStarted { .. } => "SessionStarted",
            Event::TurnStarted { .. } => "TurnStarted",
            Event::ModelResponded { .. } => "ModelResponded",
            Event::ModelRetry { .. } => "ModelRetry",
            Event::ModelSwitched { .. } => "ModelSwitched",
            Event::ToolCallProposed { .. } => "ToolCallProposed",
            Event::ApprovalResolved { .. } => "ApprovalResolved",
            Event::ToolCallFinished { .. } => "ToolCallFinished",
            Event::TurnFinished { .. } => "TurnFinished",
            Event::ClaimsUnbacked { .. } => "ClaimsUnbacked",
            Event::TurnPaused { .. } => "TurnPaused",
            Event::PauseResolved { .. } => "PauseResolved",
            Event::TaskResumed { .. } => "TaskResumed",
            Event::ContextCleared { .. } => "ContextCleared",
            Event::ReviewStarted { .. } => "ReviewStarted",
            Event::MelbaFinding { .. } => "MelbaFinding",
            Event::CriterionChecked { .. } => "CriterionChecked",
            Event::ReviewFinished { .. } => "ReviewFinished",
            Event::ReviewSuggested { .. } => "ReviewSuggested",
            Event::ChangeMeasured { .. } => "ChangeMeasured",
            Event::SpendWarning { .. } => "SpendWarning",
            Event::IssueLoaded { .. } => "IssueLoaded",
            Event::CriteriaAgreed { .. } => "CriteriaAgreed",
            Event::CriteriaSkipped { .. } => "CriteriaSkipped",
            Event::BranchCreated { .. } => "BranchCreated",
            Event::Committed { .. } => "Committed",
            Event::Pushed { .. } => "Pushed",
            Event::PullRequestOpened { .. } => "PullRequestOpened",
            Event::ChecksUpdated { .. } => "ChecksUpdated",
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        serde_json::to_vec(self).map_err(|e| ProtocolError(e.to_string()))
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        serde_json::from_slice(bytes).map_err(|e| ProtocolError(e.to_string()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("evento inválido: {0}")]
pub struct ProtocolError(String);

/// Los criterios de una sesión (ADR-0023 §1): los del último
/// `CriteriaAgreed`; si no hay, los del cuerpo de `IssueLoaded`; si no,
/// ninguno. Un `/clear todo` los olvida. Los usan Melba y `pr.open`.
pub fn criteria_of<'a>(events: impl IntoIterator<Item = &'a Event>) -> Vec<Criterion> {
    let mut agreed: Option<&[String]> = None;
    let mut issue: Option<&str> = None;
    for e in events {
        match e {
            Event::CriteriaAgreed { criteria, .. } => agreed = Some(criteria),
            Event::IssueLoaded {
                body: Some(body), ..
            } => issue = Some(body),
            Event::ContextCleared {
                kept_task: false, ..
            } => (agreed, issue) = (None, None),
            _ => {}
        }
    }
    match (agreed, issue) {
        (Some(list), _) => list
            .iter()
            .zip(1u32..)
            .map(|(text, n)| Criterion {
                n,
                text: text.clone(),
            })
            .collect(),
        (None, Some(body)) => merlin_domain::criteria::parse(body),
        (None, None) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_domain::melba::Risk;

    #[test]
    fn ida_y_vuelta_y_kind_coincide_con_el_tag() {
        let events = [
            Event::SessionStarted {
                protocol: PROTOCOL_VERSION,
                workspace: "/ws".into(),
                provider: "gemini".into(),
                model: "gemini-4-hydrogen".into(),
                project: None,
                task: None,
                work_window: None,
                window_clamped_from: None,
                role: None,
                parent: None,
            },
            Event::SessionStarted {
                protocol: PROTOCOL_VERSION,
                workspace: "/ws".into(),
                provider: "gemini".into(),
                model: "gemini-4-hydrogen".into(),
                project: Some("pagos".into()),
                task: Some("HU-12".into()),
                work_window: Some(200_000),
                window_clamped_from: Some(2_000_000),
                role: Some(SessionRole::Melba),
                parent: Some("01J0000000000000000000000".into()),
            },
            Event::ToolCallProposed {
                turn: TurnId::new(1),
                call: ToolCallId::new(2),
                tool_use_id: "call_1".into(),
                tool: "fs.read".into(),
                class: PermissionClass::Read,
                args_json: r#"{"path":"a"}"#.into(),
                paths: vec!["a".into()],
                decision: Decision::Allow,
            },
            Event::TurnFinished {
                turn: TurnId::new(1),
                state: TurnState::Finished,
                usage: Usage::default(),
            },
            Event::TurnPaused {
                turn: TurnId::new(1),
                used: 171_000,
                window: 200_000,
                extend_to: Some(400_000),
                parts: None,
            },
            Event::PauseResolved {
                turn: TurnId::new(1),
                extend_to: None,
            },
            Event::ReviewStarted {
                base: "abc".into(),
                head: Some("def".into()),
                diff_hash: "0123456789abcdef".into(),
                files: vec!["src/a.rs".into()],
                omitted: vec![OmittedFile {
                    path: "Cargo.lock".into(),
                    reason: "lockfile".into(),
                }],
                risk: Some(Box::new(RiskAssessment {
                    level: Risk::High,
                    reason: "toca `src/auth/a.rs`".into(),
                })),
                model: Some(Box::new(Routed {
                    requested: Some("groq/llama".into()),
                    used: "gemini-4-hydrogen".into(),
                    note: Some("groq/llama: sin adaptador".into()),
                })),
                auto: true,
            },
            Event::ReviewSuggested {
                risk: Box::new(RiskAssessment {
                    level: Risk::Medium,
                    reason: "300 líneas cambiadas".into(),
                }),
                diff_hash: "0123456789abcdef".into(),
            },
            Event::MelbaFinding {
                id: 1,
                finding: merlin_domain::Finding::new(
                    merlin_domain::Location::new("src/a.rs", 3).expect("loc"),
                    merlin_domain::Severity::High,
                    "n = 0",
                    "división por cero",
                    Some("cargo test div"),
                )
                .expect("finding"),
                flags: vec![FindingFlag::OutsideDiff],
            },
            Event::ReviewFinished {
                verdict: Verdict::Rejected,
                findings: 1,
                suggestions: 0,
                files_read: 1,
                files_changed: 1,
                rejected: 2,
                discarded: 0,
                incomplete: false,
                cost_micro_usd: None,
                review_session: None,
                diff_hash: Some("0123456789abcdef".into()),
                usage: Some(Usage::default()),
                criteria: Vec::new(),
            },
            Event::ChangeMeasured {
                diff_hash: Some("fedcba9876543210".into()),
            },
            Event::ChangeMeasured { diff_hash: None },
            Event::SpendWarning {
                scope: SpendScope::Day,
                limit_micro_usd: 10_000_000,
                spent_micro_usd: 10_250_000,
                unpriced: 2,
            },
        ];
        for ev in events {
            let bytes = ev.encode().expect("encode");
            let json: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
            let tag = json["type"].as_str().expect("type").replace('_', "");
            assert_eq!(tag, ev.kind().to_lowercase());
            assert_eq!(Event::decode(&bytes).expect("decode"), ev);
        }
    }

    #[test]
    fn tolera_campos_nuevos() {
        let ev = Event::decode(
            br#"{"type":"approval_resolved","call":3,"approved":true,"campo_futuro":1}"#,
        )
        .expect("decode");
        assert_eq!(
            ev,
            Event::ApprovalResolved {
                call: ToolCallId::new(3),
                approved: true,
                note: None,
            }
        );
        assert!(Event::decode(b"{}").is_err());
    }

    /// Un `SessionStarted` guardado antes de que existieran `project` y
    /// `task` se sigue leyendo, y uno sin ellos se guarda con los mismos bytes
    /// de antes (no aparecen claves `null`).
    #[test]
    fn project_y_task_son_opcionales_y_retrocompatibles() {
        let viejo = br#"{"type":"session_started","protocol":1,"workspace":"/ws","provider":"gemini","model":"m"}"#;
        let ev = Event::decode(viejo).expect("decode");
        assert_eq!(
            ev,
            Event::SessionStarted {
                protocol: 1,
                workspace: "/ws".into(),
                provider: "gemini".into(),
                model: "m".into(),
                project: None,
                task: None,
                work_window: None,
                window_clamped_from: None,
                role: None,
                parent: None,
            }
        );
        assert_eq!(ev.encode().expect("encode"), viejo.to_vec());
    }

    #[test]
    fn issue_loaded_sin_body_sigue_leyendose() {
        // #245: una sesión de antes de ADR-0023 no tiene `body`.
        let viejo = br#"{"type":"issue_loaded","repo":"farelosoft/merlin","number":7,"title":"t","url":"u"}"#;
        let ev = Event::decode(viejo).expect("decode");
        assert!(matches!(&ev, Event::IssueLoaded { body: None, .. }));
        assert_eq!(ev.encode().expect("encode"), viejo.to_vec());
    }

    #[test]
    fn los_criterios_de_la_sesion_salen_del_acuerdo_o_del_issue() {
        let issue = Event::IssueLoaded {
            repo: "r".into(),
            number: 1,
            title: "t".into(),
            url: "u".into(),
            body: Some("## Criterios\n- [ ] del issue\n- [x] otro".into()),
        };
        let agreed = |c: &[&str]| Event::CriteriaAgreed {
            criteria: c.iter().map(|s| (*s).to_owned()).collect(),
            scope: String::new(),
            decisions: Vec::new(),
            issue: None,
            approved_by: "fabio".into(),
            at: 1,
        };
        let texts = |evs: &[Event]| -> Vec<String> {
            criteria_of(evs).into_iter().map(|c| c.text).collect()
        };
        assert!(criteria_of(&[]).is_empty());
        assert_eq!(texts(std::slice::from_ref(&issue)), ["del issue", "otro"]);
        // El último acuerdo manda sobre el issue y sobre los anteriores.
        let evs = [issue, agreed(&["viejo"]), agreed(&["a", "b"])];
        let c = criteria_of(&evs);
        assert_eq!(texts(&evs), ["a", "b"]);
        assert_eq!(c[1].n, 2);
    }
}
