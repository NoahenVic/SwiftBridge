//! `swiftbridge build`: syncs the source to GitHub, runs the macOS workflow,
//! shows its progress and brings the simulator screenshot back.

use crate::cli::BuildArgs;
use crate::commands::{device, install};
use crate::config::{self, Config};
use crate::live::Live;
use crate::mascot::Mood;
use crate::proc;
use crate::ui::{self, Tone};
use anyhow::{anyhow, bail, Context, Result};
use console::style;
use dialoguer::Select;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod signing_files;

const WORKFLOW: &str = "swiftbridge.yml";
const ARTIFACT: &str = "swiftbridge-output";
/// The build workflow as a new project gets it.
const CURRENT_WORKFLOW: &str = include_str!("../../templates/workflow.yml");
pub(super) const RUNTIME_FILE: &str = ".github/swiftbridge/sim_runtime.py";
pub(super) const RUNTIME: &str = include_str!("../../templates/sim_runtime.py");
// Only upgrade exact copies of generated workflows, normalized to LF.
// The older templates also matched simulator names case-sensitively.
const PREVIOUS_WORKFLOWS: &[&str] = &[
    "a1f821e6aaba93188c3c067d8d68850fef7f94a4c69fcac48af321d2fb37b866",
    "503c5b65b26407deb34adfd0868b6bf2f6cd74a82a392549ee4f9ef6608748e1",
    // v0.2.0, v0.3.0–v0.6.0 and v0.7.0–v0.8.0, respectively.
    "a952886403b7ffbc767733dc6eeb53b44f065f9162a0abe4bc40fb22a5b3cb37",
    "782a9878ebced62fa55e5a9f23da17aa5e9c1c9fa89e7bf6e4fbf15fd0e3bd35",
    "e03081063a0d847de24002761fad4c9bfa109ccb71080def45ae8bc4efe6cf95",
    // Xcode 27 previews.
    "3c1dfa65dcf44e8d56f15e0e92a3e839237645a7a71cd174d7018c5526cc9096",
    "7229647538be49016df9f9fe923209ac86ccda8b99fee78cf23c80bf7f9b0c03",
];
const PREVIEW_RUNTIMES: &[&str] = &[
    "abb2a95d6b38ebfd78a637e5a940959db2d58e3bf8e1a3f407895dddfd3e6c95",
    "819876820e3fc1deaeb7e752d556faa467ac61f7e4941c5135eac9ab833a0d88",
    "b8f87843d7acc4f231142dae4c47bfa5d384c8e4a4e59af3d7b54fcad00bfa8d",
    "114f1c30271ed5b19d848ebd8801023951dc0283e77d0c6419f870dd680c3019",
    "5b3a0472085d6d74a750ec96a5e4cfc132e680c114abd0e0e586ed6ff8485150",
    "1d7559f07d4d180ba85d39882b4815ec015aaa2d675628addddd0e18b6f62181",
    "292639e1240aaa304b44aa9e7b2be613114d3d9c4ffb15bcfa57817f093c8fdf",
    "288ded73aca17c77f56bf7c8d42e1307f2209e3752e92b06688ac6fd50312b7c",
    "be744ab484148c1f088b66c385ef1978c70a6100fe63430603c74153755d7971",
    "1eba1ccb845d3a55f05d892a3fba582074f9ccd026848753caeb737cabddcfcc",
    "ba6217818129b9058c1120cde70fff78bcd4a6c889b7f508738d6bc478a72c8a",
    "342d8a67f4e1d53ee3f0cc98477ec6862bc0ede927de6a167a44695d3a79d5ea",
    "1c96101cbbbb339524af722313936fdc87d9d15603b29627f535b005aa9249b5",
];
/// Where that workflow can be read, for copying a step out of it by hand.
const WORKFLOW_ONLINE: &str =
    "https://github.com/NoahenVic/SwiftBridge/blob/main/templates/workflow.yml";

pub(crate) struct Run {
    pub(crate) id: String,
    pub(crate) number: u64,
    pub(crate) url: String,
    pub(crate) created_at: Option<String>,
}

/// How watching a run ended.
pub(crate) enum Watched {
    /// The run finished, with this conclusion (`success`, `failure`, ...).
    Finished(String),
    /// The run reached the step it was asked to wait for, and is still going.
    Reached(Value),
}

pub(super) fn check_runner(runner: &str) {
    if matches!(
        runner,
        "macos-15" | "macos-15-large" | "macos-15-xlarge" | "macos-15-intel"
    ) {
        ui::warn(format!("GitHub plans to retire {runner}. For Xcode 27, set runner = \"xcode-27\" under [build] in swiftbridge.toml."));
    }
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
    if args.both_displays && !device.eq_ignore_ascii_case(device::DUO) {
        bail!("Use `sb build --device \"iPhone Duo\" --both-displays` to capture both displays.");
    }
    crate::memory::remember_app(&dir);

    let what = if args.ipa {
        format!("{} · {configuration} · with .ipa", cfg.app.name)
    } else {
        format!("{} · {configuration}", cfg.app.name)
    };
    ui::title("build", &what);
    println!();
    check_runner(&cfg.build.runner);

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
    // Before the source is synced, so that a workflow replaced here is
    // pushed with everything else.
    ensure_workflow(&dir, args.ipa, args.both_displays)?;

    let slug = ensure_repository(&dir, &cfg, args.yes)?;
    let (source, commit) = sync_source(&dir, &slug)?;
    let branch = source.branch;

    let started = Instant::now();
    let mut fields = vec![
        format!("scheme={}", cfg.scheme()),
        format!("configuration={configuration}"),
        format!("device={device}"),
        format!("runner={}", cfg.build.runner),
    ];
    // Named only when asked for: GitHub refuses a run that is given an input
    // its workflow does not have, and an older project's workflow has no
    // `ipa`.
    if args.ipa {
        fields.push("ipa=true".to_string());
    }
    if args.both_displays {
        fields.push("both_displays=true".to_string());
    }
    let mut attempt = 1;
    let (run, live, conclusion) = loop {
        let run = dispatch(&slug, &branch, WORKFLOW, &fields, "build", "Build", &commit)?;

        // From here the mascot keeps the user company: amber while the build
        // waits in GitHub's queue, blue once a Mac has picked it up.
        let live = Live::start("Waiting for a macOS runner", Mood::Waiting);

        // Leaving with Ctrl+C does not stop the runner, so say how to.
        ui::set_interrupt_note(Some(format!(
            "The build keeps running on GitHub. To stop it:\ngh run cancel {} --repo {slug}",
            run.id
        )));
        let watched = watch(&slug, &run, &live, None);
        ui::set_interrupt_note(None);
        let conclusion = match watched {
            Ok(Watched::Finished(conclusion)) => conclusion,
            Ok(Watched::Reached(_)) => unreachable!("no step was given to wait for"),
            Err(err) => {
                live.clear();
                return Err(err);
            }
        };

        let failed = conclusion != "success" && conclusion != "cancelled";
        if failed && attempt < RUNNER_ATTEMPTS && had_no_runner(&slug, &run) {
            live.clear();
            announce_retry(attempt);
            attempt += 1;
            continue;
        }
        break (run, live, conclusion);
    };
    let total = started.elapsed().as_secs();

    match conclusion.as_str() {
        "success" => succeed(
            &dir,
            &cfg,
            &slug,
            &run,
            configuration,
            &device,
            total,
            &args,
            live,
        ),
        "cancelled" => {
            live.clear();
            Err(ui::hinted("The build was cancelled", run.url))
        }
        _ => fail(&cfg, &slug, &run, configuration, total, live),
    }
}

