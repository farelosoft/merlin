//! `merlin`: CLI + TUI. En M0 solo responde `--version`, para que el CI mida
//! desde ya el tamaño del binario y el tiempo de arranque.

use std::io::Write;
use std::process::ExitCode;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    let arg = std::env::args().nth(1);
    let mut out = std::io::stdout().lock();
    let res = match arg.as_deref() {
        Some("--version" | "-V") => writeln!(out, "merlin {VERSION}"),
        _ => {
            let mut err = std::io::stderr().lock();
            let _ = writeln!(err, "uso: merlin --version");
            return ExitCode::from(2);
        }
    };
    // Una tubería cerrada (`merlin --version | head -0`) no es un error del usuario.
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
