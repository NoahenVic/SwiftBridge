//! The interactive session shown when `swiftbridge` runs without a command:
//! the mascot beside the wordmark, and a menu underneath.
//!
//! The menu is short on purpose. What belongs together sits behind one line:
//! Build holds the kinds of build; Simulator the live session and its device;
//! Manage apps the other apps and making a new one. Putting the app on an
//! iPhone has a line of its own, because it is where a build is headed.

use crate::cli::{BuildArgs, CreateArgs, Signing, SimArgs, UpdateArgs};
use crate::commands::update::{self, Version};
use crate::commands::{build, create, device, doctor, install, publish, sim};
use crate::config::{self, Config};
use crate::mascot::{self, Actor, Mood};
use crate::memory::{self, KnownApp};
use crate::ui::{self, Region};
use crate::{browse, proc};
use anyhow::{Context, Result};
use console::{measure_text_width, style, truncate_str};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal;
use dialoguer::Select;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

/// How long a mood left over from the last action stays before the mascot
/// settles back to calm.
const MOOD_LINGERS: f32 = 4.0;
/// How many apps the list under Manage apps shows. The rest are reached
/// through "In another folder".
const APPS_LISTED: usize = 9;
/// The narrowest the column of names is.
const NAME_WIDTH: usize = 22;

enum Action {
    /// Opens the list of builds.
    Builds,
    Build {
        release: bool,
        ipa: bool,
    },
    /// Choose how to sign before starting a build or fetching the helper.
    InstallOptions,
    Install(Signing),
    Publish,
    Screenshot(PathBuf),
    /// Opens the list for the simulator.
    Simulators,
    Live,
    Device,
    /// Opens the list of apps.
    Apps,
    OpenApp(PathBuf),
    FindApp,
    Create,
    Doctor,
    Update,
    Back,
    Quit,
}

struct Item {
    name: String,
    about: String,
    action: Action,
}

fn item(name: impl Into<String>, about: impl Into<String>, action: Action) -> Item {
    Item {
        name: name.into(),
        about: about.into(),
        action,
    }
}

/// One list of choices: the main menu, or one opened from it.
struct Menu {
    question: String,
    items: Vec<Item>,
    /// Opened from the main menu, so leaving it goes back, not out.
    inner: bool,
}

