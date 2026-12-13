//! A TestFlight upload never enters this path. Prepare one iOS version,
//! then submit only that version, with release left in the owner's hands.
use super::{
    apple::{id, plain, rows, Apple},
    builds::{self, Build},
    confirm, Account, Project,
};
use crate::ui;
use anyhow::{bail, ensure, Context, Result};
use dialoguer::Select;
use serde_json::json;

#[derive(PartialEq, Debug)]
pub(super) struct Version {
    id: String,
    state: String,
    release: String,
    build: Option<String>,
    number: Option<String>,
}

pub(super) fn version(apple: &Apple, app: &str, marketing: &str) -> Result<Option<Version>> {
    let response = apple.get(
        &format!("apps/{app}/appStoreVersions"),
        &[
            ("filter[platform]", "IOS"),
            ("filter[versionString]", marketing),
            ("include", "build"),
            ("limit", "2"),
        ],
    )?;
    let list = rows(&response)?;
    let Some(row) = list.first() else {
        return Ok(None);
    };
    let attrs = &row["attributes"];
    ensure!(
        list.len() == 1 && attrs["platform"] == "IOS" && attrs["versionString"] == marketing,
        "Expected one matching iOS App Store version."
    );
    let state = attrs["appVersionState"]
        .as_str()
        .or_else(|| attrs["appStoreState"].as_str())
        .unwrap_or("UNKNOWN");
    let linked = row
        .pointer("/relationships/build/data")
        .context("Apple did not show the current build selection.")?;
    let number = response["included"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|b| b["type"] == "builds" && b["id"] == linked["id"])
        .and_then(|b| b["attributes"]["version"].as_str())
        .filter(|number| super::project::numeric(number))
        .map(str::to_owned);
    Ok(Some(Version {
        id: id(row, "appStoreVersions")?.to_owned(),
        state: plain(state),
        release: plain(attrs["releaseType"].as_str().unwrap_or_default()),
        number,
        build: if linked.is_null() {
            None
        } else {
            Some(id(linked, "builds")?.to_owned())
        },
    }))
}

pub(super) fn status(apple: &Apple, account: &Account, p: &Project) -> Result<()> {
    if let Some(v) = version(apple, &account.app_id, &p.version)? {
        let selected = match v.number {
            Some(number) => format!("build {number}"),
            None if v.build.is_none() => "no build selected".to_owned(),
            None => "build number unavailable".to_owned(),
        };
        ui::info(format!(
            "App Store {} · {selected} · {} · {}",
            p.version, v.state, v.release
        ));
        if v.state == "PENDING_DEVELOPER_RELEASE" && v.release == "MANUAL" {
            ui::hint("Apple approved this version. Use `sb publish release` when you want it to go live.");
        }
    } else {
        ui::info(
            "No App Store version yet. Use `sb publish appstore --prepare-only` to prepare one.",
        );
    }
    Ok(())
}

// Never release as a side effect of submission, polling, or a stale approval.
pub(super) fn release(
    apple: &Apple,
    account: &Account,
    p: &Project,
    ask: impl FnOnce(&str) -> Result<bool>,
) -> Result<()> {
    let current = version(apple, &account.app_id, &p.version)?
        .context("This version has no App Store record yet.")?;
    ensure!(
        current.state == "PENDING_DEVELOPER_RELEASE" && current.release == "MANUAL",
        "Version {} is {}. Only approved versions waiting for manual release can be released here.",
        p.version,
        current.state
    );
    let number = current
        .number
        .as_deref()
        .filter(|_| current.build.is_some())
        .context("Could not verify the approved build number. Check App Store Connect.")?;
    ui::warn(format!(
        "Release {} {} ({number}) to customers with the availability settings in App Store Connect?",
        account.bundle, p.version
    ));
    if !ask(&format!(
        "release {} {} {number}",
        account.bundle, p.version
    ))? {
        return Ok(());
    }
    ensure!(
        version(apple, &account.app_id, &p.version)?.as_ref() == Some(&current),
        "The approved version changed. Check App Store Connect before releasing."
    );
    let result = apple.write(
        "POST",
        "appStoreVersionReleaseRequests",
        json!({
            "type":"appStoreVersionReleaseRequests",
            "relationships":{"appStoreVersion":{"data":{"type":"appStoreVersions","id":current.id}}}
        }),
    )?;
    id(&result["data"], "appStoreVersionReleaseRequests")?;
    ui::ok("Apple accepted the release request. Check App Store Connect for availability.");
    Ok(())
}

