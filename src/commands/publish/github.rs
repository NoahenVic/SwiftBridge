//! GitHub is used only for the TestFlight archive and export. A normal
//! build or simulator session never asks for the publishing environment.
use super::{confirm, Account, Project};
use crate::{commands::build, config, proc, ui};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::Path;
use std::{
    fs,
    thread::sleep,
    time::{Duration, Instant},
};

const ENVIRONMENT: &str = "swiftbridge-publish";
const FILE: &str = "swiftbridge-publish.yml";
const WORKFLOW: &str = include_str!("../../../templates/publish.yml");
const BUNDLE_MARKER: &str = "__SWIFTBRIDGE_BUNDLE_ID__";
// The unmodified preview template before setup allowed a separate publish ID.
const EARLIER_WORKFLOW: &str = "a60a9858155704f3e8d075ed2055c7b1b30664004ea581a14f9ed644ac1988b1";
// The last Xcode 26 preview, before substituting the chosen publishing ID.
const XCODE_26_WORKFLOW: &str = "566882cb033cd80ee26c03e65108e3a2a540b54d00238cb326bd793b0ceb035d";

fn path(dir: &Path) -> std::path::PathBuf {
    dir.join(".github/workflows").join(FILE)
}

fn workflow(bundle: &str) -> Result<String> {
    config::validate_bundle_id(bundle)?;
    Ok(WORKFLOW.replace(BUNDLE_MARKER, bundle))
}

fn previous_bundle(contents: &str, digest: &str) -> Option<String> {
    let prefix = "          EXPECTED_BUNDLE: \"";
    let id = contents
        .lines()
        .find_map(|line| line.strip_prefix(prefix))?
        .strip_suffix('"')?;
    config::validate_bundle_id(id).ok()?;
    let original = contents.replacen(
        &format!("{prefix}{id}\""),
        &format!("{prefix}{BUNDLE_MARKER}\""),
        1,
    );
    (format!("{:x}", Sha256::digest(original.as_bytes())) == digest).then(|| id.to_owned())
}

#[derive(PartialEq)]
pub(super) enum Workflow {
    Current,
    Upgrade,
    NeedsSetup,
}

pub(super) fn workflow_ready(dir: &Path, bundle: &str) -> Result<bool> {
    Ok(workflow_state(dir, bundle)? == Workflow::Current)
}

// Setup may switch the ID in a generated workflow. Every other byte must
// still match our template. Never rewrite a customized GitHub workflow.
pub(super) fn workflow_state(dir: &Path, bundle: &str) -> Result<Workflow> {
    let file = path(dir);
    let meta = match file.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Workflow::NeedsSetup),
        result => result?,
    };
    ensure!(
        meta.is_file() && file.canonicalize()?.starts_with(dir.canonicalize()?),
        "The publishing workflow must be a regular file inside this project."
    );
    let contents = fs::read_to_string(&file)?.replace("\r\n", "\n");
    if contents == workflow(bundle)? {
        return Ok(Workflow::Current);
    }
    if let Some(old) = previous_bundle(&contents, XCODE_26_WORKFLOW) {
        return Ok(if old == bundle {
            Workflow::Upgrade
        } else {
            Workflow::NeedsSetup
        });
    }
    let (before, after) = WORKFLOW.split_once(BUNDLE_MARKER).unwrap();
    let generated = contents
        .strip_prefix(before)
        .and_then(|s| s.strip_suffix(after))
        .is_some_and(|id| config::validate_bundle_id(id).is_ok());
    ensure!(
        generated || format!("{:x}", Sha256::digest(contents.as_bytes())) == EARLIER_WORKFLOW,
        "The publishing workflow differs from this CLI. Compare it with templates/publish.yml before continuing. Your file was left alone.");
    Ok(Workflow::NeedsSetup)
}

pub(super) fn install_workflow(dir: &Path, bundle: &str) -> Result<()> {
    if !workflow_ready(dir, bundle)? {
        let contents = workflow(bundle)?;
        let file = path(dir);
        build::check_generated_path(dir, &file)?;
        fs::create_dir_all(file.parent().unwrap())?;
        ensure!(
            file.parent()
                .unwrap()
                .canonicalize()?
                .starts_with(dir.canonicalize()?),
            "The workflow folder must be in this project."
        );
        if file.try_exists()? {
            fs::write(file, contents)?;
        } else {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(file)?
                .write_all(contents.as_bytes())?;
        }
        ui::ok(format!("Configured .github/workflows/{FILE} for {bundle}."));
    }
    Ok(())
}

