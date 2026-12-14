//! Runs `swiftbridge create` as a person would and looks at what it wrote.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A folder of this test's own, empty at the start.
fn workspace(name: &str) -> PathBuf {
    let folder =
        std::env::temp_dir().join(format!("swiftbridge-create-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// Runs `swiftbridge create` in `folder` and returns whether it succeeded
/// and everything it printed.
fn create(folder: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_swiftbridge"))
        .arg("create")
        .args(args)
        .current_dir(folder)
        // What the program remembers between runs stays out of the real
        // place, which belongs to whoever runs the tests.
        .env("SWIFTBRIDGE_HOME", folder.join("home"))
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), printed)
}

#[test]
fn resume_without_an_active_session_cannot_start_a_new_one() {
    let folder = workspace("resume");
    let (ok, log) = create(&folder, &["Demo"]);
    assert!(ok, "{log}");
    let app = folder.join("Demo");
    let output = Command::new(env!("CARGO_BIN_EXE_sb"))
        .args(["sim", "--resume"])
        .current_dir(&app)
        .env("SWIFTBRIDGE_HOME", folder.join("unused"))
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let message = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(message.contains("No active simulator"), "{message}");
    assert!(!folder.join("unused").exists());
    assert!(!app.join(".github/workflows/swiftbridge-sim.yml").exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn requesting_both_displays_on_an_ipad_stops_before_github() {
    let folder = workspace("duo");
    let (ok, log) = create(&folder, &["Demo"]);
    assert!(ok, "{log}");
    let app = folder.join("Demo");
    let out = Command::new(env!("CARGO_BIN_EXE_sb"))
        .args([
            "build",
            "--device",
            "iPad Pro 13-inch (M5)",
            "--both-displays",
        ])
        .current_dir(&app)
        .env("SWIFTBRIDGE_HOME", folder.join("home"))
        .env("PATH", "")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("iPhone Duo"),
        "{out:?}"
    );
    assert!(!app.join(".github/swiftbridge/sim_screen.swift").exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn the_demo_template_writes_the_whole_app() {
    let folder = workspace("demo");
    let (succeeded, printed) = create(&folder, &["Skyline", "--template", "demo"]);
    assert!(succeeded, "{printed}");
    assert!(printed.contains("Created Skyline"), "{printed}");

    let sources = folder.join("Skyline/Sources/Skyline");
    let app = fs::read_to_string(sources.join("SkylineApp.swift")).unwrap();
    assert!(app.contains("struct SkylineApp: App"), "{app}");
    for file in [
        "ContentView.swift",
        "WelcomeView.swift",
        "TodayView.swift",
        "CommandsView.swift",
        "MascotLabView.swift",
        "YouView.swift",
        "Mascot.swift",
        "Theme.swift",
        "Session.swift",
        "Command.swift",
    ] {
        let text = fs::read_to_string(sources.join(file)).unwrap();
        assert!(!text.contains('\r'), "{file} has a carriage return");
    }

    // The pictures arrive byte for byte.
    let icon = fs::read(sources.join("Assets.xcassets/AppIcon.appiconset/AppIcon.png")).unwrap();
    assert_eq!(icon, include_bytes!("../templates/demo/AppIcon.png"));
    let small = fs::read(sources.join("Assets.xcassets/Icon.imageset/icon.jpg")).unwrap();
    assert_eq!(small, include_bytes!("../templates/demo/icon.jpg"));

    let _ = fs::remove_dir_all(&folder);
}

#[test]
fn an_app_starts_as_one_screen_unless_asked_otherwise() {
    let folder = workspace("plain");
    let (succeeded, printed) = create(&folder, &["Plain"]);
    assert!(succeeded, "{printed}");

    let sources = folder.join("Plain/Sources/Plain");
    assert!(sources.join("ContentView.swift").is_file());
    assert!(!sources.join("Mascot.swift").exists());
    assert!(!sources.join("Assets.xcassets/Icon.imageset").exists());

    let _ = fs::remove_dir_all(&folder);
}

#[test]
fn a_template_that_does_not_exist_is_refused() {
    let folder = workspace("unknown");
    let (succeeded, printed) = create(&folder, &["Plain", "--template", "flutter"]);
    assert!(!succeeded, "{printed}");
    assert!(
        printed.contains("swiftui") && printed.contains("demo"),
        "{printed}"
    );
    assert!(!folder.join("Plain").exists());

    let _ = fs::remove_dir_all(&folder);
}
