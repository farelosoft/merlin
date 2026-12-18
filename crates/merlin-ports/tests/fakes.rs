#![allow(clippy::expect_used)] // tests de integración

use merlin_domain::Usage;
use merlin_ports::fakes::*;
use merlin_ports::*;
use pollster::block_on;

fn assert_send<T: Send>(_: &T) {}

#[test]
fn mem_event_store_cumple_el_contrato() {
    let store = MemEventStore::default();
    block_on(contract::event_store(&store)).expect("contrato de EventStore");
}

#[test]
fn mem_artifact_store_cumple_el_contrato() {
    block_on(contract::artifact_store(&MemArtifactStore::default()))
        .expect("contrato de ArtifactStore");
}

#[test]
fn los_futures_de_los_puertos_son_send() {
    // El núcleo los lanza en tokio multi-hilo: si dejan de ser Send, esto no compila.
    let store = MemEventStore::default();
    let f = store.read(merlin_domain::SessionId::from_u128(1), Offset(1), 1);
    assert_send(&f);
    let model = ScriptedModel::new([]);
    let mut sink: Vec<String> = Vec::new();
    let req = request();
    let f = model.complete(&req, &mut sink);
    assert_send(&f);
}

fn request() -> ModelRequest {
    ModelRequest {
        model: "m".into(),
        system: vec![Block {
            text: "sys".into(),
            cache: true,
        }],
        tools: vec![],
        messages: vec![Message {
            role: Role::User,
            content: vec![Content::Text {
                text: "hola".into(),
                signature: None,
            }],
        }],
        max_tokens: 100,
        thinking_tokens: None,
    }
}

#[test]
fn scripted_model_emite_deltas_y_registra_peticiones() {
    let resp = ModelResponse {
        content: vec![
            Content::Thinking {
                text: "necesito leer".into(),
                signature: Some("firma".into()),
            },
            Content::Text {
                text: "leo el archivo".into(),
                signature: None,
            },
            Content::ToolUse {
                id: "tu1".into(),
                name: "fs.read".into(),
                input_json: "{}".into(),
                signature: None,
            },
        ],
        stop: StopReason::ToolUse,
        usage: Usage {
            input: 10,
            output: 5,
            ..Usage::default()
        },
    };
    let model = ScriptedModel::new([
        Ok(resp.clone()),
        Err(PortError::RateLimited { retry_after_ms: 50 }),
    ]);
    let mut sink: Vec<String> = Vec::new();
    let got = block_on(model.complete(&request(), &mut sink)).expect("primera respuesta");
    assert_eq!(got, resp);
    assert_eq!(
        sink,
        [
            "thinking:necesito leer",
            "text:leo el archivo",
            "tool:tu1:fs.read"
        ]
    );
    let err = block_on(model.complete(&request(), &mut sink)).expect_err("segunda falla");
    assert!(err.is_retryable());
    assert!(
        block_on(model.complete(&request(), &mut sink)).is_err(),
        "guion agotado"
    );
    assert_eq!(model.requests().len(), 3);
}

#[test]
fn clock_e_ids_deterministas() {
    let c = StepClock::new(100, 10);
    assert_eq!((c.now(), c.now()), (UnixMillis(100), UnixMillis(110)));
    let g = SeqIdGen::default();
    assert_ne!(g.session_id(), g.session_id());
}

#[test]
fn code_host_no_duplica_prs() {
    let host = FakeCodeHost::default();
    let repo = RepoRef {
        owner: "o".into(),
        name: "r".into(),
    };
    let pr = NewPullRequest {
        head: "feat/x".into(),
        base: "main".into(),
        title: "t".into(),
        body: "b".into(),
        draft: false,
    };
    block_on(host.push(&repo, "feat/x")).expect("push");
    let opened = block_on(host.open_pull_request(&repo, &pr)).expect("abre");
    assert_eq!(
        block_on(host.find_pull_request(&repo, "feat/x")).expect("busca"),
        Some(opened)
    );
    assert!(matches!(
        block_on(host.open_pull_request(&repo, &pr)),
        Err(PortError::Invalid(_))
    ));
    assert_eq!(host.pushes(), ["feat/x"]);
}

#[test]
fn ci_cola_del_log_respeta_utf8() {
    let ci = FakeCi::default();
    ci.logs
        .lock()
        .expect("lock")
        .insert(7, "compilando… falló en ñandú".into());
    let repo = RepoRef {
        owner: "o".into(),
        name: "r".into(),
    };
    let tail = block_on(ci.failed_log(&repo, 7, 6)).expect("log");
    assert!(tail.len() <= 6 && "compilando… falló en ñandú".ends_with(&tail));
    assert!(matches!(
        block_on(ci.failed_log(&repo, 9, 10)),
        Err(PortError::NotFound(_))
    ));
    let failed = CheckRun {
        id: 1,
        name: "ci".into(),
        status: CheckStatus::Completed,
        conclusion: Some(CheckConclusion::TimedOut),
    };
    assert!(failed.is_failed());
}

