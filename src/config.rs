//! Reads `swiftbridge.toml` and validates every value that leaves this machine.

use crate::ui;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::Path;

pub const FILE: &str = "swiftbridge.toml";

#[derive(Deserialize)]
pub struct Config {
    pub app: App,
    #[serde(default)]
    pub build: Build,
}

#[derive(Deserialize)]
pub struct App {
    pub name: String,
    pub scheme: Option<String>,
}

#[derive(Deserialize)]
#[serde(default)]
pub struct Build {
    pub runner: String,
    pub device: String,
}

impl Default for Build {
    fn default() -> Self {
        Build {
            runner: "xcode-27".to_string(),
            device: String::new(),
        }
    }
}

impl Config {
    pub fn load(dir: &Path) -> Result<Config> {
        let path = dir.join(FILE);
        if !path.exists() {
            return Err(ui::hinted(
                format!("There is no {FILE} in this folder"),
                "Run this inside a project, or create one with `swiftbridge create MyApp`.",
            ));
        }
        let text = std::fs::read_to_string(&path).with_context(|| format!("cannot read {FILE}"))?;
        let cfg: Config = toml::from_str(&text).with_context(|| format!("{FILE} is not valid"))?;

        validate_app_name(&cfg.app.name)?;
        validate_scheme(cfg.scheme())?;
        validate_runner(&cfg.build.runner)?;
        if !cfg.build.device.is_empty() {
            validate_device(&cfg.build.device)?;
        }
        Ok(cfg)
    }

    pub fn scheme(&self) -> &str {
        self.app.scheme.as_deref().unwrap_or(&self.app.name)
    }
}

fn within(value: &str, max: usize, allowed: impl Fn(char) -> bool) -> bool {
    !value.is_empty() && value.chars().count() <= max && value.chars().all(allowed)
}

pub fn validate_app_name(name: &str) -> Result<()> {
    let starts_with_letter = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
    if !starts_with_letter || !within(name, 50, |c| c.is_ascii_alphanumeric()) {
        bail!("`{name}` is not a valid app name: use letters and digits only, starting with a letter (for example MyApp)");
    }
    Ok(())
}

pub fn validate_bundle_id(id: &str) -> Result<()> {
    let parts: Vec<&str> = id.split('.').collect();
    let valid = parts.len() >= 2
        && id.len() <= 155
        && parts
            .iter()
            .all(|part| within(part, 63, |c| c.is_ascii_alphanumeric() || c == '-'));
    if !valid {
        bail!("`{id}` is not a valid bundle identifier: use letters, digits, hyphens and dots (for example com.example.MyApp)");
    }
    Ok(())
}

pub fn validate_scheme(scheme: &str) -> Result<()> {
    if !within(scheme, 80, |c| {
        c.is_ascii_alphanumeric() || " -_".contains(c)
    }) {
        bail!("`{scheme}` is not a valid scheme name: use letters, digits, spaces, hyphens and underscores");
    }
    Ok(())
}

pub fn validate_runner(runner: &str) -> Result<()> {
    if !within(runner, 80, |c| {
        c.is_ascii_alphanumeric() || "-_.".contains(c)
    }) {
        bail!("`{runner}` is not a valid runner label: use letters, digits, hyphens, underscores and dots");
    }
    Ok(())
}

pub fn validate_device(device: &str) -> Result<()> {
    if !within(device, 60, |c| {
        c.is_ascii_alphanumeric() || " ()-.,".contains(c)
    }) {
        bail!("`{device}` is not a valid simulator name (for example \"iPhone 16 Pro\")");
    }
    Ok(())
}
