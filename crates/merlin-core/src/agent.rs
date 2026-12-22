//! El loop del agente.

use crate::context::{self, system_blocks};
use futures_util::future::join_all;
use merlin_domain::evidence::{self, Call};
use merlin_domain::{
    Decision, DomainError, PermissionClass, PermissionPolicy, Session, SessionId, ToolCallId,
    ToolCallState, ToolRequest, TurnId, TurnState, Usage,
};
use merlin_ports::{
    Clock, Content, EventStore, Message, ModelEvent, ModelPort, ModelRequest, ModelResponse,
    ModelSink, Offset, PortError, Role, StopReason, ToolContext, ToolOutput, ToolPort, UnixMillis,
};
use merlin_protocol::{ContextParts, Event, PROTOCOL_VERSION, ProtocolError, SessionRole};
use std::future::Future;
use std::path::PathBuf;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::Poll;

/// Si un proveedor agota su cuota sin decir cuándo vuelve, se le da por
/// agotado una hora (#150).
const QUOTA_DEFAULT_MS: u64 = 60 * 60 * 1000;
/// Espera máxima entre reintentos del modelo.
const MAX_BACKOFF_MS: u64 = 30_000;
/// Espera máxima ante un límite de tasa: la pide el proveedor, y esperar
/// menos gasta el intento (Cerebras gratis pide ~58 s, #201).
const MAX_RATE_WAIT_MS: u64 = 120_000;
/// Con respaldo, un límite de tasa que pide esperar más que esto pasa al
/// siguiente modelo en vez de esperar (#201).
const SWITCH_AFTER_MS: u64 = 15_000;
/// Reintentos de un fallo pasajero (503, llamada sin respuesta) antes de
/// pasar al respaldo, si lo hay (#258). Sin respaldo, valen todos los de
/// `max_retries`.
const SWITCH_AFTER_RETRIES: u32 = 2;
/// Un modelo que dejó de responder queda de lado este tiempo: el turno
/// siguiente sigue con el respaldo y después vuelve a probarlo (#258).
const TRANSIENT_COOLDOWN_MS: u64 = 5 * 60 * 1000;
/// Resultado que ven el modelo y los clientes de una tool cortada por `Cancel`.
const CANCELLED: &str = "cancelada por el usuario";
/// Un error que vuelve al dominio como motivo de fallo se recorta.
const MAX_REASON_BYTES: usize = 300;

#[derive(Debug, Clone, PartialEq)]
pub struct AgentConfig {
    pub model: String,
    /// Llamadas al modelo por turno antes de cortar.
    pub max_steps: u32,
    pub max_tokens: u32,
    pub thinking_tokens: Option<u32>,
    /// Bytes de una salida de tool que ve el modelo; el resto, por artifact.
    pub head_bytes: usize,
    /// Tiempo máximo de una tool (shell).
    pub tool_timeout_ms: u64,
    /// Reintentos ante errores reintentables del modelo (429, 5xx, cortes).
    pub max_retries: u32,
    /// Una llamada al modelo sin ningún evento en este tiempo se corta y
    /// cuenta como reintento (#258); 0 la deja esperar lo que diga el
    /// transporte.
    pub stall_ms: u64,
    /// Fracción de la ventana de trabajo a partir de la cual se corta el
    /// turno. Sin compactación todavía: mejor un error claro que un 400.
    pub context_limit: f32,
    /// Ventana de trabajo pedida (la del proyecto o la global, ADR-0008).
    /// Al arrancar se recorta a la del modelo.
    pub work_window: u32,
    /// Proyecto y tarea de la sesión (ADR-0009, ADR-0012); van en
    /// `SessionStarted`. `None` en una sesión suelta.
    pub project: Option<String>,
    pub task: Option<String>,
    /// Instrucciones base en lugar de las de merlin (p. ej. las de Melba).
    /// La guía del repo (`AGENTS.md`) se agrega igual.
    pub instructions: Option<String>,
    /// Rol y sesión de origen; van en `SessionStarted` (ADR-0018 §6).
    pub role: Option<SessionRole>,
    pub parent: Option<String>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            model: String::new(),
            max_steps: 40,
            max_tokens: 16_384,
            thinking_tokens: None,
            head_bytes: 16 * 1024,
            tool_timeout_ms: 120_000,
            max_retries: 4,
            stall_ms: merlin_domain::settings::DEFAULT_STALL_SECS * 1000,
            context_limit: 0.85,
            work_window: merlin_domain::settings::DEFAULT_WORK_WINDOW,
            project: None,
            task: None,
            instructions: None,
            role: None,
            parent: None,
        }
    }
}

/// Lo que se pregunta al humano cuando la política dice `Ask`.
#[derive(Debug, Clone, Copy)]
pub struct ApprovalRequest<'a> {
    /// Llamada que se aprueba: la misma del `ToolCallProposed`.
    pub call: ToolCallId,
    pub tool: &'a str,
    pub class: PermissionClass,
    pub paths: &'a [String],
    pub args_json: &'a str,
}

/// Lo que se ofrece cuando el contexto llega al 85 % de la ventana de
/// trabajo (ADR-0008).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PauseOffer {
    pub turn: TurnId,
    /// Tokens de entrada del último paso.
    pub used: u64,
    pub window: u32,
    /// A cuánto sube con Ampliar; `None` si ya es la del modelo.
    pub extend_to: Option<u32>,
}

pub trait Approver: Send {
    fn approve(&mut self, req: &ApprovalRequest<'_>) -> impl Future<Output = bool> + Send;

    /// La nota que acompañó la última respuesta, si la persona dejó una
    /// para el modelo (p. ej. «explica por qué antes de pedirlo otra vez»).
    /// Se pide una vez, justo después de `approve`.
    fn note(&mut self) -> Option<String> {
        None
    }

    /// Turno en pausa por la ventana de trabajo: `true` amplía y sigue (si
    /// `offer.extend_to` lo permite), `false` termina. Por defecto termina:
    /// sin un humano que decida, nunca se amplía solo.
    fn extend(&mut self, offer: &PauseOffer) -> impl Future<Output = bool> + Send {
        let _ = offer;
        async { false }
    }

    /// Si la persona eligió limpiar el contexto en vez de ampliar o
    /// terminar: el resumen de la tarea con que sigue el turno. Se pide una
    /// vez, justo después de `extend`.
    fn cleared(&mut self) -> Option<String> {
        None
    }
}

/// Un evento tal como quedó en el store: lo que un daemon reenvía a sus
/// clientes sin volver a codificarlo.
#[derive(Debug, Clone, Copy)]
pub struct Stored<'a> {
    pub offset: Offset,
    pub ts: UnixMillis,
    pub kind: &'a str,
    /// JSON del evento, los mismos bytes del store.
    pub payload: &'a [u8],
}

