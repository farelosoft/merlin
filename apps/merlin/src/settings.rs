//! `merlin config [set <opción> <valor>]`: la configuración global vive en
//! el daemon (en `merlin.db`), que la valida y la aplica sin reiniciar.
//! Así nadie edita un archivo a mano.

use crate::config;
use anyhow::{Result, bail};
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use std::io::Write;

pub fn config(set: Option<(String, String)>) -> Result<()> {
    let msg = match &set {
        None => ClientMsg::GetConfig,
        Some((key, value)) => ClientMsg::SetConfig {
            key: key.clone(),
            value: value.clone(),
        },
    };
    let home = config::merlin_dir()?;
    let mut client = merlin_client::connect_or_spawn(&home, &merlin_client::daemon_bin(), "cli")?;
    let entries = match client.request(&msg)? {
        ServerMsg::Config { entries } => entries,
        ServerMsg::Error { message } => bail!("{message}"),
        other => bail!("respuesta inesperada del daemon: {other:?}"),
    };
    let mut out = std::io::stdout().lock();
    let w = entries.iter().map(|e| e.key.len()).max().unwrap_or(0);
    for e in entries {
        let changed = if e.value == e.default {
            String::new()
        } else {
            format!(" (por defecto {})", e.default)
        };
        writeln!(out, "{:<w$}  {}{changed}  # {}", e.key, e.value, e.about)?;
    }
    Ok(())
}
