//! Publishing uses an App Store Connect team key. It never uses the USB
//! helper, an Apple ID, an unsigned IPA or a simulator build.
mod apple;
mod builds;
mod github;
mod identifiers;
mod listing;
mod project;
mod review;
#[cfg(test)]
mod tests;

use self::{apple::Apple, project::Project};
use crate::cli::{PublishAction as Action, PublishArgs};
use crate::{browse, memory, ui};
use anyhow::{bail, ensure, Context, Result};
use dialoguer::{Input, Select};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

// This is all that persists on the PC. Never serialize the key or a token.
#[derive(Serialize, Deserialize)]
struct Account {
    // Older connections always published the ID from project.yml.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_bundle: Option<String>,
    bundle: String,
    app_id: String,
    team: String,
    issuer: String,
    key_id: String,
    key_path: PathBuf,
}

impl Account {
    fn load(dir: &Path, project: &Project) -> Result<Option<Self>> {
        memory::load()
            .publishing
            .get(dir)
            .map(|data| Self::restore(data, project))
            .transpose()
    }

    fn restore(data: &serde_json::Value, project: &Project) -> Result<Self> {
        let saved: Self = serde_json::from_value(data.clone())
            .context("Run `sb publish setup` again to repair your settings.")?;
        ensure!(
            saved.project_bundle.as_ref().unwrap_or(&saved.bundle) == &project.bundle,
            "The project bundle ID has changed. Run `sb publish setup` to connect the new app."
        );
        identifiers::validate(&saved.bundle, &saved.team)?;
        Ok(saved)
    }

    fn key(&self, dir: &Path) -> Result<Zeroizing<String>> {
        ensure!(
            valid_id(&self.team) && valid_id(&self.key_id) && valid_issuer(&self.issuer),
            "Invalid team, Key ID or Issuer ID. Run `sb publish setup`."
        );
        let path = self
            .key_path
            .canonicalize()
            .context("Cannot find the App Store Connect key. Run `sb publish setup` again.")?;
        ensure!(
            !path.starts_with(dir.canonicalize()?)
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("p8")),
            "Keep the AuthKey_….p8 file outside the project, in a private folder."
        );
        let meta = path.metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= 4096,
            "Expected an App Store Connect .p8 file."
        );
        Ok(Zeroizing::new(
            fs::read_to_string(path).context("Cannot read the App Store Connect key")?,
        ))
    }

    fn link(&self) -> String {
        format!("https://appstoreconnect.apple.com/apps/{}", self.app_id)
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 10
        && id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}
