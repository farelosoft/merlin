//! `merlin`: CLI. Sin argumentos abre la TUI (cliente del daemon);
//! `merlin run "<tarea>"` resuelve una tarea sin TUI y deja la sesión en
//! `~/.merlin/merlin.db`; `merlin melba` pide una revisión de Melba.
//!
//! `--version` no inicializa nada: el CI mide con él el tiempo de arranque.

mod args;
mod config;
#[cfg(feature = "github")]
mod github;
#[cfg(not(feature = "github"))]
mod github {
    const SIN: &str = "este merlin se compiló sin el conector GitHub (feature `github`)";

    pub fn github(_: crate::args::GithubCmd) -> anyhow::Result<()> {
        anyhow::bail!(SIN)
    }

    pub fn remote() -> merlin_flow::RemoteSlot<merlin_flow::NoHost> {
        Err(SIN.into())
    }

    pub fn start_issue(
        _: &std::path::Path,
        _: u64,
        _: Option<&str>,
    ) -> anyhow::Result<merlin_core::IssueStart> {
        anyhow::bail!(SIN)
    }

    pub fn tui_op(_: crate::tui::github::Op) -> crate::tui::github::Outcome {
        crate::tui::github::Outcome::Failed(SIN.into())
    }

    pub fn example_issue(_: &std::path::Path, _: u64) -> anyhow::Result<(String, u64, String)> {
        anyhow::bail!(SIN)
    }

    pub fn tracker(
        _: &std::path::Path,
    ) -> anyhow::Result<(merlin_flow::NoHost, merlin_ports::RepoRef, String)> {
        anyhow::bail!(SIN)
    }
}
mod init;
mod melba;
mod models;
mod projects;
mod refine;
mod run;
mod sessions;
mod settings;
mod tui;
mod ui;
mod usage;

use std::io::Write;
use std::process::ExitCode;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match args::parse(&argv) {
        Ok(args::Command::Version) => {
            let res = writeln!(std::io::stdout().lock(), "merlin {VERSION}");
            // Una tubería cerrada (`merlin --version | head -0`) no es un error.
            match res {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            }
        }
        Ok(args::Command::Help) => {
            let _ = write!(std::io::stdout().lock(), "{}", args::USAGE);
            ExitCode::SUCCESS
        }
        Ok(args::Command::Tui(opts)) => match tui::tui(opts) {
            Ok(code) => code,
            Err(e) => {
                let _ = writeln!(std::io::stderr().lock(), "merlin: {e:#}");
                ExitCode::FAILURE
            }
        },
        Ok(args::Command::Run(opts)) => match run::run(opts) {
            Ok(code) => code,
            Err(e) => {
                let _ = writeln!(std::io::stderr().lock(), "merlin: {e:#}");
                ExitCode::FAILURE
            }
        },
        Ok(args::Command::Project(cmd)) => match projects::project(cmd) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(std::io::stderr().lock(), "merlin: {e:#}");
                ExitCode::FAILURE
            }
        },
        Ok(args::Command::Github(cmd)) => match github::github(cmd) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(std::io::stderr().lock(), "merlin: {e:#}");
                ExitCode::FAILURE
            }
        },
        Ok(args::Command::Init(opts)) => match init::init(opts) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(std::io::stderr().lock(), "merlin: {e:#}");
                ExitCode::FAILURE
            }
        },
        Ok(args::Command::Model(opts)) => match models::model(opts) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(std::io::stderr().lock(), "merlin: {e:#}");
                ExitCode::FAILURE
            }
        },
        Ok(args::Command::Config(set)) => match settings::config(set) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(std::io::stderr().lock(), "merlin: {e:#}");
                ExitCode::FAILURE
            }
        },
        Ok(args::Command::Refine(opts)) => match refine::refine(opts) {
            Ok(code) => code,
            Err(e) => {
                let _ = writeln!(std::io::stderr().lock(), "merlin: {e:#}");
                ExitCode::FAILURE
            }
        },
        Ok(args::Command::Melba(opts)) => match melba::melba(opts) {
            Ok(code) => code,
            Err(e) => {
                let _ = writeln!(std::io::stderr().lock(), "merlin: {e:#}");
                ExitCode::from(melba::EXIT_ERROR)
            }
        },
        Ok(args::Command::Usage(opts)) => match usage::usage(opts) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(std::io::stderr().lock(), "merlin: {e:#}");
                ExitCode::FAILURE
            }
        },
        Ok(args::Command::Manolo(mode)) => match tui::manolo(mode) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(std::io::stderr().lock(), "merlin: {e:#}");
                ExitCode::FAILURE
            }
        },
        Ok(args::Command::Prices(set)) => match usage::prices(set) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(std::io::stderr().lock(), "merlin: {e:#}");
                ExitCode::FAILURE
            }
        },
        Ok(args::Command::Sessions) => match sessions::sessions() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(std::io::stderr().lock(), "merlin: {e:#}");
                ExitCode::FAILURE
            }
        },
        Err(msg) => {
            let _ = write!(std::io::stderr().lock(), "merlin: {msg}\n\n{}", args::USAGE);
            ExitCode::from(2)
        }
    }
}
