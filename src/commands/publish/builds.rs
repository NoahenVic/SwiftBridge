//! Use the same App Store Connect build number for Xcode, processing and review.
use super::{
    apple::{id, plain, rows, Apple},
    github,
    project::{check_number, order, Project},
    Account,
};
use crate::ui;
use anyhow::{bail, ensure, Context, Result};
use serde_json::json;
use std::{
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};

#[derive(Debug)]
pub(super) struct Build {
    pub id: String,
    pub number: String,
    pub processing: String,
    pub expired: bool,
    pub eligible: bool,
    pub beta: String,
}

impl Build {
    pub fn reviewable(&self) -> bool {
        self.eligible
            && !self.expired
            && self.processing == "VALID"
            && !matches!(
                self.beta.as_str(),
                "MISSING_EXPORT_COMPLIANCE" | "IN_EXPORT_COMPLIANCE_REVIEW"
            )
    }
}

pub(super) fn list(
    apple: &Apple,
    app: &str,
    version: &str,
    number: Option<&str>,
) -> Result<Vec<Build>> {
    let mut query = vec![
        ("filter[app]", app),
        ("filter[preReleaseVersion.platform]", "IOS"),
        ("filter[preReleaseVersion.version]", version),
        ("include", "buildBetaDetail"),
        ("limit", "200"),
        ("sort", "-uploadedDate"),
    ];
    if let Some(number) = number {
        check_number(number)?;
        query.push(("filter[version]", number));
    }
    let response = apple.get("builds", &query)?;
    let mut builds = Vec::new();
    for row in rows(&response)? {
        let attr = &row["attributes"];
        let num = attr["version"].as_str().context("Missing build number")?;
        check_number(num)?;
        ensure!(
            number.is_none_or(|n| n == num),
            "Apple returned a different build number."
        );
        let detail = &row["relationships"]["buildBetaDetail"]["data"]["id"];
        let beta = response["included"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|v| !detail.is_null() && &v["id"] == detail && v["type"] == "buildBetaDetails")
            .and_then(|v| v["attributes"]["internalBuildState"].as_str())
            .unwrap_or_default();
        builds.push(Build {
            id: id(row, "builds")?.to_owned(),
            number: num.to_owned(),
            processing: plain(attr["processingState"].as_str().unwrap_or("UNKNOWN")),
            expired: attr["expired"].as_bool().unwrap_or(true),
            eligible: attr["buildAudienceType"] == "APP_STORE_ELIGIBLE",
            beta: plain(beta),
        });
    }
    ensure!(
        number.is_none() || builds.len() <= 1,
        "Multiple iOS builds match that build number."
    );
    Ok(builds)
}

pub(super) fn status(apple: &Apple, account: &Account, p: &Project) -> Result<()> {
    let builds = list(apple, &account.app_id, &p.version, None)?;
    if builds.is_empty() {
        ui::info(format!("No builds yet for iOS {}.", p.version));
    }
    for b in builds.iter().take(20) {
        let state = if b.expired {
            "Expired"
        } else if b.reviewable() {
            "App Store eligible"
        } else {
            "Check in App Store Connect"
        };
        ui::info(format!(
            "Build {} · {} {} · {state}",
            b.number, b.processing, b.beta
        ));
    }
    ui::hint(format!("{}/testflight", account.link()));
    Ok(())
}

fn next_number(local: &str, existing: &[Build], requested: Option<&str>) -> Result<String> {
    if let Some(value) = requested {
        check_number(value)?;
        ensure!(
            !existing.iter().any(|b| order(&b.number) == order(value)),
            "Build {value} has already been uploaded. Pick a new number."
        );
        return Ok(value.to_string());
    }
    check_number(local)?;
    if let Some(high) = existing.iter().map(|b| order(&b.number)).max() {
        if high >= order(local) {
            return Ok(high[0]
                .checked_add(1)
                .context("Choose a build number with --build.")?
                .to_string());
        }
    }
    Ok(local.to_owned())
}

