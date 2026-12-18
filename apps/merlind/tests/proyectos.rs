#![allow(clippy::expect_used, clippy::panic)] // tests de integración

//! HU #54: el daemon recuerda los proyectos, solos al abrir una sesión en
//! un repo o a mano.

mod common;

use common::Daemon;
use merlin_client::Client;
use merlin_domain::Project;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlind::Limits;
use std::path::{Path, PathBuf};

/// Un repo de mentira (basta la carpeta `.git`) con una subcarpeta.
fn repo(parent: &Path, name: &str) -> PathBuf {
    let root = parent.join(name);
    std::fs::create_dir_all(root.join(".git")).expect("git");
    std::fs::create_dir_all(root.join("src")).expect("src");
    root.canonicalize().expect("canon")
}

fn add(c: &mut Client, path: &Path) -> ServerMsg {
    c.request(&ClientMsg::AddProject {
        path: path.display().to_string(),
    })
    .expect("add")
}

fn list(c: &mut Client) -> Vec<Project> {
    match c.request(&ClientMsg::ListProjects).expect("list") {
        ServerMsg::Projects { projects } => projects,
        other => panic!("esperaba Projects: {other:?}"),
    }
}

#[test]
fn add_registra_la_raiz_del_repo_y_no_duplica() {
    let d = Daemon::start(1, Limits::default());
    let dir = tempfile::tempdir().expect("tmp");
    let root = repo(dir.path(), "pagos");
    let mut c = d.client();

    // Desde una subcarpeta se registra la raíz.
    let ServerMsg::ProjectAdded { project, new } = add(&mut c, &root.join("src")) else {
        panic!("esperaba ProjectAdded");
    };
    assert!(new);
    assert_eq!(project.name, "pagos");
    assert_eq!(project.root, root.display().to_string());

    let ServerMsg::ProjectAdded { new, .. } = add(&mut c, &root) else {
        panic!("esperaba ProjectAdded");
    };
    assert!(!new, "la segunda vez no es nuevo");
    assert_eq!(list(&mut c).len(), 1);
}

#[test]
fn una_ruta_que_no_es_repo_falla_con_un_mensaje_claro() {
    let d = Daemon::start(1, Limits::default());
    let dir = tempfile::tempdir().expect("tmp");
    let mut c = d.client();
    match add(&mut c, dir.path()) {
        ServerMsg::Error { message } => {
            assert!(message.contains("no es un repo git"), "{message}");
        }
        other => panic!("esperaba Error: {other:?}"),
    }
    match add(&mut c, &dir.path().join("no-existe")) {
        ServerMsg::Error { message } => assert!(message.contains("no-existe"), "{message}"),
        other => panic!("esperaba Error: {other:?}"),
    }
    assert!(list(&mut c).is_empty());
}

#[test]
fn abrir_una_sesion_en_un_repo_lo_registra_y_la_etiqueta() {
    let d = Daemon::start(1, Limits::default());
    let dir = tempfile::tempdir().expect("tmp");
    let root = repo(dir.path(), "api");
    let mut c = d.client();
    let open = |c: &mut Client, workspace: &Path, project: Option<&str>| {
        let msg = ClientMsg::NewSession {
            workspace: workspace.display().to_string(),
            model: None,
            project: project.map(Into::into),
            task: None,
            issue: None,
            refine: None,
        };
        match c.request(&msg).expect("new session") {
            ServerMsg::SessionCreated { session } => session,
            other => panic!("esperaba SessionCreated: {other:?}"),
        }
    };
    let a = open(&mut c, &root.join("src"), None);
    // Fuera de un repo, sesión suelta.
    let suelta = open(&mut c, dir.path(), None);
    // Con proyecto explícito, manda el que se pidió.
    let b = open(&mut c, &root, Some("otro-nombre"));

    let names: Vec<String> = list(&mut c).into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["api"]);
    let ServerMsg::Sessions { sessions, .. } = c.request(&ClientMsg::ListSessions).expect("ls")
    else {
        panic!("esperaba Sessions");
    };
    let project_of = |id| {
        sessions
            .iter()
            .find(|s| s.session == id)
            .and_then(|s| s.project.clone())
    };
    assert_eq!(project_of(a).as_deref(), Some("api"));
    assert_eq!(project_of(suelta), None);
    assert_eq!(project_of(b).as_deref(), Some("otro-nombre"));
}

#[test]
fn rm_quita_el_proyecto_pero_no_sus_sesiones() {
    let d = Daemon::start(1, Limits::default());
    let dir = tempfile::tempdir().expect("tmp");
    let root = repo(dir.path(), "pagos");
    let mut c = d.client();
    let msg = ClientMsg::NewSession {
        workspace: root.display().to_string(),
        model: None,
        project: None,
        task: None,
        issue: None,
        refine: None,
    };
    let ServerMsg::SessionCreated { session } = c.request(&msg).expect("new") else {
        panic!("esperaba SessionCreated");
    };

    let reply = c
        .request(&ClientMsg::RemoveProject {
            name: "pagos".into(),
        })
        .expect("rm");
    assert_eq!(
        reply,
        ServerMsg::ProjectRemoved {
            name: "pagos".into()
        }
    );
    assert!(list(&mut c).is_empty());
    let ServerMsg::Sessions { sessions, .. } = c.request(&ClientMsg::ListSessions).expect("ls")
    else {
        panic!("esperaba Sessions");
    };
    let s = sessions
        .iter()
        .find(|s| s.session == session)
        .expect("sigue");
    assert_eq!(s.project.as_deref(), Some("pagos"));

    match c
        .request(&ClientMsg::RemoveProject {
            name: "pagos".into(),
        })
        .expect("rm")
    {
        ServerMsg::Error { message } => {
            assert!(
                message.contains("no hay un proyecto llamado pagos"),
                "{message}"
            );
        }
        other => panic!("esperaba Error: {other:?}"),
    }
}

#[test]
fn dos_repos_con_el_mismo_nombre_no_chocan() {
    let d = Daemon::start(1, Limits::default());
    let dir = tempfile::tempdir().expect("tmp");
    let a = repo(&dir.path().join("trabajo"), "pagos");
    let b = repo(&dir.path().join("personal"), "pagos");
    let mut c = d.client();
    add(&mut c, &a);
    add(&mut c, &b);
    let all = list(&mut c);
    let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["pagos", "pagos-2"]);
    assert_eq!(all[1].root, b.display().to_string());
}
