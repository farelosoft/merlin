#![allow(clippy::expect_used, clippy::panic)] // tests de integración
//! Fase Definir con el agente real (HU #243, ADR-0023 §0): una sesión desde
//! una HU sin refinar no escribe hasta que la persona aprueba los criterios;
//! corregir vuelve al agente y saltar deja los del issue.

use merlin_core::{Agent, AgentConfig, AgentDeps, ApprovalRequest, Approver, Observer, Stored};
use merlin_domain::git_template::GitProfile;
use merlin_domain::{PermissionClass, PermissionPolicy, SessionId, TurnState, Usage};
use merlin_flow::{Flow, IN_DEFINE, PROPOSE, Remote, SharedFlow, Tracked, with_flow};
use merlin_ports::fakes::{FakeCodeHost, FakeTree, MemEventStore, ScriptedModel, StepClock};
use merlin_ports::{
    Capabilities, Content, GitAuth, Issue, ModelEvent, ModelPort, ModelRequest, ModelResponse,
    ModelSink, PortError, StopReason, ToolContext, ToolOutput, ToolPort, ToolSpec,
};
use merlin_protocol::Event;
use pollster::block_on;
use std::sync::Arc;

/// El modelo con guion, compartido para mirar después lo que recibió.
struct Model(Arc<ScriptedModel>);

impl ModelPort for Model {
    fn provider(&self) -> &str {
        self.0.provider()
    }
    fn capabilities(&self, model: &str) -> Capabilities {
        self.0.capabilities(model)
    }
    async fn complete<S: ModelSink>(
        &self,
        req: &ModelRequest,
        sink: &mut S,
    ) -> Result<ModelResponse, PortError> {
        self.0.complete(req, sink).await
    }
}

struct Recorder {
    flow: SharedFlow,
    events: Vec<Event>,
}

impl ModelSink for Recorder {
    fn on_event(&mut self, _: ModelEvent) {}
}

impl Observer for Recorder {
    fn on_stored(&mut self, ev: &Event, _: Stored<'_>) {
        self.flow.lock().expect("lock").observe(ev);
        self.events.push(ev.clone());
    }
    fn take_extra(&mut self) -> Vec<Event> {
        self.flow.lock().expect("lock").take_events()
    }
}

/// Una respuesta por pregunta, en orden: `(aprueba, nota, saltar)`.
struct Person {
    answers: Vec<(bool, Option<&'static str>, Option<&'static str>)>,
    asked: Vec<String>,
    note: Option<String>,
    flow: SharedFlow,
}

impl Approver for Person {
    async fn approve(&mut self, req: &ApprovalRequest<'_>) -> bool {
        self.asked.push(req.tool.to_owned());
        let (ok, note, skip) = self.answers.remove(0);
        self.note = match skip {
            // Como el daemon y la terminal: lo que dice `skip` va al agente.
            Some(reason) => Some(self.flow.lock().expect("lock").skip(reason.into())),
            None => note.map(str::to_owned),
        };
        ok
    }
    fn note(&mut self) -> Option<String> {
        self.note.take()
    }
}

/// `fs.write` falsa: no toca disco.
#[derive(Debug)]
struct Write(ToolSpec);

impl Default for Write {
    fn default() -> Self {
        Self(ToolSpec {
            name: "fs.write".into(),
            description: String::new(),
            input_schema_json: "{}".into(),
            class: PermissionClass::Write,
        })
    }
}

impl ToolPort for Write {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    fn paths(&self, _: &str) -> Result<Vec<String>, PortError> {
        Ok(vec!["src/a.rs".into()])
    }
    async fn run(&self, _: ToolContext<'_>, _: &str) -> Result<ToolOutput, PortError> {
        Ok(ToolOutput {
            head: "escrito".into(),
            artifact: None,
            total_bytes: 7,
            is_error: false,
        })
    }
}

fn step(name: &str, args: &str) -> Result<ModelResponse, PortError> {
    Ok(ModelResponse {
        content: vec![Content::ToolUse {
            id: format!("u-{name}"),
            name: name.into(),
            input_json: args.into(),
            signature: None,
        }],
        stop: StopReason::ToolUse,
        usage: Usage::default(),
    })
}

