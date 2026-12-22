//! Revisiones de Melba (ADR-0018): arma el paquete con git en el sandbox de
//! solo lectura, abre una sesión con `role: melba` y, al terminar, avisa a
//! la sesión de origen.

use crate::State;
use crate::backend::{Backend, Parts};
use crate::session::{self, ReviewRun};
use merlin_core::{AgentConfig, SystemClock};
use merlin_domain::melba::{AutoAction, Risk, RiskAssessment, RiskRules, Routing, route};
use merlin_domain::{SessionId, settings};
use merlin_flow::{SharedFlow, Tracked};
use merlin_git::GitChangeSource;
use merlin_melba::{INSTRUCTIONS, PackageOptions, Prepared, Review, ReviewPackage, review_tools};
use merlin_ports::{ChangeRequest, Clock, ConfigStore, EventStore, Offset};
use merlin_protocol::wire::{EventFrame, ServerMsg};
use merlin_protocol::{Event, SessionRole};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

/// Eventos de la sesión de origen que se miran para hallar su spec.
const SPEC_SCAN: usize = 8;

/// `StartReview`: responde `ReviewCreated`. Sin cambios revisables no se
/// abre sesión ni se llama al modelo. A pedido siempre se puede, aunque ya
/// haya una revisión con la misma huella.
pub async fn start<B: Backend>(
    state: &Arc<State<B>>,
    workspace: &str,
    parent: Option<SessionId>,
    base: Option<String>,
    focus: Option<String>,
) -> Result<ServerMsg, String> {
    let workspace = session::canonical(workspace)?;
    if let Some(p) = parent {
        let last = state
            .store
            .last_offset(p)
            .await
            .map_err(|e| e.to_string())?;
        if last == Offset(0) {
            return Err(format!("la sesión de origen {p} no existe"));
        }
    }
    let prep = match prep(state, workspace, base).await? {
        Ok(p) => p,
        Err(note) => {
            return Ok(ServerMsg::ReviewCreated {
                session: None,
                note: Some(note),
            });
        }
    };
    let note = prep.package.warning();
    let config = MelbaConfig::read(state).await?;
    let risk = merlin_melba::risk(&prep.package, &config.rules);
    claim(state, &prep);
    let id = launch(state, prep, &config, risk, parent, focus, false).await?;
    Ok(ServerMsg::ReviewCreated {
        session: Some(id),
        note,
    })
}

/// Al terminar un turno de `session` que escribió archivos con éxito
/// (ADR-0018 §8): mide el riesgo del cambio de la rama y aplica
/// `melba.auto.<riesgo>`. Una vez por huella: ni se lanza ni se sugiere de
/// nuevo, aunque la persona haya ignorado la sugerencia.
///
/// Devuelve un future encajonado: la sesión que lo espera puede abrir otra
/// sesión (la de Melba), y sin la caja el compilador no puede probar que el
/// future de la sesión es `Send` (el tipo sería recursivo).
pub fn after_turn<'a, B: Backend>(
    state: &'a Arc<State<B>>,
    session: SessionId,
    workspace: &'a Path,
) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        if let Err(e) = auto(state, session, workspace).await {
            crate::log(&format!("revisión automática de {session}: {e}"));
        }
    })
}

async fn auto<B: Backend>(
    state: &Arc<State<B>>,
    session: SessionId,
    workspace: &Path,
) -> Result<(), String> {
    // Fuera de un repo no hay nada que medir.
    let Ok(prep) = prep(state, workspace.to_owned(), None).await else {
        return Ok(());
    };
    // La huella de ahora: con ella la TUI marca como desactualizada una
    // revisión de otra versión del cambio.
    let measured = Event::ChangeMeasured {
        diff_hash: prep
            .as_ref()
            .ok()
            .map(|p| p.package.fingerprint.diff_hash.clone()),
    };
    notify_parent(state, session, &measured).await?;
    let Ok(prep) = prep else {
        return Ok(());
    };
    let config = MelbaConfig::read(state).await?;
    let risk = merlin_melba::risk(&prep.package, &config.rules);
    let action = config.auto[risk.level as usize];
    if action == AutoAction::Nothing || !claim(state, &prep) {
        return Ok(());
    }
    if action == AutoAction::Suggest {
        let ev = Event::ReviewSuggested {
            diff_hash: prep.package.fingerprint.diff_hash.clone(),
            risk: Box::new(risk),
        };
        return notify_parent(state, session, &ev).await;
    }
    launch(state, prep, &config, risk, Some(session), None, true)
        .await
        .map(|_| ())
}