pub fn run() -> Result<()> {
    let started_in = std::env::current_dir().context("cannot read the current folder")?;

    // One mascot lives for the whole session, so its mood carries from the
    // result of one action into the next menu.
    let mut actor = Actor::new(Mood::Calm);
    let mut mood = Mood::Calm;
    let mut seen = 0.0;
    let mut first = true;
    let mut created = false;
    let mut updated = false;

    // Whether a newer version is out is asked in the background, so the menu
    // never waits for it. The answer shows up once it is in.
    update::check_quietly();

    loop {
        let dir = std::env::current_dir().context("cannot read the current folder")?;
        let (app, status) = describe(&dir);
        if app.is_some() {
            memory::remember_app(&dir);
        }
        let remembered = memory::load();
        let others = memory::known_apps(&remembered, &dir);
        // Once installed, the newer version is no longer news, even though
        // this window still runs the old one.
        let newer = update::waiting(&remembered).filter(|_| !updated);

        actor.set_mood(mood);
        // The mood is for the result just shown; a menu drawn again is calm.
        mood = Mood::Calm;
        let ipa = install::newest_ipa(&dir);
        let main = main_menu(app.as_ref(), ipa.as_ref(), &others, newer.as_ref());
        let picked = choose(&mut actor, &mut seen, first, &status, main)?;
        first = false;
        let Some(mut action) = picked else { break };

        // A line that holds several things opens its own list. Backing out
        // of that list returns to the main one.
        let inner = match (&action, app.as_ref()) {
            (Action::Builds, Some(app)) => Some(build_menu(&dir, app)),
            (Action::Simulators, Some(app)) => Some(simulator_menu(app)),
            (Action::InstallOptions, Some(_)) => Some(install_menu()),
            (Action::Apps, _) => Some(apps_menu(&dir, &others)),
            _ => None,
        };
        if let Some(inner) = inner {
            match choose(&mut actor, &mut seen, false, &status, inner)? {
                Some(Action::Back) | None => continue,
                Some(chosen) => action = chosen,
            }
        }

        let outcome = match action {
            Action::Build { release, ipa } => build::run(BuildArgs {
                release,
                device: None,
                both_displays: false,
                ipa,
                no_open: false,
                yes: false,
            })
            .map(|_| Mood::Success),
            Action::Live => sim::run(SimArgs {
                minutes: 10,
                device: None,
                no_open: false,
                no_watch: false,
                benchmark: false,
                settle: false,
                yes: false,
            })
            .map(|_| Mood::Calm),
            Action::Install(method) => install::from_menu(&dir, ipa.map(|(_, path)| path), method),
            Action::Publish => publish::run(Default::default()).map(|_| Mood::Calm),
            Action::Screenshot(path) => {
                build::open_file(&path);
                println!();
                ui::ok(format!("Opened {}", path.display()));
                Ok(Mood::Calm)
            }
            Action::Device => {
                let current = app
                    .as_ref()
                    .map(|app| app.device.as_str())
                    .unwrap_or_default();
                choose_device(&dir, current).map(|_| Mood::Calm)
            }
            Action::OpenApp(app_dir) => open_app(&app_dir).map(|_| Mood::Calm),
            Action::FindApp => find_app(&dir).map(|_| Mood::Calm),
            Action::Create => new_app().map(|made| {
                created |= made;
                Mood::Calm
            }),
            Action::Doctor => doctor::run().map(|_| Mood::Success),
            Action::Update => update::run(UpdateArgs {
                check: false,
                beta: false,
            })
            .map(|_| {
                updated = true;
                Mood::Success
            }),
            Action::Quit => break,
            // These only open or leave a list, which has happened by now.
            Action::Builds
            | Action::Simulators
            | Action::InstallOptions
            | Action::Apps
            | Action::Back => Ok(Mood::Calm),
        };
        mood = match outcome {
            Ok(mood) => mood,
            Err(err) => {
                ui::error(&err);
                Mood::Failure
            }
        };
    }

    let ended_in = std::env::current_dir().unwrap_or_else(|_| started_in.clone());
    println!();
    if ended_in != started_in {
        // The session moved into an app's folder; the terminal did not.
        let shown = ended_in.strip_prefix(&started_in).unwrap_or(&ended_in);
        let lead = if created {
            "Your new app is in"
        } else {
            "You were working in"
        };
        ui::hint(format!("{lead} {}", shown.display()));
    }
    ui::hint("Bye.");
    println!();
    Ok(())
}

/// The app in the current folder, as far as the menu needs to know it.
struct Project {
    name: String,
    /// The simulator it runs on; empty when the Mac picks one.
    device: String,
}

/// A few names for a menu line: "Demo, Notes and 2 more".
fn name_some(apps: &[KnownApp]) -> String {
    let names: Vec<&str> = apps.iter().take(2).map(|app| app.name.as_str()).collect();
    match apps.len() {
        0 => String::new(),
        1 | 2 => names.join(" and "),
        more => format!("{} and {} more", names.join(", "), more - 2),
    }
}

fn main_menu(
    app: Option<&Project>,
    ipa: Option<&(u64, PathBuf)>,
    others: &[KnownApp],
    newer: Option<&Version>,
) -> Menu {
    let mut items = Vec::new();
    if let Some(Project { name, device }) = app {
        items.push(item(
            "Build",
            format!("Run {name} on a Mac and get a screenshot"),
            Action::Builds,
        ));
        items.push(item(
            "Simulator",
            format!(
                "Use {name} live in your browser · {}",
                device::plainly(device)
            ),
            Action::Simulators,
        ));
        // Always there for an app, so it is found before the first .ipa
        // exists. Without one, the build that makes it comes first.
        let about = match ipa {
            Some((number, _)) => {
                format!("Sign the .ipa from build #{number} and install it over USB")
            }
            None => format!("Build {name} for your iPhone, then put it on over USB"),
        };
        items.push(item("Install on iPhone", about, Action::InstallOptions));
        items.push(item(
            "Publish",
            "TestFlight and App Store review",
            Action::Publish,
        ));
    }
    let apps = match (app.is_some(), others.is_empty()) {
        (true, true) => "Create another app, or open one from another folder".to_string(),
        (false, true) => "Create your first app, or open one from another folder".to_string(),
        (true, false) => format!("Switch to {}, or create a new app", name_some(others)),
        (false, false) => format!("Continue with {}, or create a new app", name_some(others)),
    };
    items.push(item("Manage apps", apps, Action::Apps));
    if let Some(newer) = newer {
        items.push(item(
            "Update",
            format!("Version {newer} is out · you have {}", Version::current()),
            Action::Update,
        ));
    }
    items.push(item(
        "Check setup",
        "Verify git, your GitHub sign-in and this folder, and look for a newer version",
        Action::Doctor,
    ));
    items.push(item("Quit", "", Action::Quit));
    Menu {
        question: "What do you want to do?".to_string(),
        items,
        inner: false,
    }
}

