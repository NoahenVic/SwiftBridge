//! The single-target XcodeGen project written by SwiftBridge. Ambiguous
//! settings are errors here. Xcode's actual archive is checked again on the Mac.
use crate::config::{self, Config};
use crate::ui;
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::{fs, path::Path};

const IPAD_KEY: &str = "INFOPLIST_KEY_UISupportedInterfaceOrientations_iPad";
const IPAD_ORIENTATIONS: &str = "UIInterfaceOrientationPortrait UIInterfaceOrientationPortraitUpsideDown UIInterfaceOrientationLandscapeLeft UIInterfaceOrientationLandscapeRight";

fn project_yaml(dir: &Path) -> Result<String> {
    fs::read_to_string(dir.join("project.yml"))
        .context("Publishing expects the single iOS app in SwiftBridge's project.yml.")
}

#[derive(Debug)]
pub(super) struct Project {
    pub name: String,
    pub scheme: String,
    pub bundle: String,
    pub version: String,
    pub build: String,
}

impl Project {
    pub fn load(dir: &Path) -> Result<Self> {
        let cfg = Config::load(dir)?;
        let yaml = project_yaml(dir)?;
        let bundle = setting(&yaml, "PRODUCT_BUNDLE_IDENTIFIER")?;
        config::validate_bundle_id(&bundle)?;
        let version = setting(&yaml, "MARKETING_VERSION")?;
        ensure!(
            numeric(&version),
            "Set MARKETING_VERSION in project.yml to a number such as 1.0.0."
        );
        let build = setting(&yaml, "CURRENT_PROJECT_VERSION")?;
        check_number(&build)?;
        Ok(Self {
            scheme: cfg.scheme().to_owned(),
            name: cfg.app.name,
            bundle,
            version,
            build,
        })
    }

    pub fn check_archive_inputs(&self, dir: &Path) -> Result<()> {
        let yaml = project_yaml(dir)?;
        check_deployment(&yaml)?;
        check_ipad_orientations(dir, &yaml)?;
        let catalog = dir
            .join("Sources")
            .join(&self.name)
            .join("Assets.xcassets/AppIcon.appiconset");
        let text = fs::read_to_string(catalog.join("Contents.json"))
            .context("Missing AppIcon.appiconset/Contents.json")?;
        let json: Value =
            serde_json::from_str(&text).context("Cannot read the app icon's Contents.json")?;
        let name = json["images"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|i| {
                i["size"] == "1024x1024"
                    && (i["appearances"].is_null() || i["appearances"].as_array().is_some_and(Vec::is_empty))
                    && (i["idiom"] == "ios-marketing"
                        || (i["idiom"] == "universal" && i["platform"] == "ios"))
            })
            .and_then(|i| i["filename"].as_str())
            .filter(|s| !s.contains(['/', '\\', ':']) && s.to_ascii_lowercase().ends_with(".png"))
            .context("Add a 1024 × 1024 PNG to AppIcon.appiconset and set the default image's filename in Contents.json.")?;
        let bytes = fs::read(catalog.join(name))
            .with_context(|| format!("Cannot read the app icon {name}"))?;
        ensure!(
            valid_png(&bytes),
            "Use a 1024 × 1024 RGB PNG without transparency for {name}."
        );
        Ok(())
    }
}

