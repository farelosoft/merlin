#![allow(clippy::expect_used, clippy::panic)] // tests de integración

//! HU #51: la ventana de trabajo de una sesión sale del `merlin.toml` del
//! repo o de la configuración global, y nunca pasa la del modelo.

mod common;

use common::Daemon;
use merlin_client::Client;
use merlin_domain::SessionId;
use merlin_ports::Offset;
use merlin_protocol::Event;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use merlind::Limits;
use std::path::Path;

fn open(c: &mut Client, workspace: &Path) -> Result<SessionId, String> {
    let msg = ClientMsg::NewSession {
        workspace: workspace.display().to_string(),
        model: None,
        project: None,
        task: None,
        issue: None,
        refine: None,
    };
    match c.request(&msg).expect("new") {
        ServerMsg::SessionCreated { session } => Ok(session),
        ServerMsg::Error { message } => Err(message),
        other => panic!("{other:?}"),
    }
}

/// `(work_window, window_clamped_from)` del `SessionStarted`.
fn window(c: &mut Client, s: SessionId) -> (Option<u32>, Option<u32>) {
    c.send(&ClientMsg::Subscribe {
        session: s,
        from: Offset(0),
    })
    .expect("sub");
    loop {
        if let ServerMsg::Event(f) = c.recv().expect("recv")
            && f.session == s
            && let Ok(Event::SessionStarted {
                work_window,
                window_clamped_from,
                ..
            }) = f.event()
        {
            return (work_window, window_clamped_from);
        }
    }
}

#[test]
fn manda_el_proyecto_luego_la_global_y_nunca_mas_que_el_modelo() {
    // El modelo falso acepta 1.000.000 tokens.
    let d = Daemon::start(1, Limits::default());
    let dir = tempfile::tempdir().expect("tmp");
    let mut c = d.client();

    // Sin nada configurado: la global por defecto.
    let s = open(&mut c, dir.path()).expect("abre");
    assert_eq!(window(&mut d.client(), s), (Some(200_000), None));

    // La global cambiada.
    c.request(&ClientMsg::SetConfig {
        key: "work-window".into(),
        value: "300000".into(),
    })
    .expect("set");
    let s = open(&mut c, dir.path()).expect("abre");
    assert_eq!(window(&mut d.client(), s), (Some(300_000), None));

    // El proyecto manda.
    std::fs::write(
        dir.path().join("merlin.toml"),
        "[context]\nwork_window = 64000\n",
    )
    .expect("toml");
    let s = open(&mut c, dir.path()).expect("abre");
    assert_eq!(window(&mut d.client(), s), (Some(64_000), None));

    // Más que el modelo: se usa la del modelo y queda dicho.
    std::fs::write(
        dir.path().join("merlin.toml"),
        "[context]\nwork_window = 2000000\n",
    )
    .expect("toml");
    let s = open(&mut c, dir.path()).expect("abre");
    assert_eq!(
        window(&mut d.client(), s),
        (Some(1_000_000), Some(2_000_000))
    );

    // Un valor inválido en el repo no abre la sesión, y lo explica.
    std::fs::write(
        dir.path().join("merlin.toml"),
        "[context]\nwork_window = 5\n",
    )
    .expect("toml");
    let e = open(&mut c, dir.path()).expect_err("inválido");
    assert!(e.contains("work_window"), "{e}");
}
