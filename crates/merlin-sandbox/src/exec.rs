//! Ejecución de un proceso ya envuelto por el backend: captura acotada,
//! timeout y muerte del grupo de procesos entero.

use futures_channel::oneshot;
use merlin_ports::{ExecOutput, PortError};
use rustix::process::{Pid, Signal, kill_process_group};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

/// Mata el grupo del proceso si el futuro se descarta antes de terminar.
struct KillOnDrop(Option<Pid>);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            kill_group(pid);
        }
    }
}

fn kill_group(pid: Pid) {
    // ESRCH (ya no existe) es el caso normal tras terminar: no es un error.
    let _ = kill_process_group(pid, Signal::KILL);
}

/// Lanza `cmd` en su propio grupo de procesos y espera a que termine.
pub(crate) async fn run(
    mut cmd: Command,
    timeout: Duration,
    max_output: usize,
) -> Result<ExecOutput, PortError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let child = cmd
        .spawn()
        .map_err(|e| PortError::Other(format!("no se pudo lanzar el proceso: {e}")))?;
    let pid = Pid::from_child(&child);
    let mut guard = KillOnDrop(Some(pid));

    let (reply, rx) = oneshot::channel();
    thread::Builder::new()
        .name("merlin-sandbox-exec".into())
        .spawn(move || {
            let _ = reply.send(wait(child, pid, timeout, max_output));
        })
        .map_err(|e| {
            kill_group(pid);
            PortError::Other(format!("no se pudo lanzar el hilo de espera: {e}"))
        })?;
    let out = rx
        .await
        .map_err(|_| PortError::Other("el hilo de espera terminó sin respuesta".into()))?;
    guard.0 = None;
    out
}

fn wait(
    mut child: Child,
    pid: Pid,
    timeout: Duration,
    max_output: usize,
) -> Result<ExecOutput, PortError> {
    let stdout = child.stdout.take().map(|s| capture(s, max_output));
    let stderr = child.stderr.take().map(|s| capture(s, max_output));

    let (tx, rx) = mpsc::channel();
    let waiter = thread::spawn(move || {
        let _ = tx.send(child.wait());
    });
    let (status, timed_out) = match rx.recv_timeout(timeout) {
        Ok(status) => (status, false),
        Err(RecvTimeoutError::Timeout) => {
            kill_group(pid);
            (
                rx.recv()
                    .map_err(|_| PortError::Other("se perdió el estado del proceso".into()))?,
                true,
            )
        }
        Err(RecvTimeoutError::Disconnected) => {
            return Err(PortError::Other("se perdió el estado del proceso".into()));
        }
    };
    let _ = waiter.join();
    // Nietos en segundo plano siguen teniendo los pipes abiertos: sin esto, la
    // captura no termina nunca.
    kill_group(pid);
    let status =
        status.map_err(|e| PortError::Other(format!("error esperando el proceso: {e}")))?;

    let (stdout, out_cut) = join(stdout);
    let (stderr, err_cut) = join(stderr);
    Ok(ExecOutput {
        exit_code: if timed_out { None } else { status.code() },
        stdout,
        stderr,
        truncated: out_cut || err_cut,
        timed_out,
    })
}

type Capture = thread::JoinHandle<(Vec<u8>, bool)>;

/// Lee todo el stream (para no bloquear al proceso) pero guarda como mucho `max`.
fn capture(mut r: impl Read + Send + 'static, max: usize) -> Capture {
    thread::spawn(move || {
        let mut kept = Vec::new();
        let mut cut = false;
        let mut buf = [0u8; 8192];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let room = max.saturating_sub(kept.len());
                    let take = n.min(room);
                    kept.extend_from_slice(buf.get(..take).unwrap_or_default());
                    cut |= take < n;
                }
            }
        }
        (kept, cut)
    })
}

fn join(h: Option<Capture>) -> (Vec<u8>, bool) {
    h.and_then(|h| h.join().ok()).unwrap_or_default()
}
