//! La conversación como bloques, reconstruida solo con lo que manda el
//! daemon: eventos (con offset) y deltas (en vivo, sin offset).
//!
//! No guarda nada propio: dos `Transcript` que reciben los mismos eventos
//! son iguales. Los deltas de un paso son provisionales; cuando llega su
//! `ModelResponded`, se reemplazan por la respuesta completa (que es lo
//! único que ve quien se conecta después).

use crate::ui::summary;
use merlin_domain::melba::RiskAssessment;
use merlin_domain::{
    Decision, Finding, Location, MicroUsd, PermissionClass, SessionId, ToolCallId, TurnState,
    Usage, format_usd,
};
use merlin_ports::Content;
use merlin_protocol::wire::{EventFrame, Waiting};
use merlin_protocol::{
    ContextParts, CriterionResult, CriterionStatus, Event, FindingFlag, SessionRole, SpendScope,
    Verdict,
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// Mensaje del usuario (el prompt del turno).
    User(String),
    /// Texto del modelo. `live`: llegó por deltas y aún no está guardado.
    Text {
        text: String,
        live: bool,
    },
    Thinking {
        text: String,
        live: bool,
    },
    Tool(Box<ToolCard>),
    /// Un aviso de merlin que pide atención (no del modelo ni del usuario).
    Note(String),
    /// Algo que merlin hizo o supo y solo informa: issue, rama, commit,
    /// PR, cambio de modelo, checks. `ok`: salió bien (checks en verde).
    Info {
        text: String,
        ok: bool,
    },
    /// El turno se pausó al 85 % de la ventana de trabajo (ADR-0008).
    Pause(PauseCard),
    /// Una revisión de Melba: sugerida, su veredicto o la revisión entera
    /// (ADR-0018 §10).
    Review(Box<ReviewCard>),
    Retry {
        attempt: u32,
        error: String,
        wait_ms: u64,
    },
    TurnEnd {
        state: TurnState,
        usage: Usage,
        /// Duración del turno.
        ms: u64,
        /// Cuánto de eso fue esperar al modelo y cuánto correr tools.
        model_ms: u64,
        tools_ms: u64,
        steps: u32,
        /// Cómo se repartió cada paso (para las barras).
        per_step: Vec<Step>,
        /// Para el resumen: lo último que dijo el modelo, los archivos que
        /// cambió y cuánta memoria quedó usada.
        summary: Box<TurnSummary>,
    },
}

/// Quién hizo algo, en la pestaña Actividad.
impl Block {
    /// Un evento que solo informa.
    fn info(text: String) -> Self {
        Self::Info { text, ok: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor {
    You,
    Merlin,
    Tool,
}

/// Una fila de la pestaña Actividad: un paso de la sesión.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moment {
    /// Cuándo empezó (ms Unix, reloj del daemon).
    pub at: u64,
    pub who: Actor,
    pub what: What,
    /// Cuánto duró.
    pub ms: u64,
    /// Cómo salió, si aplica.
    pub ok: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    Asked(String),
    /// Merlin respondió (paso `n` del turno).
    Thought(u32),
    /// Una tool: el índice de su tarjeta en la conversación.
    Tool(usize),
    /// Respondiste un permiso de la tarjeta `block`.
    Answered {
        block: usize,
        yes: bool,
    },
    Paused,
    Decided {
        extend: bool,
    },
    /// Limpió el contexto.
    Cleared,
    Ended(TurnState),
}

/// Un archivo que tocó la sesión (pestaña Archivos).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileStat {
    pub reads: u32,
    pub writes: u32,
    pub added: u32,
    pub removed: u32,
    /// Las tarjetas que lo escribieron o editaron, para ver su diff.
    pub changes: Vec<usize>,
}

/// Lo que cuenta el resumen al terminar un turno; sale de los eventos del
/// turno.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnSummary {
    /// El último texto del modelo en el turno.
    pub text: String,
    /// Archivos que escribieron o editaron las tools que salieron bien, con
    /// sus líneas `+` y `−`, en el orden en que se tocaron.
    pub changes: Vec<Change>,
    /// Tokens de contexto del último paso y la ventana de trabajo.
    pub memory: Option<(u64, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub added: u32,
    pub removed: u32,
}

/// Un paso del turno: una respuesta del modelo y las tools que pidió.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Step {
    /// Lo que tardó el modelo (con los reintentos que hubo antes).
    pub model_ms: u64,
    pub tools_ms: u64,
    pub usage: Usage,
}

/// Lo acumulado en toda la sesión.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Totals {
    pub turns: u32,
    pub steps: u32,
    pub model_ms: u64,
    pub tools_ms: u64,
    /// Archivos que leyeron o escribieron las tools `fs.*` que salieron
    /// bien, con cuántas veces.
    pub read: BTreeMap<String, u32>,
    pub written: BTreeMap<String, u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCard {
    pub call: ToolCallId,
    pub tool: String,
    /// El comando de shell o las rutas, en una línea.
    pub target: String,
    pub class: PermissionClass,
    /// Los argumentos tal como los pidió el modelo (para el detalle).
    pub args_json: String,
    /// Las rutas que toca, según la tool.
    pub paths: Vec<String>,
    pub decision: Decision,
    /// Respuesta a una decisión `Ask`; `None` mientras espera.
    pub approved: Option<bool>,
    /// Lo que la persona le dijo al modelo al negar.
    pub note: Option<String>,
    pub result: Option<ToolResult>,
    /// Desde cuándo corre (propuesta o, si pidió permiso, su respuesta).
    run_from: u64,
    /// Cuánto tardó la tool en sí, sin la espera por la aprobación.
    pub ran_ms: Option<u64>,
}

