//! `merlin sessions`: lista las sesiones que guarda el daemon. Es el primer
//! comando que pasa por el socket; si el daemon no corre, lo levanta.

use crate::config;
use anyhow::{Result, bail};
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use std::io::Write;

pub fn sessions() -> Result<()> {
    let home = config::merlin_dir()?;
    let mut client = merlin_client::connect_or_spawn(&home, &merlin_client::daemon_bin(), "cli")?;
    let sessions = match client.request(&ClientMsg::ListSessions)? {
        ServerMsg::Sessions { sessions, .. } => sessions,
        ServerMsg::Error { message } => bail!("el daemon respondió: {message}"),
        other => bail!("respuesta inesperada del daemon: {other:?}"),
    };
    let mut out = std::io::stdout().lock();
    if sessions.is_empty() {
        writeln!(out, "no hay sesiones")?;
        return Ok(());
    }
    for s in sessions {
        let mut line = format!("{}  {} eventos", s.session, s.last_offset.0);
        if let Some(p) = &s.project {
            line.push_str(&format!("  proyecto {p}"));
        }
        if let Some(t) = &s.task {
            line.push_str(&format!("  tarea {t}"));
        }
        writeln!(out, "{line}")?;
    }
    Ok(())
}
