//! `swiftbridge doctor`: checks the tools, GitHub sign-in and current project.

use crate::config::{self, Config};
use crate::{proc, ui};
use anyhow::{anyhow, Result};
use console::style;

pub fn run() -> Result<()> {
    ui::title("doctor", "checking this machine");
    let mut problems = 0u32;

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
            let login = proc::run("gh", &["api", "user", "--jq", ".login"], None).unwrap_or_default();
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

    println!();
    match problems {
        0 => {
            ui::ok(style("Ready to build").bold());
            println!();
            Ok(())
        }
        1 => Err(anyhow!("1 problem found")),
        n => Err(anyhow!("{n} problems found")),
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
