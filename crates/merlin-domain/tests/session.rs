#![allow(clippy::expect_used)] // tests de integración: expect con mensaje es lo idiomático

use merlin_domain::*;

fn sid() -> SessionId {
    "01JF0000000000000000000000".parse().expect("ulid válido")
}
fn write_req<'a>(paths: &'a [&'a str]) -> ToolRequest<'a> {
    ToolRequest {
        tool: "fs.edit",
        class: PermissionClass::Write,
        paths,
        granted: false,
    }
}
fn read_req() -> ToolRequest<'static> {
    ToolRequest {
        tool: "fs.read",
        class: PermissionClass::Read,
        paths: &[],
        granted: false,
    }
}

#[test]
fn solo_un_turno_abierto() {
    let mut s = Session::new(sid());
    let t1 = s.start_turn(10).expect("abre");
    assert_eq!(s.start_turn(10), Err(DomainError::TurnAlreadyOpen(t1)));
    s.open_turn_mut()
        .expect("abierto")
        .finish()
        .expect("termina");
    let t2 = s.start_turn(10).expect("abre otro");
    assert_eq!((t1.get(), t2.get()), (1, 2));
}

#[test]
fn nada_corre_sin_aprobacion() {
    let p = PermissionPolicy::default();
    let mut s = Session::new(sid());
    s.start_turn(10).expect("abre");
    let (id, d) = s
        .propose_tool(&p, &write_req(&["src/a.rs"]), "{}".into())
        .expect("propone");
    assert_eq!(d, Decision::Ask);
    let t = s.open_turn_mut().expect("abierto");
    assert_eq!(t.phase(), Some(TurnPhase::AwaitingApproval));
    assert!(matches!(
        t.start_call(id),
        Err(DomainError::InvalidToolTransition { .. })
    ));
    t.resolve_approval(id, true).expect("aprueba");
    assert_eq!(t.phase(), Some(TurnPhase::Running));
    t.start_call(id).expect("corre");
    t.finish_call(id, Ok(())).expect("termina");
    assert_eq!(*t.call(id).expect("existe").state(), ToolCallState::Done);
}

#[test]
fn denegada_no_corre_nunca() {
    let p = PermissionPolicy::new(vec![Rule {
        class: None,
        tool: None,
        path: Some(PathPattern::new(".env")),
        decision: Decision::Deny,
    }]);
    let mut s = Session::new(sid());
    s.start_turn(10).expect("abre");
    let (id, d) = s
        .propose_tool(&p, &write_req(&[".env"]), "{}".into())
        .expect("propone");
    assert_eq!(d, Decision::Deny);
    let t = s.open_turn_mut().expect("abierto");
    assert!(t.start_call(id).is_err());
    assert!(
        t.resolve_approval(id, true).is_err(),
        "no se puede aprobar lo que la política negó"
    );
    t.finish().expect("una denegada cuenta como terminada");
}

#[test]
fn read_se_aprueba_por_politica() {
    let mut s = Session::new(sid());
    s.start_turn(10).expect("abre");
    let (id, _) = s
        .propose_tool(&PermissionPolicy::default(), &read_req(), "{}".into())
        .expect("propone");
    let t = s.open_turn_mut().expect("abierto");
    assert_eq!(
        *t.call(id).expect("existe").state(),
        ToolCallState::Approved(ApprovedBy::Policy)
    );
    t.start_call(id).expect("corre directo");
}

#[test]
fn ids_de_tool_call_son_unicos_en_la_sesion() {
    let p = PermissionPolicy::default();
    let mut s = Session::new(sid());
    s.start_turn(10).expect("abre");
    let (a, _) = s.propose_tool(&p, &read_req(), "{}".into()).expect("a");
    s.open_turn_mut()
        .expect("abierto")
        .cancel()
        .expect("cancela");
    s.start_turn(10).expect("abre");
    let (b, _) = s.propose_tool(&p, &read_req(), "{}".into()).expect("b");
    assert_ne!(a, b);
}

#[test]
fn proponer_sin_turno_falla_y_no_consume_id() {
    let p = PermissionPolicy::default();
    let mut s = Session::new(sid());
    assert_eq!(
        s.propose_tool(&p, &read_req(), "{}".into()),
        Err(DomainError::NoOpenTurn)
    );
    s.start_turn(10).expect("abre");
    let (id, _) = s
        .propose_tool(&p, &read_req(), "{}".into())
        .expect("propone");
    assert_eq!(id.get(), 1);
}