fn done() -> Result<ModelResponse, PortError> {
    Ok(ModelResponse {
        content: vec![Content::Text {
            text: "listo".into(),
            signature: None,
        }],
        stop: StopReason::EndTurn,
        usage: Usage::default(),
    })
}

const PROPUESTA: &str = r#"{"criteria":["Exporta a CSV.","Con encabezados."],"scope":"solo CSV","questions":["¿Separador coma?"]}"#;

/// Lo que el modelo recibió como resultado de cada tool, en orden.
fn results(m: &ScriptedModel) -> Vec<(String, bool)> {
    let last = m.requests().pop().expect("pedidos");
    last.messages
        .iter()
        .flat_map(|msg| msg.content.iter())
        .filter_map(|c| match c {
            Content::ToolResult {
                content, is_error, ..
            } => Some((content.clone(), *is_error)),
            _ => None,
        })
        .collect()
}

struct Fx {
    flow: SharedFlow,
    host: Arc<Remote<FakeCodeHost>>,
}

fn fx() -> Fx {
    let flow = Flow::new(
        GitProfile::default(),
        Some("fabio".into()),
        Some(7),
        Vec::new(),
    )
    .shared();
    flow.lock().expect("lock").define();
    let host = FakeCodeHost::default();
    host.issues.issues.lock().expect("lock").insert(
        7,
        Issue {
            number: 7,
            title: "HU: exportar".into(),
            body: "**Como** persona, **quiero** exportar.\n\n## Criterios\n- [ ] Que exporte.\n"
                .into(),
            labels: vec![],
            open: true,
            url: "https://example.invalid/7".into(),
            parent: None,
        },
    );
    host.issues
        .board
        .lock()
        .expect("lock")
        .insert(7, "Borrador".into());
    Fx {
        flow,
        host: Arc::new(Remote {
            host,
            auth: GitAuth::new("AUTHORIZATION: basic eA=="),
        }),
    }
}

fn run(
    f: &Fx,
    script: Vec<Result<ModelResponse, PortError>>,
    person: &mut Person,
) -> (Arc<ScriptedModel>, Vec<Event>) {
    let tools: Vec<Tracked<Write, FakeTree, FakeCodeHost>> = with_flow(
        vec![Write::default()],
        Arc::clone(&f.flow),
        Arc::new(FakeTree::default()),
        Ok(Arc::clone(&f.host)),
    )
    .expect("tools");
    assert!(tools.iter().any(|t| t.spec().name == PROPOSE));
    let model = Arc::new(ScriptedModel::new(script));
    let mut obs = Recorder {
        flow: Arc::clone(&f.flow),
        events: Vec::new(),
    };
    let mut agent = block_on(Agent::start(
        AgentDeps {
            model: Model(Arc::clone(&model)),
            tools,
            store: Arc::new(MemEventStore::default()),
            clock: StepClock::new(0, 1),
        },
        SessionId::from_u128(1),
        "/ws".into(),
        PermissionPolicy::default(),
        AgentConfig::default(),
        &mut obs,
    ))
    .expect("start");
    let out = block_on(agent.run_turn("trabaja la HU", person, &mut obs)).expect("turno");
    assert_eq!(out.state, TurnState::Finished);
    (model, obs.events)
}

