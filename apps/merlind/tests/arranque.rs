#![allow(clippy::expect_used, clippy::panic)] // tests de integración
//! HU #46: un solo daemon por usuario que arranca solo.
//!
//! Cada test usa su propio `MERLIN_HOME` temporal, así que no toca
//! `~/.merlin` ni choca con otros tests en paralelo.

use merlin_client::{connect, connect_or_spawn, socket_path};
use merlin_protocol::wire::{ClientMsg, LOCK_FILE, ServerMsg};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;

const BIN: &str = env!("CARGO_BIN_EXE_merlind");

/// Directorio de merlin de un test; al soltarlo termina el daemon que haya.
struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        Home(tempfile::tempdir().expect("tempdir"))
    }
    fn path(&self) -> &Path {
        self.0.path()
    }
    fn pid(&self) -> Option<i32> {
        std::fs::read_to_string(self.path().join(LOCK_FILE))
            .ok()?
            .trim()
            .parse()
            .ok()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // Solo si el lock sigue tomado: un pid viejo podría ser ya de otro
        // proceso.
        let lock = std::fs::File::open(self.path().join(LOCK_FILE));
        if lock.is_ok_and(|f| f.try_lock().is_ok()) {
            return;
        }
        if let Some(pid) = self.pid().and_then(rustix::process::Pid::from_raw) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        }
    }
}

fn bin() -> PathBuf {
    PathBuf::from(BIN)
}

fn merlind(home: &Path) -> Output {
    Command::new(BIN)
        .env("MERLIN_HOME", home)
        .stdin(Stdio::null())
        .output()
        .expect("lanzar merlind")
}

fn list(client: &mut merlin_client::Client) -> ServerMsg {
    client.request(&ClientMsg::ListSessions).expect("request")
}

#[test]
fn sin_daemon_el_comando_lo_levanta_y_se_completa() {
    let home = Home::new();
    assert!(connect(home.path(), "test").expect("connect").is_none());

    let mut c = connect_or_spawn(home.path(), &bin(), "test").expect("autoarranque");
    assert!(c.server.starts_with("merlind "), "{}", c.server);
    match list(&mut c) {
        ServerMsg::Sessions {
            sessions, overview, ..
        } => {
            assert!(sessions.is_empty());
            let o = overview.expect("con el resumen del inicio");
            assert_eq!((o.max_agents, o.turns), (3, 0));
        }
        other => panic!("esperaba Sessions: {other:?}"),
    }

    // La segunda vez ya no levanta nada: conecta al mismo daemon.
    let pid = home.pid();
    assert!(pid.is_some());
    let mut again = connect_or_spawn(home.path(), &bin(), "test").expect("reconexión");
    assert!(matches!(list(&mut again), ServerMsg::Sessions { .. }));
    assert_eq!(home.pid(), pid);
}

#[test]
fn un_segundo_daemon_termina_con_mensaje_y_el_primero_sigue() {
    let home = Home::new();
    let mut c = connect_or_spawn(home.path(), &bin(), "test").expect("primero");
    let pid = home.pid().expect("pid del primero");

    let out = merlind(home.path());
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("ya hay un daemon corriendo"), "{err}");
    assert!(err.contains(&format!("pid {pid}")), "{err}");

    // El primero sigue intacto: misma conexión, mismo pid, mismo socket.
    assert!(matches!(list(&mut c), ServerMsg::Sessions { .. }));
    assert_eq!(home.pid(), Some(pid));
    let mut nuevo = connect(home.path(), "test")
        .expect("connect")
        .expect("vivo");
    assert!(matches!(list(&mut nuevo), ServerMsg::Sessions { .. }));
}