pub(super) fn internal_group(apple: &Apple, app: &str, name: &str) -> Result<(String, bool)> {
    ensure!(
        !name.trim().is_empty() && !name.chars().any(char::is_control),
        "Provide an internal TestFlight group name."
    );
    let reply = apple.get(
        "betaGroups",
        &[
            ("filter[app]", app),
            ("filter[isInternalGroup]", "true"),
            ("filter[name]", name),
        ],
    )?;
    let groups = rows(&reply)?;
    ensure!(
        groups.len() == 1
            && groups[0]["attributes"]["isInternalGroup"] == true
            && groups[0]["attributes"]["name"] == name,
        "Create an internal TestFlight group named {name} or check its name before uploading."
    );
    Ok((
        id(&groups[0], "betaGroups")?.to_owned(),
        groups[0]["attributes"]["hasAccessToAllBuilds"] == true,
    ))
}

pub(super) fn distribute(apple: &Apple, group: &str, build: &Build) -> Result<()> {
    ensure!(
        !build.expired
            && build.processing == "VALID"
            && matches!(build.beta.as_str(), "READY_FOR_BETA_TESTING" | "IN_BETA_TESTING"),
        "Apple processed the build but has not cleared it for testing. Check export compliance in TestFlight and add the group there.");
    apple.write(
        "POST",
        &format!("betaGroups/{group}/relationships/builds"),
        json!([{"type":"builds","id":build.id}]),
    )?;
    Ok(())
}

pub(super) fn upload(
    apple: &Apple,
    account: &Account,
    p: &Project,
    dir: &Path,
    pem: zeroize::Zeroizing<String>,
    requested: Option<&str>,
    group: Option<&str>,
) -> Result<()> {
    let existing = list(apple, &account.app_id, &p.version, requested)?;
    let number = next_number(&p.build, &existing, requested)?;
    if existing.len() == 200 {
        ensure!(
            list(apple, &account.app_id, &p.version, Some(&number))?.is_empty(),
            "Build {number} was already used. Pick another with --build."
        );
    }
    let target = if let Some(name) = group {
        let found = internal_group(apple, &account.app_id, name)?;
        ui::info(format!("Internal TestFlight group · {name}"));
        Some(found)
    } else {
        None
    };
    if !github::upload(dir, p, account, pem, &number)? {
        return Ok(());
    }
    ui::ok(format!(
        "Xcode uploaded {} ({number}). Waiting for Apple to process it.",
        p.version
    ));
    ui::hint(format!(
        "{}/testflight · Use `sb publish status` to check later.",
        account.link()
    ));
    let start = Instant::now();
    loop {
        let result = list(apple, &account.app_id, &p.version, Some(&number))
            .context("The upload completed. Check `sb publish status` before uploading again.")?;
        if let Some(build) = result.first() {
            match build.processing.as_str() {
                "VALID" => {
                    ui::ok(format!("Apple processed build {number}."));
                    if !build.beta.is_empty() {
                        ui::info(format!("Internal TestFlight state · {}", build.beta));
                    }
                    if let Some((group, all)) = target {
                        if !all {
                            distribute(apple, &group, build).context(
                                "Uploaded, but the group could not be added. Check TestFlight before retrying."
                            )?;
                        }
                        ui::ok("The internal group has access to this build.");
                    } else {
                        ui::hint(
                            "Check export compliance and choose your tester groups in TestFlight.",
                        );
                    }
                    return Ok(());
                }
                "PROCESSING" => {}
                state => {
                    bail!("Apple reports {state} for build {number}. Check App Store Connect.")
                }
            }
        }
        if start.elapsed() >= Duration::from_secs(900) {
            ui::warn("Upload completed. Processing is still unconfirmed. Check `sb publish status` and manage any groups in TestFlight.");
            return Ok(());
        }
        sleep(Duration::from_secs(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suggests_a_fresh_number_and_excludes_internal_only_and_expired_builds() {
        let mut b = Build {
            id: "1".into(),
            number: "12.3".into(),
            expired: false,
            eligible: true,
            processing: "VALID".into(),
            beta: String::new(),
        };
        assert!(b.reviewable());
        assert_eq!(
            next_number("2", std::slice::from_ref(&b), None).unwrap(),
            "13"
        );
        assert_eq!(
            next_number("15", std::slice::from_ref(&b), None).unwrap(),
            "15"
        );
        assert!(next_number("1", std::slice::from_ref(&b), Some("12.3")).is_err());
        b.expired = true;
        assert!(!b.reviewable());
        b.expired = false;
        b.eligible = false;
        assert!(!b.reviewable());
        b.eligible = true;
        b.beta = "MISSING_EXPORT_COMPLIANCE".into();
        assert!(!b.reviewable());
        b.beta.clear();
        b.processing = "PROCESSING".into();
        assert!(!b.reviewable());
    }
}