#[test]
fn limite_de_pasos_falla_el_turno() {
    let mut s = Session::new(sid());
    s.start_turn(2).expect("abre");
    let t = s.open_turn_mut().expect("abierto");
    assert_eq!(t.begin_step(), Ok(1));
    assert_eq!(t.begin_step(), Ok(2));
    assert_eq!(t.begin_step(), Err(DomainError::StepLimit(2)));
    assert_eq!(*t.state(), TurnState::Failed(TurnFailure::StepLimit));
    assert!(s.open_turn().is_none());
}

#[test]
fn cancelar_deja_lo_pendiente_en_failed_cancelled() {
    let p = PermissionPolicy::default();
    let mut s = Session::new(sid());
    s.start_turn(10).expect("abre");
    let (running, _) = s.propose_tool(&p, &read_req(), "{}".into()).expect("r");
    let (waiting, _) = s
        .propose_tool(&p, &write_req(&["a"]), "{}".into())
        .expect("w");
    let (done, _) = s.propose_tool(&p, &read_req(), "{}".into()).expect("d");
    let t = s.open_turn_mut().expect("abierto");
    t.start_call(running).expect("corre");
    t.start_call(done).expect("corre");
    t.finish_call(done, Ok(())).expect("termina");
    t.cancel().expect("cancela");
    let cancelled = ToolCallState::Failed(ToolFailure::Cancelled);
    assert_eq!(*t.call(running).expect("r").state(), cancelled);
    assert_eq!(*t.call(waiting).expect("w").state(), cancelled);
    assert_eq!(*t.call(done).expect("d").state(), ToolCallState::Done);
    assert_eq!(*t.state(), TurnState::Cancelled);
    assert_eq!(t.phase(), None);
}

#[test]
fn no_termina_con_tool_calls_pendientes() {
    let mut s = Session::new(sid());
    s.start_turn(10).expect("abre");
    let (id, _) = s
        .propose_tool(&PermissionPolicy::default(), &read_req(), "{}".into())
        .expect("p");
    let t = s.open_turn_mut().expect("abierto");
    assert_eq!(t.finish(), Err(DomainError::PendingToolCalls(1)));
    t.start_call(id).expect("corre");
    t.finish_call(id, Err("exit 1".into())).expect("falla");
    t.finish().expect("ahora sí");
}

#[test]
fn turno_cerrado_rechaza_operaciones() {
    let mut s = Session::new(sid());
    s.start_turn(10).expect("abre");
    let t = s.open_turn_mut().expect("abierto");
    t.finish().expect("termina");
    let id = t.id;
    assert_eq!(t.begin_step(), Err(DomainError::TurnClosed(id)));
    assert_eq!(t.cancel(), Err(DomainError::TurnClosed(id)));
}

#[test]
fn sesion_serializa_ida_y_vuelta() {
    let mut s = Session::new(sid());
    s.start_turn(10).expect("abre");
    s.propose_tool(
        &PermissionPolicy::default(),
        &write_req(&["a"]),
        r#"{"path":"a"}"#.into(),
    )
    .expect("p");
    let json = serde_json::to_string(&s).expect("serializa");
    let back: Session = serde_json::from_str(&json).expect("deserializa");
    assert_eq!(s, back);
}

#[test]
fn en_pausa_no_da_otro_paso_hasta_reanudar() {
    let mut s = Session::new(sid());
    let id = s.start_turn(10).expect("turno");
    let t = s.open_turn_mut().expect("abierto");
    t.begin_step().expect("paso");
    t.pause().expect("pausa");
    assert_eq!(t.phase(), Some(TurnPhase::Paused));
    assert_eq!(t.begin_step(), Err(DomainError::TurnPaused(id)));
    t.resume().expect("sigue");
    assert_eq!(t.begin_step(), Ok(2));
    // Terminar en pausa vale, y la pausa se va con el turno.
    t.pause().expect("pausa");
    t.finish().expect("termina");
    assert_eq!(t.phase(), None);
    assert!(t.pause().is_err());
}