#[test]
fn escribir_se_niega_hasta_aprobar_y_corregir_vuelve_al_agente() {
    let f = fx();
    let mut person = Person {
        answers: vec![
            (false, Some("falta el caso sin filas"), None),
            (true, None, None),
            (true, None, None),
        ],
        asked: Vec::new(),
        note: None,
        flow: Arc::clone(&f.flow),
    };
    let (model, events) = run(
        &f,
        vec![
            step("fs.write", "{}"),
            step(PROPOSE, PROPUESTA),
            step(PROPOSE, PROPUESTA),
            step("fs.write", "{}"),
            done(),
        ],
        &mut person,
    );
    // Escribir en Definir no pregunta: se niega y el modelo lo sabe.
    assert_eq!(person.asked, [PROPOSE, PROPOSE, "fs.write"]);
    let r = results(&model);
    assert!(r[0].1 && r[0].0.contains(IN_DEFINE), "{r:?}");
    assert!(
        r[1].1 && r[1].0.contains("falta el caso sin filas"),
        "{r:?}"
    );
    assert!(!r[2].1 && r[2].0.contains("aprobó 2 criterios"), "{r:?}");
    assert!(r[2].0.contains("issue #7 refinado"), "{r:?}");
    assert_eq!(r[3], ("escrito".to_owned(), false));
    // `CriteriaAgreed` queda una vez, con quién aprobó.
    let agreed: Vec<&Event> = events
        .iter()
        .filter(|e| matches!(e, Event::CriteriaAgreed { .. }))
        .collect();
    assert_eq!(agreed.len(), 1);
    assert!(
        matches!(agreed[0], Event::CriteriaAgreed { criteria, scope, approved_by, .. }
        if criteria.len() == 2 && scope == "solo CSV" && approved_by == "fabio")
    );
    // El issue quedó refinado (#244).
    let issue = f.host.host.issues.issues.lock().expect("lock")[&7].clone();
    assert!(
        merlin_domain::refine::agreed(&issue.body).is_some(),
        "{}",
        issue.body
    );
    assert_eq!(issue.labels, ["refinada"]);
    assert_eq!(f.host.host.issues.board.lock().expect("lock")[&7], "Lista");
    assert!(!f.flow.lock().expect("lock").defining());
}

#[test]
fn saltar_deja_los_criterios_del_issue_y_habilita_escribir() {
    let f = fx();
    let mut person = Person {
        answers: vec![
            (false, Some("saltado"), Some("es un arreglo chico")),
            (true, None, None),
        ],
        asked: Vec::new(),
        note: None,
        flow: Arc::clone(&f.flow),
    };
    let (model, events) = run(
        &f,
        vec![step(PROPOSE, PROPUESTA), step("fs.write", "{}"), done()],
        &mut person,
    );
    let r = results(&model);
    assert!(r[0].1, "{r:?}");
    assert_eq!(r[1], ("escrito".to_owned(), false));
    assert!(events.iter().any(
        |e| matches!(e, Event::CriteriaSkipped { reason, .. } if reason == "es un arreglo chico")
    ));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::CriteriaAgreed { .. }))
    );
    // El issue no se tocó.
    assert_eq!(
        f.host.host.issues.board.lock().expect("lock")[&7],
        "Borrador"
    );
}

#[test]
fn sin_definir_proponer_otra_vez_no_cambia_nada() {
    let f = fx();
    f.flow.lock().expect("lock").skip("ya acordado".into());
    let _ = f.flow.lock().expect("lock").take_events();
    let mut person = Person {
        answers: vec![(true, None, None)],
        asked: Vec::new(),
        note: None,
        flow: Arc::clone(&f.flow),
    };
    let (model, _) = run(&f, vec![step(PROPOSE, PROPUESTA), done()], &mut person);
    let r = results(&model);
    assert!(r[0].1 && r[0].0.contains("ya están acordados"), "{r:?}");
}

/// Un lote de #2, #3 y #4 (HU de la Feature #1, sin refinar).
fn lote() -> Fx {
    let flow = Flow::new(
        GitProfile::default(),
        Some("fabio".into()),
        None,
        Vec::new(),
    )
    .shared();
    let host = FakeCodeHost::default();
    for (n, title, parent) in [
        (1, "Feature: datos", None),
        (2, "HU: exportar", Some(1)),
        (3, "HU: importar", Some(1)),
        (4, "HU: borrar", Some(1)),
    ] {
        host.issues.issues.lock().expect("lock").insert(
            n,
            Issue {
                number: n,
                title: title.into(),
                body: format!("**Como** persona, **quiero** {title}.\n"),
                labels: vec![],
                open: true,
                url: format!("https://example.invalid/{n}"),
                parent,
            },
        );
        host.issues
            .board
            .lock()
            .expect("lock")
            .insert(n, "Borrador".into());
    }
    Fx {
        flow,
        host: Arc::new(Remote {
            host,
            auth: GitAuth::new("AUTHORIZATION: basic eA=="),
        }),
    }
}

fn select(f: &Fx, named: &[u64]) -> merlin_flow::batch::Batch {
    let repo = merlin_ports::RepoRef {
        owner: "farelosoft".into(),
        name: "merlin".into(),
    };
    block_on(merlin_flow::batch::select(&f.host.host, &repo, named, None)).expect("lote")
}

