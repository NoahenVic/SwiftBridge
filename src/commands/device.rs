//! `swiftbridge device`: chooses the simulator an app runs on.
//!
//! The choice is kept in the app's `swiftbridge.toml`, so a build and a live
//! session both use it. The list to choose from is what the Mac reported at
//! the last build or session: which simulators exist depends on the Xcode
//! installed there, and nothing on this machine knows that.

use crate::cli::DeviceArgs;
use crate::config::{self, Config};
use crate::{memory, ui};
use anyhow::{bail, Context, Result};
use console::style;
use dialoguer::{Input, Select};
use serde_json::Value;
use std::fs;
use std::path::Path;

/// What the Mac picks when no simulator is named.
pub const AUTOMATIC: &str = "the newest iPhone Pro";
pub(super) const DUO: &str = "iPhone Duo";

pub fn run(args: DeviceArgs) -> Result<()> {
    let dir = std::env::current_dir().context("cannot read the current folder")?;
    let cfg = Config::load(&dir)?;
    ui::title("device", &format!("{} · simulator", cfg.app.name));
    println!();

    let wanted = match (args.name, args.auto) {
        (Some(_), true) => bail!("give a simulator's name or --auto, not both"),
        (Some(name), false) => Some(name.trim().to_string()),
        (None, true) => Some(String::new()),
        (None, false) => {
            if !ui::is_interactive() {
                ui::info(format!("Simulator  {}", describe(&cfg.build.device)));
                print_known();
                return Ok(());
            }
            choose(&cfg.build.device)?
        }
    };
    let Some(device) = wanted else {
        ui::hint("Nothing changed.");
        println!();
        return Ok(());
    };
    set(&dir, &device)?;
    ui::ok(format!(
        "{} now runs on {}",
        cfg.app.name,
        style(plainly(&device)).bold()
    ));
    println!();
    Ok(())
}

/// How a choice is shown: the name, or what "no name" stands for.
pub fn describe(device: &str) -> String {
    if device.is_empty() {
        format!("Automatic · {AUTOMATIC}")
    } else {
        device.to_string()
    }
}

/// The same in the middle of a sentence: "runs on the newest iPhone Pro".
pub fn plainly(device: &str) -> &str {
    if device.is_empty() {
        AUTOMATIC
    } else {
        device
    }
}

fn print_known() {
    let memory = memory::load();
    if memory.simulators.is_empty() {
        ui::hint("The Mac's simulators are listed here after a build or a live session.");
    } else {
        ui::section(&format!("On the Mac  {}", style(&memory.runtime).dim()));
        for name in &memory.simulators {
            println!("    {name}");
        }
    }
    println!();
}

fn choices(mut names: Vec<String>, current: &str) -> (Vec<String>, usize) {
    // Let a new project request Duo screenshots before its first build.
    if !names.iter().any(|name| name.eq_ignore_ascii_case(DUO)) {
        names.push(DUO.to_string());
    }
    // Entry zero is Automatic. Prefer the Mac's spelling if it listed the model.
    let selected = if current.is_empty() {
        0
    } else if let Some(index) = names
        .iter()
        .position(|name| name.eq_ignore_ascii_case(current))
    {
        index + 1
    } else {
        names.insert(0, current.to_string());
        1
    };
    (names, selected)
}

/// Shows the picker. Returns the simulator's name, an empty name for
/// automatic, or `None` when the user backs out.
pub fn choose(current: &str) -> Result<Option<String>> {
    let memory = memory::load();
    let theme = ui::theme();
    let (names, selected) = choices(memory.simulators.clone(), current);

    if memory.simulators.is_empty() {
        ui::hint("The Mac reports which simulators it has after a build or a live session.");
        ui::hint("Until then, keep it automatic or type a name such as iPhone 17 Pro.");
        println!();
    }

    let mut labels = vec![format!("Automatic  {}", style(AUTOMATIC).dim())];
    labels.extend(names.iter().map(|name| {
        if name.eq_ignore_ascii_case(DUO) {
            format!("{DUO}  {}", style("requires iOS 27.1 or later").dim())
        } else {
            name.clone()
        }
    }));
    labels.push("Type a name…".to_string());
    let prompt = if memory.runtime.is_empty() {
        "Simulator".to_string()
    } else {
        format!("Simulator  ({})", memory.runtime)
    };

    let picked = Select::with_theme(&theme)
        .with_prompt(prompt)
        .items(&labels)
        .default(selected)
        .max_length(12)
        .report(false)
        .interact_opt()
        .context("could not read your choice")?;
    let Some(index) = picked else {
        return Ok(None);
    };
    if index == 0 {
        return Ok(Some(String::new()));
    }
    if let Some(name) = names.get(index - 1) {
        return Ok(Some(name.clone()));
    }

    let typed: String = Input::with_theme(&theme)
        .with_prompt("Simulator name")
        .allow_empty(true)
        .validate_with(|input: &String| -> Result<(), &'static str> {
            let name = input.trim();
            if name.is_empty() || config::validate_device(name).is_ok() {
                Ok(())
            } else {
                Err("Use the simulator's name as Xcode shows it, like iPhone 17 Pro")
            }
        })
        .interact_text()
        .context("could not read the simulator's name")?;
    let typed = typed.trim();
    Ok((!typed.is_empty()).then(|| typed.to_string()))
}