fn build_menu(dir: &Path, app: &Project) -> Menu {
    let mut items = vec![
        item(
            "Debug",
            "The everyday build: run it in a simulator and get a screenshot",
            Action::Build {
                release: false,
                ipa: false,
            },
        ),
        item(
            "Release",
            "The same, with the Release configuration",
            Action::Build {
                release: true,
                ipa: false,
            },
        ),
        item(
            "For your iPhone",
            "The Release build as an unsigned .ipa as well, to sideload",
            Action::Build {
                release: true,
                ipa: true,
            },
        ),
    ];
    if let Some((number, path)) = last_screenshot(dir) {
        items.push(item(
            "Show last screenshot",
            format!("From build #{number}"),
            Action::Screenshot(path),
        ));
    }
    items.push(item("Back", "", Action::Back));
    Menu {
        question: format!("Build {}", app.name),
        items,
        inner: true,
    }
}

fn install_menu() -> Menu {
    let mut items: Vec<_> = install::METHODS
        .into_iter()
        .map(|(method, name, about)| item(name, about, Action::Install(method)))
        .collect();
    items.push(item("Back", "", Action::Back));
    Menu {
        question: "How do you want to sign the app?".to_string(),
        items,
        inner: true,
    }
}

fn simulator_menu(app: &Project) -> Menu {
    Menu {
        question: format!("Simulator for {}", app.name),
        items: vec![
            item(
                "Open live simulator",
                format!("Use {} in your browser (prototype)", app.name),
                Action::Live,
            ),
            item(
                "Choose device",
                device::describe(&app.device),
                Action::Device,
            ),
            item("Back", "", Action::Back),
        ],
        inner: true,
    }
}

fn apps_menu(here: &Path, others: &[KnownApp]) -> Menu {
    let mut items: Vec<Item> = others
        .iter()
        .take(APPS_LISTED)
        .map(|app| {
            item(
                app.name.clone(),
                short_path(&app.dir, here),
                Action::OpenApp(app.dir.clone()),
            )
        })
        .collect();
    let find = item(
        "In another folder…",
        if others.is_empty() {
            "Open an app by going to its folder"
        } else {
            "Open an app that is not listed"
        },
        Action::FindApp,
    );
    let create = item("New app…", "Create a SwiftUI project", Action::Create);
    // With no app to go back to, making one is the likelier wish.
    if others.is_empty() {
        items.extend([create, find]);
    } else {
        items.extend([find, create]);
    }
    items.push(item("Back", "", Action::Back));
    Menu {
        question: "Manage apps".to_string(),
        items,
        inner: true,
    }
}