fn valid_issuer(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn input(prompt: &str) -> Result<String> {
    let s: String = Input::with_theme(&ui::theme())
        .with_prompt(prompt)
        .report(false)
        .allow_empty(true)
        .interact_text()?;
    Ok(s.trim().to_owned())
}

fn confirm(phrase: &str) -> Result<bool> {
    let ok = input(&format!(
        "Type {phrase} to continue, or press Enter to cancel"
    ))? == phrase;
    if !ok {
        ui::info("Stopped.");
    }
    Ok(ok)
}

fn menu(connected: bool) -> Result<Option<Action>> {
    let choice = Select::with_theme(&ui::theme())
        .with_prompt("Publish")
        .items([
            "TestFlight  ·  upload a new build",
            "App Store  ·  choose an uploaded build for review",
            "Build and review status",
            "Check this project offline",
            "Set up publishing",
            "Release an approved version on the App Store",
            "Back",
        ])
        .default(if connected { 0 } else { 4 })
        .report(false)
        .interact_opt()?;
    Ok(match choice {
        Some(0) => Some(Action::Testflight {
            build: None,
            group: None,
        }),
        Some(1) => Some(Action::Appstore {
            build: None,
            prepare_only: false,
        }),
        Some(2) => Some(Action::Status),
        Some(3) => Some(Action::Check),
        Some(4) => Some(Action::Setup),
        Some(5) => Some(Action::Release),
        _ => None,
    })
}

fn setup(dir: &Path, project: &Project, previous: Option<&Account>) -> Result<()> {
    // Refuse to overwrite a customized workflow before registering an ID.
    github::workflow_ready(dir, &project.bundle)?;
    ui::section("Connect to App Store Connect");
    ui::info("Use a paid team's App Store Connect API key to check its registered bundle IDs.");
    ui::hint("https://appstoreconnect.apple.com/access/integrations/api");
    ui::hint("Use the Team ID from developer.apple.com/account. The Key ID and Issuer ID are under Team Keys.");
    ui::warn("Team keys apply across all of your team's apps. Use a dedicated key and only a trusted repository.");
    let team = input("Apple Developer Team ID")?.to_ascii_uppercase();
    ensure!(valid_id(&team), "A Team ID has ten letters and digits.");
    let issuer = input("Issuer ID")?;
    ensure!(
        valid_issuer(&issuer),
        "Use the Issuer ID from Team Keys, including the hyphens."
    );
    let file = input("Path to your AuthKey_….p8 file outside this project")?;
    let key_path = browse::resolve(&file, dir);
    let known = key_path
        .file_stem()
        .and_then(|v| v.to_str())
        .and_then(|s| s.strip_prefix("AuthKey_"))
        .filter(|v| valid_id(v));
    let key_id = match known {
        Some(k) => k.to_owned(),
        None => input("Key ID")?.to_ascii_uppercase(),
    };
    let mut account = Account {
        project_bundle: Some(project.bundle.clone()),
        bundle: project.bundle.clone(),
        app_id: String::new(),
        team,
        issuer,
        key_id,
        key_path,
    };
    let apple = Apple::new(&account, &account.key(dir)?)?;
    let same_team = previous
        .filter(|old| old.team == account.team && old.issuer.eq_ignore_ascii_case(&account.issuer));
    let Some(name) = identifiers::setup(
        &apple,
        project,
        &mut account,
        same_team.map(|old| old.bundle.as_str()),
    )?
    else {
        ui::info("Stopped. Your local publishing settings are unchanged.");
        return Ok(());
    };
    ui::ok(format!(
        "{name} · {} · Team {} · Key {}",
        account.link(),
        account.team,
        account.key_id
    ));
    ui::info(format!("Publishing bundle ID · {}", account.bundle));
    if let Some(old) = previous.filter(|old| old.bundle != account.bundle) {
        ui::warn(format!(
            "This switches publishing from {} to {}.",
            old.bundle, account.bundle
        ));
    }
    ui::info("Save the IDs and key file location locally and add or update the publishing workflow for this ID.");
    ui::hint("No key is copied. The first TestFlight upload asks separately before storing a key in GitHub.");
    if !confirm("setup")? {
        return Ok(());
    }
    ensure!(
        Project::load(dir)?.bundle == project.bundle,
        "The project bundle ID changed during setup. Run `sb publish setup` again."
    );
    github::install_workflow(dir, &account.bundle)?;
    let value = serde_json::to_value(&account)?;
    memory::update(|m| {
        m.publishing.insert(dir.to_owned(), value.clone());
    });
    ensure!(
        memory::load().publishing.get(dir) == Some(&value),
        "Could not save your local publishing settings."
    );
    ui::ok("Connected. Review .github/workflows/swiftbridge-publish.yml and run `sb publish testflight`.");
    Ok(())
}

pub fn run(args: PublishArgs) -> Result<()> {
    if !matches!(args.action, Some(Action::Check))
        && (!ui::is_interactive()
            || !std::io::stdout().is_terminal()
            || std::env::var_os(crate::proc::WINDOWLESS).is_some())
    {
        bail!("Run `sb publish` yourself in a terminal. Use `sb publish check` for an offline project check.");
    }
    let dir = std::env::current_dir()?;
    let project = Project::load(&dir)?;
    let connection = Account::load(&dir, &project);
    ui::title(
        "publish",
        &format!(
            "{} · {} · project {}",
            project.name, project.version, project.bundle
        ),
    );
    let saved = connection.as_ref().ok().and_then(Option::as_ref);
    if let Some(account) = saved {
        ui::info(format!("Publishing bundle ID · {}", account.bundle));
    }
    let action = match args.action {
        Some(a) => a,
        None => match menu(saved.is_some())? {
            Some(a) => a,
            None => return Ok(()),
        },
    };
    match action {
        Action::Setup => return setup(&dir, &project, saved),
        Action::Check => {
            ui::ok(format!(
                "iOS scheme {} · project build {}",
                project.scheme, project.build
            ));
            let connection = connection?;
            let bundle = connection
                .as_ref()
                .map(|a| &a.bundle)
                .unwrap_or(&project.bundle);
            if bundle.starts_with("com.example.") {
                ui::warn("Choose your own permanent bundle ID in `sb publish setup` before registering the app.");
            }
            project.check_archive_inputs(&dir)?;
            ui::ok("Found a 1024 × 1024 app icon.");
            match github::workflow_state(&dir, bundle)? {
                github::Workflow::Current => ui::ok("Publishing workflow matches this CLI."),
                github::Workflow::Upgrade if connection.is_some() => {
                    ui::warn("Your next `sb publish testflight` will offer to update the workflow to Xcode 27 and keep your publishing ID.");
                }
                _ if connection.is_some() => {
                    bail!("Run `sb publish setup` to restore the workflow for {bundle}.");
                }
                _ => ui::hint(
                    "Run `sb publish setup` to configure the TestFlight workflow for this ID.",
                ),
            }
            ui::info("Offline checks passed. Apple credentials and the GitHub environment were not checked.");
            return Ok(());
        }
        Action::Testflight { ref build, .. } => {
            if let Some(number) = build {
                project::check_number(number)?;
            }
            project.check_archive_inputs(&dir)?;
        }
        _ => {}
    }
    let account = connection?.context("Connect this project first with `sb publish setup`.")?;
    let pem = account.key(&dir)?;
    let apple = Apple::new(&account, &pem)?;
    let (id, name) = apple.app(&account.bundle)?;
    ensure!(
        id == account.app_id,
        "The Apple app record changed. Run `sb publish setup` again."
    );
    ui::ok(format!("{name} · App record {id} · Team {}", account.team));
    ui::hint(account.link());
    match action {
        Action::Status => {
            builds::status(&apple, &account, &project)?;
            review::status(&apple, &account, &project)
        }
        Action::Release => review::release(&apple, &account, &project, confirm),
        Action::Testflight { build, group } => builds::upload(
            &apple,
            &account,
            &project,
            &dir,
            pem,
            build.as_deref(),
            group.as_deref(),
        ),
        Action::Appstore {
            build,
            prepare_only,
        } => review::run(&apple, &account, &project, build.as_deref(), prepare_only),
        _ => unreachable!(),
    }
}