/// Recibe los deltas del streaming (vía `ModelSink`) y cada evento ya
/// guardado en el store.
pub trait Observer: ModelSink {
    fn on_stored(&mut self, ev: &Event, stored: Stored<'_>);

    /// Eventos propios que el observador quiere guardar en la sesión, en
    /// orden, justo después del que acaba de ver (p. ej. los hallazgos que
    /// validó una tool de Melba). Se pide después de cada `on_stored`.
    fn take_extra(&mut self) -> Vec<Event> {
        Vec::new()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    /// No se pudo guardar en el store: sin fuente de verdad no se sigue.
    #[error("store: {0}")]
    Store(#[from] PortError),
    #[error(transparent)]
    Domain(#[from] DomainError),
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    /// Se eligió el modelo que la sesión ya usa.
    #[error("la sesión ya usa {0}")]
    SameModel(String),
    /// La conversación ya está vacía.
    #[error("el contexto ya está limpio: todavía no hay conversación")]
    NothingToClear,
    #[error("la sesión ya tiene conversación: no se puede retomar otra tarea en ella")]
    AlreadyStarted,
}

/// El motivo de un `ModelSwitched` que pidió la persona (#259).
pub const CHOSEN: &str = "lo eligió la persona";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnOutcome {
    pub turn: TurnId,
    pub state: TurnState,
    /// Texto final del modelo (sin el pensamiento).
    pub text: String,
    pub usage: Usage,
    pub steps: u32,
    /// Motivo de parada del último paso (p. ej. `MaxTokens` si se cortó).
    pub last_stop: Option<StopReason>,
}

/// Dependencias del agente (adaptadores ya construidos).
#[derive(Debug)]
pub struct AgentDeps<M, T, E, C> {
    pub model: M,
    pub tools: Vec<T>,
    pub store: Arc<E>,
    pub clock: C,
}

#[derive(Debug)]
pub struct Agent<M, T, E, C> {
    model: M,
    tools: Vec<T>,
    store: Arc<E>,
    clock: C,
    policy: PermissionPolicy,
    config: AgentConfig,
    workspace: PathBuf,
    /// La petición vive en el agente y crece paso a paso: el historial no se
    /// copia para cada llamada al modelo.
    req: ModelRequest,
    session: Session,
    /// Ventana de trabajo efectiva (ya recortada a la del modelo).
    window: merlin_domain::WorkWindow,
    /// La cadena de respaldo (#150): el modelo de la sesión primero (el
    /// preferido) y después los de `model.fallback`. El activo está en
    /// `model`; su lugar en la cadena queda vacío.
    chain: Vec<Slot<M>>,
    active: usize,
    /// Ya hubo un `ModelSwitched`: cada paso dice quién respondió.
    switched: bool,
    /// En el turno abierto: la última tool negada y cuántas veces seguidas
    /// (#261). La segunda corta el turno: el agente no insiste.
    denied: Option<(String, u32)>,
    /// Por qué se corta el turno al terminar este paso.
    cut: Option<String>,
    /// Tokens de entrada del último paso: lo que ocupa el contexto.
    last_input: u64,
}

/// Un modelo de la cadena de respaldo.
#[derive(Debug)]
struct Slot<M> {
    /// `proveedor/modelo`.
    spec: String,
    /// `None` mientras es el activo.
    model: Option<M>,
    /// Agotado hasta (ms Unix).
    until: Option<u64>,
}

/// El id en el proveedor de `proveedor/modelo`.
fn bare(spec: &str) -> &str {
    spec.split_once('/').map_or(spec, |(_, m)| m)
}

/// Negaciones seguidas de la misma tool que cortan el turno (#261).
const DENIALS_TO_CUT: u32 = 2;

struct Planned {
    slot: usize,
    call: ToolCallId,
    tool: usize,
    tool_use_id: String,
    args: String,
}

impl<M: ModelPort, T: ToolPort, E: EventStore, C: Clock> Agent<M, T, E, C> {
    /// Abre una sesión nueva y registra `SessionStarted`.
    pub async fn start<O: Observer>(
        deps: AgentDeps<M, T, E, C>,
        id: SessionId,
        workspace: PathBuf,
        policy: PermissionPolicy,
        config: AgentConfig,
        obs: &mut O,
    ) -> Result<Self, CoreError> {
        let req = ModelRequest {
            model: config.model.clone(),
            system: system_blocks(&workspace, config.instructions.as_deref()),
            tools: deps.tools.iter().map(|t| t.spec().clone()).collect(),
            messages: Vec::new(),
            max_tokens: config.max_tokens,
            thinking_tokens: config.thinking_tokens,
        };
        let model_window = deps.model.capabilities(&config.model).ctx_window;
        let window = merlin_domain::work_window(config.work_window, None, model_window);
        let chain = vec![Slot {
            spec: format!("{}/{}", deps.model.provider(), config.model),
            model: None,
            until: None,
        }];
        let agent = Self {
            window,
            req,
            chain,
            active: 0,
            switched: false,
            denied: None,
            cut: None,
            last_input: 0,
            model: deps.model,
            tools: deps.tools,
            store: deps.store,
            clock: deps.clock,
            policy,
            config,
            workspace,
            session: Session::new(id),
        };
        agent
            .emit(
                Event::SessionStarted {
                    protocol: PROTOCOL_VERSION,
                    workspace: agent.workspace.display().to_string(),
                    provider: agent.model.provider().to_owned(),
                    model: agent.config.model.clone(),
                    project: agent.config.project.clone(),
                    task: agent.config.task.clone(),
                    work_window: Some(agent.window.tokens),
                    window_clamped_from: agent.window.clamped_from,
                    role: agent.config.role,
                    parent: agent.config.parent.clone(),
                },
                obs,
            )
            .await?;
        Ok(agent)
    }

    /// Los modelos de respaldo, en orden (`proveedor/modelo` y su adaptador
    /// ya armado): si el activo agota su cuota, el turno sigue con el primero
    /// disponible (#150). El de la sesión se ignora si se repite.
    #[must_use]
    pub fn with_fallback(mut self, fallback: Vec<(String, M)>) -> Self {
        for (spec, model) in fallback {
            if self.chain.iter().any(|s| s.spec == spec) {
                continue;
            }
            self.chain.push(Slot {
                spec,
                model: Some(model),
                until: None,
            });
        }
        self
    }

    /// El modelo activo, `proveedor/modelo`.
    pub fn active_model(&self) -> &str {
        &self.chain[self.active].spec
    }

    /// El primero de la cadena (en orden) que no es el activo y no está
    /// agotado a `now`.
    fn next_available(&self, now: u64) -> Option<usize> {
        (0..self.chain.len()).find(|&i| {
            i != self.active
                && self.chain[i].model.is_some()
                && self.chain[i].until.is_none_or(|u| u <= now)
        })
    }

    /// Cambia al modelo `i` de la cadena y lo deja dicho en la sesión. Solo
    /// entre pasos: nunca con tools pendientes.
    async fn switch_to<O: Observer>(
        &mut self,
        i: usize,
        turn: TurnId,
        reason: String,
        until: Option<u64>,
        obs: &mut O,
    ) -> Result<(), CoreError> {
        let Some(next) = self.chain[i].model.take() else {
            return Ok(());
        };
        let from = self.chain[self.active].spec.clone();
        let old = std::mem::replace(&mut self.model, next);
        self.chain[self.active].model = Some(old);
        self.active = i;
        self.switched = true;
        let to = self.chain[i].spec.clone();
        self.adopt(&to);
        self.emit(
            Event::ModelSwitched {
                turn,
                from,
                to,
                reason,
                until,
            },
            obs,
        )
        .await
    }

    /// El modelo activo pasa a ser `spec`: la petición y la ventana de
    /// trabajo se ajustan a él.
    fn adopt(&mut self, spec: &str) {
        self.config.model = bare(spec).to_owned();
        self.req.model.clone_from(&self.config.model);
        let model_window = self.model.capabilities(&self.config.model).ctx_window;
        self.window = merlin_domain::work_window(self.config.work_window, None, model_window);
    }

    /// La persona elige el modelo de la sesión entre dos turnos (#259):
    /// `spec` (`proveedor/modelo`, con su adaptador ya armado) reemplaza al
    /// preferido de la cadena, así que el respaldo vuelve a él y no al del
    /// inicio; los de `model.fallback` siguen detrás. La conversación no se
    /// toca: el turno siguiente la manda entera al modelo nuevo. Falla con un
    /// turno abierto o si `spec` ya es el activo.
    pub async fn choose_model<O: Observer>(
        &mut self,
        spec: &str,
        model: M,
        obs: &mut O,
    ) -> Result<(), CoreError> {
        if let Some(t) = self.session.open_turn() {
            return Err(DomainError::TurnAlreadyOpen(t.id).into());
        }
        let from = self.chain[self.active].spec.clone();
        if from == spec {
            return Err(CoreError::SameModel(from));
        }
        let old = std::mem::replace(&mut self.model, model);
        self.chain[self.active].model = Some(old);
        // El preferido de antes sale de la cadena (la persona lo cambió
        // por otro) y lo elegido no se repite si era un respaldo.
        self.chain.remove(0);
        self.chain.retain(|s| s.spec != spec);
        self.chain.insert(
            0,
            Slot {
                spec: spec.to_owned(),
                model: None,
                until: None,
            },
        );
        self.active = 0;
        self.switched = true;
        self.adopt(spec);
        // Entre turnos: el cambio se cuenta en el último (0 si aún no hubo).
        let turn = self.session.turns().last().map_or(TurnId::new(0), |t| t.id);
        self.emit(
            Event::ModelSwitched {
                turn,
                from,
                to: spec.to_owned(),
                reason: CHOSEN.to_owned(),
                until: None,
            },
            obs,
        )
        .await
    }

    /// La sesión sigue la tarea `task` de otra (ADR-0009): `brief` es lo
    /// primero que recibe el modelo, junto con el próximo mensaje. No corre
    /// ningún turno. Solo en una sesión sin conversación.
    pub async fn resume_task<O: Observer>(
        &mut self,
        task: String,
        brief: String,
        obs: &mut O,
    ) -> Result<(), CoreError> {
        if !self.req.messages.is_empty() {
            return Err(CoreError::AlreadyStarted);
        }
        self.push_user(vec![Content::Text {
            text: brief.clone(),
            signature: None,
        }]);
        self.emit(Event::TaskResumed { task, brief }, obs).await
    }

    /// Limpia el contexto entre dos turnos (ADR-0008, enmienda 1): la
    /// conversación deja de mandarse al modelo y el turno siguiente parte de
    /// las instrucciones (con la guía del repo releída) y `brief`, el
    /// resumen de la tarea. `kept_task: false` si se olvidó la tarea. Lo
    /// demás de la sesión (modelo, permisos, tools, eventos) no se toca.
    pub async fn clear_context<O: Observer>(
        &mut self,
        brief: Option<String>,
        kept_task: bool,
        obs: &mut O,
    ) -> Result<(), CoreError> {
        if let Some(t) = self.session.open_turn() {
            return Err(DomainError::TurnAlreadyOpen(t.id).into());
        }
        if self.req.messages.is_empty() {
            return Err(CoreError::NothingToClear);
        }
        let turn = self.session.turns().last().map_or(TurnId::new(0), |t| t.id);
        self.clear(turn, brief, kept_task, obs).await
    }

    async fn clear<O: Observer>(
        &mut self,
        turn: TurnId,
        brief: Option<String>,
        kept_task: bool,
        obs: &mut O,
    ) -> Result<(), CoreError> {
        let old = context::size(&self.req);
        self.req.system = system_blocks(&self.workspace, self.config.instructions.as_deref());
        self.req.messages.clear();
        if let Some(text) = brief {
            // El mensaje siguiente de la persona se une a este.
            self.push_user(vec![Content::Text {
                text,
                signature: None,
            }]);
        }
        let new = context::size(&self.req);
        let before = if self.last_input > 0 {
            self.last_input
        } else {
            old / 4
        };
        // Con la medida del modelo, en proporción al tamaño.
        let after = u128::from(before) * u128::from(new) / u128::from(old.max(1));
        self.last_input = u64::try_from(after).unwrap_or(u64::MAX);
        self.emit(
            Event::ContextCleared {
                turn,
                before,
                after: self.last_input,
                kept_task,
            },
            obs,
        )
        .await
    }

    /// Guarda un evento del harness en la sesión (`IssueLoaded`,
    /// `BranchCreated`…): lo que pasó fuera del loop pero es parte de ella.
    pub async fn record<O: Observer>(&self, ev: Event, obs: &mut O) -> Result<(), CoreError> {
        self.emit(ev, obs).await
    }

    pub fn session_id(&self) -> SessionId {
        self.session.id
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Ejecuta un turno completo. Los fallos del modelo o el límite de pasos
    /// cierran el turno como `Failed` (no son `Err`); `Err` es solo cuando no
    /// se puede registrar en el store o se rompe una regla del dominio.
    pub async fn run_turn<A: Approver, O: Observer>(
        &mut self,
        prompt: &str,
        approver: &mut A,
        obs: &mut O,
    ) -> Result<TurnOutcome, CoreError> {
        self.run_turn_until(prompt, approver, obs, std::future::pending())
            .await
    }

    /// Como [`Agent::run_turn`], pero el turno se corta cuando `cancel`
    /// termina: lo que esté corriendo (modelo, espera de aprobación, tools)
    /// se suelta, y soltar una tool mata su grupo de procesos (sandbox). Las
    /// tools abiertas cierran con un error de cancelación y el turno queda
    /// `Cancelled`. Lo que ya se estaba guardando en el store termina antes.
    pub async fn run_turn_until<A: Approver, O: Observer, K: Future<Output = ()>>(
        &mut self,
        prompt: &str,
        approver: &mut A,
        obs: &mut O,
        cancel: K,
    ) -> Result<TurnOutcome, CoreError> {
        let mut cancel = pin!(cancel);
        let turn = self.session.start_turn(self.config.max_steps)?;
        self.denied = None;
        self.cut = None;
        self.emit(
            Event::TurnStarted {
                turn,
                prompt: prompt.to_owned(),
            },
            obs,
        )
        .await?;
        // Volvió la cuota del preferido: el turno empieza con él.
        let now = self.clock.now().0;
        if self.active != 0
            && self.chain[0].model.is_some()
            && self.chain[0].until.is_none_or(|u| u <= now)
        {
            let reason = format!("volvió la cuota de {}", self.chain[0].spec);
            self.chain[0].until = None;
            self.switch_to(0, turn, reason, None, obs).await?;
        }
        self.push_user(vec![Content::Text {
            text: prompt.to_owned(),
            signature: None,
        }]);

        let mut usage = Usage::default();
        let mut last_stop = None;
        loop {
            let step = match self.session.open_turn_mut()?.begin_step() {
                Ok(step) => step,
                // El dominio ya cerró el turno como Failed(StepLimit).
                Err(DomainError::StepLimit(_)) => {
                    return self.close(turn, usage, String::new(), last_stop, obs).await;
                }
                Err(e) => return Err(e.into()),
            };
            let (resp, timing) = match self.complete(turn, obs, cancel.as_mut()).await? {
                Called::Done(resp, timing) => (resp, timing),
                Called::Failed(PortError::QuotaExhausted { until_ms }) if self.chain.len() > 1 => {
                    // Sin tools pendientes (el modelo todavía no respondió):
                    // se sigue con el siguiente de la cadena.
                    let now = self.clock.now().0;
                    let until = until_ms.unwrap_or(now.saturating_add(QUOTA_DEFAULT_MS));
                    self.chain[self.active].until = Some(until);
                    if let Some(i) = self.next_available(now) {
                        let reason = format!("{} agotó su cuota", self.chain[self.active].spec);
                        self.switch_to(i, turn, reason, Some(until), obs).await?;
                        continue;
                    }
                    let first = self
                        .chain
                        .iter()
                        .filter_map(|s| s.until.map(|u| (u, s.spec.as_str())))
                        .min();
                    let why = match first {
                        Some((u, spec)) => format!(
                            "todos los modelos agotaron su cuota; el primero en volver es {spec}, en {}",
                            wait_text(u.saturating_sub(now))
                        ),
                        None => "todos los modelos agotaron su cuota".to_owned(),
                    };
                    self.session.open_turn_mut()?.fail(short(&why))?;
                    return self.close(turn, usage, String::new(), last_stop, obs).await;
                }
                Called::Failed(PortError::TooLarge(_))
                    if self.next_available(self.clock.now().0).is_some() =>
                {
                    // Este modelo no puede con el contexto; el turno sigue con
                    // otro. El contexto solo crece: no vuelve en un rato.
                    let now = self.clock.now().0;
                    let until = now.saturating_add(QUOTA_DEFAULT_MS);
                    self.chain[self.active].until = Some(until);
                    if let Some(i) = self.next_available(now) {
                        let reason = format!(
                            "{} no admite una petición de este tamaño (límite de tokens del plan)",
                            self.chain[self.active].spec
                        );
                        self.switch_to(i, turn, reason, Some(until), obs).await?;
                    }
                    continue;
                }
                Called::Failed(PortError::RateLimited { retry_after_ms })
                    if self.next_available(self.clock.now().0).is_some() =>
                {
                    // Esperar sería más caro que cambiar: el preferido vuelve
                    // en el turno siguiente si ya pasó su espera.
                    let now = self.clock.now().0;
                    let until = now.saturating_add(retry_after_ms);
                    self.chain[self.active].until = Some(until);
                    if let Some(i) = self.next_available(now) {
                        let reason = format!(
                            "{} pidió esperar {} (límite de peticiones)",
                            self.chain[self.active].spec,
                            wait_text(retry_after_ms)
                        );
                        self.switch_to(i, turn, reason, Some(until), obs).await?;
                    }
                    continue;
                }
                Called::Failed(e @ (PortError::Unavailable(_) | PortError::Timeout(_)))
                    if self.next_available(self.clock.now().0).is_some() =>
                {
                    // #258: un 503 o una llamada sin respuesta que se repite
                    // no cierra el turno si hay con quién seguir.
                    let now = self.clock.now().0;
                    let until = now.saturating_add(TRANSIENT_COOLDOWN_MS);
                    self.chain[self.active].until = Some(until);
                    if let Some(i) = self.next_available(now) {
                        let reason = format!(
                            "{} no responde ({})",
                            self.chain[self.active].spec,
                            transient_text(&e)
                        );
                        self.switch_to(i, turn, reason, Some(until), obs).await?;
                    }
                    continue;
                }
                Called::Failed(PortError::QuotaExhausted {
                    until_ms: Some(until),
                }) => {
                    // #228: «hasta 1797062399 s (Unix)» no se entiende.
                    // Redondeado al minuto de arriba: «vuelve en 0 min» no sirve.
                    let left = until
                        .saturating_sub(self.clock.now().0)
                        .div_ceil(60_000)
                        .saturating_mul(60_000);
                    let why = format!(
                        "{} agotó su cuota; vuelve en {}",
                        self.chain[self.active].spec,
                        wait_text(left)
                    );
                    self.session.open_turn_mut()?.fail(short(&why))?;
                    return self.close(turn, usage, String::new(), last_stop, obs).await;
                }
                Called::Failed(e) => {
                    self.session.open_turn_mut()?.fail(short(&e.to_string()))?;
                    return self.close(turn, usage, String::new(), last_stop, obs).await;
                }
                Called::Cancelled => {
                    self.session.open_turn_mut()?.cancel()?;
                    return self.close(turn, usage, String::new(), last_stop, obs).await;
                }
            };
            usage += resp.usage;
            last_stop = Some(resp.stop);
            // En qué se fue la entrada de este paso: la petición todavía no
            // tiene la respuesta.
            let input = resp.usage.input + resp.usage.cache_read + resp.usage.cache_write;
            let parts = context::parts(&self.req, input);
            self.last_input = input;
            self.emit(
                Event::ModelResponded {
                    turn,
                    step,
                    content: resp.content.clone(),
                    stop: resp.stop,
                    usage: resp.usage,
                    parts: Some(parts),
                    latency_ms: Some(timing.latency_ms),
                    ttft_ms: timing.ttft_ms,
                    provider: self.switched.then(|| self.model.provider().to_owned()),
                    model: self.switched.then(|| self.config.model.clone()),
                },
                obs,
            )
            .await?;
            let uses: Vec<(String, String, String)> = resp
                .content
                .iter()
                .filter_map(|c| match c {
                    Content::ToolUse {
                        id,
                        name,
                        input_json,
                        ..
                    } => Some((id.clone(), name.clone(), input_json.clone())),
                    _ => None,
                })
                .collect();
            let text = if uses.is_empty() {
                final_text(&resp)
            } else {
                String::new()
            };
            let full = self.context_full(&resp);
            let used = resp.usage.input.saturating_add(resp.usage.cache_read);
            self.req.messages.push(Message {
                role: Role::Assistant,
                content: resp.content,
            });
            if uses.is_empty() {
                self.session.open_turn_mut()?.finish()?;
                return self.close(turn, usage, text, last_stop, obs).await;
            }
            if full {
                let paused = self
                    .pause(turn, prompt, used, parts, approver, obs, cancel.as_mut())
                    .await?;
                if paused == Paused::Cleared {
                    // Lo que había pedido no corre: lo decide de nuevo con
                    // el contexto limpio.
                    continue;
                }
                if paused != Paused::Extended {
                    // Las tools que pidió no corren, pero cada una lleva su
                    // resultado: el historial queda válido.
                    let why = if paused == Paused::Ended {
                        "no se ejecutó: el turno terminó al llenarse la ventana de trabajo"
                    } else {
                        "cancelada por el usuario"
                    };
                    self.push_user(
                        uses.iter()
                            .map(|(id, _, _)| Content::ToolResult {
                                id: id.clone(),
                                content: why.into(),
                                is_error: true,
                            })
                            .collect(),
                    );
                    let t = self.session.open_turn_mut()?;
                    if paused == Paused::Ended {
                        t.finish()?;
                    } else {
                        t.cancel()?;
                    }
                    return self.close(turn, usage, String::new(), last_stop, obs).await;
                }
            }
            let (results, cancelled) = self
                .run_tools(turn, &uses, approver, obs, cancel.as_mut())
                .await?;
            // Aun cancelado, cada tool use lleva su resultado: el historial
            // queda válido para el turno siguiente.
            self.push_user(results);
            if cancelled {
                self.session.open_turn_mut()?.cancel()?;
                return self.close(turn, usage, String::new(), last_stop, obs).await;
            }
            if let Some(why) = self.cut.take() {
                self.session.open_turn_mut()?.fail(short(&why))?;
                return self.close(turn, usage, String::new(), last_stop, obs).await;
            }
        }
    }

    /// Lleva la cuenta de negaciones seguidas de una misma tool en el turno
    /// (#261): la segunda deja el turno para cortar al final del paso. Una
    /// aprobación de esa tool reinicia la cuenta.
    fn note_denial(&mut self, tool: &str, approved: bool) {
        let seguidas = match &self.denied {
            Some((t, n)) if t == tool => *n,
            _ => 0,
        };
        if approved {
            if seguidas > 0 {
                self.denied = None;
            }
            return;
        }
        let n = seguidas + 1;
        if n >= DENIALS_TO_CUT && self.cut.is_none() {
            self.cut = Some(format!(
                "se negó {tool} {n} veces seguidas: el turno se corta para no insistir. Escribe qué hacer en lugar de eso"
            ));
        }
        self.denied = Some((tool.to_owned(), n));
    }

    /// Agrega contenido del usuario. Si el último mensaje ya es del usuario
    /// (un turno cancelado antes de que el modelo respondiera), se une a él:
    /// los proveedores esperan roles alternados.
    fn push_user(&mut self, content: Vec<Content>) {
        match self.req.messages.last_mut() {
            Some(m) if m.role == Role::User => m.content.extend(content),
            _ => self.req.messages.push(Message {
                role: Role::User,
                content,
            }),
        }
    }

    /// Detiene el turno al 85 % de la ventana de trabajo y espera la
    /// decisión (ADR-0008): Ampliar duplica la ventana sin pasar la del
    /// modelo; si ya es la del modelo, queda limpiar el contexto o terminar.
    #[allow(clippy::too_many_arguments)] // interno: el estado del paso
    async fn pause<A: Approver, O: Observer, K: Future<Output = ()>>(
        &mut self,
        turn: TurnId,
        prompt: &str,
        used: u64,
        parts: ContextParts,
        approver: &mut A,
        obs: &mut O,
        cancel: Pin<&mut K>,
    ) -> Result<Paused, CoreError> {
        let model = self.model.capabilities(&self.config.model).ctx_window;
        let window = self.window.tokens;
        let extend_to = (model == 0 || window < model).then(|| {
            let doubled = window.saturating_mul(2);
            if model == 0 {
                doubled
            } else {
                doubled.min(model)
            }
        });
        self.session.open_turn_mut()?.pause()?;
        self.emit(
            Event::TurnPaused {
                turn,
                used,
                window,
                extend_to,
                parts: Some(parts),
            },
            obs,
        )
        .await?;
        let offer = PauseOffer {
            turn,
            used,
            window,
            extend_to,
        };
        let Some(wants) = or_cancel(approver.extend(&offer), cancel).await else {
            return Ok(Paused::Cancelled);
        };
        if let Some(brief) = approver.cleared() {
            let brief = context::resume(&brief, prompt, &self.req.messages);
            self.clear(turn, Some(brief), true, obs).await?;
            self.session.open_turn_mut()?.resume()?;
            return Ok(Paused::Cleared);
        }
        let extend_to = extend_to.filter(|_| wants);
        self.emit(Event::PauseResolved { turn, extend_to }, obs)
            .await?;
        let Some(to) = extend_to else {
            return Ok(Paused::Ended);
        };
        self.window.tokens = to;
        self.session.open_turn_mut()?.resume()?;
        Ok(Paused::Extended)
    }

    fn context_full(&self, resp: &ModelResponse) -> bool {
        let window = f64::from(self.window.tokens);
        let used = resp.usage.input.saturating_add(resp.usage.cache_read) as f64;
        window > 0.0 && used >= window * f64::from(self.config.context_limit)
    }

    /// Llama al modelo reintentando lo reintentable. `Called::Failed` = el
    /// modelo falló de forma definitiva (cierra el turno, no el agente).
    async fn complete<O: Observer, K: Future<Output = ()>>(
        &self,
        turn: TurnId,
        obs: &mut O,
        mut cancel: Pin<&mut K>,
    ) -> Result<Called, CoreError> {
        let mut attempt = 0u32;
        loop {
            let started = self.clock.now().0;
            let first = AtomicU64::new(0);
            let mut timed = Timed {
                inner: &mut *obs,
                clock: &self.clock,
                first: &first,
            };
            let stall = self.config.stall_ms;
            let call = until_stall(
                self.model.complete(&self.req, &mut timed),
                async move {
                    if stall == 0 {
                        std::future::pending::<()>().await;
                    }
                    self.clock.sleep(stall).await;
                },
                &first,
            );
            let Some(res) = or_cancel(call, cancel.as_mut()).await else {
                return Ok(Called::Cancelled);
            };
            let res = res.unwrap_or(Err(PortError::Timeout(stall)));
            let first = match first.load(Ordering::Relaxed) {
                0 => None,
                t => Some(t),
            };
            match res {
                Ok(resp) => {
                    let timing = Timing {
                        latency_ms: self.clock.now().0.saturating_sub(started),
                        ttft_ms: first.map(|t| t.saturating_sub(started)),
                    };
                    return Ok(Called::Done(resp, timing));
                }
                Err(PortError::RateLimited { retry_after_ms })
                    if retry_after_ms > SWITCH_AFTER_MS
                        && self.next_available(self.clock.now().0).is_some() =>
                {
                    return Ok(Called::Failed(PortError::RateLimited { retry_after_ms }));
                }
                Err(e @ (PortError::Unavailable(_) | PortError::Timeout(_)))
                    if attempt >= SWITCH_AFTER_RETRIES
                        && self.next_available(self.clock.now().0).is_some() =>
                {
                    return Ok(Called::Failed(e));
                }
                Err(e) if e.is_retryable() && attempt < self.config.max_retries => {
                    attempt += 1;
                    let (wait_ms, error) = match e {
                        PortError::RateLimited { retry_after_ms } => (
                            retry_after_ms.min(MAX_RATE_WAIT_MS),
                            format!(
                                "{}: límite de peticiones del proveedor",
                                self.active_model()
                            ),
                        ),
                        PortError::Timeout(_) => (
                            backoff_ms(attempt),
                            format!("{}: {}", self.active_model(), transient_text(&e)),
                        ),
                        _ => (backoff_ms(attempt), short(&e.to_string())),
                    };
                    self.emit(
                        Event::ModelRetry {
                            turn,
                            attempt,
                            error,
                            wait_ms,
                        },
                        obs,
                    )
                    .await?;
                    if or_cancel(self.clock.sleep(wait_ms), cancel.as_mut())
                        .await
                        .is_none()
                    {
                        return Ok(Called::Cancelled);
                    }
                }
                Err(e) => return Ok(Called::Failed(e)),
            }
        }
    }

    /// Propone cada tool use al dominio, pide aprobación si toca, corre en
    /// paralelo las aprobadas y devuelve los resultados en el orden pedido,
    /// uno por tool use. Con `true`, el turno se canceló: las llamadas
    /// abiertas ya quedaron cerradas como canceladas en el store.
    async fn run_tools<A: Approver, O: Observer, K: Future<Output = ()>>(
        &mut self,
        turn: TurnId,
        uses: &[(String, String, String)],
        approver: &mut A,
        obs: &mut O,
        mut cancel: Pin<&mut K>,
    ) -> Result<(Vec<Content>, bool), CoreError> {
        let mut results: Vec<Option<Content>> = vec![None; uses.len()];
        let mut planned = Vec::new();
        let mut cancelled = false;
        for (slot, (use_id, name, args)) in uses.iter().enumerate() {
            let Some(idx) = self.tools.iter().position(|t| t.spec().name == *name) else {
                results[slot] = Some(tool_result(
                    use_id,
                    &format!("no existe la tool `{name}`"),
                    true,
                ));
                continue;
            };
            let class = self.tools[idx].spec().class;
            let paths = match self.tools[idx].paths(args) {
                Ok(p) => p,
                Err(e) => {
                    results[slot] = Some(tool_result(use_id, &e.to_string(), true));
                    continue;
                }
            };
            let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
            let (call, decision) = self.session.propose_tool(
                &self.policy,
                &ToolRequest {
                    tool: name,
                    class,
                    paths: &refs,
                    granted: self.tools[idx].granted(args),
                },
                args.clone(),
            )?;
            self.emit(
                Event::ToolCallProposed {
                    turn,
                    call,
                    tool_use_id: use_id.clone(),
                    tool: name.clone(),
                    class,
                    args_json: args.clone(),
                    paths: paths.clone(),
                    decision,
                },
                obs,
            )
            .await?;
            let mut denial_note = None;
            let approved = match decision {
                Decision::Allow => true,
                Decision::Deny => false,
                Decision::Ask => {
                    let req = ApprovalRequest {
                        call,
                        tool: name,
                        class,
                        paths: &paths,
                        args_json: args,
                    };
                    let Some(ok) = or_cancel(approver.approve(&req), cancel.as_mut()).await else {
                        // La pregunta queda abierta en el store: se cierra
                        // con las demás llamadas pendientes.
                        planned.push(Planned {
                            slot,
                            call,
                            tool: idx,
                            tool_use_id: use_id.clone(),
                            args: args.clone(),
                        });
                        cancelled = true;
                        break;
                    };
                    self.session.open_turn_mut()?.resolve_approval(call, ok)?;
                    let note = approver.note().filter(|n| !n.trim().is_empty());
                    self.emit(
                        Event::ApprovalResolved {
                            call,
                            approved: ok,
                            note: note.clone(),
                        },
                        obs,
                    )
                    .await?;
                    denial_note = note;
                    ok
                }
            };
            self.note_denial(name, approved);
            if !approved {
                let why = if decision == Decision::Deny {
                    "denegada por la política del repositorio (merlin.toml)".to_owned()
                } else {
                    match denial_note.take() {
                        Some(n) => format!("el usuario no aprobó esta llamada. Te dice: {n}"),
                        None => "el usuario no aprobó esta llamada".to_owned(),
                    }
                };
                let why = why.as_str();
                let out = ToolOutput {
                    head: why.to_owned(),
                    artifact: None,
                    total_bytes: why.len() as u64,
                    is_error: true,
                };
                self.finished(call, use_id, &out, obs).await?;
                results[slot] = Some(tool_result(use_id, why, true));
                continue;
            }
            self.session.open_turn_mut()?.start_call(call)?;
            planned.push(Planned {
                slot,
                call,
                tool: idx,
                tool_use_id: use_id.clone(),
                args: args.clone(),
            });
        }

        let ctx = ToolContext {
            workspace: &self.workspace,
            head_bytes: self.config.head_bytes,
            timeout_ms: self.config.tool_timeout_ms,
        };
        let outputs = if cancelled {
            None
        } else {
            let runs = join_all(planned.iter().map(|p| self.tools[p.tool].run(ctx, &p.args)));
            or_cancel(runs, cancel.as_mut()).await
        };
        let Some(outputs) = outputs else {
            let out = ToolOutput {
                head: CANCELLED.to_owned(),
                artifact: None,
                total_bytes: CANCELLED.len() as u64,
                is_error: true,
            };
            for p in &planned {
                self.finished(p.call, &p.tool_use_id, &out, obs).await?;
            }
            let results = results
                .into_iter()
                .zip(uses)
                .map(|(r, (use_id, ..))| r.unwrap_or_else(|| tool_result(use_id, CANCELLED, true)))
                .collect();
            return Ok((results, true));
        };

        for (p, out) in planned.into_iter().zip(outputs) {
            let out = out.unwrap_or_else(|e| {
                let head = e.to_string();
                ToolOutput {
                    total_bytes: head.len() as u64,
                    head,
                    artifact: None,
                    is_error: true,
                }
            });
            let result = if out.is_error {
                Err(short(&out.head))
            } else {
                Ok(())
            };
            self.session.open_turn_mut()?.finish_call(p.call, result)?;
            self.finished(p.call, &p.tool_use_id, &out, obs).await?;
            results[p.slot] = Some(tool_result(&p.tool_use_id, &out.head, out.is_error));
        }
        Ok((results.into_iter().flatten().collect(), false))
    }

    async fn finished<O: Observer>(
        &self,
        call: ToolCallId,
        tool_use_id: &str,
        out: &ToolOutput,
        obs: &mut O,
    ) -> Result<(), CoreError> {
        self.emit(
            Event::ToolCallFinished {
                call,
                tool_use_id: tool_use_id.to_owned(),
                head: out.head.clone(),
                artifact: out.artifact.clone(),
                total_bytes: out.total_bytes,
                is_error: out.is_error,
            },
            obs,
        )
        .await
    }

    async fn close<O: Observer>(
        &self,
        turn: TurnId,
        usage: Usage,
        text: String,
        last_stop: Option<StopReason>,
        obs: &mut O,
    ) -> Result<TurnOutcome, CoreError> {
        let t = self
            .session
            .turns()
            .iter()
            .find(|t| t.id == turn)
            .ok_or(DomainError::NoOpenTurn)?;
        let state = t.state().clone();
        let steps = t.steps();
        let claims = self.unbacked(&text);
        if !claims.is_empty() {
            self.emit(Event::ClaimsUnbacked { turn, claims }, obs)
                .await?;
        }
        self.emit(
            Event::TurnFinished {
                turn,
                state: state.clone(),
                usage,
            },
            obs,
        )
        .await?;
        Ok(TurnOutcome {
            turn,
            state,
            text,
            usage,
            steps,
            last_stop,
        })
    }

    /// Lo que `text` afirma sin una tool de la sesión que lo respalde (#211).
    fn unbacked(&self, text: &str) -> Vec<String> {
        if text.is_empty() {
            return Vec::new();
        }
        let calls: Vec<Call<'_>> = self
            .session
            .turns()
            .iter()
            .flat_map(|t| t.tool_calls())
            .filter_map(|c| {
                let ok = match c.state() {
                    ToolCallState::Done => true,
                    ToolCallState::Failed(_) => false,
                    _ => return None,
                };
                Some(Call {
                    tool: &c.tool,
                    args_json: &c.args_json,
                    ok,
                })
            })
            .collect();
        evidence::unbacked(text, &calls)
            .into_iter()
            .map(|c| c.describe().to_owned())
            .collect()
    }

    /// Guarda el evento y solo después lo muestra.
    /// Guarda los extras pendientes del observador fuera de un turno (p. ej.
    /// el fin de una revisión).
    pub async fn flush<O: Observer>(&self, obs: &mut O) -> Result<(), CoreError> {
        for extra in obs.take_extra() {
            self.emit_one(extra, obs).await?;
        }
        Ok(())
    }

    async fn emit<O: Observer>(&self, ev: Event, obs: &mut O) -> Result<(), CoreError> {
        self.emit_one(ev, obs).await?;
        // Los extras no traen extras: el observador los entrega todos juntos.
        self.flush(obs).await
    }

    async fn emit_one<O: Observer>(&self, ev: Event, obs: &mut O) -> Result<(), CoreError> {
        let bytes = ev.encode()?;
        let ts = self.clock.now();
        let offset = self
            .store
            .append(self.session.id, ts, &[(ev.kind(), &bytes)])
            .await?;
        obs.on_stored(
            &ev,
            Stored {
                offset,
                ts,
                kind: ev.kind(),
                payload: &bytes,
            },
        );
        Ok(())
    }
}

/// «2 h 5 min», «12 min», «40 s».
fn wait_text(ms: u64) -> String {
    let s = ms / 1000;
    match (s / 3600, (s % 3600) / 60) {
        (0, 0) => format!("{s} s"),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// Cómo terminó una llamada al modelo (con sus reintentos).
/// Cómo salió una pausa por la ventana de trabajo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Paused {
    Extended,
    /// Sigue con el contexto limpio.
    Cleared,
    Ended,
    Cancelled,
}

enum Called {
    Done(ModelResponse, Timing),
    Failed(PortError),
    Cancelled,
}

/// Cuánto tardó la llamada que respondió (ADR-0019).
#[derive(Debug, Clone, Copy)]
struct Timing {
    latency_ms: u64,
    /// Hasta el primer trozo en streaming; `None` si no hubo streaming.
    ttft_ms: Option<u64>,
}

/// Pasa los trozos del modelo al observer y anota cuándo llegó el primero.
struct Timed<'a, O, C> {
    inner: &'a mut O,
    clock: &'a C,
    /// Instante del primer evento (ms Unix); 0 mientras no llega ninguno.
    first: &'a AtomicU64,
}

impl<O: ModelSink, C: Clock> ModelSink for Timed<'_, O, C> {
    fn on_event(&mut self, ev: ModelEvent<'_>) {
        if self.first.load(Ordering::Relaxed) == 0 {
            self.first
                .store(self.clock.now().0.max(1), Ordering::Relaxed);
        }
        self.inner.on_event(ev);
    }
}

/// Espera `f`, salvo que `stall` termine antes de que llegue el primer
/// evento del modelo (`first` sigue en 0): entonces `None` y `f` se suelta
/// (#258). Con el primer evento ya llegado, la espera es la de `f`.
async fn until_stall<F: Future, S: Future<Output = ()>>(
    f: F,
    stall: S,
    first: &AtomicU64,
) -> Option<F::Output> {
    let mut f = pin!(f);
    let mut stall = pin!(stall);
    let mut watching = true;
    std::future::poll_fn(|cx| {
        if let Poll::Ready(v) = f.as_mut().poll(cx) {
            return Poll::Ready(Some(v));
        }
        if watching && first.load(Ordering::Relaxed) != 0 {
            watching = false;
        }
        if watching && stall.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        Poll::Pending
    })
    .await
}

/// Un fallo pasajero dicho para una persona.
fn transient_text(e: &PortError) -> String {
    match e {
        PortError::Timeout(ms) => format!("sin respuesta del modelo en {} s", ms / 1000),
        other => short(&other.to_string()),
    }
}

/// Espera `f` salvo que `cancel` termine antes; `None` si se canceló. Mira
/// primero `cancel`: una cancelación que ya llegó gana aunque `f` esté listo.
/// Al volver `None`, `f` se suelta sin terminar.
async fn or_cancel<F: Future, K: Future<Output = ()>>(
    f: F,
    mut cancel: Pin<&mut K>,
) -> Option<F::Output> {
    let mut f = pin!(f);
    std::future::poll_fn(|cx| {
        if cancel.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        f.as_mut().poll(cx).map(Some)
    })
    .await
}

fn tool_result(id: &str, content: &str, is_error: bool) -> Content {
    Content::ToolResult {
        id: id.to_owned(),
        content: content.to_owned(),
        is_error,
    }
}

fn final_text(resp: &ModelResponse) -> String {
    resp.content
        .iter()
        .filter_map(|c| match c {
            Content::Text { text, .. } if !text.is_empty() => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 1 s, 2 s, 4 s… hasta 30 s.
fn backoff_ms(attempt: u32) -> u64 {
    1_000u64
        .saturating_mul(1u64 << attempt.saturating_sub(1).min(16))
        .min(MAX_BACKOFF_MS)
}

fn short(s: &str) -> String {
    if s.len() <= MAX_REASON_BYTES {
        return s.to_owned();
    }
    let mut cut = MAX_REASON_BYTES;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…", &s[..cut])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_crece_y_se_acota() {
        assert_eq!(
            (1..=7).map(backoff_ms).collect::<Vec<_>>(),
            [1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000]
        );
    }

    #[test]
    fn short_respeta_utf8() {
        let s = "ñ".repeat(400);
        let r = short(&s);
        assert!(r.ends_with('…') && r.len() <= MAX_REASON_BYTES + 3);
    }
}
