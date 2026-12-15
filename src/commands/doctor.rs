//! `swiftbridge doctor`: checks the tools, GitHub sign-in and current project,
//! and whether a newer SwiftBridge is out.

use crate::cli::UpdateArgs;
use crate::commands::install;
use crate::commands::update::{self, Standing, Version};
use crate::config::{self, Config};
use crate::mascot::Mood;
use crate::{live, proc, ui};
use anyhow::{Context, Result};
use dialoguer::Confirm;

pub fn run() -> Result<()> {
    ui::title("doctor", "checking this machine");
    let mut problems = 0u32;

    // A newer version is not a problem, so it is not counted as one. It is
    // offered at the end, once everything else has been said.
    ui::section("SwiftBridge");
    let newer = own_version();

    ui::section("Tools");
    match tool_version("git") {
        Some(version) => ui::ok(format!("git {version}")),
        None => {
            problems += 1;
            ui::fail("git is not installed");
            ui::hint("Install it from https://git-scm.com/download/win");
        }
    }
    let gh = tool_version("gh");
    match &gh {
        Some(version) => ui::ok(format!("GitHub CLI {version}")),
        None => {
            problems += 1;
            ui::fail("The GitHub CLI (gh) is not installed");
            ui::hint("Install it from https://cli.github.com");
        }
    }

    ui::section("GitHub");
    if gh.is_some() {
        let auth = proc::exec("gh", &["auth", "status"], None)?;
        if auth.ok {
            let login =
                proc::run("gh", &["api", "user", "--jq", ".login"], None).unwrap_or_default();
            if login.is_empty() {
                ui::ok("Signed in");
            } else {
                ui::ok(format!("Signed in as {login}"));
            }

            let report = format!("{}\n{}", auth.stdout, auth.stderr);
            match report.lines().find(|line| line.contains("Token scopes")) {
                Some(line) => {
                    let missing: Vec<&str> = ["repo", "workflow"]
                        .into_iter()
                        .filter(|scope| !line.contains(&format!("'{scope}'")))
                        .collect();
                    if missing.is_empty() {
                        ui::ok("Token can push code and start workflows");
                    } else {
                        problems += 1;
                        ui::fail(format!(
                            "Token is missing the {} scope",
                            missing.join(" and ")
                        ));
                        ui::hint(format!("Run `gh auth refresh -s {}`", missing.join(",")));
                    }
                }
                None => ui::warn("Could not read the token's permissions"),
            }
        } else {
            problems += 1;
            ui::fail("Not signed in to GitHub");
            ui::hint("Run `gh auth login`");
        }
    } else {
        ui::warn("Skipped, because the GitHub CLI is missing");
    }

    ui::section("Project");
    let dir = std::env::current_dir()?;
    if dir.join(config::FILE).exists() {
        match Config::load(&dir) {
            Ok(cfg) => {
                ui::ok(format!("{} is valid ({})", config::FILE, cfg.app.name));
                super::build::check_runner(&cfg.build.runner);

                if dir.join(".github/workflows/swiftbridge.yml").exists() {
                    ui::ok("Build workflow is in place");
                } else {
                    problems += 1;
                    ui::fail("The build workflow is missing");
                    ui::hint("Expected .github/workflows/swiftbridge.yml");
                }

                let remote = proc::exec("git", &["remote", "get-url", "origin"], Some(&dir));
                match remote {
                    Ok(out) if out.ok => ui::ok(format!("Linked to {}", out.stdout)),
                    _ => {
                        ui::info("Not on GitHub yet");
                        ui::hint("`swiftbridge build` will offer to create the repository");
                    }
                }
            }
            Err(err) => {
                problems += 1;
                ui::fail(format!("{err:#}"));
            }
        }
    } else {
        ui::info("No project in this folder");
        ui::hint("Create one with `swiftbridge create MyApp`");
    }

    // Only for someone who has the sideload helper. What it finds is not
    // counted among the problems: a build does not need an iPhone.
    install::doctor();

    let fix = "Fix what is marked ✗ above, then check again";
    match problems {
        0 => live::react(
            Mood::Success,
            "Ready to build",
            "Your tools and GitHub sign-in check out",
        ),
        1 => live::react(Mood::Failure, "1 problem found", fix),
        n => live::react(Mood::Failure, &format!("{n} problems found"), fix),
    }
    println!();
    if let Some(newer) = &newer {
        offer(newer)?;
    }
    if problems == 0 {
        Ok(())
    } else {
        Err(ui::reported())
    }
}

/// Says which version this is and whether a newer one is out, and returns
/// the newer one.
fn own_version() -> Option<Version> {
    let current = Version::current();
    let spinner = ui::spinner("Asking GitHub for the newest version");
    let standing = update::standing();
    spinner.finish_and_clear();
    match standing {
        Standing::Newest => ui::ok(format!("Version {current} · nothing newer is out")),
        Standing::FromSource => ui::ok(format!("Version {current} · built from source")),
        Standing::NotAsked => ui::ok(format!("Version {current}")),
        Standing::Unknown => {
            ui::ok(format!("Version {current}"));
            ui::hint("GitHub did not answer, so whether a newer version is out is not known");
        }
        Standing::Behind(newer) => {
            ui::info(format!("Version {newer} is out · you have {current}"));
            if !ui::is_interactive() {
                ui::hint("Install it with `swiftbridge update`.");
            }
            return Some(newer);
        }
    }
    None
}

/// Offers to install the newer version, to someone who is there to answer.
/// A script or an agent has been told the command instead.
fn offer(newer: &Version) -> Result<()> {
    if !ui::is_interactive() {
        return Ok(());
    }
    let install = Confirm::with_theme(&ui::theme())
        .with_prompt(format!("Install version {newer} now?"))
        .default(true)
        .interact()
        .context("could not read your answer")?;
    if install {
        update::run(UpdateArgs {
            check: false,
            beta: false,
        })
    } else {
        ui::hint("`swiftbridge update` installs it whenever you want.");
        println!();
        Ok(())
    }
}

/// Returns the version a tool reports, or `None` when it is not installed.
fn tool_version(program: &str) -> Option<String> {
    let out = proc::exec(program, &["--version"], None).ok()?;
    if !out.ok {
        return None;
    }
    let first_line = out.stdout.lines().next().unwrap_or_default();
    let version = first_line
        .split_whitespace()
        .find(|word| word.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .unwrap_or("installed");
    Some(version.to_string())
}