impl ToolCard {
    /// Pide aprobación y nadie respondió todavía.
    pub fn waiting(&self) -> bool {
        self.decision == Decision::Ask && self.approved.is_none() && self.result.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PauseCard {
    pub used: u64,
    pub window: u32,
    pub extend_to: Option<u32>,
    /// En qué se fue la memoria; `None` en eventos de antes de #97.
    pub parts: Option<ContextParts>,
    /// La decisión: `Some(Some(n))` amplió a `n`, `Some(None)` terminó.
    pub resolved: Option<Option<u32>>,
    /// La decisión fue limpiar el contexto y seguir (con `resolved` en
    /// `Some(None)`).
    pub cleared: bool,
}

/// Una revisión de Melba, vista desde la sesión que hizo el cambio o desde
/// la suya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewCard {
    /// El harness sugiere revisar: el cambio es de riesgo medio.
    Suggested {
        risk: RiskAssessment,
        diff_hash: String,
        stale: bool,
    },
    /// El veredicto, en la sesión de origen. `review`: la sesión de Melba.
    Summary {
        done: ReviewDone,
        review: Option<SessionId>,
        diff_hash: Option<String>,
        stale: bool,
    },
    /// La revisión entera, en la sesión de Melba.
    Report(ReviewReport),
}

impl ReviewCard {
    /// La huella del cambio al que se refiere.
    fn diff_hash(&self) -> Option<&str> {
        match self {
            Self::Suggested { diff_hash, .. } => Some(diff_hash),
            Self::Summary { diff_hash, .. } => diff_hash.as_deref(),
            Self::Report(r) => Some(&r.diff_hash),
        }
    }

    fn set_stale(&mut self, now: bool) -> bool {
        let slot = match self {
            Self::Suggested { stale, .. } | Self::Summary { stale, .. } => stale,
            Self::Report(_) => return false,
        };
        let changed = *slot != now;
        *slot = now;
        changed
    }

    /// La sesión de Melba con los hallazgos, si la tarjeta tiene alguno
    /// para pasar. `own`: la sesión que se mira.
    pub fn passable(&self, own: SessionId) -> Option<SessionId> {
        match self {
            Self::Summary {
                done,
                review: Some(r),
                ..
            } if done.findings + done.suggestions > 0 => Some(*r),
            Self::Report(r) if r.done.is_some() && !r.findings.is_empty() => Some(own),
            _ => None,
        }
    }
}

/// Lo que dice `ReviewFinished`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDone {
    pub verdict: Verdict,
    pub findings: u32,
    pub suggestions: u32,
    pub files_read: u32,
    pub files_changed: u32,
    pub rejected: u32,
    pub discarded: u32,
    pub incomplete: bool,
    pub cost_micro_usd: Option<u64>,
    pub usage: Option<Usage>,
    /// Cómo quedó cada criterio de aceptación (ADR-0023 §3).
    pub criteria: Vec<CriterionResult>,
}

/// La respuesta de Melba a un criterio, con su evidencia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub n: u32,
    pub text: String,
    pub status: CriterionStatus,
    pub evidence: Option<Location>,
    pub why: String,
}

/// La revisión en su sesión: qué revisa, con qué y lo que va encontrando.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewReport {
    pub files: usize,
    pub omitted: usize,
    pub diff_hash: String,
    pub risk: Option<RiskAssessment>,
    /// El modelo usado y, si no fue el pedido, por qué.
    pub model: Option<(String, Option<String>)>,
    pub auto: bool,
    /// Por id; un hallazgo fusionado reemplaza al anterior.
    pub findings: Vec<Found>,
    /// Por número; repetir un criterio reemplaza la respuesta.
    pub criteria: Vec<Checked>,
    pub done: Option<ReviewDone>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub id: u32,
    pub finding: Finding,
    /// Fuera del cambio: una sugerencia, no cuenta para el veredicto.
    pub outside: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    pub head: String,
    pub total_bytes: u64,
    pub is_error: bool,
}

/// Datos de cabecera de la sesión (de `SessionStarted`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Header {
    pub workspace: String,
    /// El proveedor del modelo (`gemini`, `groq`…): con `model` da el
    /// `proveedor/modelo` de la sesión.
    pub provider: String,
    pub model: String,
    pub project: Option<String>,
    pub task: Option<String>,
    /// Ventana de trabajo en tokens; `None` en sesiones de antes de #51.
    pub work_window: Option<u32>,
    /// Es una revisión de Melba.
    pub melba: bool,
    /// La sesión que pidió la revisión.
    pub parent: Option<SessionId>,
}

/// En qué anda el turno, derivado de los eventos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Sin turnos todavía, o el último terminó bien.
    Ready,
    /// Esperando al modelo.
    Thinking,
    Approval,
    Tools,
    Cancelled,
    Failed,
    /// Un mensaje espera lugar: ya trabajan `max-agents` agentes.
    Queued,
    /// Llegó al 85 % de la ventana de trabajo y espera tu decisión.
    Paused,
    /// El turno no se cerró y la sesión ya no tiene agente (el daemon se
    /// reinició): no va a terminar.
    Interrupted,
}