/// Writes the choice into the app's `swiftbridge.toml`. An empty name means
/// automatic.
pub fn set(dir: &Path, device: &str) -> Result<()> {
    if !device.is_empty() {
        config::validate_device(device)?;
        if let Some(note) = unknown_to_mac(device, &memory::load().simulators) {
            ui::warn(note);
        }
    }
    let path = dir.join(config::FILE);
    let before =
        fs::read_to_string(&path).with_context(|| format!("cannot read {}", config::FILE))?;
    let after = with_device(&before, device);
    if after == before {
        return Ok(());
    }
    fs::write(&path, &after).with_context(|| format!("cannot write {}", config::FILE))?;

    // The file is edited as text, to keep its comments. If that somehow left
    // it unreadable, put it back rather than leave a broken project.
    let kept = Config::load(dir)
        .map(|cfg| cfg.build.device == device)
        .unwrap_or(false);
    if !kept {
        let _ = fs::write(&path, &before);
        bail!("could not save the simulator in {}", config::FILE);
    }
    Ok(())
}

/// The text of a `swiftbridge.toml` with `device` set in its `[build]` table.
/// Everything else, comments included, is left as it was.
fn with_device(text: &str, device: &str) -> String {
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let entry = format!("device = \"{device}\"");
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();

    let is_table = |line: &str| line.trim_start().starts_with('[');
    let is_device = |line: &str| {
        line.trim_start()
            .strip_prefix("device")
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    };
    let build = lines.iter().position(|line| line.trim() == "[build]");

    match build {
        Some(start) => {
            let end = lines[start + 1..]
                .iter()
                .position(|line| is_table(line))
                .map_or(lines.len(), |offset| start + 1 + offset);
            match (start + 1..end).find(|&index| is_device(&lines[index])) {
                Some(index) => lines[index] = entry,
                None => lines.insert(start + 1, entry),
            }
        }
        None => {
            if lines.last().is_some_and(|line| !line.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push("[build]".to_string());
            lines.push(entry);
        }
    }
    let mut joined = lines.join(ending);
    joined.push_str(ending);
    joined
}

/// Takes over the list of simulators a build or a session reported.
pub fn learn(report: &Value) {
    let Some(names) = report["simulators"].as_array() else {
        return;
    };
    let names: Vec<String> = names
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    let runtime = report["runtime"].as_str().unwrap_or_default().to_string();
    memory::update(|memory| memory.learn_simulators(&names, &runtime));
}

/// A line for when the Mac did not have the simulator that was asked for and
/// ran another, or `None` when it ran the one asked for.
pub fn mismatch(wanted: &str, used: Option<&str>) -> Option<String> {
    let used = used?;
    if wanted.is_empty() || wanted.eq_ignore_ascii_case(used) {
        return None;
    }
    Some(format!("This Mac has no \"{wanted}\", so it ran {used}"))
}

/// A line to show when the name is not one the Mac listed, or `None` when
/// there is nothing to say: the Mac has not listed any yet, or it has this one.
pub fn unknown_to_mac(device: &str, known: &[String]) -> Option<String> {
    if device.is_empty()
        || known.is_empty()
        || known.iter().any(|name| name.eq_ignore_ascii_case(device))
    {
        return None;
    }
    if device.eq_ignore_ascii_case(DUO) {
        return Some(format!(
            "\"{device}\" was missing on the last Mac. Use xcode-27 with iOS 27.1 or later. A Duo build stops if that device is missing."
        ));
    }
    Some(format!(
        "\"{device}\" was not in the last reported simulator list. If it is unavailable, the build may pick a different simulator."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPLATE: &str = include_str!("../../templates/swiftui/swiftbridge.toml");

    fn device_in(text: &str) -> String {
        let cfg: Config = toml::from_str(text).expect("still valid");
        cfg.build.device
    }

    #[test]
    fn the_choice_replaces_the_line_and_keeps_the_comments() {
        let text = TEMPLATE.replace("__APP_NAME__", "Demo");
        let chosen = with_device(&text, "iPad Pro 13-inch (M5)");
        assert_eq!(device_in(&chosen), "iPad Pro 13-inch (M5)");
        assert_eq!(chosen.lines().count(), text.lines().count());
        assert!(chosen.contains("# Simulator to launch on"));
        assert!(chosen.contains("runner = \"xcode-27\""));

        let cleared = with_device(&chosen, "");
        assert_eq!(cleared.replace("\r\n", "\n"), text.replace("\r\n", "\n"));
    }

    #[test]
    fn the_choice_is_added_where_there_was_none() {
        let no_line = "[app]\nname = \"Demo\"\n\n[build]\nrunner = \"macos-latest\"\n\n[other]\ndevice = \"x\"\n";
        let chosen = with_device(no_line, "iPhone 17");
        assert_eq!(device_in(&chosen), "iPhone 17");
        assert!(chosen.contains("[other]\ndevice = \"x\""));

        let no_table = "[app]\nname = \"Demo\"";
        let chosen = with_device(no_table, "iPhone 17");
        assert_eq!(device_in(&chosen), "iPhone 17");
        assert!(chosen.starts_with("[app]\nname = \"Demo\"\n\n[build]\n"));
    }

    #[test]
    fn windows_line_endings_are_kept() {
        let text = "[app]\r\nname = \"Demo\"\r\n\r\n[build]\r\ndevice = \"\"\r\n";
        let chosen = with_device(text, "iPhone 17");
        assert_eq!(
            chosen,
            "[app]\r\nname = \"Demo\"\r\n\r\n[build]\r\ndevice = \"iPhone 17\"\r\n"
        );
    }

    #[test]
    fn picker_selects_the_canonical_name_without_adding_a_duplicate() {
        let known = vec![
            "iPhone 17 Pro".to_string(),
            "iPad Pro 13-inch (M5)".to_string(),
        ];
        let (names, selected) = choices(known.clone(), "ipad pro 13-inch (m5)");
        assert_eq!(names, ["iPhone 17 Pro", "iPad Pro 13-inch (M5)", DUO]);
        assert_eq!(selected, 2);
        assert_eq!(choices(known, "IPHONE DUO"), (names, 3));
        assert_eq!(choices(vec![], "").1, 0);
    }

    #[test]
    fn a_different_simulator_than_asked_for_is_pointed_out() {
        assert_eq!(mismatch("", Some("iPhone 17 Pro")), None);
        assert_eq!(mismatch("iPhone 17 Pro", Some("iPhone 17 Pro")), None);
        assert_eq!(mismatch("iPhone duo", Some("iPhone Duo")), None);
        assert_eq!(mismatch("iPhone 17 Pro", None), None);
        assert!(mismatch("iPhone 12", Some("iPhone 17 Pro"))
            .unwrap()
            .contains("iPhone 12"));
    }

    #[test]
    fn a_name_the_mac_never_listed_is_flagged_when_it_has_listed_any() {
        let known = [
            "iPhone 17 Pro".to_string(),
            "iPad Pro 13-inch (M5)".to_string(),
        ];
        assert_eq!(unknown_to_mac("", &known), None);
        assert_eq!(unknown_to_mac("iPhone 17 Pro", &known), None);
        assert_eq!(unknown_to_mac("iPad Pro 13-inch (M5)", &known), None);
        assert!(unknown_to_mac("iPhone duo", &known)
            .unwrap()
            .contains("iPhone duo"));
        // Nothing listed yet: there is nothing to check against.
        assert_eq!(unknown_to_mac("iPhone duo", &[]), None);
        assert_eq!(unknown_to_mac("iPhone duo", &[DUO.to_owned()]), None);
        assert!(unknown_to_mac(DUO, &known).unwrap().contains("xcode-27"));
    }
}