impl Version {
    fn prepared(&self, build: &Build) -> bool {
        self.release == "MANUAL" && self.build.as_deref() == Some(&build.id)
    }
    fn editable(&self) -> bool {
        matches!(
            self.state.as_str(),
            "PREPARE_FOR_SUBMISSION"
                | "DEVELOPER_REJECTED"
                | "REJECTED"
                | "METADATA_REJECTED"
                | "INVALID_BINARY"
        )
    }
}

pub(super) fn prepare(
    apple: &Apple,
    app: &str,
    marketing: &str,
    build: &Build,
    prior: Option<&Version>,
) -> Result<String> {
    ensure!(build.reviewable(), "Choose an eligible build first.");
    let mut data = json!({"type":"appStoreVersions","attributes":{"releaseType":"MANUAL"},
        "relationships":{"build":{"data":{"type":"builds","id":build.id}}}});
    let response = if let Some(current) = prior {
        if current.prepared(build) {
            return Ok(current.id.clone());
        }
        ensure!(current.editable(), "This version is no longer editable.");
        data["id"] = json!(current.id);
        apple.write("PATCH", &format!("appStoreVersions/{}", current.id), data)?
    } else {
        data["attributes"]["versionString"] = json!(marketing);
        data["attributes"]["platform"] = json!("IOS");
        data["relationships"]["app"] = json!({"data":{"type":"apps","id":app}});
        apple.write("POST", "appStoreVersions", data)?
    };
    let saved = id(&response["data"], "appStoreVersions")?;
    ensure!(
        prior.is_none_or(|v| v.id == saved),
        "Apple returned a different app version."
    );
    Ok(saved.to_string())
}

fn draft(apple: &Apple, app: &str) -> Result<Option<String>> {
    let reply = apple.get(
        &format!("apps/{app}/reviewSubmissions"),
        &[
            ("filter[platform]", "IOS"),
            ("filter[state]", "READY_FOR_REVIEW"),
            ("limit", "2"),
        ],
    )?;
    let list = rows(&reply)?;
    let Some(item) = list.first() else {
        return Ok(None);
    };
    ensure!(
        list.len() == 1
            && item["attributes"]["platform"] == "IOS"
            && item["attributes"]["state"] == "READY_FOR_REVIEW",
        "Review existing drafts in App Store Connect before submitting."
    );
    Ok(Some(id(item, "reviewSubmissions")?.to_owned()))
}

// Apple submissions can also include purchases, events and other versions.
// Never send someone else's queued changes along with this app.
fn contains_only(apple: &Apple, draft: &str, version: &str) -> Result<bool> {
    let reply = apple.get(
        &format!("reviewSubmissions/{draft}/items"),
        &[("include", "appStoreVersion"), ("limit", "2")],
    )?;
    let items = rows(&reply)?;
    ensure!(
        reply["links"]["next"].is_null() && items.len() <= 1,
        "Other items are in the review draft. Review them in App Store Connect."
    );
    let Some(item) = items.first() else {
        return Ok(false);
    };
    ensure!(
        item["type"] == "reviewSubmissionItems"
            && item["attributes"]["state"] == "READY_FOR_REVIEW"
            && item["relationships"]["appStoreVersion"]["data"]
                == json!({"type":"appStoreVersions","id":version}),
        "A different item is waiting for review. Resolve that draft in App Store Connect."
    );
    Ok(true)
}

