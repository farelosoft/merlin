//! Protocolo del socket del daemon (v1).
//!
//! - **Frames:** 4 bytes big-endian con el largo del cuerpo y luego el cuerpo.
//!   Un largo mayor que [`MAX_FRAME`] es un error: nadie reserva memoria a
//!   ciegas por un header roto o malicioso.
//! - **Codec:** MessagePack por defecto; JSON para depurar. El servidor lo
//!   detecta en el primer frame del cliente ([`Codec::sniff`]) y responde igual.
//! - **Eventos:** viajan con los mismos bytes JSON que guarda el store
//!   ([`EventFrame::payload`]). El replay no decodifica ni recodifica nada:
//!   lee del store y escribe en el socket.
//! - **Deltas:** el texto en streaming ([`ServerMsg::Delta`]) no se persiste ni
//!   tiene offset; tras reconectar llega compactado en `ModelResponded`.
//! - **Aprobaciones:** un `ToolCallProposed` con decisión `Ask` sin su
//!   `ApprovalResolved` es una aprobación pendiente; un frontend que reconecta
//!   la reconstruye desde el replay, sin evento aparte.
//!
//! Este módulo no hace I/O asíncrona: da el codec y helpers sobre
//! `Read`/`Write`, y el daemon arma su lectura async con [`frame_len`] y
//! [`Codec::decode`].

use crate::{Event, PROTOCOL_VERSION, ProtocolError};
use merlin_domain::{Project, SessionId, Task, TaskState, TaskStatus, ToolCallId, TurnId};
use merlin_ports::{Offset, UnixMillis};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

/// Socket del daemon dentro del directorio de merlin (`~/.merlin`).
pub const SOCKET_FILE: &str = "merlind.sock";
/// Lock que garantiza un solo daemon por directorio de merlin; guarda el pid.
pub const LOCK_FILE: &str = "merlind.lock";

/// `$MERLIN_HOME` o `~/.merlin`. No toca el disco: crear el directorio (0700)
/// le toca a quien lo usa.
pub fn merlin_home() -> Option<std::path::PathBuf> {
    match std::env::var_os("MERLIN_HOME") {
        Some(d) if !d.is_empty() => Some(d.into()),
        _ => std::env::home_dir().map(|h| h.join(".merlin")),
    }
}

/// Tope de un frame. Holgado para una respuesta grande del modelo (las
/// salidas de tools grandes van por artifact y no viajan enteras).
pub const MAX_FRAME: usize = 64 << 20;

/// Qué HU refina una sesión de refinamiento: las nombradas, en ese orden,
/// o las hijas sin refinar de `parent`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refine {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u64>,
}

