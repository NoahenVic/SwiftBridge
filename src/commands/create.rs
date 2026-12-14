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

/// The demo app's Swift files. The file that starts the app is the same in
/// both templates.
const DEMO_SOURCES: [(&str, &str); 10] = [
    (
        "ContentView.swift",
        include_str!("../../templates/demo/ContentView.swift"),
    ),
    (
        "WelcomeView.swift",
        include_str!("../../templates/demo/WelcomeView.swift"),
    ),
    (
        "TodayView.swift",
        include_str!("../../templates/demo/TodayView.swift"),
    ),
    (
        "CommandsView.swift",
        include_str!("../../templates/demo/CommandsView.swift"),
    ),
    (
        "MascotLabView.swift",
        include_str!("../../templates/demo/MascotLabView.swift"),
    ),
    (
        "YouView.swift",
        include_str!("../../templates/demo/YouView.swift"),
    ),
    (
        "Mascot.swift",
        include_str!("../../templates/demo/Mascot.swift"),
    ),
    (
        "Theme.swift",
        include_str!("../../templates/demo/Theme.swift"),
    ),
    (
        "Session.swift",
        include_str!("../../templates/demo/Session.swift"),
    ),
    (
        "Command.swift",
        include_str!("../../templates/demo/Command.swift"),
    ),
];
const DEMO_ACCENT_COLOR: &str = include_str!("../../templates/demo/AccentColor.json");
const DEMO_APP_ICON: &str = include_str!("../../templates/demo/AppIcon.json");
const DEMO_APP_ICON_PICTURE: &[u8] = include_bytes!("../../templates/demo/AppIcon.png");
const DEMO_ICON: &str = include_str!("../../templates/demo/Icon.json");
const DEMO_ICON_PICTURE: &[u8] = include_bytes!("../../templates/demo/icon.jpg");

/// What one file of a new project holds.
#[derive(Clone, Copy)]
enum Contents {
    /// Text, in which the app's name and bundle identifier are filled in.
    Text(&'static str),
    /// A picture, written as it is.
    Picture(&'static [u8]),
}

impl Contents {
    fn bytes(self, name: &str, bundle_id: &str) -> Vec<u8> {
        match self {
            // Shell scripts in the workflow break on CRLF, so always write LF.
            Contents::Text(text) => text
                .replace("\r\n", "\n")
                .replace("__APP_NAME__", name)
                .replace("__BUNDLE_ID__", bundle_id)
                .into_bytes(),
            Contents::Picture(bytes) => bytes.to_vec(),
        }
    }
}

/// Every file of a new project, by its place in the project's folder.
fn files(template: Template, name: &str) -> Vec<(String, Contents)> {
    let sources = format!("Sources/{name}");
    let assets = format!("{sources}/Assets.xcassets");
    let mut files = vec![
        (config::FILE.to_string(), Contents::Text(CONFIG)),
        ("project.yml".to_string(), Contents::Text(PROJECT)),
        (".gitignore".to_string(), Contents::Text(GITIGNORE)),
        (".gitattributes".to_string(), Contents::Text(GITATTRIBUTES)),
        (
            ".github/workflows/swiftbridge.yml".to_string(),
            Contents::Text(WORKFLOW),
        ),
        (
            super::build::RUNTIME_FILE.to_string(),
            Contents::Text(super::build::RUNTIME),
        ),
        (
            format!("{sources}/{name}App.swift"),
            Contents::Text(APP_SWIFT),
        ),
    ];
    match template {
        Template::Swiftui => files.extend([
            (
                format!("{sources}/ContentView.swift"),
                Contents::Text(CONTENT_VIEW),
            ),
            (format!("{assets}/Contents.json"), Contents::Text(ASSETS)),
            (
                format!("{assets}/AccentColor.colorset/Contents.json"),
                Contents::Text(ACCENT_COLOR),
            ),
            (
                format!("{assets}/AppIcon.appiconset/Contents.json"),
                Contents::Text(APP_ICON),
            ),
        ]),
        Template::Demo => {
            files.extend(
                DEMO_SOURCES
                    .iter()
                    .map(|(file, text)| (format!("{sources}/{file}"), Contents::Text(text))),
            );
            files.extend([
                (format!("{assets}/Contents.json"), Contents::Text(ASSETS)),
                (
                    format!("{assets}/AccentColor.colorset/Contents.json"),
                    Contents::Text(DEMO_ACCENT_COLOR),
                ),
                (
                    format!("{assets}/AppIcon.appiconset/Contents.json"),
                    Contents::Text(DEMO_APP_ICON),
                ),
                (
                    format!("{assets}/AppIcon.appiconset/AppIcon.png"),
                    Contents::Picture(DEMO_APP_ICON_PICTURE),
                ),
                (
                    format!("{assets}/Icon.imageset/Contents.json"),
                    Contents::Text(DEMO_ICON),
                ),
                (
                    format!("{assets}/Icon.imageset/icon.jpg"),
                    Contents::Picture(DEMO_ICON_PICTURE),
                ),
            ]);
        }
    }
    files
}

/// How a template is named in what is printed.
fn label(template: Template) -> &'static str {
    match template {
        Template::Swiftui => "SwiftUI",
        Template::Demo => "SwiftUI demo",
    }
}

pub fn run(args: CreateArgs) -> Result<()> {
    create(args, true).map(|_| ())
}

/// Creates the project and returns its folder, or `None` when the user
/// backed out of choosing where it goes. `show_next` prints the commands to
/// run afterwards, which the interactive session does not need.
pub fn create(args: CreateArgs, show_next: bool) -> Result<Option<PathBuf>> {
    let here = std::env::current_dir().context("cannot read the current folder")?;
    let remembered = memory::load();
    let given = args
        .dir
        .as_deref()
        .map(|dir| browse::resolve(&dir.to_string_lossy(), &here));

    let (name, bundle_id, parent, template) = match args.name {
        Some(name) => {
            let name = name.trim().to_string();
            config::validate_app_name(&name)?;
            let bundle_id = args
                .bundle_id
                .unwrap_or_else(|| format!("{}.{name}", bundle_prefix(&remembered)));
            let template = args.template.unwrap_or(Template::Swiftui);
            ui::title("create", &format!("{name} · {}", label(template)));
            println!();
            (
                name,
                bundle_id,
                given.unwrap_or_else(|| here.clone()),
                template,
            )
        }
        None => {
            if !ui::is_interactive() {
                return Err(ui::hinted(
                    "An app name is required",
                    "For example: swiftbridge create MyApp",
                ));
            }
            ui::title("create", "new SwiftUI app");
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
            let template = match args.template {
                Some(template) => template,
                None => match ask_template()? {
                    Some(template) => template,
                    None => {
                        ui::hint("No app was created.");
                        return Ok(None);
                    }
                },
            };
            let (name, bundle_id) = ask(&parent, args.bundle_id, &remembered)?;
            (name, bundle_id, parent, template)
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

    let files = files(template, &name);
    for (path, contents) in &files {
        let target = root.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).with_context(|| format!("cannot create {path}"))?;
        }
        fs::write(&target, contents.bytes(&name, &bundle_id))
            .with_context(|| format!("cannot write {path}"))?;
    }

    let git_ready = proc::exec("git", &["init", "-b", "main"], Some(&root))
        .map(|out| out.ok)
        .unwrap_or(false);

    // Remembered for next time: the app itself, where apps go, and the
    // start of the bundle identifier.
    let prefix = bundle_id
        .rsplit_once('.')
        .map(|(prefix, _)| prefix.to_string());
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
        let branch = if i + 1 == files.len() {
            "└─"
        } else {
            "├─"
        };
        println!("    {} {path}", style(branch).dim());
    }

