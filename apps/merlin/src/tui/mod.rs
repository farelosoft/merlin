//! `merlin`: la TUI. Un cliente más del daemon, sin estado propio: abre (o
//! crea) una sesión, se suscribe desde el offset 0 y dibuja lo que llega.
//!
//! ```text
//! hilo teclado ─┐
//!               ├─► canal ─► bucle: aplica todo lo pendiente, dibuja una vez
//! hilo socket ──┘                 └─► ClientTx (SendMessage, Subscribe…)
//! ```
//!
//! El bucle duerme en el canal: sin teclas ni eventos no gasta CPU, y una
//! ráfaga de deltas se junta en un solo cuadro.

mod app;
mod render;
mod transcript;

use crate::args::TuiOpts;
use crate::config;
use anyhow::{Context, Result, bail};
use app::{Action, App};
use merlin_client::{Client, ClientRx, ClientTx};
use merlin_domain::SessionId;
use merlin_ports::Offset;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use ratatui::crossterm::event::{self, DisableBracketedPaste, EnableBracketedPaste, Event};
use ratatui::crossterm::execute;
use std::path::Path;
use std::process::ExitCode;
use std::sync::mpsc;

/// Cada cuánto avanza el reloj del turno en pantalla.
const TICK: std::time::Duration = std::time::Duration::from_secs(1);

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

enum Input {
    Term(Event),
    Server(ServerMsg),
    /// La conexión con el daemon se cortó.
    Gone(String),
}

pub fn tui(opts: TuiOpts) -> Result<ExitCode> {
    let home = config::merlin_dir()?;
    let mut client = merlin_client::connect_or_spawn(&home, &merlin_client::daemon_bin(), "tui")?;
    let session = match opts.session {
        Some(s) => existing(&mut client, s)?,
        None => {
            let workspace = std::env::current_dir()
                .and_then(|d| d.canonicalize())
                .context("directorio actual")?;
            create(&mut client, &workspace, opts.model)?
        }
    };
    client.send(&ClientMsg::Subscribe {
        session,
        from: Offset(0),
    })?;
    let (tx, rx) = client.split()?;
    run(App::new(session), tx, rx)?;
    Ok(ExitCode::SUCCESS)
}

fn create(client: &mut Client, workspace: &Path, model: Option<String>) -> Result<SessionId> {
    let msg = ClientMsg::NewSession {
        workspace: workspace.display().to_string(),
        model,
        project: None,
        task: None,
    };
    match client.request(&msg)? {
        ServerMsg::SessionCreated { session } => Ok(session),
        ServerMsg::Error { message } => bail!("el daemon no pudo crear la sesión: {message}"),
        other => bail!("respuesta inesperada del daemon: {other:?}"),
    }
}

/// Comprueba que la sesión exista: suscribirse a una desconocida no da error,
/// solo una pantalla vacía.
fn existing(client: &mut Client, session: SessionId) -> Result<SessionId> {
    match client.request(&ClientMsg::ListSessions)? {
        ServerMsg::Sessions { sessions } if sessions.iter().any(|s| s.session == session) => {
            Ok(session)
        }
        ServerMsg::Sessions { .. } => {
            bail!("no existe la sesión {session} (ver `merlin sessions`)")
        }
        ServerMsg::Error { message } => bail!("el daemon respondió: {message}"),
        other => bail!("respuesta inesperada del daemon: {other:?}"),
    }
}

fn run(mut app: App, mut tx: ClientTx, mut rx: ClientRx) -> Result<()> {
    let (input, inbox) = mpsc::channel();

    let to_loop = input.clone();
    std::thread::spawn(move || {
        loop {
            match rx.recv() {
                Ok(m) => {
                    if to_loop.send(Input::Server(m)).is_err() {
                        return;
                    }
                }
                Err(e) => {
                    let _ = to_loop.send(Input::Gone(e.to_string()));
                    return;
                }
            }
        }
    });
    // Al salir, este hilo queda bloqueado leyendo el teclado; termina con
    // el proceso.
    std::thread::spawn(move || {
        while let Ok(ev) = event::read() {
            if input.send(Input::Term(ev)).is_err() {
                return;
            }
        }
    });

    let mut terminal = ratatui::try_init().context("abriendo la terminal")?;
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    let res = (|| -> Result<()> {
        app.tick(now_ms());
        terminal.draw(|f| app.draw(f))?;
        loop {
            // Con un turno en curso se redibuja cada segundo para que avance
            // su reloj; sin turno, se duerme hasta que pase algo.
            let first = if app.transcript.running {
                match inbox.recv_timeout(TICK) {
                    Ok(m) => Some(m),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                }
            } else {
                match inbox.recv() {
                    Ok(m) => Some(m),
                    Err(_) => return Ok(()),
                }
            };
            let mut next = first;
            while let Some(m) = next {
                if handle(&mut app, &mut tx, m) {
                    return Ok(());
                }
                next = inbox.try_recv().ok();
            }
            app.tick(now_ms());
            terminal.draw(|f| app.draw(f))?;
        }
    })();
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    // Salir no cancela nada: el turno sigue en el daemon.
    tx.close();
    res
}

/// Aplica una entrada; `true` si hay que salir.
fn handle(app: &mut App, tx: &mut ClientTx, m: Input) -> bool {
    let out = match m {
        Input::Term(Event::Key(k)) => match app.on_key(k) {
            Some(Action::Quit) => return true,
            Some(Action::Send(msg)) => Some(msg),
            None => None,
        },
        Input::Term(Event::Paste(s)) => {
            app.on_paste(&s);
            None
        }
        Input::Term(_) => None,
        Input::Server(msg) => app.on_server(msg),
        Input::Gone(e) => {
            app.conn = app::Conn::Disconnected;
            app.notify(format!("sin conexión con el daemon: {e}"));
            None
        }
    };
    if let Some(msg) = out
        && let Err(e) = tx.send(&msg)
    {
        app.notify(format!("no se pudo mandar: {e}"));
    }
    false
}

#[cfg(test)]
mod tests;
