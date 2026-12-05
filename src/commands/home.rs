//! The interactive session shown when `swiftbridge` runs without a command:
//! the mascot beside the wordmark, and a menu underneath.

use crate::cli::{BuildArgs, CreateArgs, SimArgs, Template};
use crate::commands::{build, create, doctor, sim};
use crate::config::{self, Config};
use crate::mascot::{self, Actor, Mood};
use crate::ui::{self, Region};
use crate::proc;
use anyhow::{Context, Result};
use console::style;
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

enum Action {
    Build { release: bool },
    Simulator,
    Screenshot(PathBuf),
    Create,
    Doctor,
    Quit,
}

struct Item {
    name: &'static str,
    about: String,
    action: Action,
}

pub fn run() -> Result<()> {
    let started_in = std::env::current_dir().context("cannot read the current folder")?;

    // One mascot lives for the whole session, so its mood carries from the
    // result of one action into the next menu.
    let mut actor = Actor::new(Mood::Calm);
    let mut mood = Mood::Calm;
    let mut seen = 0.0;
    let mut first = true;

    loop {
        let dir = std::env::current_dir().context("cannot read the current folder")?;
        let (app, status) = describe(&dir);
        let mut items = menu(&dir, app.as_deref());

        actor.set_mood(mood);
        let picked = choose(&mut actor, &mut seen, first, &status, &items)?;
        first = false;
        let Some(index) = picked else { break };

        let outcome = match items.swap_remove(index).action {
            Action::Build { release } => build::run(BuildArgs {
                release,
                device: None,
                no_open: false,
                yes: false,
            })
            .map(|_| Mood::Success),
            Action::Simulator => sim::run(SimArgs {
                minutes: 10,
                device: None,
                no_open: false,
                no_watch: false,
                yes: false,
            })
            .map(|_| Mood::Calm),
            Action::Screenshot(path) => {
                build::open_file(&path);
                println!();
                ui::ok(format!("Opened {}", path.display()));
                Ok(mood)
            }
            Action::Create => new_app().map(|_| Mood::Calm),
            Action::Doctor => doctor::run().map(|_| Mood::Success),
            Action::Quit => break,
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
        let shown = ended_in.strip_prefix(&started_in).unwrap_or(&ended_in);
        ui::hint(format!("Your new app is in {}", shown.display()));
    }
    ui::hint("Bye.");
    println!();
    Ok(())
}

fn menu(dir: &Path, app: Option<&str>) -> Vec<Item> {
    let mut items = Vec::new();
    if let Some(name) = app {
        items.push(Item {
            name: "Build",
            about: format!("Run {name} in a simulator and get a screenshot"),
            action: Action::Build { release: false },
        });
        items.push(Item {
            name: "Build for release",
            about: "The same, with the Release configuration".to_string(),
            action: Action::Build { release: true },
        });
        items.push(Item {
            name: "Live simulator",
            about: format!("Use {name} in your browser (prototype)"),
            action: Action::Simulator,
        });
        if let Some((number, path)) = last_screenshot(dir) {
            items.push(Item {
                name: "Show last screenshot",
                about: format!("From build #{number}"),
                action: Action::Screenshot(path),
            });
        }
        items.push(Item {
            name: "New app",
            about: "Create another SwiftUI project".to_string(),
            action: Action::Create,
        });
    } else {
        items.push(Item {
            name: "New app",
            about: "Create a SwiftUI project in this folder".to_string(),
            action: Action::Create,
        });
    }
    items.push(Item {
        name: "Check setup",
        about: "Verify git, your GitHub sign-in and this folder".to_string(),
        action: Action::Doctor,
    });
    items.push(Item {
        name: "Quit",
        about: String::new(),
        action: Action::Quit,
    });
    items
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

/// Shows the home screen and returns the chosen item, or `None` to quit.
///
/// The mascot keeps moving while it waits, which is why this reads keys
/// itself instead of using a blocking prompt.
fn choose(
    actor: &mut Actor,
    seen: &mut f32,
    first: bool,
    status: &str,
    items: &[Item],
) -> Result<Option<usize>> {
    // Redrawing in place only works if the whole screen fits in the window.
    let rows = console::Term::stdout().size().0 as usize;
    let height = screen(actor, 1.0, status, items, 0).len();
    if !ui::can_animate() || rows < height + 2 {
        return choose_plain(first, status, items);
    }

    let raw = Raw::enter()?;
    let mut region = Region::default();
    let mut selected = 0;
    let mut showing = 0.0;
    let mut last = Instant::now();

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
        region.paint(&[], &screen(actor, reveal, status, items, selected));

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
                selected = (selected + items.len() - 1) % items.len();
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                selected = (selected + 1) % items.len();
            }
            KeyCode::Enter => break Some(selected),
            KeyCode::Esc | KeyCode::Char('q') => break None,
            _ => {}
        }
    };

    // On the way out, the mascot flies off before the screen is cleared.
    let quitting = picked.map_or(true, |index| matches!(items[index].action, Action::Quit));
    if quitting {
        actor.fly_out();
        while !actor.is_gone() {
            actor.tick(0.066);
            region.paint(&[], &screen(actor, 1.0, status, items, selected));
            thread::sleep(Duration::from_millis(33));
        }
    }
    region.erase();
    Ok(picked)
}

/// The lines of the home screen.
fn screen(actor: &Actor, reveal: f32, status: &str, items: &[Item], selected: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    lines.extend(ui::beside(&actor.lines(true), &ui::banner_text(reveal)));
    lines.push(String::new());
    lines.push(status.to_string());
    lines.push(String::new());
    lines.push(format!(
        "  {} {}",
        style("?").cyan().bold(),
        style("What do you want to do?").bold()
    ));
    for (i, item) in items.iter().enumerate() {
        let name = format!("{:<22}", item.name);
        lines.push(if i == selected {
            format!(
                "  {} {}{}",
                style("❯").cyan().bold(),
                style(name).cyan().bold(),
                item.about
            )
        } else {
            format!("    {name}{}", style(&item.about).dim())
        });
    }
    lines.push(String::new());
    lines.push(format!(
        "    {}",
        style("↑↓ move   enter select   esc quit").dim()
    ));
    lines
}

/// The menu without animation, for terminals that cannot redraw in place.
fn choose_plain(first: bool, status: &str, items: &[Item]) -> Result<Option<usize>> {
    if first {
        ui::banner();
    } else {
        println!();
    }
    println!("{status}");
    println!();
    let labels: Vec<String> = items
        .iter()
        .map(|item| format!("{:<22}{}", item.name, item.about))
        .collect();
    Select::with_theme(&ui::theme())
        .with_prompt("What do you want to do?")
        .items(&labels)
        .default(0)
        .report(false)
        .interact_opt()
        .context("could not read your choice")
}

/// Creates an app, then moves the session into its folder so it can be built
/// straight away.
fn new_app() -> Result<()> {
    let root = create::create(
        CreateArgs {
            name: None,
            bundle_id: None,
            template: Template::Swiftui,
        },
        false,
    )?;
    std::env::set_current_dir(&root).context("cannot open the new project folder")?;
    Ok(())
}

/// Describes the current folder in one line, and returns the app's name when
/// the folder holds a valid project.
fn describe(dir: &Path) -> (Option<String>, String) {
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
            (Some(cfg.app.name), line)
        }
        Err(err) => (
            None,
            format!("  {} {err:#}", style("!").yellow().bold()),
        ),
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
