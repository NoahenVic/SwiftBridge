//! Read-only checks on the App Store draft. Apple decides which metadata
//! the selected build needs. Do not change the listing or guess an answer.
use super::apple::{complete, id, plain, rows, Apple};
use crate::ui;
use anyhow::{ensure, Context, Result};

pub(super) fn check(apple: &Apple, app: &str, version: &str) {
    match ratings(apple, app) {
        Ok(true) => ui::ok("Age Ratings includes answers for “Shared Location” and “Dating and Relationships”."),
        Ok(false) => ui::warn("Answer “Shared Location” and “Dating and Relationships” under App Information → Age Ratings."),
        Err(_) => ui::warn("Could not verify the age rating. Check “Shared Location” and “Dating and Relationships” in App Store Connect."),
    }
    match screenshots(apple, app, version) {
        Ok((locale, true, true)) => ui::ok(format!(
            "Found both iPhone Duo screenshot sizes in {locale}."
        )),
        Ok((locale, outer, inner)) => {
            let missing = match (outer, inner) {
                (true, _) => "inner display (2007 × 2853)",
                (_, true) => "outer display (1398 × 2034)",
                _ => "outer (1398 × 2034) and inner (2007 × 2853) displays",
            };
            ui::warn(format!(
                "Check iPhone Duo screenshots for {locale}. Could not confirm the {missing}."
            ));
            ui::hint(screenshot_hint(outer, inner));
        }
        Err(_) => ui::warn(
            "Could not verify iPhone Duo screenshots. Check the listing in App Store Connect.",
        ),
    }
}

fn screenshot_hint(outer: bool, inner: bool) -> &'static str {
    match (outer, inner) {
        (false, true) => "Run `sb build --device \"iPhone Duo\"` and check screenshot.png for the outer display.",
        (true, false) => "Run `sb build --device \"iPhone Duo\" --both-displays` and check screenshot-inner.png.",
        (false, false) => "Run `sb build --device \"iPhone Duo\" --both-displays` and check screenshot-outer.png and screenshot-inner.png.",
        (true, true) => "Check each locale in App Store Connect.",
    }
}

#[test]
fn screenshot_advice_matches_the_missing_panels() {
    let outer = screenshot_hint(false, true);
    assert!(outer.contains("screenshot.png") && !outer.contains("--both-displays"));
    let inner = screenshot_hint(true, false);
    assert!(inner.contains("--both-displays") && inner.contains("screenshot-inner.png"));
    let both = screenshot_hint(false, false);
    assert!(both.contains("screenshot-outer.png") && both.contains("screenshot-inner.png"));
}

pub(super) fn ratings(apple: &Apple, app: &str) -> Result<bool> {
    let infos = apple.get(
        &format!("apps/{app}/appInfos"),
        &[
            ("include", "ageRatingDeclaration"),
            ("fields[appInfos]", "state,ageRatingDeclaration"),
            (
                "fields[ageRatingDeclarations]",
                "sharedLocation,datingAndRelationships",
            ),
        ],
    )?;
    let entries = rows(&infos)?;
    // An approved listing can coexist with a draft whose answers differ.
    let draft = entries
        .iter()
        .find(|row| {
            matches!(
                row["attributes"]["state"].as_str(),
                Some(
                    "PREPARE_FOR_SUBMISSION"
                        | "READY_FOR_REVIEW"
                        | "DEVELOPER_REJECTED"
                        | "REJECTED"
                )
            )
        })
        .or_else(|| {
            if entries.len() == 1 {
                entries.first()
            } else {
                None
            }
        })
        .context("No current app information")?;
    let link = &draft["relationships"]["ageRatingDeclaration"]["data"];
    if link.is_null() {
        return Ok(false);
    }
    let rating = id(link, "ageRatingDeclarations")?;
    let answers = infos["included"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["type"] == "ageRatingDeclarations" && row["id"] == rating)
        .context("Missing age rating")?;
    Ok(["sharedLocation", "datingAndRelationships"]
        .iter()
        .all(|field| answers["attributes"][*field].is_boolean()))
}

// Check the primary locale only. Other languages can inherit its screenshots.
// Match actual pixel sizes, including landscape, on images attached to this version.
pub(super) fn screenshots(apple: &Apple, app: &str, version: &str) -> Result<(String, bool, bool)> {
    let record = apple.get(&format!("apps/{app}"), &[("fields[apps]", "primaryLocale")])?;
    let locale = record["data"]["attributes"]["primaryLocale"]
        .as_str()
        .context("Missing primary locale")?;
    let localizations = apple.get(
        &format!("appStoreVersions/{version}/appStoreVersionLocalizations"),
        &[
            ("filter[locale]", locale),
            ("fields[appStoreVersionLocalizations]", "locale"),
        ],
    )?;
    let [row] = rows(&localizations)? else {
        anyhow::bail!("Expected one primary locale")
    };
    ensure!(
        complete(&localizations) && row["attributes"]["locale"] == locale,
        "Could not verify the primary locale"
    );
    let localization = id(row, "appStoreVersionLocalizations")?;
    let page = apple.get(
        &format!("appStoreVersionLocalizations/{localization}/placements"),
        &[
            ("filter[placementType]", "APP_SCREENSHOT"),
            ("include", "image"),
            ("fields[appAssetLibraryImages]", "imageAsset,state"),
            ("limit", "200"),
        ],
    )?;
    let (mut outer, mut inner) = (false, false);
    for placement in rows(&page)? {
        let attr = &placement["attributes"];
        if attr["placementType"] != "APP_SCREENSHOT"
            || matches!(
                attr["state"].as_str(),
                Some("FAILED" | "ARCHIVED" | "REJECTED")
            )
        {
            continue;
        }
        let image = &placement["relationships"]["image"]["data"];
        if image["type"] != "appAssetLibraryImages" || !image["id"].is_string() {
            continue;
        }
        let Some(asset) = page["included"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["type"] == image["type"] && item["id"] == image["id"])
        else {
            continue;
        };
        if matches!(
            asset["attributes"]["state"].as_str(),
            Some("FAILED" | "ARCHIVED" | "REJECTED")
        ) {
            continue;
        }
        let size = &asset["attributes"]["imageAsset"];
        let (w, h) = (
            size["width"].as_u64().unwrap_or(0),
            size["height"].as_u64().unwrap_or(0),
        );
        match (w.min(h), w.max(h)) {
            (1398, 2034) => outer = true,
            (2007, 2853) => inner = true,
            _ => {}
        }
    }
    // A later page could contain the missing panel. Do not recommend
    // another hosted build based on a partial screenshot list.
    ensure!(
        (outer && inner) || complete(&page),
        "Screenshot list incomplete"
    );
    Ok((plain(locale), outer, inner))
}