fn slug(url: &str) -> Result<&str> {
    let path = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|prefix| url.strip_prefix(prefix))
    .context("Publishing needs a github.com origin.")?;
    let path = path.strip_suffix(".git").unwrap_or(path);
    ensure!(
        path.split('/').count() == 2
            && path.split('/').all(|part| !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))),
        "Expected a single GitHub owner/repository."
    );
    Ok(path)
}

fn api(path: &str) -> Result<Value> {
    let text = proc::run("gh", &["api", "--hostname", "github.com", path], None)?;
    serde_json::from_str(&text).context("Could not read the GitHub response.")
}

fn configure(method: &str, path: &str, data: Value) -> Result<()> {
    let response = proc::exec_with_input(
        "gh",
        &[
            "api",
            "--hostname",
            "github.com",
            "--method",
            method,
            path,
            "--input",
            "-",
        ],
        &data.to_string(),
    )?;
    ensure!(
        response.ok,
        "Could not configure {ENVIRONMENT}. Check your repository admin access and GitHub plan. {}",
        response.stderr
    );
    Ok(())
}

fn branch_only(env: &Value, policies: &Value, branch: &str) -> bool {
    let policy = &env["deployment_branch_policy"];
    let allowed = &policies["branch_policies"];
    policy["protected_branches"] == false
        && policy["custom_branch_policies"] == true
        && policies["total_count"] == 1
        && allowed[0]["name"] == branch
        && allowed[0]["type"] == "branch"
}

// A repository can move or change hands, and the default branch can advance
// while the owner is reading a confirmation. Pin the repository ID as well
// as its name and the exact commit shown to the owner.
struct Source<'a> {
    repo: &'a str,
    id: u64,
    branch: &'a str,
    head: &'a str,
}

impl Source<'_> {
    fn matches(&self, info: &Value, reference: &Value) -> bool {
        info["id"] == self.id
            && info["full_name"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(self.repo))
            && info["default_branch"] == self.branch
            && reference["ref"] == format!("refs/heads/{}", self.branch)
            && reference["object"]["sha"] == self.head
    }

    fn verify(&self) -> Result<()> {
        let path = format!("repos/{}", self.repo);
        let info = api(&path)?;
        let reference = api(&format!("{path}/git/ref/heads/{}", self.branch))?;
        ensure!(
            self.matches(&info, &reference),
            "Check {} and its default branch. The reviewed commit must still be the tip of {}.",
            self.repo,
            self.branch
        );
        Ok(())
    }
}