// Only diagnose the single-target template and literal overrides. Xcode
// resolves build settings and the archive check covers custom projects.
fn check_deployment(yaml: &str) -> Result<()> {
    let target = if yaml
        .lines()
        .any(|line| line.trim_start().starts_with("IPHONEOS_DEPLOYMENT_TARGET:"))
    {
        setting(yaml, "IPHONEOS_DEPLOYMENT_TARGET").ok()
    } else {
        let block = yaml
            .lines()
            .skip_while(|line| line.trim_end() != "options:")
            .skip(1)
            .take_while(|line| line.starts_with(' ') || line.is_empty())
            .skip_while(|line| line.trim_end() != "  deploymentTarget:")
            .skip(1)
            .take_while(|line| line.starts_with("    ") || line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        setting(&block, "iOS").ok()
    };
    if let Some(value) = target.filter(|s| numeric(s)) {
        ensure!(order(&value)[0] >= 15, "Set the iOS deployment target in project.yml to 15.0 or later before publishing. Found {value}.");
    }
    Ok(())
}

pub(super) fn ipad_error() -> anyhow::Error {
    ui::hinted(
        "iPad multitasking needs all four interface orientations.",
        format!("Set this under targets → your app → settings → base in project.yml.\n        {IPAD_KEY}: \"{IPAD_ORIENTATIONS}\""),
    )
}

// Older templates used the iPhone list for both devices. Only diagnose literal
// settings we can resolve locally. Leave custom configurations to Xcode.
fn check_ipad_orientations(dir: &Path, yaml: &str) -> Result<()> {
    let enabled = |key| matches!(setting(yaml, key).as_deref(), Ok("YES" | "true" | "1"));
    if !enabled("GENERATE_INFOPLIST_FILE")
        || !setting(yaml, "TARGETED_DEVICE_FAMILY")
            .is_ok_and(|s| s.split(',').any(|family| family.trim() == "2"))
        || enabled("INFOPLIST_KEY_UIRequiresFullScreen")
        || enabled("INFOPLIST_KEY_UIRequiresFullScreen_iPad")
    {
        return Ok(());
    }
    let orientations = setting(yaml, IPAD_KEY)
        .or_else(|_| setting(yaml, "INFOPLIST_KEY_UISupportedInterfaceOrientations"));
    let Ok(list) = orientations else {
        return Ok(());
    };
    if !list
        .split_whitespace()
        .all(|v| v.starts_with("UIInterfaceOrientation"))
        || IPAD_ORIENTATIONS
            .split_whitespace()
            .all(|value| list.split_whitespace().any(|v| v == value))
    {
        return Ok(());
    }
    // A project may merge its own Info.plist with the generated one. Only
    // inspect a small, plain XML file directly in the project folder.
    if let Ok(name) = setting(yaml, "INFOPLIST_FILE") {
        if !name.ends_with(".plist") || name.contains(['/', '\\', ':', '$']) {
            return Ok(());
        }
        let path = dir.join(name);
        if !path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 65536)
        {
            return Ok(());
        }
        let Ok(xml) = fs::read_to_string(path) else {
            return Ok(());
        };
        if !xml.contains("<plist")
            || xml.contains("UISupportedInterfaceOrientations")
            || xml.contains("UIRequiresFullScreen")
        {
            return Ok(());
        }
    }
    Err(ipad_error())
}

fn setting(yaml: &str, key: &str) -> Result<String> {
    let mut found = yaml.lines().filter_map(|line| {
        let (name, value) = line.split_once(':')?;
        if name.trim() != key {
            return None;
        }
        let text = value.split('#').next()?.trim();
        Some(text.trim_matches(['\'', '"']).to_string())
    });
    let first = found
        .next()
        .with_context(|| format!("Set {key} in project.yml."))?;
    if first.is_empty() || found.next().is_some() {
        bail!("Publishing needs one literal {key} in project.yml. Check the app target.");
    }
    Ok(first)
}