/// A folder as briefly as it can be named: from the current folder when it
/// is below it, from the home folder when it is below that, in full otherwise.
fn short_path(dir: &Path, here: &Path) -> String {
    if let Ok(below) = dir.strip_prefix(here) {
        return Path::new(".").join(below).display().to_string();
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    if let Some(below) = home.and_then(|home| dir.strip_prefix(home).ok().map(Path::to_path_buf)) {
        return Path::new("~").join(below).display().to_string();
    }
    dir.display().to_string()
}

/// Puts the terminal in raw mode so single key presses can be read, and
/// restores it however this is left.
struct Raw;

impl Raw {
    fn enter() -> Result<Raw> {
        terminal::enable_raw_mode().context("cannot read keys from this terminal")?;
        let _ = console::Term::stdout().hide_cursor();
        Ok(Raw)
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = console::Term::stdout().show_cursor();
    }
}

/// Shows a menu and returns what was chosen, or `None` when the user left it
/// with Esc: out of the program from the main menu, back from an inner one.
///
/// The mascot keeps moving while it waits, which is why this reads keys
/// itself instead of using a blocking prompt.
fn choose(
    actor: &mut Actor,
    seen: &mut f32,
    first: bool,
    status: &str,
    mut menu: Menu,
) -> Result<Option<Action>> {
    // Redrawing in place only works if the whole screen fits in the window.
    let (rows, columns) = console::Term::stdout().size();
    let columns = columns as usize;
    let height = screen(actor, 1.0, status, &menu, 0, columns).len();
    if !ui::can_animate() || (rows as usize) < height + 2 {
        let picked = choose_plain(first, status, &menu)?;
        return Ok(picked.map(|index| menu.items.swap_remove(index).action));
    }

    let raw = Raw::enter()?;
    let mut region = Region::default();
    let mut selected = 0;
    let mut showing = 0.0;
    let mut last = Instant::now();
    let count = menu.items.len();

    let picked = loop {
        let now = Instant::now();
        let elapsed = (now - last).as_secs_f32();
        last = now;
        actor.tick(elapsed);
        *seen += elapsed;
        showing += elapsed;
        if showing > MOOD_LINGERS && actor.mood() != Mood::Calm {
            actor.set_mood(Mood::Calm);
        }

        // The wordmark is revealed as the mascot flies in, once per session.
        let reveal = mascot::ease(*seen / mascot::FLY_IN_SECONDS);
        region.paint(
            &[],
            &screen(actor, reveal, status, &menu, selected, columns),
        );

        if !event::poll(Duration::from_millis(40)).context("cannot read keys")? {
            continue;
        }
        let Event::Key(key) = event::read().context("cannot read keys")? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                region.erase();
                drop(raw);
                std::process::exit(130);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                selected = (selected + count - 1) % count;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                selected = (selected + 1) % count;
            }
            KeyCode::Enter | KeyCode::Right => break Some(selected),
            KeyCode::Left | KeyCode::Backspace if menu.inner => break None,
            KeyCode::Esc => break None,
            KeyCode::Char('q') if !menu.inner => break None,
            _ => {}
        }
    };

    // On the way out of the program, the mascot flies off before the screen
    // is cleared.
    let quitting = match picked {
        Some(index) => matches!(menu.items[index].action, Action::Quit),
        None => !menu.inner,
    };
    if quitting {
        actor.fly_out();
        while !actor.is_gone() {
            actor.tick(0.066);
            region.paint(&[], &screen(actor, 1.0, status, &menu, selected, columns));
            thread::sleep(Duration::from_millis(33));
        }
    }
    region.erase();
    Ok(picked.map(|index| menu.items.swap_remove(index).action))
}

/// How wide the column of names is for these items.
fn name_width(items: &[Item]) -> usize {
    items
        .iter()
        .map(|item| measure_text_width(&item.name) + 2)
        .max()
        .unwrap_or(0)
        .max(NAME_WIDTH)
}

/// The lines of the home screen. Nothing is wider than `columns`, because a
/// line that wraps cannot be redrawn in place.
fn screen(
    actor: &Actor,
    reveal: f32,
    status: &str,
    menu: &Menu,
    selected: usize,
    columns: usize,
) -> Vec<String> {
    let mut lines = vec![String::new()];
    lines.extend(ui::beside(&actor.lines(true), &ui::banner_text(reveal)));
    lines.push(String::new());
    lines.push(status.to_string());
    lines.push(String::new());
    lines.push(format!(
        "  {} {}",
        style("?").cyan().bold(),
        style(&menu.question).bold()
    ));
    let width = name_width(&menu.items);
    let room = columns.saturating_sub(width + 5);
    for (i, item) in menu.items.iter().enumerate() {
        let name = format!("{:<width$}", item.name);
        let about = truncate_str(&item.about, room, "…");
        lines.push(if i == selected {
            format!(
                "  {} {}{}",
                style("❯").cyan().bold(),
                style(name).cyan().bold(),
                about
            )
        } else {
            format!("    {name}{}", style(about).dim())
        });
    }
    lines.push(String::new());
    let leave = if menu.inner { "esc back" } else { "esc quit" };
    lines.push(format!(
        "    {}",
        style(format!("↑↓ move   enter select   {leave}")).dim()
    ));
    lines
}