/// Del frontend al daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ClientMsg {
    /// Primer mensaje de toda conexión.
    Hello {
        protocol: u32,
        client: String,
    },
    /// Abre una sesión nueva en `workspace`; responde `SessionCreated`.
    /// `project` y `task` la agrupan para el panel y para retomar
    /// (ADR-0009, ADR-0012); sin ellos es una sesión suelta.
    NewSession {
        workspace: String,
        #[serde(default)]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        /// Empezar desde este issue del repo de `origin` (ADR-0021 §7): el
        /// daemon exige la carpeta limpia, crea la rama y manda el issue
        /// como primer mensaje.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        issue: Option<u64>,
        /// Sesión de refinamiento por lote (ADR-0023 §0, #249): acuerda los
        /// criterios de estas HU de una en una, en solo lectura. Con `issue`
        /// no se combina.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refine: Option<Refine>,
    },
    /// Replay desde `from` (inclusive) y luego eventos en vivo.
    Subscribe {
        session: SessionId,
        from: Offset,
    },
    Unsubscribe {
        session: SessionId,
    },
    SendMessage {
        session: SessionId,
        text: String,
    },
    Approve {
        session: SessionId,
        call: ToolCallId,
    },
    Deny {
        session: SessionId,
        call: ToolCallId,
        /// Una nota para el modelo (v1, opcional): por qué se niega o qué
        /// le falta explicar.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Salta el refinamiento de la HU (ADR-0023 §0) mientras `call` (un
    /// `criteria.propose`) espera respuesta: la propuesta se niega con el
    /// motivo y la sesión sigue con los criterios del issue.
    SkipCriteria {
        session: SessionId,
        call: ToolCallId,
        reason: String,
    },
    /// Corta el turno en curso (y mata los procesos que haya lanzado).
    Cancel {
        session: SessionId,
    },
    /// Responde la pausa por la ventana de trabajo (`TurnPaused`): `extend`
    /// amplía y sigue; si no, el turno termina. La primera respuesta gana.
    ResolvePause {
        session: SessionId,
        extend: bool,
    },
    /// Abre la tarea `task` (ADR-0009): su sesión viva o, si no hay, una
    /// nueva que la retoma sin la conversación vieja. Responde
    /// `SessionCreated`.
    OpenTask {
        task: String,
    },
    /// La persona cambia el estado de una tarea; se ve en el próximo
    /// `Sessions`.
    SetTaskState {
        task: String,
        state: TaskState,
    },
    /// Limpia el contexto que recibe el modelo (ADR-0008, enmienda 1):
    /// queda un `ContextCleared` y lo siguiente parte de las instrucciones y
    /// un resumen de la tarea que arma el harness; con `all`, sin resumen.
    /// Entre turnos o con el turno en pausa por la ventana de trabajo (ahí
    /// sigue el turno, y `all` no vale). Si no se puede, responde `Error`
    /// con el motivo.
    ClearContext {
        session: SessionId,
        #[serde(default)]
        all: bool,
    },
    /// Cambia el modelo (`proveedor/modelo`) de la sesión viva entre dos
    /// turnos (#259): queda un `ModelSwitched` con el motivo «lo eligió la
    /// persona» y el turno siguiente sigue la conversación con él. Con un
    /// turno en curso, una aprobación pendiente o un modelo que no se puede
    /// usar, responde `Error` con el motivo. Un daemon viejo responde que no
    /// lo conoce.
    SetSessionModel {
        session: SessionId,
        model: String,
    },
    ListSessions,
    /// Como `ListSessions`, y después un `Sessions` nuevo cada vez que
    /// cambia el estado de alguna (turno que empieza o termina, pregunta,
    /// cola, sesión nueva o que se cierra). Para el selector de la TUI.
    WatchSessions,
    /// Registra el repo que contiene `path` (ADR-0012); responde
    /// `ProjectAdded`. Una ruta que no está en un repo git es un error.
    AddProject {
        path: String,
    },
    /// Quita un proyecto del registro, sin tocar sus sesiones; responde
    /// `ProjectRemoved`.
    RemoveProject {
        name: String,
    },
    /// Responde `Projects`.
    ListProjects,
    /// Cambia una opción de la configuración global
    /// (`merlin_domain::settings`); se aplica sin reiniciar. Responde
    /// `Config`.
    SetConfig {
        key: String,
        value: String,
    },
    /// Responde `Config`.
    GetConfig,
    /// Los modelos de cada proveedor para elegir (ADR-0020, enmienda 1).
    /// Sin `refresh`, lo guardado y lo que tenga más de un día; con él,
    /// pregunta a todos. Responde `Models`.
    ListModels {
        #[serde(default)]
        refresh: bool,
    },
    /// Lanza una revisión de Melba sobre el cambio de `workspace` (ADR-0018):
    /// `base` reemplaza a la rama base; `focus`, a la spec de la sesión
    /// `parent`. Responde `ReviewCreated`.
    StartReview {
        workspace: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<SessionId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        focus: Option<String>,
    },
    /// Le pasa a la sesión de origen los hallazgos de la revisión `review`
    /// como un mensaje (ADR-0018 §10): lo decide la persona. El daemon arma
    /// el texto con lo guardado; responde `Error` si no hay sesión de origen
    /// viva o la revisión no terminó.
    PassFindings {
        review: SessionId,
    },
    /// Le pasa a la sesión la cola del log de un check fallido (ADR-0021
    /// §4), como un mensaje: lo decide la persona.
    PassCiFailure {
        session: SessionId,
        check_id: u64,
    },
}

