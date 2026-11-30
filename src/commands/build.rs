//! `swiftbridge build`: syncs the source to GitHub, runs the macOS workflow,
//! shows its progress and brings the simulator screenshot back.

use crate::cli::BuildArgs;
use crate::config::{self, Config};
use crate::ui::{self, Tone};
use crate::proc;
use anyhow::{anyhow, bail, Context, Result};
use console::style;
use dialoguer::theme::ColorfulTheme;
use dialoguer::Select;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::io::IsTerminal;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const WORKFLOW: &str = "swiftbridge.yml";
const ARTIFACT: &str = "swiftbridge-output";

struct Run {
    id: String,
    number: u64,
    url: String,
}

pub fn run(args: BuildArgs) -> Result<()> {
    let dir = std::env::current_dir().context("cannot read the current folder")?;
    let cfg = Config::load(&dir)?;
    let configuration = if args.release { "Release" } else { "Debug" };
    let device = match &args.device {
        Some(name) => name.trim().to_string(),
        None => cfg.build.device.clone(),
    };
    if !device.is_empty() {
        config::validate_device(&device)?;
    }

    ui::title("build", &format!("{} · {configuration}", cfg.app.name));
    println!();

    if !dir.join(".github/workflows").join(WORKFLOW).exists() {
        return Err(ui::hinted(
            "This project has no SwiftBridge workflow",
            format!("Expected .github/workflows/{WORKFLOW}. Create a project with `swiftbridge create`."),
        ));
    }
    if !proc::exec("gh", &["auth", "status"], None)?.ok {
        return Err(ui::hinted(
            "You are not signed in to GitHub",
            "Run `gh auth login`, then try again.",
        ));
    }

    let slug = ensure_repository(&dir, &cfg, &args)?;
    let branch = sync_source(&dir)?;

    let started = Instant::now();
    let run = dispatch(&slug, &branch, &cfg, configuration, &device)?;
    let conclusion = watch(&slug, &run)?;
    let total = started.elapsed().as_secs();

    match conclusion.as_str() {
        "success" => finish(&dir, &cfg, &slug, &run, configuration, total, args.no_open),
        "cancelled" => Err(ui::hinted("The build was cancelled", run.url)),
        _ => {
            report_failure(&slug, &run);
            println!();
            ui::panel(
                "Build failed",
                &[
                    ("App", format!("{} ({configuration})", cfg.app.name)),
                    ("Time", ui::duration(total)),
                ],
                Tone::Bad,
            );
            Err(ui::hinted("The build did not succeed", format!("Full log: {}", run.url)))
        }
    }
}

struct Visibility {
    flag: &'static str,
    label: &'static str,
}

const PRIVATE: Visibility = Visibility {
    flag: "--private",
    label: "private",
};
const PUBLIC: Visibility = Visibility {
    flag: "--public",
    label: "public",
};

/// Makes sure the project is a git repository with a GitHub `origin`, and
/// returns its `owner/name`.
fn ensure_repository(dir: &Path, cfg: &Config, args: &BuildArgs) -> Result<String> {
    // Check for `.git` here rather than asking git, so a project nested inside
    // another repository never commits to its parent.
    if !dir.join(".git").exists() {
        proc::run("git", &["init", "-b", "main"], Some(dir))?;
    }

    let remote = proc::exec("git", &["remote", "get-url", "origin"], Some(dir))?;
    if remote.ok {
        return parse_slug(&remote.stdout).ok_or_else(|| {
            ui::hinted(
                "The `origin` remote is not a GitHub repository",
                "SwiftBridge builds on GitHub Actions, so `origin` must point at github.com.",
            )
        });
    }

    let visibility = choose_visibility(args)?;
    let bar = ui::spinner("Creating GitHub repository");
    let created = proc::run(
        "gh",
        &[
            "repo",
            "create",
            &cfg.app.name,
            visibility.flag,
            "--source",
            ".",
            "--remote",
            "origin",
        ],
        Some(dir),
    );
    bar.finish_and_clear();
    created?;

    let url = proc::run("git", &["remote", "get-url", "origin"], Some(dir))?;
    let slug =
        parse_slug(&url).ok_or_else(|| anyhow!("could not read the new repository's address"))?;
    ui::ok(format!(
        "Created {} repository {}",
        visibility.label,
        style(&slug).bold()
    ));
    Ok(slug)
}

