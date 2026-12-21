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
        let changed = changed_note(&e.value, &e.default);
        writeln!(out, "{:<w$}  {}{changed}  # {}", e.key, e.value, e.about)?;
    }
    Ok(())
}

/// Lo que se añade a un valor cambiado: el de fábrica, o que no tenía.
fn changed_note(value: &str, default: &str) -> String {
    if value == default {
        String::new()
    } else if default.is_empty() {
        " (por defecto, vacío)".to_owned()
    } else {
        format!(" (por defecto {default})")
    }
}

#[cfg(test)]
mod tests {
    use super::changed_note;

    #[test]
    fn un_valor_cambiado_dice_su_valor_de_fabrica_sin_parentesis_vacios() {
        assert_eq!(changed_note("90", "90"), "");
        assert_eq!(changed_note("60", "90"), " (por defecto 90)");
        assert_eq!(
            changed_note("cerebras/gpt-oss-120b", ""),
            " (por defecto, vacío)"
        );
    }
}