/// `pr.open` de `session` pidió revisar el cambio de huella `hash` (#261):
/// lanza a Melba, salvo que ya haya una revisión en curso (entonces se
/// espera esa). El resultado vuelve al agente en `finish_review`. Si no se
/// puede revisar, se lo dice al agente ahora, para que no quede esperando.
pub fn for_pr<'a, B: Backend>(
    state: &'a Arc<State<B>>,
    session: SessionId,
    workspace: &'a Path,
    flow: &'a SharedFlow,
    hash: String,
) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        let lock = || flow.lock().unwrap_or_else(PoisonError::into_inner);
        if lock().is_reviewing() {
            return;
        }
        let tell = |text: String| {
            if let Err(e) = state.sessions.send(session, text) {
                crate::log(&format!("sesión {session}: {e}"));
            }
        };
        let failed = |why: String| {
            lock().review_failed();
            tell(format!(
                "No pude lanzar la revisión de Melba que pidió pr.open: {why}. No llames a pr.open: avisa a la persona (puede lanzarla con ctrl-r)."
            ));
        };
        let prep = match prep(state, workspace.to_owned(), None).await {
            Ok(p) => p,
            Err(e) => return failed(e),
        };
        let prep = match prep {
            Ok(p) => p,
            Err(note) => {
                lock().waive_review(hash);
                return tell(format!(
                    "Melba no tiene nada que revisar ({note}): ya puedes llamar a pr.open."
                ));
            }
        };
        // La misma foto que mide `pr.open`; si no coincide, revisar no
        // destrabaría nada y el agente volvería a pedirla sin fin.
        if prep.package.fingerprint.diff_hash != hash {
            return failed(format!(
                "la huella del cambio que vio pr.open ({hash}) no es la que revisaría Melba ({})",
                prep.package.fingerprint.diff_hash
            ));
        }
        let config = match MelbaConfig::read(state).await {
            Ok(c) => c,
            Err(e) => return failed(e),
        };
        let risk = merlin_melba::risk(&prep.package, &config.rules);
        claim(state, &prep);
        if let Err(e) = launch(state, prep, &config, risk, Some(session), None, false).await {
            failed(e);
        }
    })
}

/// Por qué una revisión terminada no deja publicar: rechazó el cambio
/// (un hallazgo grave o un criterio sin cumplir). Con los hallazgos y los
/// criterios, para que el agente sepa qué corregir.
pub fn blocked(review: &Review, finished: Option<&Event>) -> Option<String> {
    let Some(Event::ReviewFinished {
        verdict: merlin_protocol::Verdict::Rejected,
        criteria,
        ..
    }) = finished
    else {
        return None;
    };
    let mut out: Vec<String> = Vec::new();
    if let Some(h) = merlin_melba::handoff(review.findings().map(|(_, f, o)| (f, o))) {
        out.push(h);
    }
    for c in criteria
        .iter()
        .filter(|c| c.status == merlin_protocol::CriterionStatus::Unmet)
    {
        out.push(format!("- El criterio {} no se cumple: {}", c.n, c.why));
    }
    if out.is_empty() {
        out.push("Melba rechazó el cambio.".to_owned());
    }
    Some(out.join("\n"))
}

