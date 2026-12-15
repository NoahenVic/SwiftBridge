//! One of this program's own commands, run beside the server.
//!
//! The server's standard output carries the protocol and nothing else, so
//! `build`, `sim` and the others are not run inside it: each is started as a
//! copy of this program, and what it prints is collected line by line.

use crate::proc;
use anyhow::{Context, Result};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub struct Job {
    pub(super) pid: u32,
    lines: Arc<Mutex<Vec<String>>>,
    child: Arc<Mutex<Child>>,
    /// Whether the command succeeded, once it has ended.
    ended: Arc<Mutex<Option<bool>>>,
    started: Instant,
}

impl Job {
    /// Starts `program` with `args` in `dir`.
    pub fn start(program: &Path, dir: &Path, args: &[String]) -> Result<Job> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("NO_COLOR", "1")
            .env(proc::WINDOWLESS, "1");
        proc::quiet(&mut cmd);
        let mut child = cmd
            .spawn()
            .with_context(|| format!("could not start {}", program.display()))?;
        let pid = child.id();

        let lines = Arc::new(Mutex::new(Vec::new()));
        let readers = [
            child.stdout.take().map(|pipe| collect(pipe, &lines)),
            child.stderr.take().map(|pipe| collect(pipe, &lines)),
        ];
        let child = Arc::new(Mutex::new(child));
        let ended = Arc::new(Mutex::new(None));
        {
            let (child, ended) = (Arc::clone(&child), Arc::clone(&ended));
            thread::spawn(move || {
                // Everything it printed is in before it counts as ended.
                for reader in readers.into_iter().flatten() {
                    let _ = reader.join();
                }
                let succeeded = loop {
                    let waited = child.lock().map(|mut child| child.try_wait());
                    match waited {
                        Ok(Ok(Some(status))) => break status.success(),
                        Ok(Ok(None)) => thread::sleep(Duration::from_millis(50)),
                        _ => break false,
                    }
                };
                if let Ok(mut ended) = ended.lock() {
                    *ended = Some(succeeded);
                }
            });
        }
        Ok(Job {
            pid,
            lines,
            child,
            ended,
            started: Instant::now(),
        })
    }

    /// Every line printed so far, without colours or blank lines.
    pub fn lines(&self) -> Vec<String> {
        self.lines
            .lock()
            .map(|lines| lines.clone())
            .unwrap_or_default()
    }

    /// Whether the command succeeded, or `None` while it is still running.
    pub fn ended(&self) -> Option<bool> {
        self.ended.lock().ok().and_then(|ended| *ended)
    }

    pub fn running(&self) -> bool {
        self.ended().is_none()
    }

    /// How long ago the command was started.
    pub fn age(&self) -> Duration {
        self.started.elapsed()
    }

    /// Waits until the command has ended, for `limit` at most.
    pub fn wait(&self, limit: Duration) -> Option<bool> {
        let until = Instant::now() + limit;
        loop {
            if let Some(succeeded) = self.ended() {
                return Some(succeeded);
            }
            if Instant::now() >= until {
                return None;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Stops the command where it is. What it started on GitHub goes on.
    pub fn kill(&self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

/// Reads a pipe to its end on a thread of its own, keeping each line.
fn collect(
    pipe: impl Read + Send + 'static,
    lines: &Arc<Mutex<Vec<String>>>,
) -> thread::JoinHandle<()> {
    let lines = Arc::clone(lines);
    thread::spawn(move || {
        for line in BufReader::new(pipe)
            .split(b'\n')
            .map_while(|line| line.ok())
        {
            let line = clean(&String::from_utf8_lossy(&line));
            if !line.trim().is_empty() {
                if let Ok(mut lines) = lines.lock() {
                    lines.push(line);
                }
            }
        }
    })
}

/// A line as plain text: no colour codes, no carriage returns, no trailing
/// space.
fn clean(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' if chars.peek() == Some(&'[') => {
                chars.next();
                // Parameters, then one letter that ends the sequence.
                for c in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        break;
                    }
                }
            }
            '\u{1b}' | '\r' => {}
            c => out.push(c),
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_codes_are_taken_out_of_a_line() {
        assert_eq!(
            clean("  \u{1b}[32m\u{1b}[1m✓\u{1b}[0m Source synced  \r"),
            "  ✓ Source synced"
        );
        assert_eq!(
            clean("\u{1b}[38;2;0;110;240m◆\u{1b}[0m swiftbridge"),
            "◆ swiftbridge"
        );
        assert_eq!(clean("\u{1b}[?25lplain"), "plain");
        assert_eq!(clean("nothing to remove"), "nothing to remove");
    }

    #[test]
    fn a_command_is_run_and_its_output_kept() {
        // This test program itself, asked to list tests: it prints a few
        // lines and ends well.
        let program = std::env::current_exe().unwrap();
        let dir = std::env::temp_dir();
        let job = Job::start(&program, &dir, &["--list".to_string()]).unwrap();
        assert_eq!(job.wait(Duration::from_secs(60)), Some(true));
        assert!(!job.running());
        assert!(job
            .lines()
            .iter()
            .any(|line| line.contains("a_command_is_run_and_its_output_kept")));
    }

    #[test]
    fn a_command_that_fails_is_reported_as_failed() {
        let program = std::env::current_exe().unwrap();
        let dir = std::env::temp_dir();
        let job = Job::start(&program, &dir, &["--no-such-option".to_string()]).unwrap();
        assert_eq!(job.wait(Duration::from_secs(60)), Some(false));
        assert!(!job.lines().is_empty());
    }

    #[test]
    fn a_program_that_does_not_exist_cannot_be_started() {
        let dir = std::env::temp_dir();
        assert!(Job::start(Path::new("no-such-program-here"), &dir, &[]).is_err());
    }
}
