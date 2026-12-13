//! An App ID in Certificates, Identifiers & Profiles and an app record in
//! App Store Connect are separate. Only the former has a public create API.
use super::{
    apple::{id, rows, Apple, RegistryDenied},
    confirm, input, Account, Project,
};
use crate::{config, ui};
use anyhow::{ensure, Context, Result};
use dialoguer::Select;
use serde_json::{json, Value};

#[derive(Debug, PartialEq)]
pub(super) struct Choice {
    pub bundle: String,
    pub registered: bool,
}

// Match the name produced by isideload 0.6 without loading the USB helper.
// A project that already includes this team's suffix has only one candidate.
fn sideload_id(project: &str, team: &str) -> Option<String> {
    if project.rsplit('.').next()?.eq_ignore_ascii_case(team) {
        return None;
    }
    let candidate = format!("{project}.{team}");
    config::validate_bundle_id(&candidate)
        .ok()
        .map(|_| candidate)
}

pub(super) fn validate(bundle: &str, team: &str) -> Result<()> {
    config::validate_bundle_id(bundle)?;
    ensure!(
        !bundle
            .to_ascii_uppercase()
            .ends_with(&format!(".{team}.{team}")),
        "This bundle ID contains the team suffix twice. Use it only once."
    );
    Ok(())
}

fn checked_id(row: &Value) -> Result<&str> {
    id(row, "bundleIds")?;
    let attributes = &row["attributes"];
    ensure!(
        matches!(attributes["platform"].as_str(), Some("IOS" | "UNIVERSAL")),
        "Expected an iOS or universal bundle ID."
    );
    attributes["identifier"]
        .as_str()
        .context("Missing Apple bundle identifier.")
}

// Only ask about the exact IDs for this project. A failure to read the
// registry is never evidence that a new ID should be created.
fn registrations(apple: &Apple, candidates: &[String]) -> Result<Vec<String>> {
    let ids = candidates.join(",");
    let result = apple.get(
        "bundleIds",
        &[
            ("filter[identifier]", &ids),
            ("filter[platform]", "IOS,UNIVERSAL"),
            ("fields[bundleIds]", "identifier,platform"),
            ("limit", "10"),
        ],
    )?;
    ensure!(
        result["links"]["next"].is_null(),
        "Apple returned an incomplete list of bundle IDs."
    );
    let mut found = Vec::new();
    for row in rows(&result)? {
        let bundle = checked_id(row)?;
        ensure!(
            candidates.iter().any(|b| b == bundle) && !found.iter().any(|b| b == bundle),
            "Apple returned an unexpected or duplicate bundle ID. Check the exact spelling under Identifiers."
        );
        found.push(bundle.to_owned());
    }
    Ok(found)
}

pub(super) fn discover(
    apple: &Apple,
    project: &str,
    team: &str,
    previous: Option<&str>,
) -> Result<Vec<Choice>> {
    validate(project, team)?;
    let sideload = sideload_id(project, team);
    let mut candidates: Vec<String> = sideload.iter().cloned().collect();
    candidates.push(project.to_owned());
    if let Some(saved) = previous {
        validate(saved, team)?;
        if !candidates.iter().any(|b| b == saved) {
            candidates.push(saved.to_owned());
        }
    }
    let registered = match registrations(apple, &candidates) {
        Ok(ids) => ids,
        Err(error) if error.is::<RegistryDenied>() => {
            // Some team keys can read existing apps but cannot read certificates
            // and identifiers. Keep those apps usable without offering to register.
            let mut visible = Vec::new();
            for bundle in candidates {
                if apple.find_app(&bundle)?.is_some() {
                    visible.push(Choice {
                        bundle,
                        registered: true,
                    });
                }
            }
            if visible.is_empty() {
                return Err(error.context("Could not check the team's identifiers. Check the key's access to Certificates, Identifiers & Profiles."));
            }
            ui::warn("Could not read the team's identifiers. Showing only verified App Store Connect apps.");
            return Ok(visible);
        }
        Err(error) => return Err(error),
    };
    Ok(candidates
        .into_iter()
        .filter_map(|bundle| {
            let exists = registered.contains(&bundle);
            // Never invent an iSideload ID, or recreate a missing previous choice.
            (exists || bundle == project).then_some(Choice {
                bundle,
                registered: exists,
            })
        })
        .collect())
}