    println!();
    ui::info(format!("Bundle identifier  {bundle_id}"));
    if !git_ready {
        ui::warn("Could not initialise a git repository; `swiftbridge build` will try again");
    }

    if show_next {
        ui::section("Next");
        let shown = root
            .strip_prefix(&here)
            .unwrap_or(&root)
            .display()
            .to_string();
        let shown = if shown.contains(' ') {
            format!("\"{shown}\"")
        } else {
            shown
        };
        println!("    {}", ui::code(&format!("cd {shown}")));
        println!("    {}", ui::code("swiftbridge build"));
        println!();
    }
    Ok(Some(root))
}

/// The start of a new app's bundle identifier until the user has chosen one.
const DEFAULT_PREFIX: &str = "com.example";

fn bundle_prefix(remembered: &memory::Memory) -> &str {
    remembered
        .bundle_prefix
        .as_deref()
        .unwrap_or(DEFAULT_PREFIX)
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
    let beside = if inside_an_app {
        here.parent()
    } else {
        Some(here)
    };
    let beside = beside.filter(|dir| Some(*dir) != last);

    let mut places: Vec<(String, Option<&Path>)> = Vec::new();
    if let Some(dir) = last {
        places.push((
            format!(
                "{}  {}",
                dir.display(),
                style("where your last app went").dim()
            ),
            Some(dir),
        ));
    }
    if let Some(dir) = beside {
        let note = if inside_an_app {
            "next to this app"
        } else {
            "this folder"
        };
        places.push((
            format!("{}  {}", dir.display(), style(note).dim()),
            Some(dir),
        ));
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

/// Asks what the new app starts as. Returns `None` when the user backs out.
fn ask_template() -> Result<Option<Template>> {
    let choices = [
        (
            Template::Swiftui,
            "An empty app",
            "one screen, ready for your own code",
        ),
        (
            Template::Demo,
            "The demo app",
            "four tabs about SwiftBridge, to see what an app can look like",
        ),
    ];
    let labels: Vec<String> = choices
        .iter()
        .map(|(_, name, about)| format!("{name:<14}{}", style(about).dim()))
        .collect();
    let picked = Select::with_theme(&ui::theme())
        .with_prompt("What should it start as?")
        .items(&labels)
        .default(0)
        .report(false)
        .interact_opt()
        .context("could not read your choice")?;
    let Some(index) = picked else {
        return Ok(None);
    };
    let (template, name, _) = choices[index];
    ui::ok(name);
    Ok(Some(template))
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

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;

    fn text_of(files: &[(String, Contents)], path: &str) -> String {
        let (_, contents) = files
            .iter()
            .find(|(at, _)| at == path)
            .unwrap_or_else(|| panic!("{path} is missing"));
        String::from_utf8(contents.bytes("Demo", "com.example.Demo")).unwrap()
    }

    #[test]
    fn every_template_makes_a_whole_project() {
        for template in Template::value_variants() {
            let files = files(*template, "Demo");
            for needed in [
                "swiftbridge.toml",
                "project.yml",
                ".github/workflows/swiftbridge.yml",
                ".github/swiftbridge/sim_runtime.py",
                "Sources/Demo/DemoApp.swift",
                "Sources/Demo/ContentView.swift",
                "Sources/Demo/Assets.xcassets/Contents.json",
                "Sources/Demo/Assets.xcassets/AccentColor.colorset/Contents.json",
                "Sources/Demo/Assets.xcassets/AppIcon.appiconset/Contents.json",
            ] {
                assert!(
                    files.iter().any(|(path, _)| path == needed),
                    "{template:?}: {needed}"
                );
            }
            let mut paths: Vec<&String> = files.iter().map(|(path, _)| path).collect();
            paths.sort();
            paths.dedup();
            assert_eq!(paths.len(), files.len(), "{template:?} writes a file twice");
        }
    }

    #[test]
    fn text_gets_the_apps_name_and_unix_line_endings() {
        for template in Template::value_variants() {
            let files = files(*template, "Demo");
            for (path, contents) in &files {
                let Contents::Text(_) = contents else {
                    continue;
                };
                let text = String::from_utf8(contents.bytes("Demo", "com.example.Demo")).unwrap();
                assert!(!text.contains('\r'), "{path} has a carriage return");
                assert!(!text.contains("__APP_NAME__"), "{path} keeps a placeholder");
                assert!(
                    !text.contains("__BUNDLE_ID__"),
                    "{path} keeps a placeholder"
                );
            }
            assert!(text_of(&files, "Sources/Demo/DemoApp.swift").contains("struct DemoApp: App"));
            assert!(text_of(&files, "project.yml").contains("com.example.Demo"));
        }
    }

    #[test]
    fn the_demo_brings_its_pictures() {
        let files = files(Template::Demo, "Demo");
        let picture = |path: &str| -> Vec<u8> {
            let (_, contents) = files.iter().find(|(at, _)| at == path).expect(path);
            assert!(
                matches!(contents, Contents::Picture(_)),
                "{path} is not a picture"
            );
            contents.bytes("Demo", "com.example.Demo")
        };

        // The app icon: a PNG, 1024 pixels square, without transparency,
        // which is what iOS asks of one.
        let icon = picture("Sources/Demo/Assets.xcassets/AppIcon.appiconset/AppIcon.png");
        assert_eq!(&icon[..8], [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        assert_eq!(&icon[16..24], [0, 0, 4, 0, 0, 0, 4, 0], "1024 by 1024");
        assert_eq!(icon[25], 2, "colour without an alpha channel");
        assert!(text_of(
            &files,
            "Sources/Demo/Assets.xcassets/AppIcon.appiconset/Contents.json"
        )
        .contains("\"AppIcon.png\""));

        // The same icon, small, for the app's own screens.
        let small = picture("Sources/Demo/Assets.xcassets/Icon.imageset/icon.jpg");
        assert_eq!(&small[..3], [0xff, 0xd8, 0xff]);
        assert!(text_of(
            &files,
            "Sources/Demo/Assets.xcassets/Icon.imageset/Contents.json"
        )
        .contains("\"icon.jpg\""));
        assert!(text_of(&files, "Sources/Demo/Theme.swift").contains("Image(\"Icon\")"));
    }

    #[test]
    fn the_demo_names_every_view_it_shows() {
        // A view that is used but whose file was left out of the list would
        // only show as a compiler error on the Mac, minutes later.
        let files = files(Template::Demo, "Demo");
        let sources: String = files
            .iter()
            .filter(|(path, _)| path.ends_with(".swift"))
            .map(|(path, _)| text_of(&files, path))
            .collect();
        for view in [
            "WelcomeView",
            "MainView",
            "TodayView",
            "CommandsView",
            "MascotLabView",
            "YouView",
            "MascotView",
            "Sky",
        ] {
            assert!(
                sources.contains(&format!("struct {view}")),
                "{view} is not defined"
            );
        }
        for (file, _) in DEMO_SOURCES {
            assert!(files
                .iter()
                .any(|(path, _)| path == &format!("Sources/Demo/{file}")));
        }
    }

    #[test]
    fn the_demo_tells_what_the_commands_really_are() {
        // The app describes SwiftBridge's own commands; one that is renamed
        // or removed here must not live on there.
        let commands = DEMO_SOURCES
            .iter()
            .find(|(file, _)| *file == "Command.swift")
            .map(|(_, text)| *text)
            .unwrap();
        for name in [
            "create", "build", "sim", "device", "doctor", "update", "mcp",
        ] {
            assert!(commands.contains(&format!("swiftbridge {name}")), "{name}");
        }
    }
}
