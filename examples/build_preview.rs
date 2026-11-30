//! Build preview: plays a pretend build, so the build animation can be checked
//! without spending GitHub Actions minutes.
//!
//! Run it with `cargo preview` for a build that succeeds, or
//! `cargo preview fail` for one that fails.

// The CLI's own modules, used here exactly as the CLI uses them.
#![allow(dead_code)]

#[path = "../src/live.rs"]
mod live;
#[path = "../src/mascot.rs"]
mod mascot;
#[path = "../src/ui.rs"]
mod ui;

use console::style;
use live::Live;
use mascot::Mood;
use std::thread::sleep;
use std::time::Duration;
use ui::Tone;

/// A build step: its name, how long the pretend build spends on it, and the
/// duration to report.
const STEPS: [(&str, f32, u64); 8] = [
    ("Start macOS runner", 0.8, 2),
    ("Check out source", 0.6, 1),
    ("Generate Xcode project", 1.0, 4),
    ("Pick a simulator", 0.8, 4),
    ("Compile", 2.6, 15),
    ("Boot simulator", 2.2, 72),
    ("Install and launch", 1.2, 25),
    ("Capture screenshot", 1.0, 11),
];

fn pause(seconds: f32) {
    sleep(Duration::from_secs_f32(seconds));
}

fn main() {
    let failing = std::env::args().nth(1).as_deref() == Some("fail");
    ui::install_interrupt_handler();

    ui::title("build", "MyApp · Debug (preview, nothing is really built)");
    println!();
    ui::ok(format!(
        "Source synced  {}",
        style("1 file changed · main@5b08b3c").dim()
    ));
    ui::ok(format!("Build #7 started  {}", style("(pretend)").dim()));

    let live = Live::start("Waiting for a macOS runner", Mood::Waiting);
    pause(3.5);

    for (name, seconds, reported) in STEPS {
        live.set_mood(Mood::Calm);
        live.set_message(name);
        pause(seconds);
        if failing && name == "Compile" {
            live.println(ui::step(false, name, Some(reported)));
            break;
        }
        live.println(ui::step(true, name, Some(reported)));
    }

    if failing {
        live.set_message("Reading the build log");
        pause(1.2);
        live.println("");
        live.println(format!("  {}", style("Errors").bold()));
        live.println(ui::fail_line(
            style("Sources/MyApp/ContentView.swift:12:9").bold(),
        ));
        live.println("    cannot find 'foo' in scope");
        live.finish(Mood::Failure, "Build failed", "1 error, shown above");
        println!();
        ui::panel(
            "Build #7",
            &[
                ("App", "MyApp (Debug)".to_string()),
                ("Time", "41s".to_string()),
            ],
            Tone::Bad,
        );
    } else {
        live.set_message("Downloading results");
        pause(1.2);
        live.finish(
            Mood::Success,
            "Build succeeded",
            "MyApp is running in the simulator",
        );
        println!();
        ui::panel(
            "Build #7",
            &[
                ("App", "MyApp (Debug)".to_string()),
                ("Simulator", "iPhone 17 Pro · iOS 26.5".to_string()),
                ("Toolchain", "Xcode 26.6".to_string()),
                ("Time", "2m 14s".to_string()),
                (
                    "Screenshot",
                    ".swiftbridge\\builds\\7\\screenshot.png".to_string(),
                ),
            ],
            Tone::Good,
        );
    }
    println!();
}