/// Quién tiene el turno ahora mismo y desde cuándo (ms Unix, reloj del
/// daemon). Solo existe con un turno en curso y agente vivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activity<'a> {
    pub who: Who<'a>,
    pub since: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who<'a> {
    /// El modelo está pensando el paso siguiente.
    Model,
    /// Corre una tool (`running` cuenta las que corren a la vez).
    Tool { card: &'a ToolCard, running: usize },
    /// Una tool espera que alguien la apruebe.
    Approval(&'a ToolCard),
    /// Un mensaje espera lugar entre los agentes que trabajan.
    Queued(&'a Waiting),
    /// El turno espera que decidas si amplía o termina.
    Paused(&'a PauseCard),
}

/// Números del turno en curso (o del último) y de la sesión.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Respuestas del modelo en el turno.
    pub steps: u32,
    pub turn: Usage,
    pub session: Usage,
    /// Inicio del turno abierto (ms Unix, reloj del daemon).
    pub turn_started: Option<u64>,
    /// Cuánto tardó la última respuesta del modelo.
    pub last_step_ms: Option<u64>,
    /// Hora del último evento aplicado.
    pub last_ts: u64,
    /// Tiempo del turno esperando al modelo y corriendo tools.
    pub model_ms: u64,
    pub tools_ms: u64,
    /// Tokens de entrada de la última respuesta: cuánto contexto lleva la
    /// sesión.
    pub context: u64,
    /// En qué se fue ese contexto, si el evento lo trae.
    pub parts: Option<ContextParts>,
}

#[derive(Debug, Default)]
pub struct Transcript {
    blocks: Vec<Block>,
    /// Versión de cada bloque: cambia cuando el bloque cambia, para que el
    /// render sepa qué líneas cacheadas siguen valiendo.
    versions: Vec<u64>,
    next_version: u64,
    /// Desde qué bloque empiezan los provisionales del paso en curso.
    live_from: Option<usize>,
    /// Último offset aplicado; lo repetido (replay tras `Lagged`) se ignora.
    last_offset: u64,
    pub header: Header,
    /// Hay un turno abierto.
    pub running: bool,
    pub stats: Stats,
    /// Pasos del turno en curso (o del último).
    pub steps: Vec<Step>,
    /// Tiempo de modelo de reintentos que aún no tiene paso.
    retry_ms: u64,
    pub totals: Totals,
    /// La sesión paso a paso (pestaña Actividad).
    pub moments: Vec<Moment>,
    /// Los archivos que tocó la sesión (pestaña Archivos).
    pub files: BTreeMap<String, FileStat>,
    /// Hora del primer evento de la sesión.
    pub started: Option<u64>,
    /// Cómo terminó el último turno.
    last_end: Option<TurnState>,
    /// La sesión tiene agente vivo en el daemon (lo dice `ListSessions`).
    pub agent_live: bool,
    /// Un mensaje que espera lugar (`ServerMsg::Queued`): como los deltas,
    /// solo en vivo; el daemon lo repite al suscribirse.
    pub queued: Option<Waiting>,
    /// Lo gastado (`ServerMsg::Spend`): micro-USD, llamadas sin precio y %
    /// de caché. Lo calcula el daemon; `None` hasta el primer paso.
    pub spend: Option<(u64, u64, u8)>,
    /// Manolo de esta sesión (ADR-0022): sus señales salen de los mismos
    /// eventos, decodificados una sola vez.
    pub manolo: super::manolo::Manolo,
    /// La hora de la pared que puso el último `tick` de la TUI: separa el
    /// replay (que no se anima) de lo que llega en vivo.
    pub now_ms: u64,
    /// Índices de los bloques de revisión, para marcarlos desactualizados
    /// sin recorrer la conversación.
    reviews: Vec<usize>,
    /// La huella del cambio medida por última vez (`ChangeMeasured`):
    /// `Some(None)`, ya no hay cambios.
    measured: Option<Option<String>>,
    /// El check fallido del último `ChecksUpdated`: `ctrl-g` se lo pasa al
    /// agente (ADR-0021 §4).
    ci_failure: Option<(u64, String)>,
}

impl Transcript {
    /// El check fallido que `ctrl-g` le pasaría al agente.
    pub fn ci_failure(&self) -> Option<&(u64, String)> {
        self.ci_failure.as_ref()
    }

    /// Con agente vivo hasta que el daemon diga otra cosa (`on_attached`).
    pub fn new() -> Self {
        Self {
            agent_live: true,
            ..Self::default()
        }
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// El `n`-ésimo mensaje del usuario contando desde el último (0). Es
    /// el historial de la caja de texto: sale de la sesión, no de la TUI.
    pub fn prompt(&self, n: usize) -> Option<&str> {
        self.blocks
            .iter()
            .rev()
            .filter_map(|b| match b {
                Block::User(p) => Some(p.as_str()),
                _ => None,
            })
            .nth(n)
    }

    pub fn version(&self, i: usize) -> u64 {
        self.versions.get(i).copied().unwrap_or_default()
    }

    /// La llamada que espera aprobación, si hay una. El agente pregunta de a
    /// una y siempre en el turno en curso: basta mirar desde el final.
    pub fn pending_approval(&self) -> Option<&ToolCard> {
        if !self.running || !self.agent_live {
            return None;
        }
        self.blocks.iter().rev().find_map(|b| match b {
            Block::Tool(c) if c.waiting() => Some(Some(&**c)),
            // Más atrás ya es otro turno.
            Block::User(_) => Some(None),
            _ => None,
        })?
    }

    /// El último texto del modelo antes del bloque `i`, en el mismo turno:
    /// por qué pide lo que pide.
    pub fn reason_before(&self, i: usize) -> Option<&str> {
        self.blocks.get(..i)?.iter().rev().find_map(|b| match b {
            Block::Text { text, .. } => Some(Some(text.as_str())),
            Block::User(_) => Some(None),
            _ => None,
        })?
    }

    /// Índice del bloque de la llamada que espera aprobación.
    pub fn pending_index(&self) -> Option<usize> {
        let call = self.pending_approval()?.call;
        self.blocks
            .iter()
            .rposition(|b| matches!(b, Block::Tool(c) if c.call == call))
    }

    /// La pausa sin decidir del turno en curso, si hay una.
    pub fn pending_pause(&self) -> Option<&PauseCard> {
        if !self.running || !self.agent_live {
            return None;
        }
        self.blocks.iter().rev().find_map(|b| match b {
            Block::Pause(p) if p.resolved.is_none() => Some(Some(p)),
            Block::User(_) => Some(None),
            _ => None,
        })?
    }

    /// Recién conectado: lo que llegó en vivo y no se guardó ya no vale (el
    /// replay trae la versión completa).
    pub fn on_attached(&mut self, live: bool) {
        self.agent_live = live;
        self.queued = None;
        self.drop_live();
    }

    pub fn set_queued(&mut self, waiting: Option<Waiting>) {
        self.queued = waiting;
    }

    pub fn phase(&self) -> Phase {
        if self.running && !self.agent_live {
            return Phase::Interrupted;
        }
        if !self.running && self.queued.is_some() && self.agent_live {
            return Phase::Queued;
        }
        if !self.running {
            return match &self.last_end {
                Some(TurnState::Cancelled) => Phase::Cancelled,
                Some(TurnState::Failed(_)) => Phase::Failed,
                _ => Phase::Ready,
            };
        }
        if self.pending_pause().is_some() {
            return Phase::Paused;
        }
        for b in self.blocks.iter().rev() {
            match b {
                Block::Tool(c) if c.waiting() => return Phase::Approval,
                Block::Tool(c) if c.result.is_none() && c.decision != Decision::Deny => {
                    return Phase::Tools;
                }
                Block::User(_) => break,
                _ => {}
            }
        }
        Phase::Thinking
    }

    /// Quién trabaja ahora: la tool que espera aprobación, las que corren
    /// o, si no hay ninguna, el modelo (desde el último evento guardado:
    /// lo que hubo antes ya terminó).
    pub fn activity(&self) -> Option<Activity<'_>> {
        if !self.agent_live {
            return None;
        }
        if !self.running {
            return self.queued.as_ref().map(|w| Activity {
                who: Who::Queued(w),
                since: w.since.0,
            });
        }
        if let Some(p) = self.pending_pause() {
            return Some(Activity {
                who: Who::Paused(p),
                since: self.stats.last_ts,
            });
        }
        let mut running: Option<&ToolCard> = None;
        let mut n = 0;
        for b in self.blocks.iter().rev() {
            match b {
                Block::Tool(c) if c.waiting() => {
                    return Some(Activity {
                        who: Who::Approval(c),
                        since: c.run_from,
                    });
                }
                Block::Tool(c) if c.result.is_none() && c.decision != Decision::Deny => {
                    n += 1;
                    // La que más lleva corriendo es la que se nombra.
                    running = Some(c);
                }
                Block::User(_) => break,
                _ => {}
            }
        }
        Some(match running {
            Some(card) => Activity {
                who: Who::Tool { card, running: n },
                since: card.run_from,
            },
            None => Activity {
                who: Who::Model,
                since: self.stats.last_ts,
            },
        })
    }

    pub fn last_offset(&self) -> u64 {
        self.last_offset
    }

    /// Aplica un evento guardado. Un frame ilegible (de un daemon más nuevo
    /// con un evento que este binario no conoce) se salta sin romper nada.
    pub fn apply(&mut self, frame: &EventFrame) {
        if frame.offset.0 <= self.last_offset {
            return;
        }
        self.last_offset = frame.offset.0;
        self.started.get_or_insert(frame.ts.0);
        if let Ok(ev) = frame.event() {
            self.manolo.on(&ev, frame.ts.0, self.now_ms);
            self.apply_event(ev, frame.ts.0);
        }
        self.stats.last_ts = frame.ts.0;
    }

    /// Texto en streaming del paso en curso.
    pub fn delta(&mut self, thinking: bool, text: &str) {
        let last = self.blocks.len().checked_sub(1);
        let live_tail = last.filter(|&i| self.live_from.is_some_and(|f| i >= f));
        let appended = live_tail.is_some_and(|i| match self.blocks.get_mut(i) {
            Some(Block::Thinking { text: t, .. }) if thinking => {
                t.push_str(text);
                true
            }
            Some(Block::Text { text: t, .. }) if !thinking => {
                t.push_str(text);
                true
            }
            _ => false,
        });
        if appended {
            if let Some(i) = live_tail {
                self.touch(i);
            }
            return;
        }
        self.live_from.get_or_insert(self.blocks.len());
        let text = text.to_owned();
        self.push(if thinking {
            Block::Thinking { text, live: true }
        } else {
            Block::Text { text, live: true }
        });
    }

    fn apply_event(&mut self, ev: Event, ts: u64) {
        match ev {
            Event::SessionStarted {
                workspace,
                provider,
                model,
                project,
                task,
                work_window,
                window_clamped_from,
                role,
                parent,
                ..
            } => {
                if let (Some(asked), Some(got)) = (window_clamped_from, work_window) {
                    self.push(Block::Note(format!(
                        "la ventana de trabajo pedida ({asked} tokens) supera la del modelo: se usa la del modelo, {got} tokens"
                    )));
                }
                self.header = Header {
                    workspace,
                    provider,
                    model,
                    project,
                    task,
                    work_window,
                    melba: role == Some(SessionRole::Melba),
                    parent: parent.and_then(|p| p.parse().ok()),
                }
            }
            Event::TurnStarted { prompt, .. } => {
                self.drop_live();
                self.running = true;
                self.stats.steps = 0;
                self.stats.turn = Usage::default();
                self.stats.turn_started = Some(ts);
                self.stats.last_step_ms = None;
                self.stats.model_ms = 0;
                self.stats.tools_ms = 0;
                self.steps.clear();
                self.retry_ms = 0;
                self.moments.push(Moment {
                    at: ts,
                    who: Actor::You,
                    what: What::Asked(prompt.lines().next().unwrap_or_default().to_owned()),
                    ms: 0,
                    ok: None,
                });
                self.push(Block::User(prompt));
            }
            Event::ModelResponded {
                content,
                usage,
                parts,
                ..
            } => {
                self.drop_live();
                self.stats.parts = parts;
                self.stats.steps += 1;
                self.stats.turn += usage;
                self.stats.session += usage;
                self.stats.context = usage.input + usage.cache_read + usage.cache_write;
                // El modelo trabajó desde el evento anterior hasta este.
                let step = ts.saturating_sub(self.stats.last_ts);
                self.stats.last_step_ms = Some(step);
                self.stats.model_ms += step;
                self.totals.steps += 1;
                self.totals.model_ms += step;
                let model_ms = step + std::mem::take(&mut self.retry_ms);
                self.steps.push(Step {
                    model_ms,
                    tools_ms: 0,
                    usage,
                });
                self.moments.push(Moment {
                    at: ts.saturating_sub(model_ms),
                    who: Actor::Merlin,
                    what: What::Thought(self.stats.steps),
                    ms: model_ms,
                    ok: None,
                });
                for c in content {
                    match c {
                        Content::Text { text, .. } if !text.trim().is_empty() => {
                            self.push(Block::Text { text, live: false });
                        }
                        Content::Thinking { text, .. } if !text.trim().is_empty() => {
                            self.push(Block::Thinking { text, live: false });
                        }
                        // Las tools se ven con su `ToolCallProposed`.
                        _ => {}
                    }
                }
            }
            Event::ModelRetry {
                attempt,
                error,
                wait_ms,
                ..
            } => {
                // El paso se repite entero: lo que llegó en vivo no vale.
                self.drop_live();
                // El intento fallido también fue tiempo de modelo.
                let lost = ts.saturating_sub(self.stats.last_ts);
                self.stats.model_ms += lost;
                self.totals.model_ms += lost;
                self.retry_ms += lost;
                self.push(Block::Retry {
                    attempt,
                    error,
                    wait_ms,
                });
            }
            Event::ToolCallProposed {
                call,
                tool,
                class,
                args_json,
                paths,
                decision,
                ..
            } => {
                self.drop_live();
                let target = summary(&tool, &args_json, &paths);
                self.push(Block::Tool(Box::new(ToolCard {
                    call,
                    tool,
                    target,
                    class,
                    args_json,
                    paths,
                    decision,
                    approved: None,
                    note: None,
                    result: None,
                    run_from: ts,
                    ran_ms: None,
                })));
            }
            Event::ApprovalResolved {
                call,
                approved,
                note,
            } => {
                let mut waited = 0;
                self.update_tool(call, |c| {
                    waited = ts.saturating_sub(c.run_from);
                    c.approved = Some(approved);
                    c.note = note;
                    c.run_from = ts;
                });
                if let Some(block) = self.tool_index(call) {
                    self.moments.push(Moment {
                        at: ts.saturating_sub(waited),
                        who: Actor::You,
                        what: What::Answered {
                            block,
                            yes: approved,
                        },
                        ms: waited,
                        ok: Some(approved),
                    });
                }
            }
            Event::ToolCallFinished {
                call,
                head,
                total_bytes,
                is_error,
                ..
            } => {
                let mut ran = 0;
                let mut touched = None;
                let mut ran_ok = false;
                let mut delta = None;
                self.update_tool(call, |c| {
                    ran = ts.saturating_sub(c.run_from);
                    ran_ok = !is_error && c.decision != Decision::Deny && c.approved != Some(false);
                    if ran_ok && c.tool.starts_with("fs.") {
                        touched = Some((c.class, c.paths.clone()));
                        delta = lines_changed(c);
                    }
                    c.ran_ms = Some(ran);
                    c.result = Some(ToolResult {
                        head,
                        total_bytes,
                        is_error,
                    });
                });
                self.stats.tools_ms += ran;
                self.totals.tools_ms += ran;
                if let Some(s) = self.steps.last_mut() {
                    s.tools_ms += ran;
                }
                let block = self.tool_index(call);
                if let Some(block) = block {
                    self.moments.push(Moment {
                        at: ts.saturating_sub(ran),
                        who: Actor::Tool,
                        what: What::Tool(block),
                        ms: ran,
                        ok: Some(ran_ok),
                    });
                }
                if let Some((class, paths)) = touched {
                    let read = class == PermissionClass::Read;
                    let set = if read {
                        &mut self.totals.read
                    } else {
                        &mut self.totals.written
                    };
                    for p in &paths {
                        *set.entry(p.clone()).or_default() += 1;
                    }
                    for p in paths {
                        let f = self.files.entry(p).or_default();
                        if read {
                            f.reads += 1;
                        } else {
                            f.writes += 1;
                            if let Some((a, r)) = delta {
                                f.added += a;
                                f.removed += r;
                            }
                            f.changes.extend(block);
                        }
                    }
                }
            }
            Event::TurnPaused {
                used,
                window,
                extend_to,
                parts,
                ..
            } => {
                self.drop_live();
                self.moments.push(Moment {
                    at: ts,
                    who: Actor::Merlin,
                    what: What::Paused,
                    ms: 0,
                    ok: None,
                });
                self.push(Block::Pause(PauseCard {
                    used,
                    window,
                    extend_to,
                    parts,
                    resolved: None,
                    cleared: false,
                }));
            }
            Event::TaskResumed { task, .. } => {
                self.drop_live();
                self.push(Block::info(format!(
                    "Retomas la tarea {task}: Merlin ya sabe el issue, los criterios y qué cambió. Escribe para seguir."
                )));
            }
            Event::ContextCleared {
                before,
                after,
                kept_task,
                ..
            } => {
                self.drop_live();
                self.moments.push(Moment {
                    at: ts,
                    who: Actor::You,
                    what: What::Cleared,
                    ms: 0,
                    ok: None,
                });
                let at = self
                    .blocks
                    .iter()
                    .rposition(|b| matches!(b, Block::Pause(p) if p.resolved.is_none()));
                if let Some(i) = at.filter(|_| self.running) {
                    if let Some(Block::Pause(p)) = self.blocks.get_mut(i) {
                        p.resolved = Some(None);
                        p.cleared = true;
                    }
                    self.touch(i);
                }
                self.stats.context = after;
                self.stats.parts = None;
                let tail = if kept_task {
                    "Lo de arriba ya no se le manda al modelo; la tarea y los cambios siguen."
                } else {
                    "Lo de arriba ya no se le manda al modelo, tampoco el issue."
                };
                self.push(Block::info(format!(
                    "Contexto limpiado: de {} a {} tokens. {tail}",
                    super::render::tokens(before),
                    super::render::tokens(after)
                )));
            }
            Event::PauseResolved { extend_to, .. } => {
                self.moments.push(Moment {
                    at: ts,
                    who: Actor::You,
                    what: What::Decided {
                        extend: extend_to.is_some(),
                    },
                    ms: 0,
                    ok: None,
                });
                if let Some(n) = extend_to {
                    self.header.work_window = Some(n);
                }
                let at = self
                    .blocks
                    .iter()
                    .rposition(|b| matches!(b, Block::Pause(p) if p.resolved.is_none()));
                if let Some(i) = at {
                    if let Some(Block::Pause(p)) = self.blocks.get_mut(i) {
                        p.resolved = Some(extend_to);
                    }
                    self.touch(i);
                }
            }
            Event::TurnFinished { state, usage, .. } => {
                self.drop_live();
                self.running = false;
                let ms = ts.saturating_sub(self.stats.turn_started.take().unwrap_or(ts));
                self.last_end = Some(state.clone());
                let summary = Box::new(self.summary());
                self.moments.push(Moment {
                    at: ts,
                    who: Actor::Merlin,
                    what: What::Ended(state.clone()),
                    ms,
                    ok: Some(state == TurnState::Finished),
                });
                self.push(Block::TurnEnd {
                    state,
                    usage,
                    ms,
                    model_ms: self.stats.model_ms,
                    tools_ms: self.stats.tools_ms,
                    steps: self.stats.steps,
                    per_step: self.steps.clone(),
                    summary,
                });
                self.totals.turns += 1;
            }
            Event::ReviewStarted {
                files,
                omitted,
                diff_hash,
                risk,
                model,
                auto,
                ..
            } => {
                let report = ReviewReport {
                    files: files.len(),
                    omitted: omitted.len(),
                    diff_hash,
                    risk: risk.map(|r| *r),
                    model: model.map(|m| (m.used, m.note)),
                    auto,
                    findings: Vec::new(),
                    criteria: Vec::new(),
                    done: None,
                };
                self.push_review(ReviewCard::Report(report));
            }
            Event::CriterionChecked {
                n,
                text,
                status,
                evidence,
                why,
            } => {
                let c = Checked {
                    n,
                    text,
                    status,
                    evidence,
                    why,
                };
                self.update_report(|r| match r.criteria.binary_search_by_key(&n, |c| c.n) {
                    Ok(i) => r.criteria[i] = c,
                    Err(i) => r.criteria.insert(i, c),
                });
            }
            Event::MelbaFinding { id, finding, flags } => {
                let found = Found {
                    id,
                    finding,
                    outside: flags.contains(&FindingFlag::OutsideDiff),
                };
                self.update_report(|r| match r.findings.iter_mut().find(|f| f.id == id) {
                    Some(f) => *f = found,
                    None => r.findings.push(found),
                });
            }
            Event::ReviewFinished {
                verdict,
                findings,
                suggestions,
                files_read,
                files_changed,
                rejected,
                discarded,
                incomplete,
                cost_micro_usd,
                review_session,
                diff_hash,
                usage,
                criteria,
            } => {
                let done = ReviewDone {
                    verdict,
                    findings,
                    suggestions,
                    files_read,
                    files_changed,
                    rejected,
                    discarded,
                    incomplete,
                    cost_micro_usd,
                    usage,
                    criteria,
                };
                if self.header.melba {
                    self.update_report(|r| r.done = Some(done));
                } else {
                    let stale = self.is_stale(diff_hash.as_deref());
                    self.push_review(ReviewCard::Summary {
                        done,
                        review: review_session.and_then(|s| s.parse().ok()),
                        diff_hash,
                        stale,
                    });
                }
            }
            Event::ReviewSuggested { risk, diff_hash } => {
                let stale = self.is_stale(Some(&diff_hash));
                self.push_review(ReviewCard::Suggested {
                    risk: *risk,
                    diff_hash,
                    stale,
                });
            }
            Event::SpendWarning {
                scope,
                limit_micro_usd,
                spent_micro_usd,
                unpriced,
            } => {
                let who = match scope {
                    SpendScope::Day => "Hoy",
                    _ => "Esta sesión",
                };
                let mut text = format!(
                    "{who} ya gastó {} (tu aviso: {}). Nada se detiene; los umbrales se cambian en la configuración.",
                    format_usd(MicroUsd(spent_micro_usd)),
                    format_usd(MicroUsd(limit_micro_usd))
                );
                if unpriced > 0 {
                    text.push_str(&format!(
                        " Hay {unpriced} llamadas sin precio: el gasto real puede ser mayor."
                    ));
                }
                self.drop_live();
                self.push(Block::Note(text));
            }
            Event::ClaimsUnbacked { claims, .. } => {
                self.drop_live();
                self.push(Block::Note(format!(
                    "Lo que dice no cuadra con lo que hizo: {}. Revisa antes de seguir.",
                    claims.join("; ")
                )));
            }
            Event::ModelSwitched {
                from, to, reason, ..
            } => {
                self.drop_live();
                // La cabecera muestra el id en el proveedor, como en
                // `SessionStarted`.
                let (provider, model) = to.split_once('/').unwrap_or(("", to.as_str()));
                provider.clone_into(&mut self.header.provider);
                model.clone_into(&mut self.header.model);
                self.push(Block::info(format!(
                    "Cambio de modelo: {from} → {to} ({reason})."
                )));
            }
            Event::IssueLoaded {
                repo,
                number,
                title,
                url,
                ..
            } => {
                self.drop_live();
                self.push(Block::info(format!(
                    "Issue #{number} de {repo}: {title} · {url}"
                )));
            }
            Event::BranchCreated {
                name,
                base,
                existed,
            } => {
                self.drop_live();
                self.push(Block::info(if existed {
                    format!("Sigues en la rama {name}, que ya existía.")
                } else {
                    format!("Rama {name} creada desde {base}.")
                }));
            }
            Event::Committed { sha, title, files } => {
                self.drop_live();
                self.push(Block::info(format!(
                    "Commit {} · {title} ({files} archivos).",
                    sha.get(..7).unwrap_or(&sha)
                )));
            }
            Event::Pushed { branch, sha } => {
                self.drop_live();
                self.push(Block::info(format!(
                    "Push de {branch} ({}).",
                    sha.get(..7).unwrap_or(&sha)
                )));
            }
            Event::PullRequestOpened {
                number,
                url,
                updated,
                ..
            } => {
                self.drop_live();
                self.push(Block::info(if updated {
                    format!("PR #{number} actualizado · {url}")
                } else {
                    format!("PR #{number} abierto · {url}")
                }));
            }
            Event::ChecksUpdated {
                sha,
                passed,
                failed,
                pending,
                failed_names,
                failed_ids,
                timed_out,
            } => {
                self.ci_failure = failed_ids
                    .first()
                    .copied()
                    .zip(failed_names.first().cloned());
                let mut text = format!(
                    "Checks de {}: {passed} ok · {failed} fallaron",
                    sha.get(..7).unwrap_or(&sha)
                );
                if !failed_names.is_empty() {
                    text.push_str(&format!(" ({})", failed_names.join(", ")));
                }
                text.push_str(&format!(" · {pending} en curso"));
                if timed_out {
                    text.push_str(". Dejé de mirar tras 45 min");
                }
                if let Some((_, name)) = &self.ci_failure {
                    text.push_str(&format!(
                        ". {} le pasa el log de {name} al agente",
                        super::keys::CTRL_G
                    ));
                }
                self.drop_live();
                // ⚠ solo si algo falló o se dejó de mirar; en verde, ✓.
                self.push(if failed > 0 || timed_out {
                    Block::Note(text)
                } else {
                    Block::Info {
                        text,
                        ok: pending == 0,
                    }
                });
            }
            Event::ChangeMeasured { diff_hash } => {
                self.measured = Some(diff_hash);
                for k in 0..self.reviews.len() {
                    let Some(&i) = self.reviews.get(k) else {
                        continue;
                    };
                    let hash = match self.blocks.get(i) {
                        Some(Block::Review(r)) => r.diff_hash().map(str::to_owned),
                        _ => continue,
                    };
                    let stale = self.is_stale(hash.as_deref());
                    let changed = match self.blocks.get_mut(i) {
                        Some(Block::Review(r)) => r.set_stale(stale),
                        _ => false,
                    };
                    if changed {
                        self.touch(i);
                    }
                }
            }
            _ => {}
        }
    }

    /// Los hallazgos de una revisión con otra huella que la medida por
    /// última vez ya no hablan del cambio de ahora.
    fn is_stale(&self, hash: Option<&str>) -> bool {
        match (&self.measured, hash) {
            (Some(now), Some(h)) => now.as_deref() != Some(h),
            _ => false,
        }
    }

    fn push_review(&mut self, card: ReviewCard) {
        // Es un evento guardado: lo provisional del paso no vale.
        self.drop_live();
        self.reviews.push(self.blocks.len());
        self.push(Block::Review(Box::new(card)));
    }

    /// Cambia la revisión de esta sesión (la última, en una de Melba).
    fn update_report(&mut self, f: impl FnOnce(&mut ReviewReport)) {
        let Some(&i) = self.reviews.last() else {
            return;
        };
        if let Some(Block::Review(card)) = self.blocks.get_mut(i)
            && let ReviewCard::Report(r) = &mut **card
        {
            f(r);
            self.touch(i);
        }
    }

    /// El resumen del turno que se cierra: recorre solo sus bloques (desde
    /// el último mensaje del usuario).
    fn summary(&self) -> TurnSummary {
        let from = self
            .blocks
            .iter()
            .rposition(|b| matches!(b, Block::User(_)))
            .unwrap_or(0);
        let mut out = TurnSummary {
            memory: self
                .header
                .work_window
                .filter(|_| self.stats.context > 0)
                .map(|w| (self.stats.context, w)),
            ..TurnSummary::default()
        };
        for b in self.blocks.get(from..).unwrap_or_default() {
            match b {
                Block::Text { text, .. } if !text.trim().is_empty() => {
                    out.text = text.trim().to_owned();
                }
                Block::Tool(c) if c.result.as_ref().is_some_and(|r| !r.is_error) => {
                    let (added, removed) = match lines_changed(c) {
                        Some(n) => n,
                        None => continue,
                    };
                    let path = c.paths.first().cloned().unwrap_or_else(|| c.target.clone());
                    match out.changes.iter_mut().find(|x| x.path == path) {
                        Some(x) => {
                            x.added += added;
                            x.removed += removed;
                        }
                        None => out.changes.push(Change {
                            path,
                            added,
                            removed,
                        }),
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// El índice de la tarjeta de `call`, buscando desde atrás.
    fn tool_index(&self, call: ToolCallId) -> Option<usize> {
        self.blocks
            .iter()
            .rposition(|b| matches!(b, Block::Tool(c) if c.call == call))
    }

    /// Las tool calls de un turno son pocas y van al final: se buscan desde
    /// atrás.
    fn update_tool(&mut self, call: ToolCallId, f: impl FnOnce(&mut ToolCard)) {
        let found = self
            .blocks
            .iter_mut()
            .enumerate()
            .rev()
            .find_map(|(i, b)| match b {
                Block::Tool(c) if c.call == call => Some((i, c)),
                _ => None,
            });
        if let Some((i, card)) = found {
            f(card);
            self.touch(i);
        }
    }

    fn drop_live(&mut self) {
        if let Some(from) = self.live_from.take() {
            self.blocks.truncate(from);
            self.versions.truncate(from);
            self.reviews.retain(|&i| i < from);
        }
    }

    fn push(&mut self, b: Block) {
        self.blocks.push(b);
        self.next_version += 1;
        self.versions.push(self.next_version);
    }

    fn touch(&mut self, i: usize) {
        self.next_version += 1;
        if let Some(v) = self.versions.get_mut(i) {
            *v = self.next_version;
        }
    }
}

/// Líneas `+` y `−` de una escritura o edición; `None` si la tool no cambia
/// archivos.
fn lines_changed(c: &ToolCard) -> Option<(u32, u32)> {
    let args: serde_json::Value = serde_json::from_str(&c.args_json).unwrap_or_default();
    let count = |k: &str| {
        let n = args
            .get(k)
            .and_then(|v| v.as_str())
            .map_or(0, |s| s.lines().count());
        u32::try_from(n).unwrap_or(u32::MAX)
    };
    match c.tool.as_str() {
        "fs.write" => Some((count("content"), 0)),
        "fs.edit" => Some((count("new_string"), count("old_string"))),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use merlin_domain::{SessionId, TurnId};
    use merlin_ports::{Offset, StopReason, UnixMillis};

    /// Frames con offsets consecutivos desde 1, como los del store.
    pub fn frames(events: impl IntoIterator<Item = Event>) -> Vec<EventFrame> {
        events
            .into_iter()
            .enumerate()
            .map(|(i, ev)| {
                let n = i as u64 + 1;
                EventFrame {
                    session: SessionId::from_u128(1),
                    offset: Offset(n),
                    ts: UnixMillis(n),
                    kind: ev.kind().into(),
                    payload: ev.encode().expect("encode"),
                }
            })
            .collect()
    }

    pub fn turn(prompt: &str, content: Vec<Content>) -> Vec<Event> {
        let t = TurnId::new(1);
        vec![
            Event::TurnStarted {
                turn: t,
                prompt: prompt.into(),
            },
            Event::ModelResponded {
                turn: t,
                step: 1,
                content,
                stop: StopReason::EndTurn,
                usage: Usage::default(),
                parts: None,
                latency_ms: None,
                ttft_ms: None,
                provider: None,
                model: None,
            },
            Event::TurnFinished {
                turn: t,
                state: TurnState::Finished,
                usage: Usage::default(),
            },
        ]
    }

    pub fn text(t: &str) -> Content {
        Content::Text {
            text: t.into(),
            signature: None,
        }
    }

    fn thinking(t: &str) -> Content {
        Content::Thinking {
            text: t.into(),
            signature: None,
        }
    }

    fn tool_call(decision: Decision) -> [Event; 3] {
        let call = ToolCallId::new(5);
        [
            Event::ToolCallProposed {
                turn: TurnId::new(1),
                call,
                tool_use_id: "u1".into(),
                tool: "fs.write".into(),
                class: PermissionClass::Write,
                args_json: "{}".into(),
                paths: vec!["src/a.rs".into()],
                decision,
            },
            Event::ApprovalResolved {
                call,
                approved: true,
                note: None,
            },
            Event::ToolCallFinished {
                call,
                tool_use_id: "u1".into(),
                head: "escrito".into(),
                artifact: None,
                total_bytes: 7,
                is_error: false,
            },
        ]
    }

    fn build(frames: &[EventFrame]) -> Transcript {
        let mut t = Transcript::new();
        for f in frames {
            t.apply(f);
        }
        t
    }

    #[test]
    fn los_deltas_se_reemplazan_por_la_respuesta_guardada() {
        let evs = turn("hola", vec![thinking("pienso"), text("listo")]);
        let fs = frames(evs);
        let mut t = Transcript::new();
        t.apply(&fs[0]);
        t.delta(true, "pien");
        t.delta(true, "so");
        t.delta(false, "lis");
        assert_eq!(
            t.blocks()[1..],
            [
                Block::Thinking {
                    text: "pienso".into(),
                    live: true
                },
                Block::Text {
                    text: "lis".into(),
                    live: true
                }
            ]
        );
        assert!(t.running);
        t.apply(&fs[1]);
        t.apply(&fs[2]);
        assert!(!t.running);
        // Igual que quien no vio los deltas: solo con el replay.
        assert_eq!(t.blocks(), build(&fs).blocks());
        assert!(matches!(t.blocks()[2], Block::Text { live: false, .. }));
    }

    #[test]
    fn un_reintento_descarta_lo_que_llego_en_vivo() {
        let fs = frames([
            Event::TurnStarted {
                turn: TurnId::new(1),
                prompt: "p".into(),
            },
            Event::ModelRetry {
                turn: TurnId::new(1),
                attempt: 1,
                error: "503".into(),
                wait_ms: 500,
            },
        ]);
        let mut t = Transcript::new();
        t.apply(&fs[0]);
        t.delta(false, "a medias");
        t.apply(&fs[1]);
        assert_eq!(t.blocks().len(), 2);
        assert!(matches!(t.blocks()[1], Block::Retry { attempt: 1, .. }));
    }

    #[test]
    fn la_tarjeta_de_tool_junta_propuesta_aprobacion_y_resultado() {
        let t = build(&frames(tool_call(Decision::Ask)));
        let card = match t.blocks() {
            [Block::Tool(card)] => card,
            other => unreachable!("{other:?}"),
        };
        assert_eq!(card.tool, "fs.write");
        assert_eq!(card.target, "src/a.rs");
        assert_eq!(card.decision, Decision::Ask);
        assert_eq!(card.approved, Some(true));
        assert_eq!(
            card.result,
            Some(ToolResult {
                head: "escrito".into(),
                total_bytes: 7,
                is_error: false
            })
        );
    }

    #[test]
    fn lo_repetido_tras_resuscribirse_no_se_duplica() {
        let fs = frames(turn("hola", vec![text("listo")]));
        let mut t = build(&fs);
        let once = t.blocks().to_vec();
        for f in &fs {
            t.apply(f);
        }
        assert_eq!(t.blocks(), once);
        assert_eq!(t.last_offset(), 3);
    }

    #[test]
    fn la_version_cambia_solo_en_el_bloque_que_cambia() {
        let fs = frames(tool_call(Decision::Ask));
        let mut t = Transcript::new();
        t.apply(&fs[0]);
        let v = t.version(0);
        t.apply(&fs[1]);
        assert_ne!(t.version(0), v);
    }

    #[test]
    fn un_evento_ilegible_se_salta() {
        let mut fs = frames(turn("hola", vec![text("listo")]));
        fs[1].payload = br#"{"type":"evento_del_futuro"}"#.to_vec();
        let t = build(&fs);
        assert_eq!(t.blocks().len(), 2);
        assert_eq!(t.last_offset(), 3);
    }
}
