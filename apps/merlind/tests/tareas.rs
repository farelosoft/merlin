#![allow(clippy::expect_used, clippy::panic)] // tests de integración

//! HU #273 y #274: la tarea de un issue agrupa sus sesiones y se retoma
//! tras reiniciar el daemon, sin la conversación vieja.

mod common;

use common::{Daemon, ISSUE, REPITE, SIN_REFINAR, Seen, read_turn, subscribe};
use merlin_client::Client;
use merlin_domain::{SessionId, TaskState, TaskStatus};
use merlin_protocol::Event;
use merlin_protocol::wire::{ClientMsg, ServerMsg, TaskInfo};
use merlind::Limits;

const TASK: &str = "farelosoft/merlin#7";

fn created(c: &mut Client, msg: &ClientMsg) -> SessionId {
    match c.request(msg).expect("pedido") {
        ServerMsg::SessionCreated { session } => session,
        other => panic!("esperaba SessionCreated: {other:?}"),
    }
}

fn from_issue(d: &Daemon, c: &mut Client, issue: u64) -> SessionId {
    created(
        c,
        &ClientMsg::NewSession {
            workspace: d.home.path().display().to_string(),
            model: None,
            project: None,
            task: None,
            issue: Some(issue),
            refine: None,
        },
    )
}

fn resume(c: &mut Client) -> ServerMsg {
    c.request(&ClientMsg::OpenTask { task: TASK.into() })
        .expect("pedido")
}

fn tasks(d: &Daemon) -> Vec<TaskInfo> {
    match d.client().request(&ClientMsg::ListSessions).expect("ls") {
        ServerMsg::Sessions { tasks, .. } => tasks,
        other => panic!("esperaba Sessions: {other:?}"),
    }
}

fn turn(d: &Daemon, c: &mut Client, session: SessionId, text: Option<&str>) -> Seen {
    if let Some(text) = text {
        c.send(&ClientMsg::SendMessage {
            session,
            text: text.into(),
        })
        .expect("send");
    }
    d.open_gate(1);
    let mut seen = Seen::default();
    read_turn(c, &mut seen);
    seen
}

#[test]
fn el_mismo_issue_es_la_misma_tarea() {
    let d = Daemon::start(1, Limits::default());
    let mut c = d.client();
    let s = from_issue(&d, &mut c, ISSUE);
    subscribe(&mut c, s, 0);
    turn(&d, &mut c, s, None);
    let t = tasks(&d);
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].task.id, TASK);
    assert_eq!(t[0].task.branch, "yo/feat/7-hu-exportar-a-csv");
    assert_eq!(
        (t[0].status, t[0].session, t[0].sessions),
        (TaskStatus::Active, Some(s), 1)
    );
    // Otra vez el issue: la sesión viva, no otra.
    assert_eq!(from_issue(&d, &mut d.client(), ISSUE), s);
    // Otro issue, otra tarea.
    from_issue(&d, &mut d.client(), SIN_REFINAR);
    assert_eq!(tasks(&d).len(), 2);

    // La persona la cierra; volver al issue la reabre.
    let mut other = d.client();
    other
        .send(&ClientMsg::SetTaskState {
            task: TASK.into(),
            state: TaskState::Done,
        })
        .expect("send");
    let status = |d: &Daemon| {
        tasks(d)
            .into_iter()
            .find(|t| t.task.id == TASK)
            .map(|t| t.status)
    };
    // El comando no responde: la lista por la misma conexión llega después.
    other.request(&ClientMsg::ListSessions).expect("ls");
    assert_eq!(status(&d), Some(TaskStatus::Done));
    assert_eq!(from_issue(&d, &mut d.client(), ISSUE), s);
    assert_eq!(status(&d), Some(TaskStatus::Active));
}

#[test]
fn tras_reiniciar_se_retoma_sabiendo_en_que_iba() {
    let d = Daemon::start(1, Limits::default());
    let mut c = d.client();
    let old = from_issue(&d, &mut c, ISSUE);
    subscribe(&mut c, old, 0);
    turn(&d, &mut c, old, None);
    turn(&d, &mut c, old, Some("charla vieja"));
    // Un turno cortado a la mitad: el daemon se apaga con él abierto.
    c.send(&ClientMsg::SendMessage {
        session: old,
        text: "sigue".into(),
    })
    .expect("send");
    drop(c);
    let d = d.restart();
    assert_eq!(tasks(&d)[0].status, TaskStatus::Paused);

    let mut c = d.client();
    let ServerMsg::SessionCreated { session: new } = resume(&mut c) else {
        panic!("esperaba SessionCreated");
    };
    assert_ne!(new, old);
    subscribe(&mut c, new, 0);
    let seen = turn(&d, &mut c, new, Some(REPITE));
    let got = seen
        .decoded
        .iter()
        .find_map(|e| match e {
            Event::ModelResponded { content, .. } => Some(format!("{content:?}")),
            _ => None,
        })
        .expect("respuesta");
    for want in [
        "Retomas una tarea",
        "Trabaja en el issue #7",
        "yo/feat/7-hu-exportar-a-csv",
        REPITE,
    ] {
        assert!(got.contains(want), "{want}: {got}");
    }
    assert!(!got.contains("charla vieja"), "{got}");
    // Los criterios siguen acordados: no vuelve a Definir.
    assert!(seen.events.iter().any(|(_, k)| k == "CriteriaAgreed"));
    assert!(!got.contains("fase Definir"), "{got}");

    let t = &tasks(&d)[0];
    assert_eq!(
        (t.status, t.session, t.sessions),
        (TaskStatus::Active, Some(new), 2)
    );
    // Retomarla otra vez con el agente vivo da la misma sesión.
    assert!(matches!(resume(&mut c), ServerMsg::SessionCreated { session } if session == new));
}

#[test]
fn en_otra_rama_con_cambios_no_la_retoma_y_dice_por_que() {
    let d = Daemon::start(1, Limits::default());
    let mut c = d.client();
    let s = from_issue(&d, &mut c, ISSUE);
    subscribe(&mut c, s, 0);
    turn(&d, &mut c, s, None);
    drop(c);
    let d = d.restart();
    *d.tree.dirty.lock().expect("lock") = vec!["a.rs".into()];
    // En su rama, los cambios son de la tarea: se puede.
    *d.tree.current.lock().expect("lock") = "main".into();
    match resume(&mut d.client()) {
        ServerMsg::Error { message } => {
            assert!(
                message.contains("a.rs") && message.contains("otra rama"),
                "{message}"
            );
        }
        other => panic!("esperaba un error: {other:?}"),
    }
    assert_eq!(tasks(&d)[0].status, TaskStatus::Paused);
    *d.tree.current.lock().expect("lock") = "yo/feat/7-hu-exportar-a-csv".into();
    assert!(matches!(
        resume(&mut d.client()),
        ServerMsg::SessionCreated { .. }
    ));
}
