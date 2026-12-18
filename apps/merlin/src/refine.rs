//! `merlin refine #N #M … | --parent #F` (ADR-0023 §0, HU #249): una
//! sesión de refinamiento en la terminal. Recorre las HU de una en una; el
//! agente lee, pregunta y propone, y la persona aprueba, corrige o salta.
//! Entre turno y turno se conversa: una línea vacía corta el lote. Al final
//! (o al cortar), el resumen de qué quedó refinado y qué no.

use crate::args::RefineOpts;
use crate::config;
use crate::ui::{Terminal, TerminalApprover};
use anyhow::{Context, Result};
use merlin_core::{Agent, AgentConfig, AgentDeps, SystemClock, UlidGen};
use merlin_flow::{Flow, SharedFlow, Tracked, with_flow};
use merlin_models::{AnyModel, bare};
use merlin_ports::{IdGen, WorkingTree};
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use merlin_store::SqliteStore;
use merlin_tools::builtin_tools;
use std::io::{BufRead, IsTerminal, Write};
use std::process::ExitCode;
use std::sync::{Arc, PoisonError};

pub fn refine(opts: RefineOpts) -> Result<ExitCode> {
    let workspace = std::env::current_dir()
        .context("directorio actual")?
        .canonicalize()
        .context("directorio actual")?;
    let (tracker, repo, user) = crate::github::tracker(&workspace)?;
    let batch = pollster::block_on(merlin_flow::batch::select(
        &tracker,
        &repo,
        &opts.issues,
        opts.parent,
    ))
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut err = std::io::stderr().lock();
    if batch.current().is_none() {
        writeln!(err, "No hay HU por refinar:\n{}", batch.summary())?;
        return Ok(ExitCode::SUCCESS);
    }
    if !std::io::stdin().is_terminal() {
        anyhow::bail!("refinar necesita una persona en la terminal: aprueba cada HU");
    }
    writeln!(
        err,
        "Refinamos {} HU de {repo}, de una en una. Después de cada turno escribe tu respuesta; una línea vacía corta el lote.",
        batch.total()
    )?;
    drop(err);
    let prompt = merlin_flow::batch::intro(&batch);

    let home = config::home_dir();
    let db = config::merlin_dir()?.join("merlin.db");
    let store =
        Arc::new(SqliteStore::open(&db).with_context(|| format!("abriendo {}", db.display()))?);
    let model = opts
        .model
        .clone()
        .unwrap_or_else(|| crate::run::default_model(&store));
    let sandbox = Arc::new(
        NativeSandbox::new(
            SandboxConfig::new(&workspace, home.as_deref()),
            home.clone(),
        )
        .context("sandbox")?,
    );
    let tree = Arc::new(merlin_git::GitTree::new(Arc::clone(&sandbox)));
    let baseline = pollster::block_on(tree.dirty()).unwrap_or_default();
    let flow: SharedFlow = Flow::new(
        merlin_core::git_profile(&workspace, home.as_deref())?,
        Some(user),
        None,
        baseline,
    )
    .shared();
    flow.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .start_batch(batch);
    let base = builtin_tools(Arc::clone(&sandbox), Arc::clone(&store));
    let tools: Vec<Tracked<_, _, _>> =
        with_flow(base, Arc::clone(&flow), tree, crate::github::remote())?;
    let port = AnyModel::for_spec(&model).map_err(anyhow::Error::msg)?;
    let mut approver = TerminalApprover::new(false, Some(Arc::clone(&flow)));
    let mut term = Terminal::with_flow(Some(Arc::clone(&flow)));
    let mut agent = pollster::block_on(Agent::start(
        AgentDeps {
            model: port,
            tools,
            store: Arc::clone(&store),
            clock: SystemClock,
        },
        UlidGen.session_id(),
        workspace.clone(),
        merlin_core::repo_policy(&workspace)?,
        AgentConfig {
            model: bare(&model).to_owned(),
            work_window: crate::run::work_window(&store, &workspace)?,
            task: Some("refinamiento".into()),
            stall_ms: crate::run::stall_ms(&store),
            ..AgentConfig::default()
        },
        &mut term,
    ))?
    .with_fallback(crate::run::fallback(&store));

    let mut next = prompt;
    loop {
        pollster::block_on(agent.run_turn(&next, &mut approver, &mut term))?;
        let done = flow
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .batch()
            .is_none_or(|b| b.current().is_none());
        if done {
            break;
        }
        let mut err = std::io::stderr().lock();
        write!(err, "\ntú> ")?;
        err.flush()?;
        drop(err);
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        next = line.to_owned();
    }
    let f = flow.lock().unwrap_or_else(PoisonError::into_inner);
    let (summary, refined, total) = f
        .batch()
        .map(|b| (b.summary(), b.refined(), b.total()))
        .unwrap_or_default();
    let mut err = std::io::stderr().lock();
    writeln!(
        err,
        "\nRefinamiento: {refined} de {total} HU refinadas.\n{summary}\n  sesión {} guardada en {}",
        agent.session_id(),
        db.display()
    )?;
    Ok(ExitCode::SUCCESS)
}