fn ensure_key(source: &Source, key_id: &str, pem: &str) -> Result<bool> {
    let (repo, branch) = (source.repo, source.branch);
    let env = format!("repos/{repo}/environments/{ENVIRONMENT}");
    let policies = format!("{env}/deployment-branch-policies");
    let github = format!("github.com/{repo}");
    let secret = format!("SWIFTBRIDGE_ASC_{key_id}");
    let current = proc::exec("gh", &["api", "--hostname", "github.com", &env], None)?;
    let new = !current.ok && current.stderr.contains("HTTP 404");
    if !new {
        ensure!(
            current.ok,
            "Cannot inspect GitHub environment {ENVIRONMENT}. Check repository admin access and whether your GitHub plan supports environments here. {}",
            current.stderr
        );
        verify_policy(&env, &policies, branch, repo)?;
        let names = proc::run(
            "gh",
            &[
                "secret",
                "list",
                "--env",
                ENVIRONMENT,
                "--repo",
                &github,
                "--json",
                "name",
            ],
            None,
        )?;
        let names: Vec<Value> = serde_json::from_str(&names)?;
        if names.iter().any(|v| v["name"] == secret) {
            source.verify()?;
            return Ok(true);
        }
    }

    ui::section("GitHub signing key");
    ui::warn(format!(
        "This stores key {key_id} as an encrypted Actions secret in {repo} / {ENVIRONMENT}."
    ));
    if new {
        ui::info(format!(
            "Create this environment and allow only the {branch} branch."
        ));
    }
    ui::warn(format!("Anyone who can change workflows on {branch} could use this team key across your company's apps. Protect the branch and only continue if you trust its maintainers."));
    ui::hint("You can remove the secret in the repository's Settings → Environments.");
    if !confirm(&format!("store {key_id}"))? {
        return Ok(false);
    }
    // Never edit the policy of an existing environment or fall back to a
    // repository secret. Re-read the actual rules before sending key bytes.
    if new {
        source.verify()?;
        let current = proc::exec("gh", &["api", "--hostname", "github.com", &env], None)?;
        ensure!(
            !current.ok && current.stderr.contains("HTTP 404"),
            "The GitHub environment may have changed. Check its settings and try again."
        );
        configure(
            "PUT",
            &env,
            json!({"deployment_branch_policy":{"protected_branches":false,"custom_branch_policies":true}}),
        )?;
        configure("POST", &policies, json!({"name":branch,"type":"branch"}))?;
    }
    verify_policy(&env, &policies, branch, repo)?;
    source.verify()?;
    let result = proc::exec_with_input(
        "gh",
        &[
            "secret",
            "set",
            &secret,
            "--repo",
            &github,
            "--env",
            ENVIRONMENT,
        ],
        pem,
    )
    .map_err(|_| anyhow::anyhow!("Could not pass the publishing key to the GitHub CLI."))?;
    ensure!(
        result.ok,
        "GitHub could not save the environment secret. Check your repository permissions."
    );
    ui::ok(format!("Saved {secret} in {ENVIRONMENT}."));
    Ok(true)
}

fn verify_policy(env: &str, policies: &str, branch: &str, repo: &str) -> Result<()> {
    let settings = api(env)?;
    ensure!(
        branch_only(&settings, &api(policies)?, branch),
        "Restrict the {ENVIRONMENT} environment to just the {branch} branch under https://github.com/{repo}/settings/environments. Existing rules were left alone.");
    Ok(())
}

pub(super) fn upload(
    dir: &Path,
    p: &Project,
    account: &Account,
    pem: zeroize::Zeroizing<String>,
    number: &str,
) -> Result<bool> {
    match workflow_state(dir, &account.bundle)? {
        Workflow::Current => {}
        Workflow::NeedsSetup => {
            bail!("Run `sb publish setup` to configure the workflow for this publishing ID.")
        }
        Workflow::Upgrade => {
            ui::info("Update the generated TestFlight workflow to Xcode 27 and keep your publishing ID. Review the change before syncing.");
            if !confirm("update workflow")? {
                return Ok(false);
            }
            install_workflow(dir, &account.bundle)?;
        }
    }
    ensure!(
        dir.join(".git").exists(),
        "Connect the app to a GitHub repository first. `sb build` can do this."
    );
    let origin = proc::run("git", &["remote", "get-url", "origin"], Some(dir))?;
    let repo = slug(&origin)?;
    ensure!(
        proc::run(
            "git",
            &["remote", "get-url", "--push", "--all", "origin"],
            Some(dir)
        )? == origin,
        "Git fetch and push must point to the same GitHub repository."
    );
    let info = api(&format!("repos/{repo}"))?;
    let branch = proc::run("git", &["symbolic-ref", "--short", "HEAD"], Some(dir))?;
    ensure!(
        info["full_name"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(repo))
            && info["default_branch"] == branch
            && branch
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._/".contains(&b)),
        "Publish from the repository's default branch. Check the origin and branch name."
    );
    let changes = proc::run(
        "git",
        &["status", "--short", "--untracked-files=all"],
        Some(dir),
    )?;
    if !changes.is_empty() {
        ui::section("Review the changes to sync");
        println!("{changes}");
        ui::info(format!("Commit and push these changes to {repo} on {branch}. You can also cancel to commit them yourself."));
        if !confirm("sync")? {
            return Ok(false);
        }
        build::commit_and_push(dir)?;
    }
    let head = proc::run("git", &["rev-parse", "--verify", "HEAD"], Some(dir))?;
    let committed = proc::run(
        "git",
        &[
            "--no-replace-objects",
            "show",
            &format!("{head}:.github/workflows/{FILE}"),
        ],
        Some(dir),
    )
    .context("Commit the publishing workflow on the default branch.")?;
    ensure!(
        committed.replace("\r\n", "\n") == workflow(&account.bundle)?.trim()
            && proc::run("git", &["status", "--porcelain"], Some(dir))?.is_empty(),
        "Check the committed publishing workflow and finish syncing changes first."
    );
    let source = Source {
        repo,
        id: info["id"]
            .as_u64()
            .context("GitHub did not return a repository ID.")?,
        branch: &branch,
        head: &head,
    };
    source.verify()?;
    ui::info(format!(
        "Upload {} {} ({number}) from {repo} · {branch} · {}",
        account.bundle,
        p.version,
        &head[..12]
    ));
    ui::warn("This uses GitHub macOS minutes and uploads a signed build to Apple. TestFlight groups with automatic distribution may receive it.");
    if !confirm(&format!("upload {number}"))? {
        return Ok(false);
    }
    if !ensure_key(&source, &account.key_id, &pem)? {
        return Ok(false);
    }
    drop(pem);

    let inputs = upload_inputs(p, account, &head, number);
    let run = build::dispatch(
        &format!("github.com/{repo}"),
        &branch,
        FILE,
        &inputs,
        "TestFlight upload",
        "Upload",
        &head,
    )?;
    ui::set_interrupt_note(Some(format!(
        "The upload may still be running. Check {} before retrying.",
        run.url
    )));
    let result = follow(repo, &run, &head);
    ui::set_interrupt_note(None);
    result.with_context(|| {
        format!(
            "Check the upload at {} and App Store Connect before retrying.",
            run.url
        )
    })?;
    Ok(true)
}