fn choose_visibility(args: &BuildArgs) -> Result<Visibility> {
    if args.yes {
        return Ok(PRIVATE);
    }
    if !std::io::stdin().is_terminal() {
        return Err(ui::hinted(
            "This project is not on GitHub yet",
            "Run `swiftbridge build --yes` to create a private repository, or add a GitHub remote named `origin`.",
        ));
    }

    ui::info("This project is not on GitHub yet, so SwiftBridge will create a repository for it.");
    let choice = Select::with_theme(&ColorfulTheme::default())
        .with_prompt("Repository visibility")
        .items(&[
            "Private  (builds use your GitHub Actions minutes)",
            "Public   (code is visible to everyone; macOS minutes are free)",
            "Cancel",
        ])
        .default(0)
        .interact()
        .context("could not read your choice")?;
    match choice {
        0 => Ok(PRIVATE),
        1 => Ok(PUBLIC),
        _ => bail!("cancelled before creating a repository"),
    }
}

/// Extracts `owner/name` from an HTTPS or SSH GitHub remote address.
fn parse_slug(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let host_end = url.find("github.com")? + "github.com".len();
    let rest = url[host_end..].trim_start_matches([':', '/']);
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if owner.is_empty() || name.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

/// Commits any local changes and pushes them. Returns the branch name.
fn sync_source(dir: &Path) -> Result<String> {
    let bar = ui::spinner("Syncing source");
    let result = commit_and_push(dir);
    bar.finish_and_clear();
    let (branch, sha, changed) = result?;

    let what = match changed {
        0 => "no local changes".to_string(),
        1 => "1 file changed".to_string(),
        n => format!("{n} files changed"),
    };
    ui::ok(format!(
        "Source synced  {}",
        style(format!("{what} · {branch}@{sha}")).dim()
    ));
    Ok(branch)
}

fn commit_and_push(dir: &Path) -> Result<(String, String, usize)> {
    ensure_ignored(dir)?;
    proc::run("git", &["add", "-A"], Some(dir))?;
    let pending = proc::run("git", &["status", "--porcelain"], Some(dir))?;
    let changed = pending.lines().filter(|line| !line.trim().is_empty()).count();

    if changed > 0 {
        let commit = proc::exec(
            "git",
            &["commit", "--quiet", "-m", "Sync from swiftbridge"],
            Some(dir),
        )?;
        if !commit.ok {
            if commit.stderr.contains("tell me who you are") || commit.stderr.contains("user.email") {
                return Err(ui::hinted(
                    "Git does not know your name and email yet",
                    "Run `git config --global user.name \"Your Name\"`\nand `git config --global user.email you@example.com`, then try again.",
                ));
            }
            bail!("git could not commit your changes: {}", commit.stderr);
        }
    }

    if !proc::exec("git", &["rev-parse", "--verify", "--quiet", "HEAD"], Some(dir))?.ok {
        bail!("there is nothing to build yet: the project has no files");
    }
    let branch = proc::run("git", &["rev-parse", "--abbrev-ref", "HEAD"], Some(dir))?;
    let sha = proc::run("git", &["rev-parse", "--short", "HEAD"], Some(dir))?;

    // Push with the GitHub CLI's token for this one command, without touching
    // the user's git configuration.
    let push = proc::exec(
        "git",
        &[
            "-c",
            "credential.helper=",
            "-c",
            "credential.helper=!gh auth git-credential",
            "push",
            "--quiet",
            "-u",
            "origin",
            "HEAD",
        ],
        Some(dir),
    )?;
    if !push.ok {
        return Err(ui::hinted("Could not push your code to GitHub", push.stderr));
    }
    Ok((branch, sha, changed))
}

/// Keeps downloaded build results out of the repository.
fn ensure_ignored(dir: &Path) -> Result<()> {
    let path = dir.join(".gitignore");
    let mut text = fs::read_to_string(&path).unwrap_or_default();
    let ignored = text
        .lines()
        .any(|line| line.trim().trim_end_matches('/') == ".swiftbridge");
    if ignored {
        return Ok(());
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(".swiftbridge/\n");
    fs::write(&path, text).context("cannot update .gitignore")
}

fn dispatch(
    slug: &str,
    branch: &str,
    cfg: &Config,
    configuration: &str,
    device: &str,
) -> Result<Run> {
    let bar = ui::spinner("Starting the build on GitHub Actions");
    let result = start_run(slug, branch, cfg, configuration, device);
    bar.finish_and_clear();
    let run = result?;
    ui::ok(format!(
        "Build #{} started  {}",
        run.number,
        style(&run.url).dim()
    ));
    Ok(run)
}

fn start_run(
    slug: &str,
    branch: &str,
    cfg: &Config,
    configuration: &str,
    device: &str,
) -> Result<Run> {
    // The run's title carries this id, which is how we find the run we started.
    let request_id = new_request_id();
    let fields = [
        format!("request_id={request_id}"),
        format!("scheme={}", cfg.scheme()),
        format!("configuration={configuration}"),
        format!("device={device}"),
        format!("runner={}", cfg.build.runner),
    ];
    let mut cmd = vec!["workflow", "run", WORKFLOW, "--repo", slug, "--ref", branch];
    for field in &fields {
        cmd.push("-f");
        cmd.push(field);
    }

    // Right after the first push GitHub needs a moment to register the workflow.
    let mut attempts = 0;
    loop {
        let out = proc::exec("gh", &cmd, None)?;
        if out.ok {
            break;
        }
        attempts += 1;
        let error = out.stderr.to_lowercase();
        let not_ready = error.contains("404")
            || error.contains("not found")
            || error.contains("workflow_dispatch");
        if !not_ready || attempts >= 10 {
            return Err(ui::hinted(
                "GitHub did not accept the build request",
                format!(
                    "{}\nThe workflow has to exist on the repository's default branch.",
                    out.stderr
                ),
            ));
        }
        sleep(Duration::from_secs(3));
    }

    for _ in 0..40 {
        sleep(Duration::from_secs(2));
        let out = proc::exec(
            "gh",
            &[
                "run",
                "list",
                "--repo",
                slug,
                "--workflow",
                WORKFLOW,
                "--event",
                "workflow_dispatch",
                "--limit",
                "10",
                "--json",
                "databaseId,displayTitle,number,url",
            ],
            None,
        )?;
        if !out.ok {
            continue;
        }
        let runs: Value = serde_json::from_str(&out.stdout).unwrap_or(Value::Null);
        let found = runs.as_array().and_then(|list| {
            list.iter().find(|run| {
                run["displayTitle"]
                    .as_str()
                    .is_some_and(|title| title.contains(&request_id))
            })
        });
        if let Some(run) = found {
            let id = run["databaseId"]
                .as_u64()
                .context("GitHub returned a run without an id")?;
            return Ok(Run {
                id: id.to_string(),
                number: run["number"].as_u64().unwrap_or(0),
                url: run["url"].as_str().unwrap_or_default().to_string(),
            });
        }
    }
    bail!("the build was requested, but it did not show up on GitHub within 80 seconds")
}

fn new_request_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    format!("sb-{:x}", nanos ^ ((std::process::id() as u64) << 40))
}

fn api(path: &str) -> Result<Value> {
    let text = proc::run("gh", &["api", path], None)?;
    serde_json::from_str(&text).context("GitHub sent a response that could not be read")
}

/// Follows the run until it finishes, printing each step as it completes.
/// Returns the run's conclusion, such as `success` or `failure`.
fn watch(slug: &str, run: &Run) -> Result<String> {
    let jobs_path = format!("repos/{slug}/actions/runs/{}/jobs", run.id);
    let run_path = format!("repos/{slug}/actions/runs/{}", run.id);
    let bar = ui::spinner("Waiting for a macOS runner");
    let mut shown: HashSet<u64> = HashSet::new();
    let mut misses = 0;

    let conclusion = loop {
        match api(&jobs_path) {
            Ok(data) => {
                misses = 0;
                if let Some(job) = data["jobs"].get(0) {
                    for step in job["steps"].as_array().into_iter().flatten() {
                        let name = step["name"].as_str().unwrap_or_default();
                        if name.starts_with("Post ") || name == "Complete job" {
                            continue;
                        }
                        let label = if name == "Set up job" {
                            "Start macOS runner"
                        } else {
                            name
                        };
                        let number = step["number"].as_u64().unwrap_or(0);
                        match step["status"].as_str() {
                            Some("completed") if shown.insert(number) => {
                                let secs = seconds_between(
                                    step["started_at"].as_str(),
                                    step["completed_at"].as_str(),
                                );
                                let line = match step["conclusion"].as_str() {
                                    Some("success") => Some(ui::step(true, label, secs)),
                                    Some("failure") => Some(ui::step(false, label, secs)),
                                    _ => None,
                                };
                                if let Some(line) = line {
                                    bar.suspend(|| println!("{line}"));
                                }
                            }
                            Some("in_progress") => bar.set_message(label.to_string()),
                            _ => {}
                        }
                    }
                    if job["status"] == "completed" {
                        break job["conclusion"].as_str().unwrap_or("failure").to_string();
                    }
                } else if let Ok(info) = api(&run_path) {
                    // A run can fail before any job exists, e.g. an invalid workflow file.
                    if info["status"] == "completed" {
                        break info["conclusion"].as_str().unwrap_or("failure").to_string();
                    }
                }
            }
            Err(err) => {
                misses += 1;
                if misses >= 10 {
                    bar.finish_and_clear();
                    return Err(err.context("lost contact with GitHub while watching the build"));
                }
            }
        }
        sleep(Duration::from_secs(3));
    };

    bar.finish_and_clear();
    Ok(conclusion)
}

fn seconds_between(start: Option<&str>, end: Option<&str>) -> Option<u64> {
    let elapsed = parse_timestamp(end?)? - parse_timestamp(start?)?;
    u64::try_from(elapsed).ok()
}

/// Parses the start of an ISO 8601 timestamp (`2026-11-30T12:34:56...`) into
/// seconds since the Unix epoch. GitHub reports these in UTC.
fn parse_timestamp(text: &str) -> Option<i64> {
    let field = |from: usize, to: usize| -> Option<i64> { text.get(from..to)?.parse().ok() };
    let (year, month, day) = (field(0, 4)?, field(5, 7)?, field(8, 10)?);
    let (hour, minute, second) = (field(11, 13)?, field(14, 16)?, field(17, 19)?);

    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

fn finish(
    dir: &Path,
    cfg: &Config,
    slug: &str,
    run: &Run,
    configuration: &str,
    total: u64,
    no_open: bool,
) -> Result<()> {
    let out_dir = dir
        .join(".swiftbridge")
        .join("builds")
        .join(run.number.to_string());

    let bar = ui::spinner("Downloading results");
    let fetched = download(slug, run, &out_dir);
    bar.finish_and_clear();
    fetched?;
    ui::ok("Results downloaded");

    let meta: Value = fs::read_to_string(out_dir.join("build.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    let screenshot = out_dir.join("screenshot.png");

    let mut rows = vec![("App", format!("{} ({configuration})", cfg.app.name))];
    if let (Some(device), Some(runtime)) = (meta["device"].as_str(), meta["runtime"].as_str()) {
        rows.push(("Simulator", format!("{device} · {runtime}")));
    }
    if let Some(xcode) = meta["xcode"].as_str() {
        rows.push(("Toolchain", xcode.to_string()));
    }
    rows.push(("Time", ui::duration(total)));
    if screenshot.exists() {
        let shown = screenshot.strip_prefix(dir).unwrap_or(&screenshot);
        rows.push(("Screenshot", shown.display().to_string()));
    }

    println!();
    ui::panel("Build succeeded", &rows, Tone::Good);
    println!("  {}", style(&run.url).dim());
    println!();

    if screenshot.exists() && !no_open {
        open_file(&screenshot);
    }
    Ok(())
}

fn download(slug: &str, run: &Run, out_dir: &Path) -> Result<()> {
    let target = out_dir.to_string_lossy().to_string();
    let mut last_error = String::new();
    // The artifact can take a few seconds to appear after the job ends.
    for attempt in 0..4 {
        if attempt > 0 {
            sleep(Duration::from_secs(3));
        }
        if out_dir.exists() {
            fs::remove_dir_all(out_dir).context("cannot clear the previous results")?;
        }
        fs::create_dir_all(out_dir).context("cannot create the results folder")?;
        let out = proc::exec(
            "gh",
            &[
                "run", "download", &run.id, "--repo", slug, "--name", ARTIFACT, "--dir", &target,
            ],
            None,
        )?;
        if out.ok {
            return Ok(());
        }
        last_error = out.stderr;
    }
    bail!("could not download the build results: {last_error}")
}

fn open_file(path: &Path) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = Command::new(program)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Prints the compiler errors from a failed run, or the end of its log.
fn report_failure(slug: &str, run: &Run) {
    let bar = ui::spinner("Reading the build log");
    let mut log = String::new();
    for attempt in 0..4 {
        if attempt > 0 {
            sleep(Duration::from_secs(3));
        }
        let out = proc::exec(
            "gh",
            &["run", "view", &run.id, "--repo", slug, "--log-failed"],
            None,
        );
        if let Ok(out) = out {
            if out.ok && !out.stdout.is_empty() {
                log = out.stdout;
                break;
            }
        }
    }
    bar.finish_and_clear();

    let lines: Vec<&str> = log
        .lines()
        .map(log_message)
        .filter(|line| !line.trim().is_empty())
        .collect();

    let mut errors: Vec<&str> = Vec::new();
    for line in &lines {
        let is_error = line.contains(": error: ") || line.starts_with("error: ");
        if is_error && !errors.contains(line) {
            errors.push(line);
        }
    }

    if !errors.is_empty() {
        ui::section("Errors");
        for line in errors.iter().take(20) {
            match strip_workspace(line).split_once(": error: ") {
                Some((place, message)) => {
                    ui::fail(style(place).bold());
                    println!("    {message}");
                }
                None => ui::fail(line.trim_start_matches("error: ")),
            }
        }
        if errors.len() > 20 {
            ui::hint(format!("and {} more", errors.len() - 20));
        }
    } else if !lines.is_empty() {
        ui::section("Last lines of the log");
        let from = lines.len().saturating_sub(15);
        for line in &lines[from..] {
            println!("    {}", style(line).dim());
        }
    }
}

/// Reduces a `gh run view --log` line (`job<TAB>step<TAB>timestamp message`)
/// to just the message.
fn log_message(line: &str) -> &str {
    let message = line.rsplit('\t').next().unwrap_or(line);
    let is_timestamp =
        |word: &str| word.len() >= 20 && word.ends_with('Z') && word.as_bytes()[4] == b'-';
    match message.split_once(' ') {
        Some((first, rest)) if is_timestamp(first) => rest,
        None if is_timestamp(message) => "",
        _ => message,
    }
}

/// Turns `/Users/runner/work/<repo>/<repo>/Sources/App.swift` into `Sources/App.swift`.
fn strip_workspace(line: &str) -> &str {
    if let Some(index) = line.find("/work/") {
        let mut parts = line[index + "/work/".len()..].splitn(3, '/');
        if let (Some(_), Some(_), Some(tail)) = (parts.next(), parts.next(), parts.next()) {
            return tail;
        }
    }
    line
}
