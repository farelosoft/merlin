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
//!
//! Si se corta la conexión, un hilo reintenta (levantando el daemon si no
//! corre), vuelve a suscribirse desde el último offset aplicado y le pasa la
//! conexión nueva al bucle. Lo que se guardó mientras tanto llega en el
//! replay; nada se pierde ni se repite.

mod app;
mod demo;
mod detect;
mod editor;
pub mod github;
mod keys;
mod kitty;
mod manolo;
mod models;
mod options;
mod panel;
mod phrases;
mod picker;
pub mod profile;
mod render;
mod review;
mod tabs;
mod theme;
mod transcript;

use crate::args::TuiOpts;
use crate::config;
use anyhow::{Context, Result, bail};
use app::{Action, App};
use merlin_client::{Client, ClientRx, ClientTx};
use merlin_domain::{SessionId, Settings};
use merlin_ports::Offset;
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use ratatui::crossterm::event::{self, DisableBracketedPaste, EnableBracketedPaste, Event};
use ratatui::crossterm::execute;
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, mpsc};
use std::time::Duration;

/// Alto de una celda de la terminal sobre su ancho, si la terminal informa
/// su tamaño en píxeles.
pub(super) fn cell_ratio() -> Option<f64> {
    let w = ratatui::crossterm::terminal::window_size().ok()?;
    (w.width > 0 && w.height > 0 && w.columns > 0 && w.rows > 0).then(|| {
        (f64::from(w.height) / f64::from(w.rows)) / (f64::from(w.width) / f64::from(w.columns))
    })
}

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

enum Input {
    Term(Event),
    Server(ServerMsg),
    /// La conexión con el daemon se cortó.
    Gone(String),
    /// Un intento de reconectar falló; se reintenta solo.
    Retrying(String),
    Reconnected(Attached),
    /// Terminó lo que pidió el panel de GitHub.
    Github(github::Outcome),
    /// Terminó lo que pidió la sección de la convención git.
    Profile(profile::Outcome),
}

/// Primer intento de reconexión y tope de la espera entre intentos.
const RETRY_FIRST: Duration = Duration::from_millis(200);
const RETRY_MAX: Duration = Duration::from_secs(5);

/// Una conexión suscrita a la sesión, ya separada en sus dos mitades.
pub struct Attached {
    tx: ClientTx,
    rx: ClientRx,
    /// La sesión tiene agente vivo en el daemon.
    live: bool,
}

/// Cómo conseguir una conexión nueva con el daemon (levantándolo si hace
/// falta); los tests usan uno que no lanza procesos.
type Connector = Arc<dyn Fn() -> Result<Client> + Send + Sync>;

/// `merlin manolo [auto|graficos|bloques|apagado]`: la demo de Manolo.
pub fn manolo(mode: merlin_domain::settings::ManoloMode) -> Result<()> {
    demo::demo(mode)
}

pub fn tui(opts: TuiOpts) -> Result<ExitCode> {
    let home = config::merlin_dir()?;
    let connector: Connector = Arc::new(move || {
        Ok(merlin_client::connect_or_spawn(
            &home,
            &merlin_client::daemon_bin(),
            "tui",
        )?)
    });
    let mut client = connector()?;
    let session = match opts.session {
        Some(s) => s,
        None => {
            let workspace = std::env::current_dir()
                .and_then(|d| d.canonicalize())
                .context("directorio actual")?;
            create(&mut client, &workspace, opts.model)?
        }
    };
    let settings = settings(&mut client);
    let depth = theme::Depth::from_env(
        std::env::var("NO_COLOR").ok().as_deref(),
        std::env::var("COLORTERM").ok().as_deref(),
    );
    // Solo la TUI le pregunta a la terminal, una vez y solo lo que hace
    // falta: el fondo con el tema `auto`, el protocolo Kitty con Manolo
    // `auto` en una terminal que puede tenerlo.
    let env = detect::Env::from_process(depth != theme::Depth::None);
    let reply = detect::ask(
        settings.theme == merlin_domain::settings::ThemeChoice::Auto,
        settings.manolo == merlin_domain::settings::ManoloMode::Auto && env.may_have_kitty(),
    );
    let dark = theme::resolve(settings.theme, || reply.dark);
    // Para pasar a `auto` desde el panel sin volver a preguntarle a la
    // terminal (su respuesta se mezclaría con el teclado).
    let auto_dark = match settings.theme {
        merlin_domain::settings::ThemeChoice::Auto => dark,
        _ => theme::colorfgbg(std::env::var("COLORFGBG").ok().as_deref()).unwrap_or(true),
    };
    let attached = attach(client, session, Offset(0))?;
    let mut app = App::new(session);
    app.theme = theme::Theme::new(dark, depth);
    app.detail = settings.detail;
    app.auto_dark = auto_dark;
    app.manolo_mode = settings.manolo;
    // Pasar a `auto` desde el panel usa la respuesta de ahora; sin
    // preguntar por Kitty (otro modo pedido), `auto` queda en bloques.
    app.auto_manolo = detect::auto(&env, reply.kitty);
    app.tip = first_time(&config::merlin_dir()?);
    run(app, attached, connector)?;
    Ok(ExitCode::SUCCESS)
}