#[test]
fn clases_de_permiso_las_fija_el_puerto() {
    use merlin_domain::PermissionClass;
    assert_eq!(PUSH_CLASS, PermissionClass::Write);
    assert_eq!(OPEN_PR_CLASS, PermissionClass::Write);
    assert_eq!(CI_RERUN_CLASS, PermissionClass::Write);
    assert_eq!(READ_ISSUE_CLASS, PermissionClass::Read);
}

#[test]
fn errores_reintentables() {
    assert!(PortError::Timeout(10).is_retryable());
    assert!(PortError::Unavailable("503".into()).is_retryable());
    assert!(!PortError::Unauthorized("token".into()).is_retryable());
    assert!(!PortError::Denied("/etc".into()).is_retryable());
}

#[test]
fn la_firma_se_serializa_solo_si_existe() {
    let sin = Content::Text {
        text: "a".into(),
        signature: None,
    };
    assert_eq!(
        serde_json::to_string(&sin).expect("json"),
        r#"{"type":"text","text":"a"}"#
    );
    let con: Content =
        serde_json::from_str(r#"{"type":"thinking","text":"t","signature":"s"}"#).expect("json");
    assert_eq!(
        con,
        Content::Thinking {
            text: "t".into(),
            signature: Some("s".into())
        }
    );
}

#[test]
fn el_registro_en_memoria_cumple_su_contrato() {
    block_on(contract::project_store(&MemProjectStore::default()))
        .expect("contrato de ProjectStore");
}

#[test]
fn la_config_en_memoria_cumple_su_contrato() {
    block_on(contract::config_store(&MemConfigStore::default())).expect("contrato de ConfigStore");
}

#[test]
fn fake_change_source_cumple_el_contrato() {
    let mut src = FakeChangeSource::with_diff("diff --git a/cambiado.txt b/cambiado.txt\n");
    src.snapshot.untracked.push(UntrackedFile {
        path: "nuevo.txt".into(),
        size: 2,
        bytes: Some(b"hi".to_vec()),
    });
    block_on(contract::change_source(&src)).expect("contrato de ChangeSource");
}

#[test]
fn fake_change_source_respeta_base_explicita_y_error() {
    let mut src = FakeChangeSource::with_diff("");
    src.branches.push("develop".into());
    let snap = block_on(src.snapshot(&ChangeRequest::new(Some("develop".into()), None)))
        .expect("develop existe");
    assert!(matches!(snap.base, ChangeBase::MergeBase { with, .. } if with == "develop"));
    src.error = Some(PortError::Invalid("no es un repo git".into()));
    assert!(matches!(
        block_on(src.snapshot(&ChangeRequest::new(None, None))),
        Err(PortError::Invalid(_))
    ));
}

fn repo() -> RepoRef {
    RepoRef {
        owner: "o".into(),
        name: "r".into(),
    }
}

#[test]
fn fake_code_host_cumple_el_contrato() {
    block_on(contract::code_host(
        &FakeCodeHost::default(),
        &repo(),
        "feat/x",
    ))
    .expect("contrato de CodeHost");
}

#[test]
fn fake_ci_cumple_el_contrato() {
    let ci = FakeCi::default();
    ci.checks.lock().expect("lock").insert(
        "abc".into(),
        vec![CheckRun {
            id: 3,
            name: "test".into(),
            status: CheckStatus::Completed,
            conclusion: Some(CheckConclusion::Failure),
        }],
    );
    ci.logs
        .lock()
        .expect("lock")
        .insert(3, "error: falló".into());
    block_on(contract::ci_provider(&ci, &repo(), "abc", 99)).expect("contrato de CiProvider");
}

#[test]
fn fake_issues_cumple_el_contrato() {
    let t = FakeIssues::default();
    t.issues.lock().expect("lock").insert(
        5,
        Issue {
            number: 5,
            title: "Arreglar el login".into(),
            body: String::new(),
            labels: vec![],
            open: true,
            url: "https://example.invalid/o/r/issues/5".into(),
            parent: None,
        },
    );
    t.prs.lock().expect("lock").push(6);
    block_on(contract::issue_tracker(&t, &repo(), 5, 6, 7)).expect("contrato de IssueTracker");
    if let Some(i) = t.issues.lock().expect("lock").get_mut(&5) {
        i.labels.push("refinada".into());
    }
    t.board.lock().expect("lock").insert(5, "Borrador".into());
    block_on(contract::issue_tracker_writes(&t, &repo(), 5, "Lista", 7))
        .expect("contrato de escrituras");
    let mut child = t.issues.lock().expect("lock")[&5].clone();
    child.number = 9;
    child.parent = Some(5);
    t.issues.lock().expect("lock").insert(9, child);
    block_on(contract::issue_tracker_tree(&t, &repo(), 5, 9, 7)).expect("contrato del árbol");
    assert_eq!(t.board.lock().expect("lock")[&5], "Lista");
}
