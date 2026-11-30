//! Runs `git` and `gh`. Arguments are passed as a list, never through a shell.

use crate::ui;
use anyhow::{anyhow, bail, Result};
use std::io::ErrorKind;
use std::path::Path;
use std::process::{Command, Stdio};

pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs a program and returns its output, whether or not it succeeded.
pub fn exec(program: &str, args: &[&str], dir: Option<&Path>) -> Result<Output> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }

    let out = cmd.output().map_err(|err| {
        if err.kind() == ErrorKind::NotFound {
            ui::hinted(
                format!("`{program}` is not installed or not on your PATH"),
                "Run `swiftbridge doctor` to see what is missing.",
            )
        } else {
            anyhow!("could not start `{program}`: {err}")
        }
    })?;

    Ok(Output {
        ok: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).trim().to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
    })
}

/// Runs a program and returns its stdout, failing if it exits with an error.
pub fn run(program: &str, args: &[&str], dir: Option<&Path>) -> Result<String> {
    let out = exec(program, args, dir)?;
    if !out.ok {
        let what = args.iter().take(2).copied().collect::<Vec<_>>().join(" ");
        let why = if out.stderr.is_empty() {
            out.stdout
        } else {
            out.stderr
        };
        bail!("`{program} {what}` failed: {why}");
    }
    Ok(out.stdout)
}