/// Del daemon al frontend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ServerMsg {
    Welcome {
        protocol: u32,
        server: String,
    },
    /// Versión mayor distinta: el daemon cierra la conexión después.
    Incompatible {
        protocol: u32,
    },
    SessionCreated {
        session: SessionId,
    },
    Event(EventFrame),
    /// Texto en streaming de un paso del modelo; solo en vivo.
    Delta {
        session: SessionId,
        turn: TurnId,
        thinking: bool,
        text: String,
    },
    /// El cliente se atrasó y se perdió eventos en vivo; su suscripción
    /// terminó. `last` es el último offset que se le entregó: se pone al día
    /// con `Subscribe { from: last + 1 }` (replay desde el store), sin huecos
    /// ni duplicados.
    Lagged {
        session: SessionId,
        last: Offset,
    },
    Sessions {
        sessions: Vec<SessionInfo>,
        /// Agentes y consumo reciente, para el inicio de la TUI (v1,
        /// opcional).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        overview: Option<Overview>,
        /// Las tareas (v1, opcional), de la que cambió último a la más
        /// vieja. `SessionInfo::task` dice de cuál es cada sesión.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tasks: Vec<TaskInfo>,
    },
    /// `new`: no estaba registrado (registrar dos veces no duplica).
    ProjectAdded {
        project: Project,
        new: bool,
    },
    ProjectRemoved {
        name: String,
    },
    Projects {
        projects: Vec<Project>,
    },
    /// Cada opción de la configuración global con su valor actual.
    Config {
        entries: Vec<ConfigEntry>,
    },
    /// El catálogo por proveedor y el modelo por defecto actual
    /// (`proveedor/modelo`).
    Models {
        providers: Vec<ProviderModels>,
        default: String,
    },
    /// Un turno de la sesión espera lugar porque ya trabajan `max_agents`
    /// agentes (`Some`), o dejó de esperar: arrancó o se canceló (`None`).
    /// Solo en vivo, como los deltas: al suscribirse llega después del
    /// replay si sigue esperando.
    Queued {
        session: SessionId,
        waiting: Option<Waiting>,
    },
    /// Respuesta a `StartReview`. `session` es la sesión de Melba; sin ella
    /// no había nada que revisar y `note` dice por qué. Con ella, `note` es
    /// un aviso para antes de empezar (p. ej. sin base, se revisa todo).
    ReviewCreated {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<SessionId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Lo gastado en la sesión, en vivo (ADR-0019 §6): llega al suscribirse
    /// y después de cada paso del modelo. No se guarda; sale de
    /// `usage_events` y la tabla de precios.
    Spend {
        session: SessionId,
        cost_micro_usd: u64,
        /// Llamadas sin precio (su costo no se suma).
        #[serde(default)]
        unpriced: u64,
        /// Tokens de entrada servidos desde caché, en % de la entrada.
        #[serde(default)]
        cache_pct: u8,
    },
    /// Error de un comando (sesión desconocida, aprobación ya resuelta…).
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventFrame {
    pub session: SessionId,
    pub offset: Offset,
    pub ts: UnixMillis,
    /// Nombre del evento, para filtrar sin decodificar el payload.
    pub kind: String,
    /// El evento en JSON, tal como está en el store.
    #[serde(with = "serde_bytes")]
    pub payload: Vec<u8>,
}

impl EventFrame {
    pub fn event(&self) -> Result<Event, ProtocolError> {
        Event::decode(&self.payload)
    }
}

/// Los modelos de un proveedor, o por qué no hay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderModels {
    pub provider: String,
    pub models: Vec<ModelEntry>,
    /// Cuándo se pidieron (ms Unix); falta si nunca.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<u64>,
    /// Sin key, o el proveedor falló al refrescar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelEntry {
    /// Id en el proveedor, sin el prefijo.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctx_window: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigEntry {
    pub key: String,
    pub value: String,
    pub default: String,
    /// Qué hace, para mostrarlo.
    pub about: String,
    /// El nombre para una persona («Agentes a la vez»); falta en daemons de
    /// antes del panel de configuración.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Qué valores acepta; sin él, la interfaz solo deja escribirlo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ConfigKind>,
}