fn create(client: &mut Client, workspace: &Path, model: Option<String>) -> Result<SessionId> {
    let msg = ClientMsg::NewSession {
        workspace: workspace.display().to_string(),
        model,
        project: None,
        task: None,
        issue: None,
        refine: None,
    };
    match client.request(&msg)? {
        ServerMsg::SessionCreated { session } => Ok(session),
        ServerMsg::Error { message } => bail!("el daemon no pudo crear la sesión: {message}"),
        other => bail!("respuesta inesperada del daemon: {other:?}"),
    }
}

/// En macOS, la primera vez que se abre la TUI: que ⌃ es control y no ⌘.
/// Queda registrado en `~/.merlin` para no repetirlo.
fn first_time(home: &Path) -> Option<String> {
    if !keys::MAC {
        return None;
    }
    let mark = home.join("tui-intro");
    if mark.exists() {
        return None;
    }
    let _ = std::fs::write(&mark, b"");
    Some(format!("{} · ? muestra todas las teclas", keys::CTRL_NOTE))
}

/// La configuración global; si el daemon no la da, la de por defecto.
fn settings(client: &mut Client) -> Settings {
    match client.request(&ClientMsg::GetConfig) {
        Ok(ServerMsg::Config { entries }) => {
            Settings::from_pairs(entries.iter().map(|e| (e.key.as_str(), e.value.as_str())))
        }
        _ => Settings::default(),
    }
}

/// Comprueba que la sesión exista (suscribirse a una desconocida no da
/// error, solo una pantalla vacía) y dice si tiene agente vivo.
fn existing(client: &mut Client, session: SessionId) -> Result<bool> {
    match client.request(&ClientMsg::ListSessions)? {
        ServerMsg::Sessions { sessions, .. } => {
            match sessions.iter().find(|s| s.session == session) {
                Some(info) => Ok(info.live),
                None => bail!("no existe la sesión {session} (ver `merlin sessions`)"),
            }
        }
        ServerMsg::Error { message } => bail!("el daemon respondió: {message}"),
        other => bail!("respuesta inesperada del daemon: {other:?}"),
    }
}

/// Se suscribe a la sesión desde `from` (replay y luego en vivo).
fn attach(mut client: Client, session: SessionId, from: Offset) -> Result<Attached> {
    let live = existing(&mut client, session)?;
    client.send(&ClientMsg::Subscribe { session, from })?;
    // El selector de sesiones se mantiene al día solo.
    client.send(&ClientMsg::WatchSessions)?;
    client.send(&ClientMsg::ListProjects)?;
    let (tx, rx) = client.split()?;
    Ok(Attached { tx, rx, live })
}

/// Lee del daemon hasta que se corte la conexión.
fn spawn_reader(mut rx: ClientRx, input: mpsc::Sender<Input>) {
    std::thread::spawn(move || {
        loop {
            match rx.recv() {
                Ok(m) => {
                    if input.send(Input::Server(m)).is_err() {
                        return;
                    }
                }
                Err(e) => {
                    let _ = input.send(Input::Gone(e.to_string()));
                    return;
                }
            }
        }
    });
}

/// Reintenta hasta reconectar (o hasta que la TUI se cierre).
fn spawn_reconnect(
    connector: Connector,
    session: SessionId,
    from: Offset,
    input: mpsc::Sender<Input>,
) {
    std::thread::spawn(move || {
        let mut wait = RETRY_FIRST;
        loop {
            match connector().and_then(|c| attach(c, session, from)) {
                Ok(a) => {
                    let _ = input.send(Input::Reconnected(a));
                    return;
                }
                Err(e) => {
                    if input.send(Input::Retrying(format!("{e:#}"))).is_err() {
                        return;
                    }
                }
            }
            std::thread::sleep(wait);
            wait = (wait * 2).min(RETRY_MAX);
        }
    });
}