/// The menu without animation, for terminals that cannot redraw in place.
fn choose_plain(first: bool, status: &str, menu: &Menu) -> Result<Option<usize>> {
    if first {
        ui::banner();
    } else {
        println!();
    }
    if !menu.inner {
        println!("{status}");
        println!();
    }
    let width = name_width(&menu.items);
    let labels: Vec<String> = menu
        .items
        .iter()
        .map(|item| format!("{:<width$}{}", item.name, item.about))
        .collect();
    Select::with_theme(&ui::theme())
        .with_prompt(&menu.question)
        .items(&labels)
        .default(0)
        .report(false)
        .interact_opt()
        .context("could not read your choice")
}

/// Creates an app, then moves the session into its folder so it can be built
/// straight away. Returns whether an app was created.
fn new_app() -> Result<bool> {
    let made = create::create(
        CreateArgs {
            name: None,
            bundle_id: None,
            dir: None,
            template: None,
        },
        false,
    )?;
    let Some(root) = made else {
        return Ok(false);
    };
    std::env::set_current_dir(&root).context("cannot open the new project folder")?;
    Ok(true)
}

/// Moves the session into the folder of another app.
fn open_app(dir: &Path) -> Result<()> {
    // Loading it checks that the folder really holds an app.
    let cfg = Config::load(dir).map_err(|err| {
        if dir.join(config::FILE).exists() {
            err
        } else {
            ui::hinted(
                format!("There is no app in {}", dir.display()),
                format!("An app's folder is the one that holds {}.", config::FILE),
            )
        }
    })?;
    std::env::set_current_dir(dir).context("cannot open that folder")?;
    println!();
    ui::ok(format!("Opened {}", style(cfg.app.name).bold()));
    Ok(())
}

/// Lets the user go to the folder of an app that was not listed.
fn find_app(here: &Path) -> Result<()> {
    println!();
    match browse::folder(here, "Open the app in this folder")? {
        Some(dir) => open_app(&dir),
        None => Ok(()),
    }
}

/// Lets the user pick the simulator the app in `dir` runs on.
fn choose_device(dir: &Path, current: &str) -> Result<()> {
    println!();
    match device::choose(current)? {
        Some(chosen) => {
            device::set(dir, &chosen)?;
            ui::ok(format!(
                "Runs on {}",
                style(device::plainly(&chosen)).bold()
            ));
        }
        None => ui::hint("Nothing changed."),
    }
    Ok(())
}

/// Describes the current folder in one line, and returns the app when the
/// folder holds a valid project.
fn describe(dir: &Path) -> (Option<Project>, String) {
    if !dir.join(config::FILE).exists() {
        let line = ui::info_line(format!(
            "No app in this folder  {}",
            style(dir.display()).dim()
        ));
        return (None, line);
    }
    match Config::load(dir) {
        Ok(cfg) => {
            let place = proc::exec("git", &["remote", "get-url", "origin"], Some(dir))
                .ok()
                .filter(|out| out.ok)
                .and_then(|out| build::parse_slug(&out.stdout))
                .map(|slug| format!("github.com/{slug}"))
                .unwrap_or_else(|| "not on GitHub yet".to_string());
            let line = ui::info_line(format!(
                "{}  {}",
                style(&cfg.app.name).bold(),
                style(place).dim()
            ));
            let project = Project {
                name: cfg.app.name,
                device: cfg.build.device,
            };
            (Some(project), line)
        }
        Err(err) => (None, format!("  {} {err:#}", style("!").yellow().bold())),
    }
}