pub(super) fn upload_inputs(
    p: &Project,
    account: &Account,
    head: &str,
    number: &str,
) -> [String; 9] {
    [
        format!("commit={head}"),
        format!("scheme={}", p.scheme),
        format!("team_id={}", account.team),
        format!("issuer_id={}", account.issuer),
        format!("key_id={}", account.key_id),
        format!("project_bundle_id={}", p.bundle),
        format!("bundle_id={}", account.bundle),
        format!("version={}", p.version),
        format!("build_number={number}"),
    ]
}

// Signing logs can contain sensitive data. Only return our own instructions
// for recognized errors, never the raw log or parts of it.
fn upload_error(log: &str) -> anyhow::Error {
    let emitted = |part: &str| {
        log.lines()
            .any(|line| line.contains(part) && !line.contains("echo "))
    };
    if emitted("iOS SDK 27 or later") {
        return anyhow::anyhow!(
            "Check that both TestFlight jobs use xcode-27 and build with iOS SDK 27 or later."
        );
    }
    if emitted("Set the iOS deployment target to 15.0 or later") {
        return anyhow::anyhow!("Set the iOS deployment target to 15.0 or later in project.yml.");
    }
    if log.lines().any(|line| {
        line.contains("Invalid bundle")
            && line.contains("UISupportedInterfaceOrientations")
            && line.contains("iPad multitasking")
    }) {
        return super::project::ipad_error();
    }
    anyhow::anyhow!(
        "The TestFlight workflow failed. Open the failed step in GitHub Actions for details."
    )
}

