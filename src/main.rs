mod cli;
mod commands;
mod config;
mod live;
mod mascot;
mod proc;
mod ui;

use clap::Parser;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args = cli::Cli::parse();
    ui::install_interrupt_handler();

    let result = match args.command {
        // On its own, `swiftbridge` opens the interactive session. When the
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
        Some(cli::Command::Doctor) => commands::doctor::run(),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            ui::error(&err);
            ExitCode::FAILURE
        }
    }
}