fn refined(f: &Fx, n: u64) -> bool {
    let issue = f.host.host.issues.issues.lock().expect("lock")[&n].clone();
    merlin_domain::refine::agreed(&issue.body).is_some()
        && issue.labels.iter().any(|l| l == "refinada")
        && f.host.host.issues.board.lock().expect("lock")[&n] == "Lista"
}

#[test]
fn un_lote_de_tres_aprobada_corregida_y_saltada() {
    let f = lote();
    let b = select(&f, &[2, 3, 4]);
    assert!(merlin_flow::batch::intro(&b).contains("HU #2: HU: exportar"));
    f.flow.lock().expect("lock").start_batch(b);
    let mut person = Person {
        answers: vec![
            (true, None, None),
            (false, Some("separa importar de validar"), None),
            (true, None, None),
            (false, None, Some("todavía no sabemos qué borrar")),
        ],
        asked: Vec::new(),
        note: None,
        flow: Arc::clone(&f.flow),
    };
    let (model, events) = run(
        &f,
        vec![
            step(PROPOSE, PROPUESTA),
            step(PROPOSE, PROPUESTA),
            step(PROPOSE, PROPUESTA),
            step(PROPOSE, PROPUESTA),
            // Un lote no construye: escribir se niega hasta el final.
            step("fs.write", "{}"),
            done(),
        ],
        &mut person,
    );
    let r = results(&model);
    // Cada HU aprobada queda refinada al aprobarse y llega la siguiente.
    assert!(
        r[0].0.contains("issue #2 refinado") && r[0].0.contains("HU 2 de 3"),
        "{r:?}"
    );
    assert!(r[0].0.contains("HU #3: HU: importar"), "{r:?}");
    assert!(
        r[1].1 && r[1].0.contains("separa importar de validar"),
        "{r:?}"
    );
    assert!(
        r[2].0.contains("issue #3 refinado") && r[2].0.contains("HU #4"),
        "{r:?}"
    );
    // Saltar la última cierra el lote con el resumen.
    assert!(r[3].0.contains("Terminó el lote"), "{r:?}");
    assert!(r[3].0.contains("- #2: issue #2 refinado"), "{r:?}");
    assert!(
        r[3].0
            .contains("- #4: sin refinar, la saltaste (todavía no sabemos qué borrar)"),
        "{r:?}"
    );
    assert!(r[4].1 && r[4].0.contains(IN_DEFINE), "{r:?}");
    assert!(refined(&f, 2) && refined(&f, 3) && !refined(&f, 4));
    let per_hu: Vec<(&str, Option<u64>)> = events
        .iter()
        .filter_map(|e| match e {
            Event::CriteriaAgreed { issue, .. } => Some(("acordada", *issue)),
            Event::CriteriaSkipped { issue, .. } => Some(("saltada", *issue)),
            _ => None,
        })
        .collect();
    assert_eq!(
        per_hu,
        [
            ("acordada", Some(2)),
            ("acordada", Some(3)),
            ("saltada", Some(4))
        ]
    );
    assert_eq!(
        f.flow.lock().expect("lock").batch().map(|b| b.refined()),
        Some(2)
    );
}

#[test]
fn cortado_a_la_mitad_se_retoma_desde_la_primera_sin_refinar() {
    let f = lote();
    f.flow
        .lock()
        .expect("lock")
        .start_batch(select(&f, &[2, 3, 4]));
    let mut person = Person {
        answers: vec![(true, None, None)],
        asked: Vec::new(),
        note: None,
        flow: Arc::clone(&f.flow),
    };
    // Aprueba #2 y la persona corta ahí.
    run(&f, vec![step(PROPOSE, PROPUESTA), done()], &mut person);
    let cut = f
        .flow
        .lock()
        .expect("lock")
        .batch()
        .map(|b| b.summary())
        .expect("lote");
    assert!(
        cut.contains("- #3: sin refinar, el lote se cortó antes"),
        "{cut}"
    );
    assert!(refined(&f, 2) && !refined(&f, 3));
    // Retomar es pedir el mismo lote: #2 ya está refinada y queda afuera.
    let again = select(&f, &[2, 3, 4]);
    assert_eq!(again.current().map(|h| h.number), Some(3));
    assert_eq!(again.total(), 2);
    assert!(again.summary().contains("#2: ya está refinada"));
}