#[test]
fn varios_comandos_a_la_vez_dejan_un_solo_daemon() {
    let home = Home::new();
    let dir = home.path().to_owned();
    let hilos: Vec<_> = (0..6)
        .map(|_| {
            let dir = dir.clone();
            thread::spawn(move || {
                let mut c = connect_or_spawn(&dir, &bin(), "test").expect("conecta");
                matches!(list(&mut c), ServerMsg::Sessions { .. })
            })
        })
        .collect();
    for h in hilos {
        assert!(h.join().expect("hilo"));
    }
    // Un solo dueño del lock, y ese es quien responde.
    let pid = home.pid().expect("pid");
    let out = merlind(home.path());
    assert!(String::from_utf8_lossy(&out.stderr).contains(&format!("pid {pid}")));
}

#[test]
fn el_socket_tiene_permisos_0600() {
    let home = Home::new();
    let _c = connect_or_spawn(home.path(), &bin(), "test").expect("arranque");
    let mode = std::fs::metadata(socket_path(home.path()))
        .expect("socket")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    let dir = std::fs::metadata(home.path())
        .expect("dir")
        .permissions()
        .mode();
    assert_eq!(dir & 0o777, 0o700, "{dir:o}");
}

#[test]
fn un_socket_huerfano_se_reemplaza_sin_intervencion() {
    let home = Home::new();
    // Un daemon muerto deja el archivo del socket, pero nadie escucha.
    drop(std::os::unix::net::UnixListener::bind(socket_path(home.path())).expect("bind"));
    assert!(socket_path(home.path()).exists());

    let mut c = connect_or_spawn(home.path(), &bin(), "test").unwrap_or_else(|e| {
        // Si falla, lo que dijo el daemon explica por qué.
        let log = std::fs::read_to_string(home.path().join(merlin_client::DAEMON_LOG));
        panic!("reemplaza: {e}\nlog del daemon: {log:?}")
    });
    assert!(matches!(list(&mut c), ServerMsg::Sessions { .. }));
}

#[test]
fn un_socket_que_responde_no_se_quita_aunque_nadie_tenga_el_lock() {
    // #214: dos merlind vivos sobre el mismo home. Si el lock no protege
    // (se borró el archivo, por ejemplo), el socket vivo frena al segundo.
    let home = Home::new();
    let vivo = std::os::unix::net::UnixListener::bind(socket_path(home.path())).expect("bind");
    let out = merlind(home.path());
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("ya hay un daemon escuchando"), "{err}");
    // El socket sigue siendo del primero.
    let _c = std::os::unix::net::UnixStream::connect(socket_path(home.path())).expect("connect");
    assert!(vivo.accept().is_ok());
}

#[test]
fn un_archivo_que_no_es_socket_no_se_borra() {
    let home = Home::new();
    std::fs::write(socket_path(home.path()), b"mio").expect("write");
    let out = merlind(home.path());
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no es un socket"));
    assert_eq!(
        std::fs::read(socket_path(home.path())).expect("read"),
        b"mio"
    );
}

#[test]
fn al_terminar_con_sigterm_quita_el_socket() {
    let home = Home::new();
    let _c = connect_or_spawn(home.path(), &bin(), "test").expect("arranque");
    let pid = rustix::process::Pid::from_raw(home.pid().expect("pid")).expect("pid > 0");
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).expect("kill");
    let sock = socket_path(home.path());
    for _ in 0..200 {
        if !sock.exists() {
            return;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("el socket sigue en {}", sock.display());
}

#[test]
fn cliente_de_otra_version_recibe_incompatible() {
    use merlin_protocol::wire::{Codec, read_frame, write_frame};
    let home = Home::new();
    let _c = connect_or_spawn(home.path(), &bin(), "test").expect("arranque");
    let mut s = std::os::unix::net::UnixStream::connect(socket_path(home.path())).expect("conn");
    let hello = ClientMsg::Hello {
        protocol: 99,
        client: "futuro".into(),
    };
    write_frame(Codec::Json, &mut s, &hello).expect("write");
    let got: ServerMsg = read_frame(Codec::Json, &mut s)
        .expect("read")
        .expect("frame");
    assert!(matches!(got, ServerMsg::Incompatible { protocol: 1 }));
    // Y cierra la conexión.
    assert!(
        read_frame::<_, ServerMsg>(Codec::Json, &mut s)
            .expect("eof")
            .is_none()
    );
}
