mod cli;
mod commands;
mod config;
mod proc;
mod ui;

use clap::Parser;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args = cli::Cli::parse();

    let result = match args.command {
        None => {
            ui::banner();
            ui::overview();
            Ok(())
        }
        Some(cli::Command::Create(args)) => commands::create::run(args),
        Some(cli::Command::Build(args)) => commands::build::run(args),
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