/// Qué valores acepta una opción de la configuración.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ConfigKind {
    /// Uno de estos valores.
    Choice { values: Vec<String> },
    /// Un número entre `min` y `max`; `steps` son los valores redondos por
    /// los que se avanza (vacío: de uno en uno).
    Number { min: u64, max: u64, steps: Vec<u64> },
    /// Texto libre; vacío vale. `hint` dice qué forma lleva.
    Text { hint: String },
}

impl From<merlin_domain::settings::Kind> for ConfigKind {
    fn from(k: merlin_domain::settings::Kind) -> Self {
        use merlin_domain::settings::Kind;
        match k {
            Kind::Choice(values) => ConfigKind::Choice {
                values: values.iter().map(|v| (*v).to_owned()).collect(),
            },
            Kind::Number { min, max, steps } => ConfigKind::Number {
                min: min.into(),
                max: max.into(),
                steps: steps.iter().map(|n| u64::from(*n)).collect(),
            },
            Kind::Text { hint } => ConfigKind::Text {
                hint: hint.to_owned(),
            },
        }
    }
}

/// Un turno esperando lugar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    /// El mensaje que correrá cuando haya lugar.
    pub prompt: String,
    /// Desde cuándo espera (reloj del daemon).
    pub since: UnixMillis,
    /// El tope en ese momento (todos sus lugares ocupados).
    pub max_agents: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub session: SessionId,
    pub last_offset: Offset,
    /// Tiene un agente vivo en este daemon: acepta mensajes y su turno
    /// abierto, si lo hay, sigue corriendo. Una sesión de antes de reiniciar
    /// el daemon no lo tiene (y un turno suyo sin cerrar quedó interrumpido).
    #[serde(default)]
    pub live: bool,
    /// Tiene un turno esperando lugar (ver `ServerMsg::Queued`).
    #[serde(default)]
    pub queued: bool,
    /// Tiene un turno corriendo.
    #[serde(default)]
    pub running: bool,
    /// Ese turno espera que alguien apruebe una tool.
    #[serde(default)]
    pub approval: bool,
    /// Ese turno está en pausa por la ventana de trabajo.
    #[serde(default)]
    pub paused: bool,
    /// El primer mensaje de la sesión, para reconocerla.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// La rama de git del workspace, si es un repo (v1, opcional).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// Una tarea para la lista (ADR-0009).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskInfo {
    pub task: Task,
    pub status: TaskStatus,
    /// Su sesión viva o, si no hay, la última.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// Cuántas sesiones trabajaron en ella.
    #[serde(default)]
    pub sessions: u32,
}

/// Lo que muestra el inicio de la TUI además de las sesiones.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overview {
    /// Agentes trabajando a la vez como mucho (`max-agents`).
    pub max_agents: u32,
    /// Turnos terminados en las últimas 24 h, en todas las sesiones.
    pub turns: u32,
    /// Tokens de esos turnos: entrada (con caché) y salida.
    pub input: u64,
    pub output: u64,
}

