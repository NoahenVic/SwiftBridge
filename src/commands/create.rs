//! `swiftbridge create`: writes a new app project from the embedded template.

use crate::cli::{CreateArgs, Template};
use crate::{browse, config, memory, proc, ui};
use anyhow::{Context, Result};
use console::style;
use dialoguer::{Input, Select};
use std::fs;
use std::path::{Path, PathBuf};

const WORKFLOW: &str = include_str!("../../templates/workflow.yml");
const CONFIG: &str = include_str!("../../templates/swiftui/swiftbridge.toml");
const PROJECT: &str = include_str!("../../templates/swiftui/project.yml");
const GITIGNORE: &str = include_str!("../../templates/swiftui/gitignore");
const GITATTRIBUTES: &str = include_str!("../../templates/swiftui/gitattributes");
const APP_SWIFT: &str = include_str!("../../templates/swiftui/App.swift");
const CONTENT_VIEW: &str = include_str!("../../templates/swiftui/ContentView.swift");
const ASSETS: &str = include_str!("../../templates/swiftui/Assets.json");
const ACCENT_COLOR: &str = include_str!("../../templates/swiftui/AccentColor.json");
const APP_ICON: &str = include_str!("../../templates/swiftui/AppIcon.json");

pub fn run(args: CreateArgs) -> Result<()> {
    create(args, true).map(|_| ())
}

/// Creates the project and returns its folder, or `None` when the user
/// backed out of choosing where it goes. `show_next` prints the commands to
/// run afterwards, which the interactive session does not need.
pub fn create(args: CreateArgs, show_next: bool) -> Result<Option<PathBuf>> {
    let here = std::env::current_dir().context("cannot read the current folder")?;
    let template = match args.template {
        Template::Swiftui => "SwiftUI",
    };

    let remembered = memory::load();
    let given = args.dir.as_deref().map(|dir| browse::resolve(&dir.to_string_lossy(), &here));

    let (name, bundle_id, parent) = match args.name {
        Some(name) => {
            let name = name.trim().to_string();
            config::validate_app_name(&name)?;
            let bundle_id = args
                .bundle_id
                .unwrap_or_else(|| format!("{}.{name}", bundle_prefix(&remembered)));
            ui::title("create", &format!("{name} · {template}"));
            println!();
            (name, bundle_id, given.unwrap_or_else(|| here.clone()))
        }
        None => {
            if !ui::is_interactive() {
                return Err(ui::hinted(
                    "An app name is required",
                    "For example: swiftbridge create MyApp",
                ));
            }
            ui::title("create", &format!("new {template} app"));
            println!();
            // Where it goes is settled first, so the name can be checked
            // against the folders already there.
            let parent = match given {
                Some(dir) => dir,
                None => match ask_where(&here, &remembered)? {
                    Some(dir) => dir,
                    None => {
                        ui::hint("No app was created.");
                        return Ok(None);
                    }
                },
            };
            let (name, bundle_id) = ask(&parent, args.bundle_id, &remembered)?;
            (name, bundle_id, parent)
        }
    };
    config::validate_bundle_id(&bundle_id)?;

    if parent.is_file() {
        return Err(ui::hinted(
            format!("{} is a file, not a folder", parent.display()),
            "Give --dir the folder the app's own folder should be made in.",
        ));
    }
    let root = parent.join(&name);
    if occupied(&root) {
        return Err(ui::hinted(
            format!(
                "A folder named {name} already exists in {} and is not empty",
                parent.display()
            ),
            "Pick another name, or remove that folder first.",
        ));
    }

    let sources = format!("Sources/{name}");
    let files = [
        (config::FILE.to_string(), CONFIG),
        ("project.yml".to_string(), PROJECT),
        (".gitignore".to_string(), GITIGNORE),
        (".gitattributes".to_string(), GITATTRIBUTES),
        (".github/workflows/swiftbridge.yml".to_string(), WORKFLOW),
        (format!("{sources}/{name}App.swift"), APP_SWIFT),
        (format!("{sources}/ContentView.swift"), CONTENT_VIEW),
        (format!("{sources}/Assets.xcassets/Contents.json"), ASSETS),
        (
            format!("{sources}/Assets.xcassets/AccentColor.colorset/Contents.json"),
            ACCENT_COLOR,
        ),
        (
            format!("{sources}/Assets.xcassets/AppIcon.appiconset/Contents.json"),
            APP_ICON,
        ),
    ];

    for (path, contents) in &files {
        // Shell scripts in the workflow break on CRLF, so always write LF.
        let text = contents
            .replace("\r\n", "\n")
            .replace("__APP_NAME__", &name)
            .replace("__BUNDLE_ID__", &bundle_id);
        let target = root.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).with_context(|| format!("cannot create {path}"))?;
        }
        fs::write(&target, text).with_context(|| format!("cannot write {path}"))?;
    }

    let git_ready = proc::exec("git", &["init", "-b", "main"], Some(&root))
        .map(|out| out.ok)
        .unwrap_or(false);

    // Remembered for next time: the app itself, where apps go, and the
    // start of the bundle identifier.
    let prefix = bundle_id.rsplit_once('.').map(|(prefix, _)| prefix.to_string());
    memory::update(|memory| {
        memory.touch_app(&root);
        memory.projects = Some(parent.clone());
        if let Some(prefix) = prefix.filter(|prefix| prefix != DEFAULT_PREFIX) {
            memory.bundle_prefix = Some(prefix);
        }
    });

    ui::ok(format!(
        "Created {}  {}",
        style(&name).bold(),
        style(root.display()).dim()
    ));
    println!();
    println!("    {}", style(format!("{name}/")).bold());
    for (i, (path, _)) in files.iter().enumerate() {
        let branch = if i + 1 == files.len() { "└─" } else { "├─" };
        println!("    {} {path}", style(branch).dim());
    }

    println!();
    ui::info(format!("Bundle identifier  {bundle_id}"));
    if !git_ready {
        ui::warn("Could not initialise a git repository; `swiftbridge build` will try again");
    }

    if show_next {
        ui::section("Next");
        let shown = root.strip_prefix(&here).unwrap_or(&root).display().to_string();
        let shown = if shown.contains(' ') { format!("\"{shown}\"") } else { shown };
        println!("    {}", ui::code(&format!("cd {shown}")));
        println!("    {}", ui::code("swiftbridge build"));
        println!();
    }
    Ok(Some(root))
}

