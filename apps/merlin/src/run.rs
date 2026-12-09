//! `merlin run`: arma los adaptadores y corre un turno.

use crate::args::{DEFAULT_MODEL, RunOpts};
use crate::config;
use crate::ui::{Terminal, TerminalApprover};
use anyhow::{Context, Result};
use merlin_core::{Agent, AgentConfig, AgentDeps, SystemClock, UlidGen};
use merlin_domain::TurnState;
use merlin_flow::{Flow, Tracked, with_flow};
use merlin_model_gemini::{ApiKey, GeminiModel};
use merlin_ports::IdGen;
use merlin_ports::WorkingTree;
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
    let sandbox = Arc::new(
        NativeSandbox::new(
            SandboxConfig::new(&workspace, home.as_deref()),
            home.clone(),
        )
        .context("sandbox")?,
    );
    let base = builtin_tools(Arc::clone(&sandbox), Arc::clone(&store));
    let policy = merlin_core::repo_policy(&workspace)?;
    let work_window = work_window(&store, &workspace)?;
    let key = ApiKey::from_env_or_keychain()?;
    // Desde un issue: el harness deja todo listo antes de abrir la sesión;
    // si la carpeta está sucia, no se abre nada.
    let start = opts
        .issue
        .map(|n| crate::github::start_issue(&workspace, n, opts.kind.as_deref()))
        .transpose()?;
    // El flujo de git (`git.commit`), si la carpeta es un repo: lo que ya
    // estaba sucio no es de esta sesión.
    let tree = Arc::new(merlin_git::GitTree::new(Arc::clone(&sandbox)));
    let flow = match pollster::block_on(tree.dirty()) {
        Ok(baseline) => Some(
            Flow::new(
                merlin_core::git_profile(&workspace, home.as_deref())?,
                start.as_ref().map(|s| s.user.clone()),
                opts.issue,
                baseline,
            )
            .shared(),
        ),
        Err(_) => None,
    };
    let tools: Vec<Tracked<_, _, _>> = match &flow {
        Some(f) => with_flow(base, Arc::clone(f), tree, crate::github::remote())?,
        None => base.into_iter().map(Tracked::Plain).collect(),
    };
    let prompt = match &start {
        Some(s) if opts.prompt.is_empty() => s.prompt(),
        Some(s) => format!("{}\n\nAdemás: {}", s.prompt(), opts.prompt),
        None => opts.prompt.clone(),
    };

    let mut term = Terminal::with_flow(flow);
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
            work_window,
            ..AgentConfig::default()
        },
        &mut term,
    ))?;
    for ev in start.iter().flat_map(merlin_core::IssueStart::events) {
        pollster::block_on(agent.record(ev, &mut term))?;
    }
    let outcome = pollster::block_on(agent.run_turn(
        &prompt,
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

/// La ventana de trabajo pedida: la del `merlin.toml` del repo o, si no
/// fija una, la global (`merlin config`). La CLI sin daemon lee la misma
/// configuración que el daemon.
fn work_window(store: &SqliteStore, workspace: &std::path::Path) -> Result<u32> {
    use merlin_ports::ConfigStore;
    if let Some(n) = merlin_core::repo_work_window(workspace)? {
        return Ok(n);
    }
    let pairs = pollster::block_on(store.config())?;
    Ok(
        merlin_domain::Settings::from_pairs(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .work_window,
    )
}