/// Pasa a otra sesión: deja la de ahora y se suscribe a la nueva desde 0.
fn switch(app: &mut App, tx: &mut ClientTx, to: SessionId) -> ClientMsg {
    let old = app.session;
    app.switch_to(to);
    let _ = tx.send(&ClientMsg::Unsubscribe { session: old });
    ClientMsg::Subscribe {
        session: to,
        from: Offset(0),
    }
}

fn run(mut app: App, attached: Attached, connector: Connector) -> Result<()> {
    let (input, inbox) = mpsc::channel();
    let Attached { mut tx, rx, live } = attached;
    app.on_attached(live);
    spawn_reader(rx, input.clone());
    let keys = input.clone();
    // Al salir, este hilo queda bloqueado leyendo el teclado; termina con
    // el proceso.
    std::thread::spawn(move || {
        while let Ok(ev) = event::read() {
            if keys.send(Input::Term(ev)).is_err() {
                return;
            }
        }
    });

    let mut terminal = ratatui::try_init().context("abriendo la terminal")?;
    let mut kitty = kitty::Kitty::new(cell_ratio());
    let mut out = std::io::stdout();
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    let res = (|| -> Result<()> {
        app.tick(now_ms());
        terminal.draw(|f| app.draw(f))?;
        kitty::Kitty::write_to(&kitty.sync(app.manolo_spot()), &mut out)?;
        loop {
            // Con un turno en curso se redibuja seguido para que avancen el
            // indicador y los relojes; con Manolo a la vista, a su ritmo; si
            // no, se duerme hasta que pase algo.
            let first = if let Some(wait) = app.wait() {
                match inbox.recv_timeout(wait) {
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
                let out = match m {
                    Input::Gone(e) => {
                        app.on_disconnected(&e);
                        let from = Offset(app.transcript.last_offset() + 1);
                        spawn_reconnect(Arc::clone(&connector), app.session, from, input.clone());
                        None
                    }
                    Input::Retrying(e) => {
                        app.notify(format!("sin daemon, reintentando: {e}"));
                        None
                    }
                    Input::Reconnected(a) => {
                        tx = a.tx;
                        app.on_attached(a.live);
                        spawn_reader(a.rx, input.clone());
                        None
                    }
                    Input::Term(Event::Key(k)) => match app.on_key(k) {
                        Some(Action::Quit) => return Ok(()),
                        Some(Action::Send(msg)) => Some(msg),
                        Some(Action::Switch(to)) => Some(switch(&mut app, &mut tx, to)),
                        None => None,
                    },
                    Input::Term(Event::Paste(s)) => {
                        app.on_paste(&s);
                        None
                    }
                    Input::Term(Event::Resize(..)) => {
                        // ratatui borra la pantalla al cambiar de tamaño.
                        kitty.forget_placement();
                        None
                    }
                    Input::Term(_) => None,
                    Input::Github(o) => {
                        app.on_github(o);
                        None
                    }
                    Input::Profile(o) => {
                        app.on_profile(o);
                        None
                    }
                    Input::Server(msg) => match app.on_server(msg) {
                        // Llegó la sesión nueva que pediste: se abre.
                        None => app.take_switch().map(|to| switch(&mut app, &mut tx, to)),
                        reply => reply,
                    },
                };
                if let Some(op) = app.take_github() {
                    let done = input.clone();
                    std::thread::spawn(move || {
                        let _ = done.send(Input::Github(crate::github::tui_op(op)));
                    });
                }
                if let Some(op) = app.take_profile() {
                    let done = input.clone();
                    std::thread::spawn(move || {
                        let _ = done.send(Input::Profile(crate::init::tui_op(op)));
                    });
                }
                if let Some(msg) = out
                    && let Err(e) = tx.send(&msg)
                {
                    app.notify(format!("no se pudo mandar: {e}"));
                }
                next = inbox.try_recv().ok();
            }
            app.tick(now_ms());
            terminal.draw(|f| app.draw(f))?;
            kitty::Kitty::write_to(&kitty.sync(app.manolo_spot()), &mut out)?;
        }
    })();
    // Al salir no quedan imágenes de Manolo en la terminal.
    let _ = kitty::Kitty::write_to(&kitty.close(), &mut out);
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    // Salir no cancela nada: el turno sigue en el daemon.
    tx.close();
    res
}

#[cfg(test)]
mod tests;
