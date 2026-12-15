//! A TestFlight upload never enters this path. Prepare one iOS version,
//! then submit only that version, with release left in the owner's hands.
use super::{
    apple::{complete, id, plain, rows, Apple},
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
    marketing: String,
    state: String,
    release: String,
    build: Option<String>,
    number: Option<String>,
}

// A new app can already have an editable 1.0 draft when the project starts
// at 1.0.0. Match only trailing zero components. The App Store version
// must still have the exact project spelling before submission or release.
fn version_strings(marketing: &str) -> Vec<String> {
    let short = marketing.trim_end_matches(".0");
    let mut names = vec![short.to_owned()];
    for _ in short.split('.').count()..3 {
        names.push(format!("{}.0", names.last().unwrap()));
    }
    names
}

pub(super) fn version(apple: &Apple, app: &str, marketing: &str) -> Result<Option<Version>> {
    let names = version_strings(marketing);
    let response = apple.get(
        &format!("apps/{app}/appStoreVersions"),
        &[
            ("filter[platform]", "IOS"),
            ("filter[versionString]", &names.join(",")),
            ("include", "build"),
            ("limit", "2"),
        ],
    )?;
    let list = rows(&response)?;
    ensure!(
        list.len() <= 1 && complete(&response),
        "Could not confirm a unique iOS version for {marketing}. Check the versions in App Store Connect."
    );
    let Some(row) = list.first() else {
        return Ok(None);
    };
    let attrs = &row["attributes"];
    let actual = attrs["versionString"].as_str().unwrap_or_default();
    ensure!(
        attrs["platform"] == "IOS" && names.iter().any(|name| name == actual),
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
        marketing: actual.to_owned(),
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
        let selected = match &v.number {
            Some(number) => format!("build {number}"),
            None if v.build.is_none() => "no build selected".to_owned(),
            None => "build number unavailable".to_owned(),
        };
        ui::info(format!(
            "App Store {} · {selected} · {} · {}",
            v.marketing, v.state, v.release
        ));
        if v.marketing != p.version {
            if v.editable() {
                ui::hint(format!("Your project uses {}. Preparing the draft will ask before updating its version number.", p.version));
            } else {
                ui::warn(format!(
                    "Your project uses {}. Check the version in App Store Connect.",
                    p.version
                ));
            }
        } else if v.state == "PENDING_DEVELOPER_RELEASE" && v.release == "MANUAL" {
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
        current.marketing == p.version,
        "Apple shows version {}. Match MARKETING_VERSION to the approved version before releasing.",
        current.marketing
    );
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
        "Release {} {} ({number}) on team {} to customers with the availability settings in App Store Connect?",
        account.bundle, p.version, account.team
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
    fn prepared(&self, marketing: &str, build: &Build) -> bool {
        self.marketing == marketing
            && self.release == "MANUAL"
            && self.build.as_deref() == Some(&build.id)
            && self
                .number
                .as_ref()
                .is_none_or(|number| number == &build.number)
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
    if let Some(reason) = build.draft_issue() {
        bail!("{} · {reason}", build.summary());
    }
    let mut data = json!({"type":"appStoreVersions","attributes":{"releaseType":"MANUAL"},
        "relationships":{"build":{"data":{"type":"builds","id":build.id}}}});
    let response = if let Some(current) = prior {
        if current.prepared(marketing, build) {
            return Ok(current.id.clone());
        }
        ensure!(current.editable(), "This version is no longer editable.");
        if current.marketing != marketing {
            ensure!(
                version_strings(marketing).contains(&current.marketing),
                "Check the version number before changing an existing draft."
            );
            data["attributes"]["versionString"] = json!(marketing);
        }
        data["id"] = json!(current.id);
        apple.write("PATCH", &format!("appStoreVersions/{}", current.id), data)?
    } else {
        // A different draft (for example 1.1 instead of 1.0) is never
        // ours to rename and can block creation of a new iOS version.
        let drafts = apple.get(
            &format!("apps/{app}/appStoreVersions"),
            &[
                ("filter[platform]", "IOS"),
                ("filter[appVersionState]", "PREPARE_FOR_SUBMISSION,READY_FOR_REVIEW,DEVELOPER_REJECTED,REJECTED,METADATA_REJECTED,INVALID_BINARY"),
                ("limit", "1"),
            ],
        )?;
        if let Some(other) = rows(&drafts)?.first() {
            let number = plain(
                other["attributes"]["versionString"]
                    .as_str()
                    .unwrap_or("unknown"),
            );
            bail!("There is already an iOS draft for {number}. Check MARKETING_VERSION and App Store Connect before preparing {marketing}.");
        }
        ensure!(
            complete(&drafts),
            "The iOS draft list is incomplete. Check App Store Connect before creating a version."
        );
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
    let verified = version(apple, app, marketing).context(
        "Apple saved the draft. Check its build and release setting in App Store Connect.",
    )?;
    ensure!(
        verified.is_some_and(|v| v.id == saved && v.prepared(marketing, build)),
        "Could not confirm version {marketing}, build {} and manual release. Check the draft in App Store Connect before retrying.",
        build.number
    );
    Ok(saved.to_string())
}

// Read the review and its items together before mutating an existing
// draft. An attachment can appear in the review before its item is listed.
fn draft(apple: &Apple, app: &str, version: Option<&str>) -> Result<Option<(String, bool)>> {
    // After an interrupted submit the version can still look editable
    // while the review has already moved out of READY_FOR_REVIEW.
    let reply = apple.get(
        &format!("apps/{app}/reviewSubmissions"),
        &[
            ("filter[platform]", "IOS"),
            ("filter[state]", "READY_FOR_REVIEW,WAITING_FOR_REVIEW,IN_REVIEW,UNRESOLVED_ISSUES,CANCELING,COMPLETING"),
            ("include", "appStoreVersionForReview"),
            ("limit", "20"),
        ],
    )?;
    ensure!(
        complete(&reply),
        "Could not check every open review. Check App Store Connect before continuing."
    );
    let mut ready = None;
    for item in rows(&reply)? {
        let review = id(item, "reviewSubmissions")?;
        let attr = &item["attributes"];
        ensure!(attr["platform"] == "IOS", "Unexpected review platform.");
        if attr["state"] == "READY_FOR_REVIEW" {
            ensure!(
                ready.is_none(),
                "Review existing drafts in App Store Connect before submitting."
            );
            let linked = item
                .pointer("/relationships/appStoreVersionForReview/data")
                .filter(|value| !value.is_null())
                .map(|value| id(value, "appStoreVersions"))
                .transpose()?;
            ensure!(
                linked.is_none() || linked == version,
                "The review draft already refers to another version. Check App Store Connect."
            );
            ready = Some((review.to_owned(), linked.is_some()));
        } else {
            // Apple can review other items separately. Only an explicit
            // null relationship rules out an in-flight app version.
            ensure!(
                item.pointer("/relationships/appStoreVersionForReview/data").is_some_and(|v| v.is_null()),
                "An iOS review is already active or changing. Check its status in App Store Connect before retrying."
            );
        }
    }
    let Some((review, linked)) = ready else {
        return Ok(None);
    };
    let attached = contains_only(apple, &review, version.unwrap_or_default())?;
    ensure!(
        !linked || attached,
        "The version is already linked but its review item is not visible yet. Check App Store Connect before retrying."
    );
    Ok(Some((review, attached)))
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
        complete(&reply) && items.len() <= 1,
        "Other items are in the review draft. Review them in App Store Connect."
    );
    let Some(item) = items.first() else {
        return Ok(false);
    };
    let target = &item["relationships"]["appStoreVersion"]["data"];
    ensure!(
        id(item, "reviewSubmissionItems").is_ok()
            && item["attributes"]["state"] == "READY_FOR_REVIEW"
            && id(target, "appStoreVersions").is_ok_and(|value| value == version),
        "A different item is waiting for review. Resolve that draft in App Store Connect."
    );
    Ok(true)
}

/// A prompt can stay open while a build expires or its eligibility
/// changes. Re-read the exact selection before saving or submitting.
fn recheck_build(
    apple: &Apple,
    app: &str,
    marketing: &str,
    build: &Build,
    issue: fn(&Build) -> Option<&'static str>,
) -> Result<()> {
    let refreshed = builds::list(apple, app, marketing, Some(&build.number))?;
    let current = refreshed
        .first()
        .filter(|b| b.id == build.id)
        .context("The selected build changed. Check TestFlight before continuing.")?;
    if let Some(reason) = issue(current) {
        bail!("{} · {reason}", current.summary());
    }
    Ok(())
}

pub(super) fn submit(
    apple: &Apple,
    app: &str,
    marketing: &str,
    version_id: &str,
    build: &Build,
) -> Result<String> {
    let check_version = || -> Result<Version> {
        let live = version(apple, app, marketing)?.context("The chosen version disappeared.")?;
        ensure!(
            live.id == version_id
                && live.prepared(marketing, build)
                && (live.editable() || live.state == "READY_FOR_REVIEW"),
            "The release setting, build or version changed. Check the selection in App Store Connect.");
        Ok(live)
    };
    if let Some(reason) = build.review_issue() {
        bail!("{} · {reason}", build.summary());
    }
    let live = check_version()?;
    recheck_build(apple, app, marketing, build, Build::review_issue)?;
    let (review, attached) = match draft(apple, app, Some(version_id))? {
        Some(existing) => existing,
        None => {
            ensure!(live.editable(), "The version is already attached to a review but its draft is unavailable. Check App Store Connect.");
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
        ensure!(
            live.editable(),
            "The review draft does not show the selected version yet. Check App Store Connect."
        );
        let item = apple.write(
            "POST",
            "reviewSubmissionItems",
            json!({
                "type":"reviewSubmissionItems","relationships":{
                    "reviewSubmission":{"data":{"type":"reviewSubmissions","id":review}},
                    "appStoreVersion":{"data":{"type":"appStoreVersions","id":version_id}}
                }
            }),
        )?;
        id(&item["data"], "reviewSubmissionItems")?;
    }
    check_version()?;
    // The version and item can still look ready after another client
    // submits or cancels the review. Check the owning review as well as
    // its current items. Never follow a replacement draft into submission.
    ensure!(
        matches!(draft(apple, app, Some(version_id))?, Some((id, true)) if id == review),
        "The selected review draft changed or is not visible yet. Check App Store Connect before retrying."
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
    run_with_confirmation(apple, account, p, requested, prepare_only, confirm)
}

pub(super) fn run_with_confirmation(
    apple: &Apple,
    account: &Account,
    p: &Project,
    requested: Option<&str>,
    prepare_only: bool,
    mut ask: impl FnMut(&str) -> Result<bool>,
) -> Result<()> {
    let builds = builds::list(apple, &account.app_id, &p.version, requested)?;
    if builds.is_empty() {
        let target = requested
            .map(|n| format!("build {n}"))
            .unwrap_or_else(|| "builds".into());
        bail!("Apple returned no {target} for iOS {}. Check the version and build number in TestFlight at {}/testflight.", p.version, account.link());
    }
    let issue = if prepare_only {
        Build::draft_issue
    } else {
        Build::review_issue
    };
    let choices: Vec<_> = builds.iter().filter(|b| issue(b).is_none()).collect();
    if choices.is_empty() {
        let reasons = builds
            .iter()
            .take(5)
            .map(|b| {
                let hint = if !prepare_only && b.draft_issue().is_none() {
                    " You can still save a draft with --prepare-only."
                } else {
                    ""
                };
                format!("{} · {}{hint}", b.summary(), issue(b).unwrap())
            })
            .collect::<Vec<_>>()
            .join("\n");
        bail!(
            "No eligible iOS build for {}.\n{reasons}\n{}/testflight",
            p.version,
            account.link()
        );
    }
    let build = if requested.is_some() {
        choices[0]
    } else {
        let labels = choices
            .iter()
            .map(|b| format!("{} · build {} · {}", p.version, b.number, b.beta))
            .collect::<Vec<_>>();
        let Some(index) = Select::with_theme(&ui::theme())
            .with_prompt(if prepare_only {
                "Which iOS build should the draft use?"
            } else {
                "Which iOS build should Apple review?"
            })
            .items(&labels)
            .default(0)
            .interact_opt()?
        else {
            return Ok(());
        };
        choices[index]
    };
    if let Some(reason) = build.review_issue() {
        ui::warn(format!("{} · {reason}", build.summary()));
    }
    let current = version(apple, &account.app_id, &p.version)?;
    if let Some(v) = &current {
        if !(v.editable() || v.state == "READY_FOR_REVIEW" && v.prepared(&p.version, build)) {
            bail!(
                "Version {} is {}. Check it in App Store Connect.",
                v.marketing,
                v.state
            );
        }
        if v.marketing != p.version {
            ui::warn(format!(
                "This updates the existing iOS draft from {} to {} and keeps its listing.",
                v.marketing, p.version
            ));
        }
        if v.build.as_ref().is_some_and(|id| id != &build.id) {
            ui::warn("This replaces the build currently selected for this version.");
        }
        if v.release != "MANUAL" {
            ui::warn("This changes the release setting to manual.");
        }
    }
    let label = format!("{} {} ({})", account.bundle, p.version, build.number);
    let version_id = if let Some(ready) = current.as_ref().filter(|v| v.prepared(&p.version, build))
    {
        ready.id.clone()
    } else {
        ui::info(format!(
            "Prepare {label} for manual release in App Store Connect."
        ));
        if prepare_only {
            ui::info("This only saves the draft. Nothing will be sent to App Review or released.");
        }
        if !ask(&format!("prepare {}", build.number))? {
            return Ok(());
        }
        ensure!(
            version(apple, &account.app_id, &p.version)? == current,
            "The draft changed. Check App Store Connect before continuing."
        );
        draft(
            apple,
            &account.app_id,
            current.as_ref().map(|v| v.id.as_str()),
        )?;
        recheck_build(apple, &account.app_id, &p.version, build, issue)?;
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
        "Send {label} on team {} to Apple for review? You will release it manually after approval.",
        account.team
    ));
    if !ask(&format!("submit {} {}", account.bundle, build.number))? {
        return Ok(());
    }
    let state = submit(apple, &account.app_id, &p.version, &version_id, build)
        .context("Check the draft and review status in App Store Connect before retrying. Your changes may be saved.")?;
    ui::ok(format!(
        "Apple accepted the submission · {state} · Manual release"
    ));
    Ok(())
}