// Publishing spans two jobs. The first job completing says nothing about
// the upload. A reviewer can keep the second job waiting for approval.
fn follow(repo: &str, run: &build::Run, head: &str) -> Result<()> {
    let path = format!("repos/{repo}/actions/runs/{}", run.id);
    let start = Instant::now();
    let mut previous = String::new();
    while start.elapsed() < Duration::from_secs(3600) {
        let data = api(&path)?;
        ensure!(
            data["head_sha"] == head,
            "The branch changed before dispatch. The workflow requires the exact reviewed commit."
        );
        if data["status"] == "completed" {
            if data["conclusion"] == "failure" {
                return Err(upload_error(&build::failed_log(
                    &format!("github.com/{repo}"),
                    run,
                )));
            }
            ensure!(
                data["conclusion"] == "success",
                "The TestFlight workflow ended with {}.",
                data["conclusion"]
            );
            return Ok(());
        }
        let message = if data["status"] == "waiting" {
            "Waiting for GitHub environment approval. Open the run link above.".to_owned()
        } else {
            let jobs = api(&format!("{path}/jobs"))?;
            jobs["jobs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|j| j["status"] == "in_progress")
                .flat_map(|j| j["steps"].as_array().into_iter().flatten())
                .find(|s| s["status"] == "in_progress")
                .and_then(|s| s["name"].as_str())
                .unwrap_or("Waiting for a macOS runner")
                .to_owned()
        };
        if message != previous {
            ui::info(&message);
            previous = message;
        }
        sleep(Duration::from_secs(6));
    }
    bail!("Stopped watching after an hour. The workflow may still be running.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_literal_valid_id_can_vary_in_the_previous_workflow() {
        let template = "before\n          EXPECTED_BUNDLE: \"__SWIFTBRIDGE_BUNDLE_ID__\"\nafter\n";
        let digest = format!("{:x}", Sha256::digest(template.as_bytes()));
        let generated = template.replace(BUNDLE_MARKER, "com.example.Demo.TEAM012345");
        assert_eq!(
            previous_bundle(&generated, &digest).as_deref(),
            Some("com.example.Demo.TEAM012345")
        );
        assert!(previous_bundle(&generated.replace("after", "edited"), &digest).is_none());
        assert!(previous_bundle(&template.replace(BUNDLE_MARKER, "bad id"), &digest).is_none());
        assert!(previous_bundle(&generated, XCODE_26_WORKFLOW).is_none());
    }

    #[test]
    fn signing_failures_give_safe_guidance_without_copying_log_text() {
        for (log, recognized) in [
            ("error: exportArchive Invalid bundle. UISupportedInterfaceOrientations in private-app must support iPad multitasking.", true),
            ("error: exportArchive Invalid bundle. Something else in private-app.", false),
            ("", false),
        ] {
            let message = ui::plain(&upload_error(log));
            assert!(!message.contains("private-app"));
            assert_eq!(message.contains("UIInterfaceOrientationPortraitUpsideDown"), recognized);
            assert_eq!(message.contains("GitHub Actions"), !recognized);
        }
    }

    #[test]
    fn the_reviewed_commit_and_repository_must_still_match() {
        let source = Source {
            repo: "team/app",
            id: 37,
            branch: "main",
            head: "abc",
        };
        let info = json!({"id":37,"full_name":"Team/App","default_branch":"main"});
        let reference = json!({"ref":"refs/heads/main","object":{"sha":"abc"}});
        assert!(source.matches(&info, &reference));
        for (field, replacement) in [
            ("id", json!(38)),
            ("full_name", json!("other/app")),
            ("default_branch", json!("dev")),
        ] {
            let mut changed = info.clone();
            changed[field] = replacement;
            assert!(!source.matches(&changed, &reference));
        }
        let mut moved = reference.clone();
        moved["object"]["sha"] = json!("def");
        assert!(!source.matches(&info, &moved));
        let mut tag = reference;
        tag["ref"] = json!("refs/tags/main");
        assert!(!source.matches(&info, &tag));
    }

    #[test]
    fn verifies_the_exact_host_and_branch() {
        assert_eq!(slug("git@github.com:team/app.git").unwrap(), "team/app");
        assert_eq!(slug("https://github.com/team/app").unwrap(), "team/app");
        for bad in [
            "https://othergithub.com/team/app",
            "https://github.com/team/../app",
            "https://github.com/team/app?ref=dev",
            "https://github.com/team/app\nother",
        ] {
            assert!(slug(bad).is_err());
        }
        let env = json!({"deployment_branch_policy":{"protected_branches":false,"custom_branch_policies":true}});
        let mut policies =
            json!({"total_count":1,"branch_policies":[{"name":"main","type":"branch"}]});
        assert!(branch_only(&env, &policies, "main"));
        assert!(!branch_only(&Value::Null, &policies, "main"));
        assert!(!branch_only(&env, &policies, "staging"));
        policies["branch_policies"][0]["type"] = json!("tag");
        assert!(!branch_only(&env, &policies, "main"));
        policies["branch_policies"][0]["type"] = json!("branch");
        policies["total_count"] = json!(2);
        assert!(!branch_only(&env, &policies, "main"));
    }
}
