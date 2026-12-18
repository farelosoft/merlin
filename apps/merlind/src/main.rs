//! `merlind`: el daemon de merlin (ADR-0003).
//!
//! - **Uno por usuario:** un lock (`merlind.lock`, con el pid) en el
//!   directorio de merlin. El segundo daemon termina con un mensaje y el
//!   primero sigue intacto.
//! - **Socket:** `merlind.sock` con permisos `0600` dentro de un directorio
//!   `0700`. Como solo quien tiene el lock lo crea, un socket que ya existe es
//!   huérfano de un daemon muerto y se reemplaza.
//! - **Runtime:** tokio `current_thread`; el store usa sus propios hilos.
//!
//! La CLI lo levanta sola si no corre (`merlin-client`).

mod lock;

use anyhow::{Context, Result};
use std::io::Write;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const USAGE: &str = "uso: merlind [--version | --help]

Daemon de merlin. Normalmente no hace falta lanzarlo: `merlin` lo levanta
si no está corriendo. Usa $MERLIN_HOME o ~/.merlin.
";

fn main() -> ExitCode {
    let arg = std::env::args().nth(1);
    match arg.as_deref() {
        None => {}
        Some("--version" | "-V") => {
            let _ = writeln!(std::io::stdout().lock(), "merlind {VERSION}");
            return ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            let _ = write!(std::io::stdout().lock(), "{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(other) => {
            let _ = write!(
                std::io::stderr().lock(),
                "merlind: argumento desconocido: {other}\n\n{USAGE}"
            );
            return ExitCode::from(2);
        }
    }
    match run() {
        Ok(code) => code,
        Err(e) => {
            let _ = writeln!(std::io::stderr().lock(), "merlind: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode> {
    let home = merlin_protocol::wire::merlin_home().context("no se encontró el directorio home")?;
    std::fs::create_dir_all(&home).with_context(|| format!("creando {}", home.display()))?;
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("ajustando permisos de {}", home.display()))?;

    // El lock se suelta solo cuando el proceso termina, aunque muera mal.
    let _lock = match lock::acquire(&home.join(merlin_protocol::wire::LOCK_FILE))? {
        lock::Acquired::Mine(f) => f,
        lock::Acquired::Busy { pid } => {
            let who = pid.map_or_else(String::new, |p| format!(" (pid {p})"));
            let _ = writeln!(
                std::io::stderr().lock(),
                "merlind: ya hay un daemon corriendo{who} en {}; este termina y el otro sigue",
                home.display()
            );
            return Ok(ExitCode::FAILURE);
        }
    };

    let sock = home.join(merlin_protocol::wire::SOCKET_FILE);
    let listener = bind(&sock)?;
    let store = merlin_store::SqliteStore::open(&home.join("merlin.db"))
        .with_context(|| format!("abriendo {}", home.join("merlin.db").display()))?;
    let _ = writeln!(
        std::io::stderr().lock(),
        "merlind {VERSION}: escuchando en {} (pid {})",
        sock.display(),
        std::process::id()
    );

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("creando el runtime")?;
    let res = rt.block_on(async {
        let shutdown = shutdown_signal()?;
        merlind::serve(
            listener,
            store,
            merlind::NativeBackend,
            merlind::Limits::default(),
            shutdown,
        )
        .await
    });
    // Primero el socket y luego (al salir) el lock: quien llegue después ve
    // "no hay daemon" y levanta uno nuevo.
    let _ = std::fs::remove_file(&sock);
    res?;
    Ok(ExitCode::SUCCESS)
}

/// Se resuelve con SIGTERM o SIGINT. Las señales se registran antes de
/// atender a nadie, así ninguna se pierde.
fn shutdown_signal() -> std::io::Result<impl std::future::Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
        let _ = writeln!(
            std::io::stderr().lock(),
            "merlind: señal recibida, cerrando"
        );
    })
}

/// Crea el socket `0600`, reemplazando uno huérfano. Solo se llama con el
/// lock tomado, así que lo que haya en la ruta no es de un daemon vivo.
fn bind(sock: &PathBuf) -> Result<std::os::unix::net::UnixListener> {
    remove_stale(sock)?;
    let listener = std::os::unix::net::UnixListener::bind(sock)
        .with_context(|| format!("abriendo el socket {}", sock.display()))?;
    // El directorio ya es 0700, así que la ventana entre bind y chmod no
    // expone el socket a otros usuarios.
    std::fs::set_permissions(sock, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("ajustando permisos de {}", sock.display()))?;
    listener
        .set_nonblocking(true)
        .context("socket no bloqueante")?;
    Ok(listener)
}

fn remove_stale(sock: &Path) -> Result<()> {
    match std::fs::symlink_metadata(sock) {
        // Segunda defensa además del lock (#214): si alguien todavía atiende
        // el socket (el lock se borró a mano, otro binario…), no se le quita.
        Ok(m) if m.file_type().is_socket() => {
            if std::os::unix::net::UnixStream::connect(sock).is_ok() {
                anyhow::bail!(
                    "ya hay un daemon escuchando en {} aunque nadie tiene el lock; este termina y el otro sigue",
                    sock.display()
                );
            }
            std::fs::remove_file(sock)
                .with_context(|| format!("quitando el socket huérfano {}", sock.display()))
        }
        Ok(_) => anyhow::bail!(
            "{} existe y no es un socket; no se toca: muévelo a mano",
            sock.display()
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("revisando {}", sock.display())),
    }
}
