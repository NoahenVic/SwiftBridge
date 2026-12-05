//! Runs `git` and `gh`. Arguments are passed as a list, never through a shell.

use crate::ui;
use anyhow::{anyhow, bail, Result};
use std::io::ErrorKind;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

/// Set in the environment of the commands that `swiftbridge mcp` starts.
pub const WINDOWLESS: &str = "SWIFTBRIDGE_WINDOWLESS";

static NO_WINDOWS: AtomicBool = AtomicBool::new(false);

/// Call when this program may be running without a terminal of its own, as
/// it does when an AI client starts it. On Windows a console program that is
/// started from one without a console gets a window of its own, which would
/// flash on screen for every `git` and `gh` this program runs.
pub fn run_without_windows() {
    NO_WINDOWS.store(true, Ordering::Relaxed);
}

/// Keeps a program that is about to be started from opening a window.
pub fn quiet(cmd: &mut Command) {
    #[cfg(windows)]
    if NO_WINDOWS.load(Ordering::Relaxed) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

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
    quiet(&mut cmd);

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

/// Runs a program with `input` on its standard input, and returns its output.
/// This is for values that must not appear on a command line, such as secrets.
pub fn exec_with_input(program: &str, args: &[&str], input: &str) -> Result<Output> {
    use std::io::Write;

    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1");
    quiet(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|err| anyhow!("could not start `{program}`: {err}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.as_bytes())
            .map_err(|err| anyhow!("could not send input to `{program}`: {err}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|err| anyhow!("`{program}` did not finish: {err}"))?;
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
