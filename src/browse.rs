//! Choosing a folder in the terminal: walk through the folders with the arrow
//! keys, make a new one, or type a path.

use crate::ui;
use anyhow::{Context, Result};
use dialoguer::{Input, Select};
use std::fs;
use std::path::{Path, PathBuf};

/// How many rows of a long folder are shown at once.
const ROWS: usize = 12;

enum Row {
    Accept,
    Up,
    Into(PathBuf),
    Make,
    Typed,
}

/// Lets the user pick a folder, starting in `start`. `accept` is the wording
/// of the choice that takes the folder shown. Returns `None` when the user
/// backs out with Esc.
pub fn folder(start: &Path, accept: &str) -> Result<Option<PathBuf>> {
    let theme = ui::theme();
    // `None` stands for the list of drives, one step above a drive on Windows.
    let mut at = Some(start.to_path_buf());

    loop {
        let mut rows: Vec<(String, Row)> = Vec::new();
        match &at {
            Some(dir) => {
                rows.push((accept.to_string(), Row::Accept));
                if dir.parent().is_some() || cfg!(windows) {
                    rows.push(("..  up one folder".to_string(), Row::Up));
                }
                for sub in subfolders(dir) {
                    let name = sub.file_name().unwrap_or_default().to_string_lossy();
                    rows.push((
                        format!("{name}{}", std::path::MAIN_SEPARATOR),
                        Row::Into(sub),
                    ));
                }
                rows.push(("New folder…".to_string(), Row::Make));
            }
            None => {
                for drive in drives() {
                    rows.push((drive.display().to_string(), Row::Into(drive)));
                }
            }
        }
        rows.push(("Type a path…".to_string(), Row::Typed));

        let shown = match &at {
            Some(dir) => dir.display().to_string(),
            None => "This computer".to_string(),
        };
        let labels: Vec<&str> = rows.iter().map(|(label, _)| label.as_str()).collect();
        let picked = Select::with_theme(&theme)
            .with_prompt(shown)
            .items(&labels)
            .default(0)
            .max_length(ROWS)
            .report(false)
            .interact_opt()
            .context("could not read your choice")?;
        let Some(index) = picked else {
            return Ok(None);
        };

        match (rows.swap_remove(index).1, &at) {
            (Row::Accept, Some(dir)) => return Ok(Some(dir.clone())),
            (Row::Up, Some(dir)) => at = dir.parent().map(Path::to_path_buf),
            (Row::Into(dir), _) => at = Some(dir),
            (Row::Make, Some(dir)) => {
                if let Some(made) = make_folder(dir)? {
                    at = Some(made);
                }
            }
            (Row::Typed, _) => {
                let base = at.clone().unwrap_or_else(|| start.to_path_buf());
                if let Some(typed) = typed_folder(&base)? {
                    return Ok(Some(typed));
                }
            }
            // The list of drives has no folder to accept, leave or add to.
            (Row::Accept | Row::Up | Row::Make, None) => {}
        }
    }
}

/// The folders inside `dir` a person would look for, in alphabetical order.
/// Hidden folders and the system's own are left out.
fn subfolders(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with(['.', '$']))
        .map(|entry| entry.path())
        .collect();
    found.sort_by_key(|path| {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
    });
    found
}

fn drives() -> Vec<PathBuf> {
    ('C'..='Z')
        .map(|letter| PathBuf::from(format!("{letter}:\\")))
        .filter(|drive| drive.is_dir())
        .collect()
}

/// Asks for a name and makes that folder inside `dir`. An empty name makes
/// nothing.
fn make_folder(dir: &Path) -> Result<Option<PathBuf>> {
    let name: String = Input::with_theme(&ui::theme())
        .with_prompt("Name of the new folder")
        .allow_empty(true)
        .validate_with(|input: &String| -> Result<(), &'static str> {
            let name = input.trim();
            if name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) || name == ".." {
                return Err("Use a plain name, without slashes or other special characters");
            }
            Ok(())
        })
        .interact_text()
        .context("could not read the folder's name")?;
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    let made = dir.join(name);
    match fs::create_dir_all(&made) {
        Ok(()) => Ok(Some(made)),
        Err(err) => {
            ui::warn(format!("Could not make {}: {err}", made.display()));
            Ok(None)
        }
    }
}

/// Asks for a path. A folder that does not exist yet is made. An empty answer
/// goes back to the list.
fn typed_folder(base: &Path) -> Result<Option<PathBuf>> {
    let typed: String = Input::with_theme(&ui::theme())
        .with_prompt("Folder")
        .allow_empty(true)
        .interact_text()
        .context("could not read the folder")?;
    if typed.trim().is_empty() {
        return Ok(None);
    }
    let dir = resolve(&typed, base);
    if dir.is_file() {
        ui::warn(format!("{} is a file, not a folder", dir.display()));
        return Ok(None);
    }
    match fs::create_dir_all(&dir) {
        Ok(()) => Ok(Some(dir)),
        Err(err) => {
            ui::warn(format!("Could not use {}: {err}", dir.display()));
            Ok(None)
        }
    }
}

/// Turns what was typed into a full path: quotes around it are dropped, `~`
/// is the home folder, and anything relative starts at `base`.
pub fn resolve(typed: &str, base: &Path) -> PathBuf {
    let text = typed.trim().trim_matches('"').trim_matches('\'').trim();
    // Windows takes either slash; one kind reads better when it is shown.
    let text = if cfg!(windows) {
        text.replace('/', "\\")
    } else {
        text.to_string()
    };
    let text = text.as_str();
    let home = || {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
    };
    if text == "~" {
        return home().unwrap_or_else(|| base.to_path_buf());
    }
    if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
        if let Some(home) = home() {
            return home.join(rest);
        }
    }
    let path = Path::new(text);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_path_becomes_a_full_one() {
        let base = if cfg!(windows) {
            Path::new("C:\\work")
        } else {
            Path::new("/work")
        };
        assert_eq!(resolve("  apps  ", base), base.join("apps"));
        assert_eq!(resolve("\"apps\"", base), base.join("apps"));

        let full = if cfg!(windows) {
            "D:\\projects"
        } else {
            "/projects"
        };
        assert_eq!(resolve(full, base), PathBuf::from(full));

        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
        if let Some(home) = home.map(PathBuf::from) {
            assert_eq!(resolve("~", base), home);
            assert_eq!(resolve("~/apps", base), home.join("apps"));
        }
    }

    #[test]
    fn hidden_folders_are_not_offered() {
        let dir =
            std::env::temp_dir().join(format!("swiftbridge-test-browse-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for name in ["beta", "Alpha", ".git", "$Recycle"] {
            fs::create_dir_all(dir.join(name)).unwrap();
        }
        fs::write(dir.join("file.txt"), "").unwrap();
        let names: Vec<String> = subfolders(&dir)
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, ["Alpha", "beta"]);
        let _ = fs::remove_dir_all(dir);
    }
}