impl ClientMsg {
    pub fn hello(client: impl Into<String>) -> Self {
        ClientMsg::Hello {
            protocol: PROTOCOL_VERSION,
            client: client.into(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WireError {
    #[error("E/S del socket: {0}")]
    Io(#[from] io::Error),
    #[error("frame de {len} bytes supera el máximo de {MAX_FRAME}")]
    TooLarge { len: usize },
    #[error("la conexión se cortó a mitad de un frame")]
    Truncated,
    #[error("frame inválido: {0}")]
    Decode(String),
    #[error("no se pudo codificar el mensaje: {0}")]
    Encode(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    MsgPack,
    Json,
}

impl Codec {
    /// Un cuerpo JSON empieza con `{` o `"` (variante sin campos); en
    /// MessagePack esos bytes no abren ningún mensaje válido.
    pub fn sniff(body: &[u8]) -> Codec {
        match body.iter().find(|b| !b.is_ascii_whitespace()) {
            Some(b'{' | b'"') => Codec::Json,
            _ => Codec::MsgPack,
        }
    }

    /// Escribe header + cuerpo al final de `out` (sin vaciarlo: se pueden
    /// acumular varios frames y mandarlos con una sola escritura).
    pub fn encode<T: Serialize>(self, msg: &T, out: &mut Vec<u8>) -> Result<(), WireError> {
        let start = out.len();
        out.extend_from_slice(&[0; 4]);
        match self {
            Codec::MsgPack => rmp_serde::encode::write_named(out, msg)
                .map_err(|e| WireError::Encode(e.to_string()))?,
            Codec::Json => serde_json::to_writer(&mut *out, msg)
                .map_err(|e| WireError::Encode(e.to_string()))?,
        }
        let len = out.len() - start - 4;
        if len > MAX_FRAME {
            out.truncate(start);
            return Err(WireError::TooLarge { len });
        }
        let header = u32::try_from(len)
            .map_err(|_| WireError::TooLarge { len })?
            .to_be_bytes();
        if let Some(h) = out.get_mut(start..start + 4) {
            h.copy_from_slice(&header);
        }
        Ok(())
    }

    pub fn decode<T: DeserializeOwned>(self, body: &[u8]) -> Result<T, WireError> {
        match self {
            Codec::MsgPack => {
                rmp_serde::from_slice(body).map_err(|e| WireError::Decode(e.to_string()))
            }
            Codec::Json => {
                serde_json::from_slice(body).map_err(|e| WireError::Decode(e.to_string()))
            }
        }
    }
}

/// Largo del cuerpo según el header, validado contra [`MAX_FRAME`].
pub fn frame_len(header: [u8; 4]) -> Result<usize, WireError> {
    let len = usize::try_from(u32::from_be_bytes(header))
        .map_err(|_| WireError::TooLarge { len: usize::MAX })?;
    if len > MAX_FRAME {
        return Err(WireError::TooLarge { len });
    }
    Ok(len)
}

/// Lee el cuerpo de un frame. `Ok(None)` si la conexión se cerró limpia
/// entre frames.
pub fn read_body<R: Read>(r: &mut R, buf: &mut Vec<u8>) -> Result<Option<()>, WireError> {
    let mut header = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        let n = match r.read(header.get_mut(got..).unwrap_or_default()) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        if n == 0 {
            return if got == 0 {
                Ok(None)
            } else {
                Err(WireError::Truncated)
            };
        }
        got += n;
    }
    let len = frame_len(header)?;
    buf.clear();
    buf.resize(len, 0);
    r.read_exact(buf).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => WireError::Truncated,
        _ => WireError::Io(e),
    })?;
    Ok(Some(()))
}

/// Lee y decodifica un frame entero (clientes síncronos, tests).
pub fn read_frame<R: Read, T: DeserializeOwned>(
    codec: Codec,
    r: &mut R,
) -> Result<Option<T>, WireError> {
    let mut buf = Vec::new();
    match read_body(r, &mut buf)? {
        Some(()) => codec.decode(&buf).map(Some),
        None => Ok(None),
    }
}

pub fn write_frame<W: Write, T: Serialize>(
    codec: Codec,
    w: &mut W,
    msg: &T,
) -> Result<(), WireError> {
    let mut out = Vec::new();
    codec.encode(msg, &mut out)?;
    w.write_all(&out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use merlin_domain::{TurnState, Usage};
    use std::io::Cursor;

    fn sid() -> SessionId {
        SessionId::from_u128(7)
    }

    fn client_msgs() -> Vec<ClientMsg> {
        vec![
            ClientMsg::hello("tui"),
            ClientMsg::NewSession {
                workspace: "/ws".into(),
                model: Some("gemini-4-hydrogen".into()),
                project: Some("pagos".into()),
                task: Some("HU-12".into()),
                issue: None,
                refine: None,
            },
            ClientMsg::NewSession {
                workspace: "/ws".into(),
                model: None,
                project: None,
                task: None,
                issue: None,
                refine: None,
            },
            ClientMsg::Subscribe {
                session: sid(),
                from: Offset(1),
            },
            ClientMsg::Unsubscribe { session: sid() },
            ClientMsg::SendMessage {
                session: sid(),
                text: "arregla el test ñandú 🦔".into(),
            },
            ClientMsg::Approve {
                session: sid(),
                call: ToolCallId::new(3),
            },
            ClientMsg::Deny {
                session: sid(),
                call: ToolCallId::new(4),
                note: None,
            },
            ClientMsg::Cancel { session: sid() },
            ClientMsg::OpenTask {
                task: "o/r#7".into(),
            },
            ClientMsg::SetTaskState {
                task: "o/r#7".into(),
                state: TaskState::Done,
            },
            ClientMsg::ClearContext {
                session: SessionId::from_u128(1),
                all: true,
            },
            ClientMsg::ResolvePause {
                session: sid(),
                extend: true,
            },
            ClientMsg::SetSessionModel {
                session: sid(),
                model: "groq/openai/gpt-oss-120b".into(),
            },
            ClientMsg::ListSessions,
            ClientMsg::WatchSessions,
            ClientMsg::AddProject {
                path: "/repos/pagos/src".into(),
            },
            ClientMsg::RemoveProject {
                name: "pagos".into(),
            },
            ClientMsg::ListProjects,
            ClientMsg::SetConfig {
                key: "max-agents".into(),
                value: "5".into(),
            },
            ClientMsg::GetConfig,
            ClientMsg::ListModels { refresh: true },
            ClientMsg::StartReview {
                workspace: "/repos/pagos".into(),
                parent: Some(sid()),
                base: Some("main".into()),
                focus: Some("el cobro no debe duplicarse".into()),
            },
            ClientMsg::StartReview {
                workspace: "/repos/pagos".into(),
                parent: None,
                base: None,
                focus: None,
            },
            ClientMsg::PassFindings { review: sid() },
            ClientMsg::PassCiFailure {
                session: sid(),
                check_id: 42,
            },
        ]
    }

    fn server_msgs() -> Vec<ServerMsg> {
        let ev = Event::TurnFinished {
            turn: TurnId::new(1),
            state: TurnState::Finished,
            usage: Usage::default(),
        };
        vec![
            ServerMsg::Welcome {
                protocol: PROTOCOL_VERSION,
                server: "merlind 0.1".into(),
            },
            ServerMsg::Incompatible { protocol: 2 },
            ServerMsg::SessionCreated { session: sid() },
            ServerMsg::Event(EventFrame {
                session: sid(),
                offset: Offset(9),
                ts: UnixMillis(1_700_000_000_000),
                kind: ev.kind().into(),
                payload: ev.encode().expect("encode"),
            }),
            ServerMsg::Delta {
                session: sid(),
                turn: TurnId::new(1),
                thinking: true,
                text: "pienso".into(),
            },
            ServerMsg::Lagged {
                session: sid(),
                last: Offset(42),
            },
            ServerMsg::Sessions {
                sessions: vec![
                    SessionInfo {
                        session: sid(),
                        last_offset: Offset(42),
                        live: true,
                        queued: true,
                        running: true,
                        approval: true,
                        paused: false,
                        title: Some("arregla el test".into()),
                        project: Some("pagos".into()),
                        task: Some("HU-12".into()),
                        branch: Some("victorfrl/feat/12".into()),
                    },
                    SessionInfo {
                        session: sid(),
                        last_offset: Offset(1),
                        live: false,
                        queued: false,
                        running: false,
                        approval: false,
                        paused: true,
                        title: None,
                        project: None,
                        task: None,
                        branch: None,
                    },
                ],
                overview: Some(Overview {
                    max_agents: 3,
                    turns: 12,
                    input: 1_200_000,
                    output: 40_000,
                }),
                tasks: vec![TaskInfo {
                    task: Task {
                        id: "o/r#7".into(),
                        project: Some("r".into()),
                        issue: 7,
                        title: "HU".into(),
                        url: "https://x".into(),
                        branch: "feat/7".into(),
                        workspace: "/r".into(),
                        state: TaskState::InReview,
                        pr: Some((3, "https://pr".into())),
                        updated: 9,
                    },
                    status: TaskStatus::InReview,
                    session: Some(SessionId::from_u128(1)),
                    sessions: 2,
                }],
            },
            ServerMsg::ProjectAdded {
                project: Project {
                    name: "pagos".into(),
                    root: "/repos/pagos".into(),
                },
                new: true,
            },
            ServerMsg::ProjectRemoved {
                name: "pagos".into(),
            },
            ServerMsg::Projects { projects: vec![] },
            ServerMsg::Models {
                providers: vec![ProviderModels {
                    provider: "groq".into(),
                    models: vec![ModelEntry {
                        id: "openai/gpt-oss-120b".into(),
                        owner: Some("OpenAI".into()),
                        ctx_window: Some(131_072),
                    }],
                    fetched_at: Some(1),
                    problem: None,
                }],
                default: "groq/openai/gpt-oss-120b".into(),
            },
            ServerMsg::Config {
                entries: vec![
                    ConfigEntry {
                        key: "max-agents".into(),
                        value: "5".into(),
                        default: "3".into(),
                        about: "agentes a la vez".into(),
                        label: None,
                        kind: None,
                    },
                    ConfigEntry {
                        key: "theme".into(),
                        value: "auto".into(),
                        default: "auto".into(),
                        about: "tema".into(),
                        label: Some("Tema".into()),
                        kind: Some(ConfigKind::Choice {
                            values: vec!["auto".into(), "oscuro".into()],
                        }),
                    },
                    ConfigEntry {
                        key: "work-window".into(),
                        value: "200000".into(),
                        default: "200000".into(),
                        about: "ventana".into(),
                        label: Some("Ventana de contexto".into()),
                        kind: Some(ConfigKind::Number {
                            min: 8_000,
                            max: 10_000_000,
                            steps: vec![8_000, 200_000],
                        }),
                    },
                ],
            },
            ServerMsg::Queued {
                session: sid(),
                waiting: Some(Waiting {
                    prompt: "arregla el test".into(),
                    since: UnixMillis(1_700_000_000_000),
                    max_agents: 3,
                }),
            },
            ServerMsg::Queued {
                session: sid(),
                waiting: None,
            },
            ServerMsg::Error {
                message: "sesión desconocida".into(),
            },
            ServerMsg::ReviewCreated {
                session: Some(sid()),
                note: Some("sin base: se revisa todo".into()),
            },
            ServerMsg::ReviewCreated {
                session: None,
                note: Some("no hay cambios que revisar".into()),
            },
            ServerMsg::Spend {
                session: sid(),
                cost_micro_usd: 12_300,
                unpriced: 1,
                cache_pct: 45,
            },
        ]
    }

    fn roundtrip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(msgs: Vec<T>) {
        for codec in [Codec::MsgPack, Codec::Json] {
            let mut out = Vec::new();
            for m in &msgs {
                codec.encode(m, &mut out).expect("encode");
            }
            let mut r = Cursor::new(out);
            for m in &msgs {
                let got: T = read_frame(codec, &mut r).expect("read").expect("frame");
                assert_eq!(&got, m, "{codec:?}");
            }
            assert!(read_frame::<_, T>(codec, &mut r).expect("eof").is_none());
        }
    }

    #[test]
    fn ida_y_vuelta_de_todos_los_mensajes_en_ambos_codecs() {
        roundtrip(client_msgs());
        roundtrip(server_msgs());
    }

    #[test]
    fn el_evento_viaja_con_los_bytes_del_store() {
        let ServerMsg::Event(frame) = &server_msgs()[3] else {
            unreachable!()
        };
        assert!(matches!(
            frame.event().expect("event"),
            Event::TurnFinished { .. }
        ));
        // En MessagePack el payload va como binario, no como array de enteros.
        let mut out = Vec::new();
        Codec::MsgPack
            .encode(&server_msgs()[3], &mut out)
            .expect("encode");
        assert!(out.len() < frame.payload.len() + 128, "{}", out.len());
    }

    #[test]
    fn una_opcion_de_un_daemon_viejo_llega_sin_nombre_ni_valores() {
        let old = r#"{"key":"theme","value":"auto","default":"auto","about":"tema"}"#;
        let e: ConfigEntry = serde_json::from_str(old).expect("decode");
        assert_eq!((e.label, e.kind), (None, None));
    }

    #[test]
    fn detecta_el_codec_por_el_primer_frame() {
        for msg in client_msgs() {
            for codec in [Codec::MsgPack, Codec::Json] {
                let mut out = Vec::new();
                codec.encode(&msg, &mut out).expect("encode");
                assert_eq!(Codec::sniff(out.get(4..).unwrap_or_default()), codec);
            }
        }
    }

    #[test]
    fn frames_rotos_son_error_y_no_reservan_memoria() {
        // Header que anuncia 4 GB.
        let mut r = Cursor::new(vec![0xff, 0xff, 0xff, 0xff, 1, 2]);
        assert!(matches!(
            read_frame::<_, ClientMsg>(Codec::MsgPack, &mut r),
            Err(WireError::TooLarge { .. })
        ));
        // Corte a mitad del header y a mitad del cuerpo.
        let mut r = Cursor::new(vec![0, 0]);
        assert!(matches!(
            read_frame::<_, ClientMsg>(Codec::MsgPack, &mut r),
            Err(WireError::Truncated)
        ));
        let mut r = Cursor::new(vec![0, 0, 0, 10, 1, 2, 3]);
        assert!(matches!(
            read_frame::<_, ClientMsg>(Codec::MsgPack, &mut r),
            Err(WireError::Truncated)
        ));
        // Cuerpo que no es un mensaje.
        let mut r = Cursor::new(vec![0, 0, 0, 3, 0xc1, 0xc1, 0xc1]);
        assert!(matches!(
            read_frame::<_, ClientMsg>(Codec::MsgPack, &mut r),
            Err(WireError::Decode(_))
        ));
        let mut r = Cursor::new(b"\0\0\0\x02{}".to_vec());
        assert!(matches!(
            read_frame::<_, ClientMsg>(Codec::Json, &mut r),
            Err(WireError::Decode(_))
        ));
    }

    #[test]
    fn un_mensaje_demasiado_grande_no_se_codifica() {
        let msg = ClientMsg::SendMessage {
            session: sid(),
            text: "x".repeat(MAX_FRAME + 1),
        };
        let mut out = vec![9];
        assert!(matches!(
            Codec::MsgPack.encode(&msg, &mut out),
            Err(WireError::TooLarge { .. })
        ));
        assert_eq!(out, vec![9], "no deja un frame a medias");
    }

    #[test]
    fn json_legible_para_depurar() {
        let mut out = Vec::new();
        Codec::Json
            .encode(&ClientMsg::ListSessions, &mut out)
            .expect("encode");
        assert_eq!(out.get(4..), Some(&b"\"ListSessions\""[..]));
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use merlin_ports::Content;

    /// `cargo test --release -p merlin-protocol bench_ -- --ignored --nocapture`
    #[test]
    #[ignore = "medición, no prueba"]
    #[allow(clippy::print_stderr)]
    fn bench_replay_10k_eventos() {
        let ev = Event::ModelResponded {
            turn: TurnId::new(1),
            step: 1,
            content: vec![Content::Text {
                text: "una respuesta mediana del modelo ".repeat(30),
                signature: None,
            }],
            stop: merlin_ports::StopReason::EndTurn,
            usage: merlin_domain::Usage::default(),
            parts: None,
            latency_ms: None,
            ttft_ms: None,
            provider: None,
            model: None,
        };
        let payload = ev.encode().expect("encode");
        let frames: Vec<EventFrame> = (1..=10_000)
            .map(|i| EventFrame {
                session: SessionId::from_u128(1),
                offset: Offset(i),
                ts: UnixMillis(i),
                kind: ev.kind().into(),
                payload: payload.clone(),
            })
            .collect();
        let mut best = f64::MAX;
        let mut size = 0;
        for _ in 0..5 {
            let t = std::time::Instant::now();
            let mut out = Vec::with_capacity(frames.len() * (payload.len() + 64));
            for f in &frames {
                Codec::MsgPack
                    .encode(&ServerMsg::Event(f.clone()), &mut out)
                    .expect("encode");
            }
            best = best.min(t.elapsed().as_secs_f64() * 1000.0);
            size = out.len();
        }
        eprintln!(
            "10k eventos ({:.1} MB): {best:.2} ms en codificar el replay",
            size as f64 / 1e6
        );
    }
}