pub(super) fn numeric(s: &str) -> bool {
    s.len() <= 32
        && s.split('.').count() <= 3
        && s.split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

pub(super) fn check_number(value: &str) -> Result<()> {
    ensure!(
        numeric(value) && order(value)[0] > 0 && value.split('.').all(|v| v.parse::<u32>().is_ok()),
        "Use a positive build number such as 12 or 12.1 in CURRENT_PROJECT_VERSION or --build."
    );
    Ok(())
}

pub(super) fn order(number: &str) -> [u32; 3] {
    let mut value = [0; 3];
    for (out, text) in value.iter_mut().zip(number.split('.')) {
        *out = text.parse().unwrap_or_default();
    }
    value
}

// Xcode does the full decode. Check the header and reject alpha and tRNS here.
fn valid_png(bytes: &[u8]) -> bool {
    if bytes.len() < 33
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        || bytes[16..24] != [0, 0, 4, 0, 0, 0, 4, 0]
        || bytes[25] != 2
    {
        return false;
    }
    let mut pos = 33;
    while let Some(header) = bytes.get(pos..pos + 8) {
        let size = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        if size > bytes.len().saturating_sub(pos + 12) {
            return false;
        }
        match &header[4..] {
            b"tRNS" => return false,
            b"IDAT" => return true,
            _ => pos += 12 + size,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ipad_uses_its_own_orientations_before_the_generic_list() {
        let template = include_str!("../../../templates/swiftui/project.yml");
        let phone = setting(template, "INFOPLIST_KEY_UISupportedInterfaceOrientations").unwrap();
        assert!(!phone.contains("PortraitUpsideDown"));
        assert_eq!(setting(template, IPAD_KEY).unwrap(), IPAD_ORIENTATIONS);
        let dir = Path::new(".");
        let older = format!("GENERATE_INFOPLIST_FILE: YES\nTARGETED_DEVICE_FAMILY: '1, 2'\nINFOPLIST_KEY_UISupportedInterfaceOrientations: {phone}");
        assert!(check_ipad_orientations(dir, &older).is_err());
        let all = older.replace(&phone, IPAD_ORIENTATIONS);
        for yaml in [
            template.to_owned(),
            all.clone(),
            older.replace("1, 2", "1"),
            format!("{older}\nINFOPLIST_KEY_UIRequiresFullScreen: YES"),
            format!("{older}\n{IPAD_KEY}: $(CUSTOM_LIST)"),
        ] {
            check_ipad_orientations(dir, &yaml).unwrap();
        }
        for missing in IPAD_ORIENTATIONS.split_whitespace() {
            let list = IPAD_ORIENTATIONS
                .split_whitespace()
                .filter(|v| *v != missing)
                .collect::<Vec<_>>()
                .join(" ");
            let yaml = format!("{all}\n{IPAD_KEY}: {list}");
            assert!(check_ipad_orientations(dir, &yaml).is_err(), "{missing}");
        }
    }

    #[test]
    fn reads_standard_settings_but_does_not_guess_between_targets() {
        let yaml = include_str!("../../../templates/swiftui/project.yml");
        assert_eq!(setting(yaml, "MARKETING_VERSION").unwrap(), "1.0.0");
        assert_eq!(
            setting(
                "  PRODUCT_BUNDLE_IDENTIFIER: 'be.demo.app' # comment",
                "PRODUCT_BUNDLE_IDENTIFIER"
            )
            .unwrap(),
            "be.demo.app"
        );
        assert!(setting(&format!("{yaml}\n{yaml}"), "MARKETING_VERSION").is_err());
        assert!(setting(yaml, "MISSING").is_err());
    }
    #[test]
    fn checks_the_literal_deployment_target_and_leaves_variables_to_xcode() {
        let yaml = include_str!("../../../templates/swiftui/project.yml");
        let old = yaml.replace("17.0", "14.8");
        assert!(check_deployment(yaml).is_ok());
        assert!(check_deployment(&old).is_err());
        assert!(check_deployment(&format!("{old}\n  IPHONEOS_DEPLOYMENT_TARGET: 15.0")).is_ok());
        assert!(check_deployment("IPHONEOS_DEPLOYMENT_TARGET: $(MIN_IOS)").is_ok());
        assert!(check_deployment("IPHONEOS_DEPLOYMENT_TARGET: 12.0").is_err());
        assert!(check_deployment("options:\r\n  deploymentTarget:\r\n    iOS: 14.0").is_err());
    }

    #[test]
    fn rejects_invalid_versions_and_transparent_icons() {
        for value in [
            "",
            "0",
            "0.1",
            "1...2",
            "-1",
            "1.2.3.4",
            "42a",
            "1\n2",
            "9999999999999",
        ] {
            assert!(check_number(value).is_err(), "{value}");
        }
        assert!(order("10.2") > order("9.99"));
        let mut icon = include_bytes!("../../../templates/demo/AppIcon.png").to_vec();
        assert!(valid_png(&icon));
        icon[25] = 6;
        assert!(!valid_png(&icon));
        assert!(!valid_png(&icon[..12]));
    }
}
