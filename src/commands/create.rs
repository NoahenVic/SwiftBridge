//! `swiftbridge create`: writes a new app project from the embedded template.

use crate::cli::{CreateArgs, Template};
use crate::{config, proc, ui};
use anyhow::{Context, Result};
use console::style;
use std::fs;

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
    let name = args.name.trim().to_string();
    config::validate_app_name(&name)?;
    let bundle_id = args
        .bundle_id
        .clone()
        .unwrap_or_else(|| format!("com.example.{name}"));
    config::validate_bundle_id(&bundle_id)?;
    let template = match args.template {
        Template::Swiftui => "SwiftUI",
    };

    let root = std::env::current_dir()
        .context("cannot read the current folder")?
        .join(&name);
    if root.exists() && fs::read_dir(&root)?.next().is_some() {
        return Err(ui::hinted(
            format!("A folder named {name} already exists here and is not empty"),
            "Pick another name, or remove that folder first.",
        ));
    }

    ui::title("create", &format!("{name} · {template}"));
    println!();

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

    ui::ok(format!("Created {}", style(&name).bold()));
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

    ui::section("Next");
    println!("    {}", ui::code(&format!("cd {name}")));
    println!("    {}", ui::code("swiftbridge build"));
    println!();
    Ok(())
}
