//! `merlin project add|list|rm`: el registro de proyectos vive en el daemon
//! (ADR-0012); este comando solo se lo pide por el socket.

use crate::args::ProjectCmd;
use crate::config;
use anyhow::{Context, Result, bail};
use merlin_protocol::wire::{ClientMsg, ServerMsg};
use std::io::Write;

pub fn project(cmd: ProjectCmd) -> Result<()> {
    let msg = match &cmd {
        // El daemon corre en otro directorio: la ruta viaja absoluta.
        ProjectCmd::Add(path) => ClientMsg::AddProject {
            path: path
                .canonicalize()
                .with_context(|| format!("{}", path.display()))?
                .display()
                .to_string(),
        },
        ProjectCmd::List => ClientMsg::ListProjects,
        ProjectCmd::Rm(name) => ClientMsg::RemoveProject { name: name.clone() },
    };
    let home = config::merlin_dir()?;
    let mut client = merlin_client::connect_or_spawn(&home, &merlin_client::daemon_bin(), "cli")?;
    let reply = client.request(&msg)?;
    let mut out = std::io::stdout().lock();
    match reply {
        ServerMsg::ProjectAdded { project, new: true } => {
            writeln!(out, "registrado {}  {}", project.name, project.root)?;
        }
        ServerMsg::ProjectAdded {
            project,
            new: false,
        } => {
            writeln!(
                out,
                "ya estaba registrado: {}  {}",
                project.name, project.root
            )?;
        }
        ServerMsg::ProjectRemoved { name } => {
            writeln!(out, "quitado {name} (sus sesiones siguen guardadas)")?;
        }
        ServerMsg::Projects { projects } if projects.is_empty() => {
            writeln!(
                out,
                "no hay proyectos: abre merlin dentro de un repo o usa merlin project add <ruta>"
            )?;
        }
        ServerMsg::Projects { projects } => {
            let w = projects
                .iter()
                .map(|p| p.name.chars().count())
                .max()
                .unwrap_or(0);
            for p in projects {
                writeln!(out, "{:<w$}  {}", p.name, p.root)?;
            }
        }
        ServerMsg::Error { message } => bail!("{message}"),
        other => bail!("respuesta inesperada del daemon: {other:?}"),
    }
    Ok(())
}