/// Whether a build workflow can be asked for an .ipa: whether it has the
/// `ipa` input. One written before that input existed does not.
fn packages_ipa(workflow: &str) -> bool {
    workflow.lines().any(|line| line.trim() == "ipa:")
}

// Check the nearest existing parent before creating a folder under .github.
pub(super) fn check_generated_path(dir: &Path, path: &Path) -> Result<()> {
    let root = dir.canonicalize()?;
    for candidate in path.ancestors() {
        match candidate.symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            result => {
                let meta = result?;
                let expected = if candidate == path {
                    meta.is_file()
                } else {
                    meta.is_dir()
                };
                anyhow::ensure!(
                    expected && candidate.canonicalize()?.starts_with(&root),
                    "Keep SwiftBridge workflow files inside the project. Check {}.",
                    candidate.display()
                );
                return Ok(());
            }
        }
    }
    bail!("Cannot find the project folder.")
}

pub(super) fn install_runtime(dir: &Path) -> Result<bool> {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let path = dir.join(RUNTIME_FILE);
    check_generated_path(dir, &path)?;
    if path.try_exists()? {
        let current = fs::read_to_string(&path)?.replace("\r\n", "\n");
        if current == RUNTIME {
            return Ok(false);
        }
        anyhow::ensure!(
            PREVIEW_RUNTIMES
                .contains(&format!("{:x}", Sha256::digest(current.as_bytes())).as_str()),
            "Review your changes to {RUNTIME_FILE} before updating the build workflow."
        );
        fs::write(&path, RUNTIME)?;
        return Ok(true);
    }
    fs::create_dir_all(path.parent().unwrap())?;
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?
        .write_all(RUNTIME.as_bytes())?;
    Ok(true)
}

/// Refresh generated projects before showing the changes to sync. Customized
/// workflows keep the existing opt-in replacement for old IPA builds.
fn ensure_workflow(dir: &Path, ipa: bool, both_displays: bool) -> Result<()> {
    use sha2::{Digest, Sha256};
    let path = dir.join(".github/workflows").join(WORKFLOW);
    let text = fs::read_to_string(&path)
        .context("cannot read the build workflow")?
        .replace("\r\n", "\n");
    let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
    let generated = text == CURRENT_WORKFLOW || PREVIOUS_WORKFLOWS.contains(&digest.as_str());
    if generated {
        check_generated_path(dir, &path)?;
    }
    if both_displays {
        anyhow::ensure!(
            generated || text.lines().any(|line| line.trim() == "both_displays:"),
            "This customized workflow has no both_displays input. Merge the Duo screenshot steps from {WORKFLOW_ONLINE} before using --both-displays."
        );
        super::sim::install_screen_helper(dir)?;
    } else if generated {
        install_runtime(dir)?;
    }
    if generated {
        if text != CURRENT_WORKFLOW {
            fs::write(&path, CURRENT_WORKFLOW)?;
            ui::info("Updated the generated build workflow for simulator runtimes and iPhone Duo screenshots.");
        }
        return Ok(());
    }
    if !ipa || packages_ipa(&text) {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        return Err(ui::hinted(
            "This project's build workflow cannot make an .ipa yet",
            format!(
                "It was written by an earlier SwiftBridge. Run `swiftbridge build --ipa` in a terminal to have it replaced,\nor copy the `ipa` input and the \"Package for iPhone\" step into .github/workflows/{WORKFLOW} from\n{WORKFLOW_ONLINE}"
            ),
        ));
    }

    ui::info("This project's build workflow was written by an earlier SwiftBridge and cannot make an .ipa yet.");
    let choice = Select::with_theme(&ui::theme())
        .with_prompt(format!(
            "Replace .github/workflows/{WORKFLOW} with the current one?"
        ))
        .items([
            "Replace it  (changes you made to that file go; git keeps the old one)",
            "Cancel",
        ])
        .default(0)
        .interact()
        .context("could not read your choice")?;
    if choice != 0 {
        bail!("cancelled before changing the build workflow");
    }
    check_generated_path(dir, &path)?;
    install_runtime(dir)?;
    // Shell on the runner needs Unix line endings.
    fs::write(&path, CURRENT_WORKFLOW.replace("\r\n", "\n"))
        .context("cannot write the build workflow")?;
    ui::ok("Replaced the build workflow with the current one");
    Ok(())
}

/// The .ipa among a build's results, when the build made one.
pub(crate) fn find_ipa(out_dir: &Path) -> Option<PathBuf> {
    fs::read_dir(out_dir)
        .ok()?
        .filter_map(|item| Some(item.ok()?.path()))
        .find(|path| {
            path.extension()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("ipa"))
        })
}