pub(super) fn submit(
    apple: &Apple,
    app: &str,
    marketing: &str,
    version_id: &str,
    build: &Build,
) -> Result<String> {
    let check_version = || -> Result<()> {
        let live = version(apple, app, marketing)?.context("The chosen version disappeared.")?;
        ensure!(
            live.id == version_id
                && live.prepared(build)
                && (live.editable() || live.state == "READY_FOR_REVIEW"),
            "The release setting, build or version changed. Check the selection in App Store Connect.");
        Ok(())
    };
    ensure!(build.reviewable(), "Choose an App Store eligible build.");
    check_version()?;
    let (review, attached) = match draft(apple, app)? {
        Some(existing) => {
            let attached = contains_only(apple, &existing, version_id)?;
            (existing, attached)
        }
        None => {
            let created = apple.write(
                "POST",
                "reviewSubmissions",
                json!({
                    "type":"reviewSubmissions","attributes":{"platform":"IOS"},
                    "relationships":{"app":{"data":{"type":"apps","id":app}}}
                }),
            )?;
            (id(&created["data"], "reviewSubmissions")?.to_owned(), false)
        }
    };
    if !attached {
        apple.write(
            "POST",
            "reviewSubmissionItems",
            json!({
                "type":"reviewSubmissionItems","relationships":{
                    "reviewSubmission":{"data":{"type":"reviewSubmissions","id":review}},
                    "appStoreVersion":{"data":{"type":"appStoreVersions","id":version_id}}
                }
            }),
        )?;
    }
    check_version()?;
    ensure!(
        contains_only(apple, &review, version_id)?,
        "The review draft does not contain the selected version yet."
    );
    let response = apple.write(
        "PATCH",
        &format!("reviewSubmissions/{review}"),
        json!({
            "type":"reviewSubmissions","id":review,"attributes":{"submitted":true}
        }),
    )?;
    let state = response["data"]["attributes"]["state"]
        .as_str()
        .unwrap_or_default();
    ensure!(
        id(&response["data"], "reviewSubmissions")? == review
            && matches!(
                state,
                "WAITING_FOR_REVIEW" | "IN_REVIEW" | "COMPLETING" | "COMPLETE"
            ),
        "Submission status is unconfirmed. Check App Store Connect before retrying."
    );
    Ok(state.to_owned())
}

pub(super) fn run(
    apple: &Apple,
    account: &Account,
    p: &Project,
    requested: Option<&str>,
    prepare_only: bool,
) -> Result<()> {
    let builds = builds::list(apple, &account.app_id, &p.version, requested)?;
    let choices: Vec<_> = builds.iter().filter(|b| b.reviewable()).collect();
    ensure!(
        !choices.is_empty(),
        "No eligible iOS build for {}. Check processing, expiry and export compliance in TestFlight. Internal-only builds cannot go to App Review.",
        p.version
    );
    let build = if requested.is_some() {
        choices[0]
    } else {
        let labels = choices
            .iter()
            .map(|b| format!("{} · build {}", p.version, b.number))
            .collect::<Vec<_>>();
        let Some(index) = Select::with_theme(&ui::theme())
            .with_prompt("Which iOS build should Apple review?")
            .items(&labels)
            .default(0)
            .interact_opt()?
        else {
            return Ok(());
        };
        choices[index]
    };
    let current = version(apple, &account.app_id, &p.version)?;
    if let Some(v) = &current {
        if !(v.editable() || v.state == "READY_FOR_REVIEW" && v.prepared(build)) {
            bail!(
                "Version {} is {}. Check it in App Store Connect.",
                p.version,
                v.state
            );
        }
        if v.build.as_ref().is_some_and(|id| id != &build.id) {
            ui::warn("This replaces the build currently selected for this version.");
        }
        if v.release != "MANUAL" {
            ui::warn("This changes the release setting to manual.");
        }
    }
    let label = format!("{} {} ({})", account.bundle, p.version, build.number);
    let version_id = if let Some(ready) = current.as_ref().filter(|v| v.prepared(build)) {
        ready.id.clone()
    } else {
        ui::info(format!(
            "Prepare {label} for manual release in App Store Connect."
        ));
        if !confirm(&format!("prepare {}", build.number))? {
            return Ok(());
        }
        ensure!(
            version(apple, &account.app_id, &p.version)? == current,
            "The draft changed. Check App Store Connect before continuing."
        );
        if let Some(existing) = draft(apple, &account.app_id)? {
            contains_only(
                apple,
                &existing,
                current.as_ref().map(|v| v.id.as_str()).unwrap_or(""),
            )?;
        }
        prepare(apple, &account.app_id, &p.version, build, current.as_ref())?
    };
    ui::ok(format!("Selected {label} · Manual release"));
    super::listing::check(apple, &account.app_id, &version_id);
    ui::hint(format!(
        "Finish your store listing, screenshots, privacy, pricing, review contact and export compliance at {}/distribution",
        account.link()
    ));
    if prepare_only {
        ui::info(format!(
            "When the listing is ready, run `sb publish appstore --build {}`.",
            build.number
        ));
        return Ok(());
    }
    ui::warn(format!(
        "Send {label} to Apple for review? You will release it manually after approval."
    ));
    if !confirm(&format!("submit {} {}", account.bundle, build.number))? {
        return Ok(());
    }
    let state = submit(apple, &account.app_id, &p.version, &version_id, build)
        .context("Check the draft and review status in App Store Connect before retrying. Your changes may be saved.")?;
    ui::ok(format!(
        "Apple accepted the submission · {state} · Manual release"
    ));
    Ok(())
}
