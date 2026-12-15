//! SwiftBridge: build native iOS apps from Windows, on GitHub's macOS runners.
//!
//! The program is installed under two names, `swiftbridge` and the shorter
//! `sb`. Both are thin wrappers around `run`.

mod browse;
mod cli;
mod commands;
mod config;
mod live;
mod mascot;
mod mcp;
mod memory;
mod proc;
mod ui;

use clap::{CommandFactory, FromArgMatches};
use std::path::Path;
use std::process::ExitCode;

/// The name the program was started as, so help text shows what was typed.
fn invoked_as() -> &'static str {
    let started_as = std::env::args_os().next().and_then(|path| {
        let stem = Path::new(&path).file_stem()?;
        Some(stem.to_string_lossy().to_lowercase())
    });
    match started_as.as_deref() {
        Some("sb") => "sb",
        _ => "swiftbridge",
    }
}

pub fn run() -> ExitCode {
    // Puts right what an earlier update left behind, finished or cut off.
    // First of all, because `--version` and `--help` end the program while
    // the command line is being read.
    commands::update::recover();

    if std::env::var_os(proc::WINDOWLESS).is_some() {
        proc::run_without_windows();
    }

    let matches = cli::Cli::command().bin_name(invoked_as()).get_matches();
    let args = cli::Cli::from_arg_matches(&matches).unwrap_or_else(|err| err.exit());
    ui::install_interrupt_handler();

    let result = match args.command {
        // On its own, the program opens the interactive session. When the
        // output is piped or scripted there is nobody to ask, so print help.
        None if ui::is_interactive() => commands::home::run(),
        None => {
            ui::banner();
            ui::overview();
            Ok(())
        }
        Some(cli::Command::Create(args)) => commands::create::run(args),
        Some(cli::Command::Build(args)) => commands::build::run(args),
        Some(cli::Command::Sim(args)) => commands::sim::run(args),
        Some(cli::Command::Device(args)) => commands::device::run(args),
        Some(cli::Command::Install(args)) => commands::install::run(args),
        Some(cli::Command::Publish(args)) => commands::publish::run(args),
        Some(cli::Command::Doctor) => commands::doctor::run(),
        Some(cli::Command::Update(args)) => commands::update::run(args),
        Some(cli::Command::Mcp) => mcp::run(),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            ui::error(&err);
            ExitCode::FAILURE
        }
    }
}
