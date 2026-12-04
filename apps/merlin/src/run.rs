//! `merlin run`: arma los adaptadores y corre un turno.

use crate::args::{DEFAULT_MODEL, RunOpts};
use crate::config;
use crate::ui::{Terminal, TerminalApprover};
use anyhow::{Context, Result};
use merlin_core::{Agent, AgentConfig, AgentDeps, SystemClock, UlidGen};
use merlin_domain::TurnState;
use merlin_model_gemini::{ApiKey, GeminiModel};
use merlin_ports::IdGen;
use merlin_sandbox::{NativeSandbox, SandboxConfig};
use merlin_store::SqliteStore;
use merlin_tools::builtin_tools;
use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;

pub fn run(opts: RunOpts) -> Result<ExitCode> {
    let workspace = match opts.workspace {
        Some(w) => w,
        None => std::env::current_dir().context("directorio actual")?,
    };
    let workspace = workspace
        .canonicalize()
        .with_context(|| format!("workspace {}", workspace.display()))?;
    let model = opts
        .model
        .or_else(|| std::env::var("MERLIN_MODEL").ok())
        .unwrap_or_else(|| DEFAULT_MODEL.to_owned());

    let home = config::home_dir();
    let db = config::merlin_dir()?.join("merlin.db");
    let store =
        Arc::new(SqliteStore::open(&db).with_context(|| format!("abriendo {}", db.display()))?);
    let sandbox = NativeSandbox::new(SandboxConfig::new(&workspace, home.as_deref()), home)
        .context("sandbox")?;
    let tools = builtin_tools(Arc::new(sandbox), Arc::clone(&store));
    let policy = config::policy(&workspace)?;
    let key = ApiKey::new(config::gemini_key()?).context("API key")?;

    let mut term = Terminal::default();
    let mut agent = pollster::block_on(Agent::start(
        AgentDeps {
            model: GeminiModel::new(key),
            tools,
            store: Arc::clone(&store),
            clock: SystemClock,
        },
        UlidGen.session_id(),
        workspace,
        policy,
        AgentConfig {
            model,
            max_steps: opts.max_steps.unwrap_or(AgentConfig::default().max_steps),
            ..AgentConfig::default()
        },
        &mut term,
    ))?;
    let outcome = pollster::block_on(agent.run_turn(
        &opts.prompt,
        &mut TerminalApprover { yes: opts.yes },
        &mut term,
    ))?;
    let _ = writeln!(
        std::io::stderr().lock(),
        "  sesión {} guardada en {}",
        agent.session_id(),
        db.display()
    );
    Ok(match outcome.state {
        TurnState::Finished => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    })
}