/// The start of a new app's bundle identifier until the user has chosen one.
const DEFAULT_PREFIX: &str = "com.example";

fn bundle_prefix(remembered: &memory::Memory) -> &str {
    remembered.bundle_prefix.as_deref().unwrap_or(DEFAULT_PREFIX)
}

/// Asks which folder the new app's folder is made in. Returns `None` when
/// the user backs out.
fn ask_where(here: &Path, remembered: &memory::Memory) -> Result<Option<PathBuf>> {
    let last = remembered
        .projects
        .as_deref()
        .filter(|dir| dir.is_dir() && *dir != here);

    // An app does not go inside another app: from an app's folder, the
    // folder that app is in is offered instead.
    let inside_an_app = here.join(config::FILE).exists();
    let beside = if inside_an_app { here.parent() } else { Some(here) };
    let beside = beside.filter(|dir| Some(*dir) != last);

    let mut places: Vec<(String, Option<&Path>)> = Vec::new();
    if let Some(dir) = last {
        places.push((
            format!("{}  {}", dir.display(), style("where your last app went").dim()),
            Some(dir),
        ));
    }
    if let Some(dir) = beside {
        let note = if inside_an_app { "next to this app" } else { "this folder" };
        places.push((format!("{}  {}", dir.display(), style(note).dim()), Some(dir)));
    }
    places.push(("Another folder…".to_string(), None));

    let labels: Vec<&str> = places.iter().map(|(label, _)| label.as_str()).collect();
    let picked = Select::with_theme(&ui::theme())
        .with_prompt("Where should the app go?")
        .items(&labels)
        .default(0)
        .report(false)
        .interact_opt()
        .context("could not read your choice")?;
    let Some(index) = picked else {
        return Ok(None);
    };
    let chosen = match places[index].1 {
        Some(dir) => Some(dir.to_path_buf()),
        None => browse::folder(last.or(beside).unwrap_or(here), "Create the app here")?,
    };
    if let Some(dir) = &chosen {
        ui::ok(format!("In {}", style(dir.display()).cyan()));
    }
    Ok(chosen)
}

/// Asks for the app's name and bundle identifier.
fn ask(
    here: &Path,
    bundle_id: Option<String>,
    remembered: &memory::Memory,
) -> Result<(String, String)> {
    let theme = ui::theme();

    let name: String = Input::with_theme(&theme)
        .with_prompt("App name")
        .validate_with(|input: &String| -> Result<(), &'static str> {
            let name = input.trim();
            if config::validate_app_name(name).is_err() {
                return Err("Use letters and digits only, starting with a letter, like MyApp");
            }
            if occupied(&here.join(name)) {
                return Err("A folder with that name already exists there");
            }
            Ok(())
        })
        .interact_text()
        .context("could not read the app name")?;
    let name = name.trim().to_string();

    let bundle_id = match bundle_id {
        Some(id) => id,
        None => {
            ui::hint("A unique id for the app, usually your reversed domain plus its name.");
            Input::with_theme(&theme)
                .with_prompt("Bundle identifier")
                .default(format!("{}.{name}", bundle_prefix(remembered)))
                .validate_with(|input: &String| -> Result<(), &'static str> {
                    config::validate_bundle_id(input.trim()).map_err(|_| {
                        "Use letters, digits, hyphens and dots, like com.yourname.MyApp"
                    })
                })
                .interact_text()
                .context("could not read the bundle identifier")?
        }
    };
    println!();
    Ok((name, bundle_id.trim().to_string()))
}

fn occupied(root: &Path) -> bool {
    root.exists()
        && fs::read_dir(root)
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(true)
}