/// A file's size as a person reads it: "840 KB", "3.4 MB".
fn file_size(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    } else {
        format!("{} KB", bytes.div_ceil(1000))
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
pub(crate) fn ensure_repository(dir: &Path, cfg: &Config, yes: bool) -> Result<String> {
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

    let visibility = choose_visibility(yes)?;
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

fn choose_visibility(yes: bool) -> Result<Visibility> {
    if yes {
        return Ok(PRIVATE);
    }
    if !std::io::stdin().is_terminal() {
        return Err(ui::hinted(
            "This project is not on GitHub yet",
            "Run `swiftbridge build --yes` to create a private repository, or add a GitHub remote named `origin`.",
        ));
    }

    ui::info("This project is not on GitHub yet, so SwiftBridge will create a repository for it.");
    let choice = Select::with_theme(&ui::theme())
        .with_prompt("Repository visibility")
        .items([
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
pub(crate) fn parse_slug(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let rest = if let Some((scheme, address)) = url.split_once("://") {
        let (authority, path) = address.split_once('/')?;
        let host = authority.rsplit('@').next()?.to_ascii_lowercase();
        match (scheme.to_ascii_lowercase().as_str(), host.as_str()) {
            ("https", "github.com" | "github.com:443")
            | ("ssh", "github.com" | "github.com:22" | "ssh.github.com:443")
            | ("git" | "http", "github.com") => path,
            _ => return None,
        }
    } else {
        let (host, rest) = url.split_once(':')?;
        if !host.rsplit('@').next()?.eq_ignore_ascii_case("github.com") {
            return None;
        }
        rest.trim_start_matches('/')
    };
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if parts.next().is_some()
        || [owner, name].iter().any(|part| {
            matches!(*part, "" | "." | "..")
                || !part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        })
    {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

/// The repository and run that a line of this program's output names, as in
/// "Build #5 started  https://github.com/owner/name/actions/runs/123".
pub(crate) fn run_in(line: &str) -> Option<(String, String)> {
    let rest = line.split_once("https://github.com/")?.1;
    let (slug, id) = rest.split_once("/actions/runs/")?;
    let id: String = id.chars().take_while(char::is_ascii_digit).collect();
    let mut parts = slug.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if owner.is_empty() || name.is_empty() || parts.next().is_some() || id.is_empty() {
        return None;
    }
    Some((slug.to_string(), id))
}

/// Validate before staging and retain the exact push destination for live edits.
pub(crate) fn sync_source(dir: &Path, slug: &str) -> Result<(LiveSource, String)> {
    let branch = proc::run("git", &["symbolic-ref", "--short", "HEAD"], Some(dir))?;
    let urls = proc::run(
        "git",
        &["remote", "get-url", "--push", "--all", "origin"],
        Some(dir),
    )?;
    if urls.is_empty()
        || !urls
            .lines()
            .all(|url| parse_slug(url).is_some_and(|push| push.eq_ignore_ascii_case(slug)))
    {
        bail!("Git fetch and every push destination must point to the same GitHub repository. Check the push URLs of origin before syncing.");
    }
    let source = LiveSource {
        branch,
        destination: LiveSource::digest(&urls),
    };
    let bar = ui::spinner("Syncing source");
    let result = sync_checked(dir, Some(&source), |_| false);
    bar.finish_and_clear();
    let (branch, sha, changed) = result?;

    let what = match changed {
        0 => "no local changes".to_string(),
        1 => "1 file changed".to_string(),
        n => format!("{n} files changed"),
    };
    ui::ok(format!(
        "Source synced  {}",
        style(format!("{what} · {branch}@{sha:.8}")).dim()
    ));
    Ok((source, sha))
}

/// Commits whatever changed and pushes it. Returns the branch, the short
/// commit id and how many files changed.
pub(crate) fn commit_and_push(dir: &Path) -> Result<(String, String, usize)> {
    sync_on_branch(dir, None, |_| false)
}

/// A live session keeps reading the same repository and branch for its
/// entire lifetime. Remember only a digest of Git's push URLs, which may
/// contain credentials and can differ from the fetch URL.
#[derive(Clone)]
pub(crate) struct LiveSource {
    pub(crate) branch: String,
    destination: [u8; 32],
}

impl LiveSource {
    pub(crate) fn new(dir: &Path, branch: String) -> Result<Self> {
        Ok(Self {
            branch,
            destination: Self::destination(dir)?,
        })
    }

    fn destination(dir: &Path) -> Result<[u8; 32]> {
        let urls = proc::run(
            "git",
            &["remote", "get-url", "--push", "--all", "origin"],
            Some(dir),
        )?;
        Ok(Self::digest(&urls))
    }

    fn digest(urls: &str) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        Sha256::digest(urls).into()
    }

    fn check(&self, dir: &Path, branch: &str) -> Result<()> {
        if self.branch != branch {
            bail!("the project changed branches while the simulator was open");
        }
        if Self::destination(dir)? != self.destination {
            bail!("the Git push destination changed while the simulator was open");
        }
        Ok(())
    }
}

/// During a live session only sync the branch the Mac is fetching. If a
/// connection fails, retry the same checked object rather than staging again.
pub(super) fn sync_on_branch(
    dir: &Path,
    expected: Option<&LiveSource>,
    retry: impl FnMut(&str) -> bool,
) -> Result<(String, String, usize)> {
    let (branch, commit, changed) = sync_checked(dir, expected, retry)?;
    let short = proc::run("git", &["rev-parse", "--short", &commit], Some(dir))?;
    Ok((branch, short, changed))
}

fn sync_checked(
    dir: &Path,
    expected: Option<&LiveSource>,
    mut retry: impl FnMut(&str) -> bool,
) -> Result<(String, String, usize)> {
    let branch = proc::run("git", &["symbolic-ref", "--short", "HEAD"], Some(dir))?;
    if let Some(source) = expected {
        source.check(dir, &branch)?;
    }
    ensure_ignored(dir)?;
    signing_files::check_files(dir)?;
    proc::run("git", &["add", "-A"], Some(dir))?;
    signing_files::check_files(dir)?;
    let pending = proc::run("git", &["status", "--porcelain"], Some(dir))?;
    let changed = pending
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count();

    if changed > 0 {
        let commit = proc::exec(
            "git",
            &["commit", "--quiet", "-m", "Sync from swiftbridge"],
            Some(dir),
        )?;
        if !commit.ok {
            if commit.stderr.contains("tell me who you are") || commit.stderr.contains("user.email")
            {
                return Err(ui::hinted(
                    "Git does not know your name and email yet",
                    "Run `git config --global user.name \"Your Name\"`\nand `git config --global user.email you@example.com`, then try again.",
                ));
            }
            bail!("git could not commit your changes: {}", commit.stderr);
        }
    }

    let head = proc::exec(
        "git",
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        Some(dir),
    )?;
    if !head.ok {
        bail!("there is nothing to build yet: the project has no files");
    }
    signing_files::check_history(dir, &head.stdout, &branch)?;

    // Send only the commit we checked, even if an editor commits during sync.
    loop {
        // The user can switch projects during a long offline retry.
        if let Some(source) = expected {
            let current = proc::run("git", &["symbolic-ref", "--short", "HEAD"], Some(dir))?;
            source.check(dir, &current)?;
        }
        let push = proc::exec(
            "git",
            &[
                "-c",
                "credential.helper=",
                "-c",
                "credential.helper=!gh auth git-credential",
                "push",
                "--quiet",
                "--no-follow-tags",
                "origin",
                &format!("{}:refs/heads/{branch}", head.stdout),
            ],
            Some(dir),
        )?;
        if push.ok {
            break;
        }
        if keeps_email_private(&push.stderr) {
            return Err(ui::hinted(
                "GitHub refused the push: it would publish an email address you keep private",
                private_email_advice(noreply_address().as_deref()),
            ));
        }
        if retry(&push.stderr) {
            continue;
        }
        return Err(ui::hinted(
            "Could not push your code to GitHub",
            push.stderr,
        ));
    }
    // A push by object ID cannot use -u. Keep the usual upstream for this branch.
    let upstream = format!("origin/{branch}");
    if proc::exec(
        "git",
        &["rev-parse", "--abbrev-ref", "@{upstream}"],
        Some(dir),
    )?
    .stdout
        != upstream
    {
        let _ = proc::exec(
            "git",
            &["branch", "--set-upstream-to", &upstream, "--", &branch],
            Some(dir),
        );
    }
    Ok((branch, head.stdout, changed))
}

/// True when GitHub turned a push down because a commit in it carries an
/// email address that the account is set to keep private.
fn keeps_email_private(stderr: &str) -> bool {
    stderr.contains("GH007") || stderr.contains("email privacy restrictions")
}

/// The address GitHub gives the signed-in account to commit with in place of
/// a private one. None when GitHub cannot be asked.
fn noreply_address() -> Option<String> {
    let user = api("user").ok()?;
    let (id, login) = (user["id"].as_u64()?, user["login"].as_str()?);
    Some(format!("{id}+{login}@users.noreply.github.com"))
}

/// What to do about a push refused for a private email address. The commit
/// that was just made carries that address too, so it is made again.
fn private_email_advice(noreply: Option<&str>) -> String {
    let address =
        noreply.unwrap_or("<the noreply address shown at https://github.com/settings/emails>");
    format!(
        "Git puts an address on your commits that your GitHub account does not show to others.\n\
         To commit to this project with the address GitHub gives you for that, run in its folder:\n\
         \x20 git config user.email \"{address}\"\n\
         \x20 git commit --amend --reset-author --no-edit\n\
         and build again. Earlier commits that were never pushed need the same change.\n\
         The setting itself is at https://github.com/settings/emails"
    )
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

/// Starts a workflow run with the given `name=value` inputs. `what` and
/// `label` name it in messages: "build" and "Build", say.
pub(crate) fn dispatch(
    slug: &str,
    branch: &str,
    workflow: &str,
    fields: &[String],
    what: &str,
    label: &str,
    commit: &str,
) -> Result<Run> {
    let bar = ui::spinner(format!("Starting the {what} on GitHub Actions"));
    let result = start_run(
        slug,
        branch,
        workflow,
        fields,
        &new_request_id(commit),
        false,
    );
    bar.finish_and_clear();
    let run = result?;
    ui::ok(format!(
        "{label} #{} started  {}",
        run.number,
        style(&run.url).dim()
    ));
    Ok(run)
}

// Newer gh versions print the created run URL. Accept only the repository we
// dispatched to. Build artifacts still need the workflow's build number.
fn dispatched_id(slug: &str, output: &str) -> Option<String> {
    output.split_whitespace().find_map(|word| {
        let (repo, id) = run_in(word)?;
        (repo.eq_ignore_ascii_case(slug)
            && word == format!("https://github.com/{repo}/actions/runs/{id}")
            && id.parse::<u64>().is_ok_and(|n| n > 0))
        .then_some(id)
    })
}

#[derive(Debug)]
pub(super) struct DispatchUnconfirmed;

impl std::fmt::Display for DispatchUnconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GitHub may have started the run, but its ID was not confirmed")
    }
}

pub(super) fn start_run(
    slug: &str,
    branch: &str,
    workflow: &str,
    fields: &[String],
    request_id: &str,
    session: bool,
) -> Result<Run> {
    let request_field = format!("request_id={request_id}");
    let mut cmd = vec!["workflow", "run", workflow, "--repo", slug, "--ref", branch];
    for field in std::iter::once(&request_field).chain(fields) {
        cmd.push("-f");
        cmd.push(field);
    }

    // Right after the first push GitHub needs a moment to register the workflow.
    let mut attempts = 0;
    loop {
        let out = proc::exec("gh", &cmd, None)?;
        if out.ok {
            if session {
                if let Some(id) =
                    dispatched_id(slug, &out.stdout).or_else(|| dispatched_id(slug, &out.stderr))
                {
                    return Ok(Run {
                        url: format!("https://github.com/{slug}/actions/runs/{id}"),
                        number: 0,
                        id,
                        created_at: None,
                    });
                }
            }
            break;
        }
        attempts += 1;
        let error = out.stderr.to_lowercase();
        // Only retry a rejection that says the workflow is not registered.
        // A transport error can include the endpoint or workflow name too.
        let not_ready = error.contains("http 404")
            || error.contains("could not find any workflows named")
            || error.contains("does not have 'workflow_dispatch' trigger");
        if !not_ready || attempts >= 10 {
            if !not_ready
                && !["http 400", "http 401", "http 403", "http 422"]
                    .iter()
                    .any(|status| error.contains(status))
            {
                return Err(anyhow!("{}", out.stderr).context(DispatchUnconfirmed));
            }
            return Err(ui::hinted(
                "GitHub did not accept the request",
                format!(
                    "{}\nThe workflow has to exist on the repository's default branch.",
                    out.stderr
                ),
            ));
        }
        sleep(Duration::from_secs(3));
    }

    for attempt in 0..=40 {
        if attempt > 0 {
            sleep(Duration::from_secs(2));
        }
        if let Some(run) = find_request(
            slug,
            workflow,
            request_id,
            if attempt < 3 { "10" } else { "100" },
        ) {
            return Ok(run);
        }
    }
    Err(
        anyhow!("the run was requested, but it did not show up on GitHub within 80 seconds")
            .context(DispatchUnconfirmed),
    )
}

pub(super) fn matches_request(title: &str, request_id: &str) -> bool {
    title == request_id || title.ends_with(&format!("[{request_id}]"))
}

fn find_request(slug: &str, workflow: &str, request_id: &str, limit: &str) -> Option<Run> {
    let out = proc::exec(
        "gh",
        &[
            "run",
            "list",
            "--repo",
            slug,
            "--workflow",
            workflow,
            "--event",
            "workflow_dispatch",
            "--limit",
            limit,
            "--json",
            "databaseId,displayTitle,number,url,createdAt",
        ],
        None,
    )
    .ok()?;
    if !out.ok {
        return None;
    }
    let runs: Value = serde_json::from_str(&out.stdout).unwrap_or(Value::Null);
    let mut matched = runs.as_array()?.iter().filter(|run| {
        run["displayTitle"]
            .as_str()
            .is_some_and(|title| matches_request(title, request_id))
    });
    if let Some(run) = matched.next() {
        if matched.next().is_some() {
            return None;
        }
        let id = run["databaseId"].as_u64().filter(|id| *id != 0)?;
        return Some(Run {
            id: id.to_string(),
            number: run["number"].as_u64().unwrap_or(0),
            url: run["url"].as_str().unwrap_or_default().to_string(),
            created_at: run["createdAt"].as_str().map(str::to_owned),
        });
    }
    None
}

// Carry the checked commit in the existing workflow input so older default
// branches keep accepting dispatches without a new required input.
pub(super) fn new_request_id(commit: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    format!(
        "sb-{:x}-{commit}",
        nanos ^ ((std::process::id() as u64) << 40)
    )
}

fn api(path: &str) -> Result<Value> {
    let text = proc::run("gh", &["api", path], None)?;
    serde_json::from_str(&text).context("GitHub sent a response that could not be read")
}

// A hosted Mac can stay queued for minutes. Only back off when GitHub
// explicitly says it is waiting. Active jobs, transient API errors and
// sharing a live session keep their short polling intervals.
fn poll_seconds(status: Option<&str>, elapsed: Duration) -> u64 {
    if matches!(status, Some("queued" | "waiting" | "pending" | "requested")) {
        match elapsed.as_secs() {
            15..=59 => 6,
            60.. => 9,
            _ => 3,
        }
    } else {
        3
    }
}

/// Follows the run, printing each step as it completes, until it finishes or
/// (when `until` names a step) until that step has started.
pub(crate) fn watch(slug: &str, run: &Run, live: &Live, until: Option<&str>) -> Result<Watched> {
    let jobs_path = format!("repos/{slug}/actions/runs/{}/jobs", run.id);
    let run_path = format!("repos/{slug}/actions/runs/{}", run.id);
    let mut shown: HashSet<u64> = HashSet::new();
    let mut named: HashSet<u64> = HashSet::new();
    let mut misses = 0;
    let started = Instant::now();

    loop {
        let mut pause = 3;
        match api(&jobs_path) {
            Ok(data) => {
                misses = 0;
                if let Some(job) = data["jobs"].get(0) {
                    pause = poll_seconds(job["status"].as_str(), started.elapsed());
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
                                match step["conclusion"].as_str() {
                                    Some("success") => live.println(ui::step(true, label, secs)),
                                    Some("failure") => live.println(ui::step(false, label, secs)),
                                    _ => {}
                                }
                            }
                            Some("in_progress") => {
                                if until == Some(name) {
                                    return Ok(Watched::Reached(job.clone()));
                                }
                                pause = 3;
                                if until.is_some()
                                    && matches!(name, "Open session" | "Share session address")
                                {
                                    pause = 1;
                                }
                                // A Mac has picked the run up, so the wait is over.
                                live.set_mood(Mood::Calm);
                                live.set_message(label);
                                // Output that cannot be animated has no
                                // status line, so the step is named once,
                                // on a line of its own. Without it a long
                                // step looks like nothing is happening.
                                if !live.animated() && named.insert(number) {
                                    live.println(ui::doing(label));
                                }
                            }
                            _ => {}
                        }
                    }
                    if job["status"] == "completed" {
                        let conclusion = job["conclusion"].as_str().unwrap_or("failure");
                        return Ok(Watched::Finished(conclusion.to_string()));
                    }
                } else if let Ok(info) = api(&run_path) {
                    // A run can fail before any job exists, e.g. an invalid workflow file.
                    if info["status"] == "completed" {
                        let conclusion = info["conclusion"].as_str().unwrap_or("failure");
                        return Ok(Watched::Finished(conclusion.to_string()));
                    }
                    pause = poll_seconds(info["status"].as_str(), started.elapsed());
                }
            }
            Err(err) => {
                misses += 1;
                if misses >= 10 {
                    return Err(err.context("lost contact with GitHub while watching the run"));
                }
            }
        }
        sleep(Duration::from_secs(pause));
    }
}

pub(super) fn seconds_between(start: Option<&str>, end: Option<&str>) -> Option<u64> {
    let elapsed = parse_timestamp(end?)? - parse_timestamp(start?)?;
    u64::try_from(elapsed).ok()
}

/// Parses the start of an ISO 8601 timestamp (`2026-11-30T12:34:56...`) into
/// seconds since the Unix epoch. GitHub reports these in UTC.
pub(super) fn parse_timestamp(text: &str) -> Option<i64> {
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

/// Downloads the results, lets the mascot celebrate and shows the summary.
#[allow(clippy::too_many_arguments)]
fn succeed(
    dir: &Path,
    cfg: &Config,
    slug: &str,
    run: &Run,
    configuration: &str,
    wanted: &str,
    total: u64,
    args: &BuildArgs,
    live: Live,
) -> Result<()> {
    let builds = dir.join(".swiftbridge").join("builds");
    let out_dir = builds.join(run.number.to_string());
    live.set_message("Downloading results");
    match download(slug, run, &builds, args.both_displays) {
        Ok(Some(previous)) => live.println(ui::info_line(format!(
            "Previous results are in {}",
            previous.display()
        ))),
        Ok(None) => {}
        Err(err) => {
            live.clear();
            return Err(err);
        }
    }

    live.finish(
        Mood::Success,
        "Build succeeded",
        &format!("{} is running in the simulator", cfg.app.name),
    );

    let meta: Value = fs::read_to_string(out_dir.join("build.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    let screenshot = out_dir.join("screenshot.png");
    // The Mac says which simulators it has, for the picker to offer next time.
    device::learn(&meta);

    let mut rows = vec![("App", format!("{} ({configuration})", cfg.app.name))];
    if let (Some(device), Some(runtime)) = (meta["device"].as_str(), meta["runtime"].as_str()) {
        rows.push(("Simulator", format!("{device} · {runtime}")));
    }
    if let Some(xcode) = meta["xcode"].as_str() {
        rows.push(("Toolchain", xcode.to_string()));
    }
    rows.push(("Time", ui::duration(total)));
    if args.both_displays {
        for (label, file) in [
            ("Outer", "screenshot-outer.png"),
            ("Inner", "screenshot-inner.png"),
        ] {
            let path = out_dir.join(file);
            rows.push((
                label,
                path.strip_prefix(dir)
                    .unwrap_or(&path)
                    .display()
                    .to_string(),
            ));
        }
    } else if screenshot.exists() {
        let shown = screenshot.strip_prefix(dir).unwrap_or(&screenshot);
        rows.push(("Screenshot", shown.display().to_string()));
    }
    let ipa = find_ipa(&out_dir);
    if let Some(ipa) = &ipa {
        let shown = ipa.strip_prefix(dir).unwrap_or(ipa).display().to_string();
        let size = fs::metadata(ipa).map(|file| file_size(file.len()));
        rows.push(match size {
            Ok(size) => ("iPhone app", format!("{shown}  ({size})")),
            Err(_) => ("iPhone app", shown),
        });
    }

    println!();
    ui::panel(&format!("Build #{}", run.number), &rows, Tone::Good);
    println!("  {}", style(&run.url).dim());
    if let Some(note) = device::mismatch(wanted, meta["device"].as_str()) {
        println!();
        ui::warn(note);
        ui::hint("Pick one this Mac has with `swiftbridge device`.");
    }
    if args.ipa {
        println!();
        if ipa.is_some() {
            install::after_build();
        } else {
            ui::warn("The build brought back no .ipa.");
            ui::hint("The \"Package for iPhone\" step of the run, linked above, says why.");
        }
    }
    println!();

    if screenshot.exists() && !args.no_open {
        open_file(&screenshot);
    }
    Ok(())
}

/// Shows what went wrong, lets the mascot react and shows the summary.
fn fail(
    cfg: &Config,
    slug: &str,
    run: &Run,
    configuration: &str,
    total: u64,
    live: Live,
) -> Result<()> {
    live.set_message("Reading the build log");
    let (lines, errors) = explain_failure(slug, run);
    let detail = match errors {
        0 if lines.is_empty() => "No reason was given; the link below has the full run".to_string(),
        0 => "The reason is shown above".to_string(),
        1 => "1 error, shown above".to_string(),
        n => format!("{n} errors, shown above"),
    };
    for line in lines {
        live.println(line);
    }
    live.finish(Mood::Failure, "Build failed", &detail);

    println!();
    ui::panel(
        &format!("Build #{}", run.number),
        &[
            ("App", format!("{} ({configuration})", cfg.app.name)),
            ("Time", ui::duration(total)),
        ],
        Tone::Bad,
    );
    println!("  {}", style(&run.url).dim());
    println!();
    Err(ui::reported())
}

fn download(slug: &str, run: &Run, builds: &Path, both_displays: bool) -> Result<Option<PathBuf>> {
    fs::create_dir_all(builds).context("cannot create the results folder")?;
    let download = super::artifact::Artifact::fetch(
        builds,
        slug,
        &run.id,
        ARTIFACT,
        4,
        Duration::from_secs(3),
    )?;
    if both_displays {
        check_duo_results(download.path())
            .with_context(|| format!("Check the iPhone Duo capture step at {}.", run.url))?;
    }
    download.keep(run.number)
}

// The Mac decodes the images and checks that the display is lit. Check the
// downloaded files too, including older and customized workflows. Read only
// the compressed bytes, even for full-resolution captures.
fn check_duo_results(folder: &Path) -> Result<()> {
    for (name, expected) in [
        ("screenshot.png", (1398, 2034)),
        ("screenshot-outer.png", (1398, 2034)),
        ("screenshot-inner.png", (2007, 2853)),
    ] {
        let path = folder.join(name);
        let meta = path
            .symlink_metadata()
            .with_context(|| format!("Missing {name}"))?;
        anyhow::ensure!(meta.is_file() && meta.len() >= 58, "Incomplete {name}");
        let image = super::png::inspect(fs::File::open(&path)?)
            .with_context(|| format!("Invalid or incomplete PNG in {name}"))?;
        let (w, h) = image.size;
        anyhow::ensure!(
            (w.min(h), w.max(h)) == expected,
            "{name} is {w} × {h}. Expected {} × {} or landscape.",
            expected.0,
            expected.1
        );
    }
    Ok(())
}

pub(crate) fn open_file(path: &Path) {
    open(path.as_os_str());
}

/// Opens a file or a web address with whatever the system uses for it.
pub(crate) fn open(target: &std::ffi::OsStr) {
    let _ = try_open(target);
}

pub(crate) fn try_open(target: &std::ffi::OsStr) -> std::io::Result<()> {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(program)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

/// Fetches the log of the steps that failed. Empty when it cannot be read.
pub(crate) fn failed_log(slug: &str, run: &Run) -> String {
    // The log can take a few seconds to become available after the job ends.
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
                return out.stdout;
            }
        }
    }
    String::new()
}

/// Explains a failed run in lines to show, and counts the compiler errors.
///
/// Usually the explanation is in the log. A run can also fail before it has
/// one, for instance when GitHub has no runner free, and then GitHub's own
/// notes on the run are the only explanation there is.
pub(crate) fn explain_failure(slug: &str, run: &Run) -> (Vec<String>, usize) {
    let (mut lines, errors) = failure_report(&failed_log(slug, run));
    if lines.is_empty() {
        let notes = run_notes(slug, run);
        if !notes.is_empty() {
            lines.push(String::new());
            lines.push(format!("  {}", style("GitHub says").bold()));
            lines.extend(notes.iter().map(|note| format!("    {note}")));
        }
    }
    (lines, errors)
}

/// How many times a run is started before giving up, when GitHub has no
/// macOS runner to give it. Each attempt can wait a quarter of an hour.
pub(crate) const RUNNER_ATTEMPTS: u32 = 3;

/// True when the run failed because GitHub never gave it a runner. That says
/// nothing about the project, so it is worth simply trying again.
pub(crate) fn had_no_runner(slug: &str, run: &Run) -> bool {
    run_notes(slug, run)
        .iter()
        .any(|note| note.contains("not acquired by Runner"))
}

/// Tells the user that a run is being started again for want of a runner.
pub(crate) fn announce_retry(attempt: u32) {
    ui::warn(format!(
        "GitHub had no Mac free. Trying again (attempt {} of {RUNNER_ATTEMPTS}).",
        attempt + 1
    ));
}

/// The messages GitHub attached to a run's jobs, without repeats.
fn run_notes(slug: &str, run: &Run) -> Vec<String> {
    let Ok(jobs) = api(&format!("repos/{slug}/actions/runs/{}/jobs", run.id)) else {
        return Vec::new();
    };
    let mut notes: Vec<String> = Vec::new();
    for job in jobs["jobs"].as_array().into_iter().flatten() {
        let Some(id) = job["id"].as_u64() else {
            continue;
        };
        let Ok(list) = api(&format!("repos/{slug}/check-runs/{id}/annotations")) else {
            continue;
        };
        for note in list.as_array().into_iter().flatten() {
            let message = note["message"].as_str().unwrap_or_default().trim();
            if !message.is_empty() && !notes.iter().any(|seen| seen == message) {
                notes.push(message.to_string());
            }
        }
    }
    notes
}

/// Turns a failed run's log into lines to show: the compiler errors if there
/// are any, otherwise the end of the log. Also returns the number of errors.
fn failure_report(log: &str) -> (Vec<String>, usize) {
    let lines: Vec<&str> = log
        .lines()
        .map(log_message)
        .filter(|line| !line.trim().is_empty())
        .collect();

    // Xcode also prints "error:" for a destination it can no longer see.
    // Keep that separate from the count of errors in the user's source.
    if let Some(reason) = lines.iter().find(|line| {
        line.starts_with("error: Simulator on the Mac:")
            || line.starts_with(
                "xcodebuild: error: Unable to find a device matching the provided destination",
            )
            || line.starts_with(
                "xcodebuild: error: Unable to find a destination matching the provided destination",
            )
            || line.starts_with("xcodebuild: error: Timed out waiting for all destinations")
    }) {
        return (
            vec![
                String::new(),
                format!("  {}", style("Simulator on the Mac").bold()),
                ui::fail_line(reason.trim_start_matches("error: Simulator on the Mac: ")),
                "    Check the device and runtime on the runner, or retry on a fresh Mac.".into(),
            ],
            0,
        );
    }

    let mut errors: Vec<&str> = Vec::new();
    for line in &lines {
        let is_error = line.contains(": error: ") || line.starts_with("error: ");
        if is_error && !errors.contains(line) {
            errors.push(line);
        }
    }

    let mut report = Vec::new();
    if !errors.is_empty() {
        report.push(String::new());
        report.push(format!("  {}", style("Errors").bold()));
        for line in errors.iter().take(20) {
            match strip_workspace(line).split_once(": error: ") {
                Some((place, message)) => {
                    report.push(ui::fail_line(style(place).bold()));
                    report.push(format!("    {message}"));
                }
                None => report.push(ui::fail_line(line.trim_start_matches("error: "))),
            }
        }
        if errors.len() > 20 {
            report.push(format!(
                "    {}",
                style(format!("and {} more", errors.len() - 20)).dim()
            ));
        }
    } else if !lines.is_empty() {
        report.push(String::new());
        report.push(format!("  {}", style("Last lines of the log").bold()));
        let from = lines.len().saturating_sub(15);
        for line in &lines[from..] {
            report.push(format!("    {}", style(line).dim()));
        }
    }
    (report, errors.len())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polling_slows_only_during_a_confirmed_queue() {
        for (elapsed, expected) in [(0, 3), (14, 3), (15, 6), (59, 6), (60, 9), (306, 9)] {
            let elapsed = Duration::from_secs(elapsed);
            assert_eq!(poll_seconds(Some("queued"), elapsed), expected);
            assert_eq!(poll_seconds(Some("waiting"), elapsed), expected);
            for status in [
                None,
                Some("unknown"),
                Some("in_progress"),
                Some("completed"),
            ] {
                assert_eq!(poll_seconds(status, elapsed), 3);
            }
        }
    }

    #[test]
    fn signing_files_are_kept_out_of_builds_and_simulator_syncs() {
        let dir = std::env::temp_dir().join(format!("swiftbridge-signing-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("Keys")).unwrap();
        proc::run("git", &["init", "--quiet"], Some(&dir)).unwrap();
        fs::write(dir.join("Keys/Team.P12"), "test").unwrap();
        assert!(signing_files::check_files(&dir).is_err());
        fs::write(
            dir.join(".gitignore"),
            include_str!("../../templates/swiftui/gitignore"),
        )
        .unwrap();
        fs::write(dir.join("Keys/profile.mobileprovision"), "test").unwrap();
        fs::remove_file(dir.join("Keys/Team.P12")).unwrap();
        signing_files::check_files(&dir).unwrap();
        proc::run(
            "git",
            &["add", "-f", "Keys/profile.mobileprovision"],
            Some(&dir),
        )
        .unwrap();
        assert!(signing_files::check_files(&dir).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_the_repository_and_run_from_a_line_of_output() {
        let line =
            "  ✓ Session #25 started  https://github.com/octo/MyApp/actions/runs/47537326953";
        assert_eq!(
            run_in(line),
            Some(("octo/MyApp".to_string(), "47537326953".to_string()))
        );
        assert_eq!(
            run_in("  ✓ Source synced  no local changes · main@1a2b3c4"),
            None
        );
        assert_eq!(run_in("https://github.com/octo/MyApp/actions/runs/"), None);
        assert_eq!(run_in("https://github.com/octo/actions/runs/12"), None);
        assert_eq!(
            run_in("https://github.com/octo/MyApp/extra/actions/runs/12"),
            None
        );
    }

    #[test]
    fn knows_a_workflow_that_packages_an_ipa_from_one_that_does_not() {
        assert!(packages_ipa(CURRENT_WORKFLOW));
        // The step is there as well, or the input would ask for nothing.
        assert!(CURRENT_WORKFLOW.contains("- name: Package for iPhone"));
        assert!(CURRENT_WORKFLOW.contains("if: ${{ inputs.ipa }}"));

        let earlier = "on:\n  workflow_dispatch:\n    inputs:\n      runner:\n        default: macos-latest\n";
        assert!(!packages_ipa(earlier));
        // A word in a comment or a file's name is not the input.
        assert!(!packages_ipa(
            "# makes no ipa: yet\n      - run: zip out/App.ipa Payload\n"
        ));
    }

    #[test]
    fn explains_a_push_refused_for_a_private_email_address() {
        let refused = "remote: error: GH007: Your push would publish a private email address.\n\
                       ! [remote rejected] HEAD -> main (push declined due to email privacy restrictions)";
        assert!(keeps_email_private(refused));
        assert!(!keeps_email_private(
            "fatal: unable to access 'https://github.com/': Could not resolve host"
        ));

        let advice = private_email_advice(Some("12345+octo@users.noreply.github.com"));
        assert!(advice.contains("git config user.email \"12345+octo@users.noreply.github.com\""));
        assert!(advice.contains("git commit --amend --reset-author --no-edit"));
        // Only this project is changed, never the user's settings for all of git.
        assert!(!advice.contains("--global"));

        // Without the address, the advice says where it is to be found.
        let unknown = private_email_advice(None);
        assert!(unknown.contains("https://github.com/settings/emails"));
        assert!(!unknown.contains("users.noreply.github.com\""));
    }

    #[test]
    fn finds_the_ipa_among_a_builds_results() {
        let folder = std::env::temp_dir().join(format!("swiftbridge-ipa-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("screenshot.png"), b"png").unwrap();
        fs::write(folder.join("Demo.app.zip"), b"zip").unwrap();
        assert_eq!(find_ipa(&folder), None);

        fs::write(folder.join("Demo.ipa"), b"ipa").unwrap();
        assert_eq!(find_ipa(&folder), Some(folder.join("Demo.ipa")));
        let _ = fs::remove_dir_all(&folder);

        assert_eq!(find_ipa(&folder), None);
    }

    #[test]
    fn says_a_files_size_briefly() {
        assert_eq!(file_size(1), "1 KB");
        assert_eq!(file_size(840_000), "840 KB");
        assert_eq!(file_size(3_449_000), "3.4 MB");
    }

    #[test]
    fn reads_owner_and_name_from_remote_addresses() {
        let expected = Some("octo/MyApp".to_string());
        assert_eq!(parse_slug("https://github.com/octo/MyApp.git"), expected);
        assert_eq!(parse_slug("git@github.com:octo/MyApp.git"), expected);
        assert_eq!(parse_slug("https://github.com/octo/MyApp/"), expected);
        assert_eq!(parse_slug("https://gitlab.com/octo/MyApp.git"), None);
        assert_eq!(parse_slug("ssh://git@github.com/octo/MyApp.git"), expected);
        assert_eq!(
            parse_slug("https://user@github.com/octo/MyApp.git"),
            expected
        );
        assert_eq!(
            parse_slug("https://example.com/github.com/octo/MyApp.git"),
            None
        );
        assert_eq!(
            parse_slug("https://github.com.invalid/octo/MyApp.git"),
            None
        );
    }

    #[test]
    fn dispatched_url_must_identify_the_requested_repository_and_run() {
        let output = "https://github.com/other/demo/actions/runs/8\nhttps://github.com/Octo/demo/actions/runs/123\n";
        assert_eq!(dispatched_id("octo/demo", output).as_deref(), Some("123"));
        assert_eq!(
            dispatched_id(
                "octo/demo",
                "https://github.com/octo/demo/actions/runs/123/job/9"
            ),
            None
        );
        assert_eq!(
            dispatched_id("octo/demo", "https://github.com/octo/demo/actions/runs/0"),
            None
        );
        assert_eq!(dispatched_id("owner/other", output), None);
    }

    #[test]
    fn measures_step_durations() {
        let secs = seconds_between(Some("2026-11-30T18:02:49Z"), Some("2026-11-30T18:04:01Z"));
        assert_eq!(secs, Some(72));
        let over_midnight =
            seconds_between(Some("2026-12-31T23:59:50Z"), Some("2027-01-01T00:00:05Z"));
        assert_eq!(over_midnight, Some(15));
    }

    #[test]
    fn runtime_failures_are_distinct_from_swift_errors() {
        for line in [
            "error: Simulator on the Mac: xcrun simctl bootstatus timed out after 180 seconds",
            "xcodebuild: error: Unable to find a device matching the provided destination specifier:",
            "xcodebuild: error: Timed out waiting for all destinations matching the provided destination specifier",
        ] {
            let (report, errors) = failure_report(&format!("job\tCompile\t2026-12-13T16:30:59.000Z {line}"));
            assert_eq!(errors, 0);
            assert!(report.join("\n").contains("Simulator on the Mac"));
        }
    }

    #[test]
    fn duo_capture_installs_only_its_controls_and_leaves_custom_files_alone() {
        let dir = std::env::temp_dir().join(format!("swiftbridge-duo-{}", std::process::id()));
        let path = dir.join(".github/workflows/swiftbridge.yml");
        let helper = dir.join(".github/swiftbridge/sim_screen.swift");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "name: Customized\n").unwrap();
        let err = ensure_workflow(&dir, false, true).unwrap_err();
        assert!(err.to_string().contains("both_displays"));
        assert!(!helper.exists() && !dir.join(RUNTIME_FILE).exists());
        fs::write(&path, CURRENT_WORKFLOW).unwrap();
        ensure_workflow(&dir, false, false).unwrap();
        assert!(!helper.exists());
        ensure_workflow(&dir, false, true).unwrap();
        assert!(fs::read_to_string(&helper)
            .unwrap()
            .contains("func selectPose"));
        assert!(!dir.join(".github/swiftbridge/sim_agent.py").exists());
        assert!(!dir.join(".github/workflows/swiftbridge-sim.yml").exists());
        fs::write(&helper, "// local changes").unwrap();
        ensure_workflow(&dir, false, false).unwrap();
        assert!(ensure_workflow(&dir, false, true).is_err());
        assert_eq!(fs::read_to_string(&helper).unwrap(), "// local changes");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn build_and_sim_preserve_edits_to_the_shared_runtime() {
        let dir = std::env::temp_dir().join(format!("swiftbridge-runtime-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join(".github/workflows/swiftbridge.yml");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let customized = format!("# local edits\n{CURRENT_WORKFLOW}");
        fs::write(&path, &customized).unwrap();
        ensure_workflow(&dir, false, false).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), customized);
        assert!(!dir.join(RUNTIME_FILE).exists());
        fs::write(&path, CURRENT_WORKFLOW).unwrap();
        ensure_workflow(&dir, false, false).unwrap();
        assert!(!install_runtime(&dir).unwrap());
        fs::write(dir.join(RUNTIME_FILE), "# edited").unwrap();
        assert!(install_runtime(&dir).is_err());
        assert_eq!(
            fs::read_to_string(dir.join(RUNTIME_FILE)).unwrap(),
            "# edited"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reports_compiler_errors_from_a_log() {
        let log = "build\tCompile\t2026-11-30T18:03:10.1234567Z /Users/runner/work/MyApp/MyApp/Sources/MyApp/ContentView.swift:12:9: error: cannot find 'foo' in scope\n\
                   build\tCompile\t2026-11-30T18:03:10.2234567Z ** BUILD FAILED **";
        let (report, errors) = failure_report(log);
        assert_eq!(errors, 1);
        let text = console::strip_ansi_codes(&report.join("\n")).to_string();
        assert!(text.contains("Sources/MyApp/ContentView.swift:12:9"));
        assert!(text.contains("cannot find 'foo' in scope"));
        assert!(!text.contains("/Users/runner"));
    }

    #[test]
    fn falls_back_to_the_end_of_the_log() {
        let log = "build\tBoot\t2026-11-30T18:03:10.1234567Z the simulator did not start";
        let (report, errors) = failure_report(log);
        assert_eq!(errors, 0);
        assert!(report.join("\n").contains("the simulator did not start"));
    }
}