/// Finds the screenshot of the most recent downloaded build.
fn last_screenshot(dir: &Path) -> Option<(u64, PathBuf)> {
    fs::read_dir(dir.join(".swiftbridge").join("builds"))
        .ok()?
        .filter_map(|item| {
            let item = item.ok()?;
            let number: u64 = item.file_name().to_str()?.parse().ok()?;
            let path = item.path().join("screenshot.png");
            path.exists().then_some((number, path))
        })
        .max_by_key(|(number, _)| *number)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(menu: &Menu) -> Vec<&str> {
        menu.items.iter().map(|item| item.name.as_str()).collect()
    }

    fn app() -> Project {
        Project {
            name: "Demo".to_string(),
            device: String::new(),
        }
    }

    fn other(name: &str) -> KnownApp {
        KnownApp {
            name: name.to_string(),
            dir: PathBuf::from("/apps").join(name),
        }
    }

    #[test]
    fn the_main_menu_is_short_and_groups_what_belongs_together() {
        let with_app = main_menu(Some(&app()), None, &[], None);
        assert_eq!(
            names(&with_app),
            [
                "Build",
                "Simulator",
                "Install on iPhone",
                "Publish",
                "Manage apps",
                "Check setup",
                "Quit"
            ]
        );
        assert!(!with_app.inner);

        // Without an app there is nothing to build, to run or to install.
        let without = main_menu(None, None, &[other("Notes")], None);
        assert_eq!(names(&without), ["Manage apps", "Check setup", "Quit"]);
        assert!(without.items[0].about.contains("Notes"));

        // A newer version gets a line of its own, and only then.
        let newer = Version::parse("99.0.0").unwrap();
        let with_news = main_menu(None, None, &[], Some(&newer));
        assert_eq!(
            names(&with_news),
            ["Manage apps", "Update", "Check setup", "Quit"]
        );
        assert!(with_news.items[1].about.contains("99.0.0"));
    }

    #[test]
    fn installing_is_offered_for_an_app_whether_or_not_a_build_made_an_ipa() {
        // Even when a build is needed, the user gets to choose or go back first.
        let before = main_menu(Some(&app()), None, &[], None);
        assert!(matches!(before.items[2].action, Action::InstallOptions));
        assert!(before.items[2].about.contains("Build Demo for your iPhone"));

        // With one, it is that .ipa that goes on the phone.
        let ipa = (
            4,
            PathBuf::from("/apps/Demo/.swiftbridge/builds/4/Demo.ipa"),
        );
        let after = main_menu(Some(&app()), Some(&ipa), &[], None);
        assert!(matches!(after.items[2].action, Action::InstallOptions));
        assert!(after.items[2].about.contains("build #4"));
        let menu = install_menu();
        assert_eq!(
            names(&menu),
            ["Automatic signing", "Manual signing", "Back"]
        );
        assert!(menu.inner);
        assert!(matches!(
            menu.items[0].action,
            Action::Install(Signing::Automatic)
        ));
        assert!(menu.items[0].about.contains("Recommended"));
        assert!(matches!(
            menu.items[1].action,
            Action::Install(Signing::Manual)
        ));
        assert!(menu.items[1].about.contains("Advanced"));
        assert!(matches!(menu.items[2].action, Action::Back));
    }

    #[test]
    fn every_inner_menu_can_be_left() {
        let here = Path::new("/apps/Demo");
        let menus = [
            build_menu(here, &app()),
            simulator_menu(&app()),
            apps_menu(here, &[other("Notes")]),
        ];
        for menu in &menus {
            assert!(menu.inner);
            assert!(matches!(
                menu.items.last().map(|item| &item.action),
                Some(Action::Back)
            ));
        }
        assert_eq!(
            names(&menus[0]),
            ["Debug", "Release", "For your iPhone", "Back"]
        );
        assert_eq!(
            names(&menus[1]),
            ["Open live simulator", "Choose device", "Back"]
        );
        assert_eq!(
            names(&menus[2]),
            ["Notes", "In another folder…", "New app…", "Back"]
        );
        assert_eq!(
            names(&apps_menu(here, &[])),
            ["New app…", "In another folder…", "Back"]
        );
    }

    #[test]
    fn a_long_list_of_apps_is_cut_and_the_names_stay_in_one_column() {
        let many: Vec<KnownApp> = (0..30).map(|n| other(&format!("App{n}"))).collect();
        let menu = apps_menu(Path::new("/elsewhere"), &many);
        assert_eq!(menu.items.len(), APPS_LISTED + 3);

        let long = [item("AVeryLongAppNameThatGoesOnAndOn", "", Action::Back)];
        assert_eq!(
            name_width(&long),
            "AVeryLongAppNameThatGoesOnAndOn".len() + 2
        );
        assert_eq!(name_width(&[item("Build", "", Action::Back)]), NAME_WIDTH);
    }

    #[test]
    fn folders_are_named_briefly() {
        let here = Path::new("/work");
        let below = here.join("apps").join("Demo");
        let brief = Path::new(".").join("apps").join("Demo");
        assert_eq!(short_path(&below, here), brief.display().to_string());

        let apart = Path::new("/other").join("Demo");
        assert_eq!(short_path(&apart, here), apart.display().to_string());
    }
}
