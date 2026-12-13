//! The offline check can run in CI. Everything else needs a person.
use std::fs;
use std::process::Command;

#[test]
fn no_network_or_setup_from_piped_commands() {
    for args in [
        vec!["publish"],
        vec!["publish", "setup"],
        vec!["publish", "status"],
        vec!["publish", "testflight"],
        vec!["publish", "testflight", "--group", "Team"],
        vec!["publish", "appstore", "--build", "9"],
        vec!["publish", "appstore", "--prepare-only"],
        vec!["publish", "release"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_sb"))
            .args(args)
            .output()
            .unwrap();
        let message = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.status.success());
        assert!(message.contains("in a terminal"), "{message}");
    }
}

#[test]
fn both_commands_offer_publishing_and_the_offline_check_reads_a_real_app() {
    let root = std::env::temp_dir().join(format!("sb-publish-check-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let app = root.join("Skyline");
    for program in [env!("CARGO_BIN_EXE_sb"), env!("CARGO_BIN_EXE_swiftbridge")] {
        let help = Command::new(program)
            .args(["publish", "--help"])
            .output()
            .unwrap();
        assert!(help.status.success());
        let usage = String::from_utf8_lossy(&help.stdout);
        for name in [
            "setup",
            "check",
            "testflight",
            "status",
            "appstore",
            "release",
        ] {
            assert!(usage.contains(name), "{usage}");
        }
    }
    let create = Command::new(env!("CARGO_BIN_EXE_sb"))
        .args([
            "create",
            "Skyline",
            "--template",
            "demo",
            "--bundle-id",
            "be.demo.Skyline",
        ])
        .env("SWIFTBRIDGE_HOME", root.join("home"))
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(create.status.success(), "{create:?}");
    let check = || {
        Command::new(env!("CARGO_BIN_EXE_sb"))
            .args(["publish", "check"])
            .env("SWIFTBRIDGE_HOME", root.join("unused"))
            .current_dir(&app)
            .output()
            .unwrap()
    };
    let checked = check();
    assert!(checked.status.success(), "{checked:?}");
    let report = String::from_utf8_lossy(&checked.stdout);
    assert!(
        report.contains("be.demo.Skyline")
            && report.contains("1.0.0")
            && report.contains("Offline checks passed")
    );
    assert!(!root.join("unused").exists());
    assert!(!app
        .join(".github/workflows/swiftbridge-publish.yml")
        .exists());

    let before = fs::read(app.join("project.yml")).unwrap();
    // Reproduce an older universal app with an unrelated custom Info.plist.
    let legacy = std::str::from_utf8(&before)
        .unwrap()
        .lines()
        .map(|line| {
            if line.contains("INFOPLIST_KEY_UISupportedInterfaceOrientations_iPad:") {
                "        INFOPLIST_FILE: Skyline-Info.plist"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let plist = app.join("Skyline-Info.plist");
    fs::write(
        &plist,
        "<plist><dict><key>UIBackgroundModes</key><array/></dict></plist>",
    )
    .unwrap();
    fs::write(app.join("project.yml"), &legacy).unwrap();
    let invalid = check();
    assert!(!invalid.status.success(), "{invalid:?}");
    let error = String::from_utf8_lossy(&invalid.stderr);
    assert!(
        error.contains("INFOPLIST_KEY_UISupportedInterfaceOrientations_iPad:")
            && error.contains("UIInterfaceOrientationPortraitUpsideDown"),
        "{error}"
    );
    assert_eq!(fs::read_to_string(app.join("project.yml")).unwrap(), legacy);
    fs::write(
        &plist,
        "<plist><dict><key>UIRequiresFullScreen</key><true/></dict></plist>",
    )
    .unwrap();
    assert!(check().status.success());
    fs::write(app.join("project.yml"), &before).unwrap();

    // Verify a saved iSideload selection without a real key or any API calls.
    let publish_id = "be.demo.Skyline.TEAM012345";
    let workflow = app.join(".github/workflows/swiftbridge-publish.yml");
    fs::create_dir_all(workflow.parent().unwrap()).unwrap();
    let template = include_str!("../templates/publish.yml");
    fs::write(
        &workflow,
        template.replace("__SWIFTBRIDGE_BUNDLE_ID__", publish_id),
    )
    .unwrap();
    fs::create_dir(root.join("unused")).unwrap();
    let memory = serde_json::json!({"publishing":{ (app.to_str().unwrap()): {
        "bundle": publish_id, "project_bundle": "be.demo.Skyline", "app_id": "123",
        "team": "TEAM012345", "issuer": "12345678-4321-1234-9876-123456789012",
        "key_id": "KEY1234567", "key_path": "does-not-exist.p8"
    }}});
    fs::write(root.join("unused/memory.json"), memory.to_string()).unwrap();
    let connected = check();
    assert!(connected.status.success(), "{connected:?}");
    let report = String::from_utf8_lossy(&connected.stdout);
    assert!(
        report.contains(publish_id) && report.contains("workflow matches"),
        "{report}"
    );
    assert_eq!(fs::read(app.join("project.yml")).unwrap(), before);
    fs::write(
        &workflow,
        template.replace("__SWIFTBRIDGE_BUNDLE_ID__", "be.demo.Skyline"),
    )
    .unwrap();
    let mismatch = check();
    assert!(!mismatch.status.success(), "{mismatch:?}");
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("sb publish setup"));
    let icon = app.join("Sources/Skyline/Assets.xcassets/AppIcon.appiconset/AppIcon.png");
    fs::write(icon, "invalid").unwrap();
    let invalid = check();
    assert!(!invalid.status.success());
    assert!(
        String::from_utf8_lossy(&invalid.stderr).contains("1024"),
        "{invalid:?}"
    );
    fs::remove_dir_all(root).unwrap();
}