pub(super) fn choose(
    apple: &Apple,
    project: &Project,
    account: &Account,
    previous: Option<&str>,
) -> Result<Option<Choice>> {
    let options = discover(apple, &project.bundle, &account.team, previous)?;
    let sideload = sideload_id(&project.bundle, &account.team);
    let mut labels: Vec<_> = options
        .iter()
        .map(|c| {
            let action = if !c.registered {
                "Register new project ID"
            } else if Some(&c.bundle) == sideload.as_ref() {
                "Reuse iSideload ID"
            } else if c.bundle == project.bundle {
                "Use registered project ID"
            } else {
                "Use saved publishing ID"
            };
            format!("{action}  ·  {}", c.bundle)
        })
        .collect();
    labels.push("Enter another bundle ID…".to_owned());
    labels.push("Cancel".to_owned());
    ui::section("Publishing identifier");
    ui::info("This choice applies to TestFlight and the App Store. Your project and USB install settings stay the same.");
    if options.iter().any(|c| Some(&c.bundle) == sideload.as_ref()) {
        ui::hint("Reusing the iSideload ID gives both copies the same identity. Choose a separate ID to keep them side by side.");
    }
    ui::warn("The first upload locks the app record to this bundle ID.");
    let default = options
        .iter()
        .position(|c| Some(c.bundle.as_str()) == previous)
        .unwrap_or(0);
    let Some(index) = Select::with_theme(&ui::theme())
        .with_prompt("Which bundle ID should this app use?")
        .items(&labels)
        .default(default)
        .report(false)
        .interact_opt()?
    else {
        return Ok(None);
    };
    if index == options.len() {
        let bundle = input("Bundle ID, for example com.yourcompany.app (Enter to cancel)")?;
        if bundle.is_empty() {
            return Ok(None);
        }
        validate(&bundle, &account.team)?;
        let registered = !registrations(apple, std::slice::from_ref(&bundle))?.is_empty();
        return Ok(Some(Choice { bundle, registered }));
    }
    Ok(options.into_iter().nth(index))
}

fn register(apple: &Apple, bundle: &str, name: &str) -> Result<()> {
    let existing = registrations(apple, &[bundle.to_owned()])?;
    ensure!(existing.is_empty(), "This ID was registered while you were choosing. Run `sb publish setup` again to review it.");
    let response = apple.write("POST", "bundleIds", json!({
        "type":"bundleIds",
        "attributes":{"identifier":bundle, "name":name, "platform":"IOS"}
    })).context("Check Identifiers on developer.apple.com before retrying. The ID may already exist or this key may lack registration access.")?;
    ensure!(
        checked_id(&response["data"])? == bundle,
        "Apple returned a different bundle ID. Check the registration before continuing."
    );
    ui::ok(format!("Registered {bundle}."));
    Ok(())
}

// Returning None cancels setup. A confirmed registration remains with the
// team even if the owner elects to create the app record another day.
pub(super) fn connect(
    apple: &Apple,
    account: &Account,
    choice: &Choice,
    app_name: &str,
    ask: impl FnOnce(&str) -> Result<bool>,
    mut recheck: impl FnMut() -> Result<bool>,
) -> Result<Option<(String, String)>> {
    let bundle = &choice.bundle;
    validate(bundle, &account.team)?;
    if let Some(record) = apple.find_app(bundle)? {
        return Ok(Some(record));
    }
    if !choice.registered {
        let name = format!("SwiftBridge {app_name}");
        ui::warn(format!(
            "Register {bundle} as “{name}” on the team that owns key {}?",
            account.key_id
        ));
        ui::info(format!(
            "Team ID entered · {}   Key issuer · {}",
            account.team, account.issuer
        ));
        ui::hint("Check that this key belongs to that team. The ID stays registered even if you stop setup later.");
        if !ask(&format!("register {bundle}"))? {
            return Ok(None);
        }
        register(apple, bundle, &name)?;
    }
    ui::section("Create the app record");
    ui::info("In App Store Connect, choose Apps → + → New App → iOS.");
    ui::hint("https://appstoreconnect.apple.com/apps");
    ui::info(format!("Select {bundle} for Bundle ID, then click Create."));
    ui::hint("If the record already exists, check that this key can access it.");
    while recheck()? {
        if let Some(record) = apple.find_app(bundle)? {
            return Ok(Some(record));
        }
        ui::info(format!("Apple hasn't shown a record for {bundle} yet."));
    }
    Ok(None)
}

pub(super) fn setup(
    apple: &Apple,
    project: &Project,
    account: &mut Account,
    previous: Option<&str>,
) -> Result<Option<String>> {
    let Some(choice) = choose(apple, project, account, previous)? else {
        return Ok(None);
    };
    let Some((id, name)) = connect(apple, account, &choice, &project.name, confirm, || {
        Ok(input("Press Enter to check again or type q to stop")?.is_empty())
    })?
    else {
        return Ok(None);
    };
    account.bundle = choice.bundle;
    account.app_id = id;
    Ok(Some(name))
}