/// Lo que recibe el agente cuando termina la revisión que esperaba
/// `pr.open`.
pub fn resume_text(blocked: Option<&str>) -> String {
    match blocked {
        Some(why) => format!(
            "Melba revisó el cambio y lo rechazó, así que pr.open no publica todavía:\n{why}\nCorrige lo que señala, haz git.commit y vuelve a llamar a pr.open (el cambio nuevo se revisa solo)."
        ),
        None => "Melba revisó el cambio sin rechazarlo: ya puedes llamar a pr.open.".to_owned(),
    }
}

/// Lo que hace falta para lanzar una revisión.
struct Prep<B: Backend> {
    workspace: PathBuf,
    parts: Parts<B::Model, B::Tool>,
    sandbox: Arc<B::Sandbox>,
    window: u32,
    package: ReviewPackage,
}

/// Arma el paquete. `Ok(Err(nota))`: no hay nada que revisar.
async fn prep<B: Backend>(
    state: &Arc<State<B>>,
    workspace: PathBuf,
    base: Option<String>,
) -> Result<Result<Prep<B>, String>, String> {
    // El modelo se cambia después de rutear; aquí, el de siempre.
    let model = session::default_model(state).await;
    let (parts, sandbox) = state
        .backend
        .build_review(&workspace, &state.store, &model)?;
    let window = session::work_window(state, &workspace).await?;
    let changes = GitChangeSource::new(Arc::clone(&sandbox));
    let prepared = merlin_melba::prepare(
        &changes,
        &*state.store,
        &ChangeRequest::new(base, None),
        PackageOptions {
            window_tokens: window,
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(match prepared {
        Prepared::Ready(package) => Ok(Prep {
            workspace,
            parts,
            sandbox,
            window,
            package,
        }),
        Prepared::NoChanges { omitted } if omitted.is_empty() => {
            Err("no hay cambios que revisar".to_owned())
        }
        Prepared::NoChanges { omitted } => Err(format!(
            "no hay cambios revisables: los {} archivos cambiados son binarios, lockfiles o generados",
            omitted.len()
        )),
    })
}

/// Los archivos que cambian contra la base, también los que Melba no revisa
/// (binarios, lockfiles). Vacío si no hay cambios o no se pueden medir.
pub async fn changed_files<B: Backend>(state: &Arc<State<B>>, workspace: &Path) -> Vec<String> {
    let Ok(Ok(prep)) = prep(state, workspace.to_owned(), None).await else {
        return Vec::new();
    };
    let p = prep.package;
    p.files
        .into_iter()
        .map(|f| f.path)
        .chain(p.omitted.into_iter().map(|o| o.path))
        .collect()
}

/// Anota la huella del cambio como revisada o sugerida. `false` si ya
/// estaba.
fn claim<B: Backend>(state: &State<B>, prep: &Prep<B>) -> bool {
    let key = format!(
        "{}\0{}",
        prep.workspace.display(),
        prep.package.fingerprint.diff_hash
    );
    state
        .reviewed
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key)
}

/// La configuración de Melba guardada.
struct MelbaConfig {
    routing: Routing,
    rules: RiskRules,
    auto: [AutoAction; 3],
}

impl MelbaConfig {
    async fn read<B>(state: &State<B>) -> Result<Self, String> {
        let pairs = state.store.config().await.map_err(|e| e.to_string())?;
        let pairs: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let (routing, rules) = settings::melba(&pairs);
        let auto = Risk::ALL.map(|r| settings::melba_auto(&pairs, r));
        Ok(Self {
            routing,
            rules,
            auto,
        })
    }
}

/// Elige el modelo y abre la sesión de Melba.
async fn launch<B: Backend>(
    state: &Arc<State<B>>,
    prep: Prep<B>,
    config: &MelbaConfig,
    risk: RiskAssessment,
    parent: Option<SessionId>,
    focus: Option<String>,
    auto: bool,
) -> Result<SessionId, String> {
    let Prep {
        workspace,
        parts,
        sandbox,
        window,
        package,
    } = prep;
    let origin = match parent {
        Some(p) => origin(state, p).await,
        None => Origin::default(),
    };
    let spec = focus.or(origin.spec);
    let session_model = match origin.model {
        Some(m) => m,
        None => session::default_model(state).await,
    };
    let routed = route(
        &config.routing,
        risk.level,
        package.diff_tokens(),
        &session_model,
        |m| state.backend.available(&m.provider),
    );
    let model = routed.used.clone();
    let port = state.backend.model(&model)?;
    let prompt = merlin_melba::prompt(&package, spec.as_deref(), &origin.criteria);
    let review = Arc::new(Mutex::new(
        Review::with(package, Some(risk), Some(routed), auto).with_criteria(origin.criteria),
    ));
    let project = crate::project::register(state, &workspace).await;
    let agent = AgentConfig {
        work_window: window,
        stall_ms: crate::session::stall_ms(state).await,
        model: merlin_models::bare(&model).to_owned(),
        project,
        instructions: Some(INSTRUCTIONS.to_owned()),
        role: Some(SessionRole::Melba),
        parent: parent.map(|p| p.to_string()),
        ..AgentConfig::default()
    };
    let parts = Parts {
        model: port,
        tools: review_tools(
            parts.tools.into_iter().map(Tracked::Plain).collect(),
            Arc::clone(&review),
            sandbox,
        ),
        policy: parts.policy,
    };
    let run = ReviewRun {
        review,
        parent,
        prompt,
    };
    // `pr.open` de la sesión de origen espera esta revisión (#261). Se
    // marca antes de abrirla: una revisión corta puede terminar enseguida.
    let flow = parent.and_then(|p| state.sessions.flow(p));
    let lock = |f: &SharedFlow| f.lock().unwrap_or_else(PoisonError::into_inner).reviewing();
    if let Some(f) = &flow {
        lock(f);
    }
    let opened = session::open(
        state,
        workspace,
        parts,
        agent,
        Some(run),
        session::Extras::default(),
    )
    .await;
    if let (Err(_), Some(f)) = (&opened, &flow) {
        f.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .review_failed();
    }
    opened
}

/// `PassFindings`: arma el mensaje con los hallazgos guardados de la
/// revisión `review` y lo manda a su sesión de origen, como si lo hubiera
/// escrito la persona (que es quien lo decidió).
pub async fn pass_findings<B: Backend>(
    state: &Arc<State<B>>,
    review: SessionId,
) -> Result<(), String> {
    let events = state
        .store
        .read(review, Offset(0), usize::MAX)
        .await
        .map_err(|e| e.to_string())?;
    let mut parent = None;
    let mut melba = false;
    let mut finished = false;
    let mut found = std::collections::BTreeMap::new();
    for e in &events {
        match Event::decode(&e.payload) {
            Ok(Event::SessionStarted {
                role, parent: p, ..
            }) => {
                melba = role == Some(SessionRole::Melba);
                parent = p;
            }
            Ok(Event::MelbaFinding { id, finding, flags }) => {
                let outside = flags.contains(&merlin_protocol::FindingFlag::OutsideDiff);
                found.insert(id, (finding, outside));
            }
            Ok(Event::ReviewFinished { .. }) => finished = true,
            _ => {}
        }
    }
    if !melba {
        return Err(format!("{review} no es una revisión de Melba"));
    }
    if !finished {
        return Err("la revisión todavía no terminó".to_owned());
    }
    let parent: SessionId = parent
        .ok_or("la revisión no tiene sesión de origen: se lanzó desde la terminal")?
        .parse()
        .map_err(|_| "la sesión de origen de la revisión no es válida".to_owned())?;
    let text = merlin_melba::handoff(found.values().map(|(f, o)| (f, *o)))
        .ok_or("la revisión no tiene hallazgos que pasar")?;
    state.sessions.send(parent, text)
}

/// Lo que se toma de la sesión de origen.
#[derive(Debug, Default)]
struct Origin {
    /// Su primer mensaje y, si la tiene, su tarea. Nunca la conversación.
    spec: Option<String>,
    /// Su modelo: el último respaldo del ruteo.
    model: Option<String>,
    /// Sus criterios (ADR-0023 §1): el último acuerdo o los del issue.
    criteria: Vec<merlin_domain::criteria::Criterion>,
}

async fn origin<B>(state: &State<B>, parent: SessionId) -> Origin {
    let mut out = Origin {
        criteria: criteria(state, parent).await,
        ..Origin::default()
    };
    let Ok(events) = state.store.read(parent, Offset(0), SPEC_SCAN).await else {
        return out;
    };
    let mut task = None;
    // Tras un `/clear todo`, el tema es el primer mensaje que vino después.
    let events = match forgot_at(state, parent).await {
        Some(at) => events
            .into_iter()
            .take(1)
            .chain(
                state
                    .store
                    .read(parent, at, SPEC_SCAN)
                    .await
                    .unwrap_or_default(),
            )
            .collect(),
        None => events,
    };
    for e in events {
        match Event::decode(&e.payload) {
            Ok(Event::SessionStarted {
                task: t,
                model,
                provider,
                ..
            }) => {
                task = t;
                out.model = Some(format!("{provider}/{model}"));
            }
            Ok(Event::TurnStarted { prompt, .. }) => {
                out.spec = Some(match task.take() {
                    Some(t) => format!("Tarea {t}.\n{prompt}"),
                    None => prompt,
                });
                return out;
            }
            _ => {}
        }
    }
    out.spec = task.map(|t| format!("Tarea {t}."));
    out
}

/// Desde dónde leer tras el último `/clear todo` de la sesión, si hubo.
async fn forgot_at<B>(state: &State<B>, session: SessionId) -> Option<Offset> {
    let stored = state
        .store
        .read(session, Offset(0), usize::MAX)
        .await
        .ok()?;
    let at = stored.iter().rev().find(|e| {
        e.kind == "ContextCleared"
            && matches!(
                Event::decode(&e.payload),
                Ok(Event::ContextCleared {
                    kept_task: false,
                    ..
                })
            )
    })?;
    Some(at.offset)
}

/// Los criterios de la sesión `parent`. Un acuerdo puede llegar en
/// cualquier momento: se recorre la sesión entera, pero solo se decodifican
/// los tipos que importan.
async fn criteria<B>(
    state: &State<B>,
    parent: SessionId,
) -> Vec<merlin_domain::criteria::Criterion> {
    let Ok(stored) = state.store.read(parent, Offset(0), usize::MAX).await else {
        return Vec::new();
    };
    let events: Vec<Event> = stored
        .iter()
        .filter(|e| {
            matches!(
                e.kind.as_str(),
                "IssueLoaded" | "CriteriaAgreed" | "ContextCleared"
            )
        })
        .filter_map(|e| Event::decode(&e.payload).ok())
        .collect();
    merlin_protocol::criteria_of(&events)
}

/// Deja `ev` en la sesión de origen y lo publica a quien la mire.
pub async fn notify_parent<B>(
    state: &State<B>,
    parent: SessionId,
    ev: &Event,
) -> Result<(), String> {
    let bytes = ev.encode().map_err(|e| e.to_string())?;
    let ts = SystemClock.now();
    let offset = state
        .store
        .append(parent, ts, &[(ev.kind(), &bytes)])
        .await
        .map_err(|e| e.to_string())?;
    let tx = state.hub.sender(parent);
    // Sin suscriptores, `send` falla: nadie mira, no es un error.
    let _ = tx.send(Arc::new(ServerMsg::Event(EventFrame {
        session: parent,
        offset,
        ts,
        kind: ev.kind().to_owned(),
        payload: bytes,
    })));
    drop(tx);
    state.hub.release(parent, state.sessions.is_live(parent));
    Ok(())
}
