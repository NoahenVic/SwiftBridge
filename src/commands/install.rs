//! `swiftbridge install`: puts an app on the user's own iPhone, over USB.
//!
//! A second program, the sideload helper, signs and installs the app.
//! Automatic signing uses Apple's sign-in and a third-party server. Manual
//! signing uses files on this PC. Each has its own warnings and consent.
//!
//! So the first time, this command explains all of that and asks. Only a
//! `yes` typed at a terminal counts. The helper is then downloaded from this
//! repository's release for the running version, checked against the
//! release's SHA-256 list, and put beside the other programs. That the user
//! agreed is remembered together with the number of the text they agreed to,
//! so a text that has changed is shown and asked about again.
//!
//! Nothing here happens silently. Without a terminal, as in a script or under
//! the MCP server, the command downloads nothing, takes nothing as agreed and
//! installs nothing: it stops and says so.
//!
//! The helper asks for credentials itself with the terminal attached.
//! This program never sees them and has no way to pass them on.

use crate::cli::{BuildArgs, InstallArgs, Signing};
use crate::commands::build;
use crate::commands::update::{self, Platform, Source, Version, HELPER};
use crate::mascot::Mood;
use crate::{memory, proc, ui};
use anyhow::{Context, Result};
use console::style;
use dialoguer::{Confirm, Select};
use std::fs;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The number of the warning text below. Raise it whenever the text changes
/// in what it says, and everyone is shown the new text and asked again. A
/// test holds the text and this number together.
pub const NOTICE: u32 = 3;

/// Set this to the path of a helper built from source, and that one is used
/// in place of a downloaded one. For working on SwiftBridge itself.
pub const LOCAL: &str = "SWIFTBRIDGE_SIDELOAD";

/// The anisette server the helper asks unless it is given another. A test in
/// the helper's own crate fails when the two stop agreeing.
const ANISETTE: &str = "https://ani.iloader.app";

/// Also used by the main menu, so the two ways in offer the same choices.
pub(super) const METHODS: [(Signing, &str, &str); 2] = [
    (
        Signing::Automatic,
        "Automatic signing",
        "Recommended · Sign in with Apple ID and choose a team",
    ),
    (
        Signing::Manual,
        "Manual signing",
        "Advanced · Use a .p12 and .mobileprovision",
    ),
];

const LICENCE: (&str, &str) = (
    "It is a larger download, under another licence",
    "About 13 MB, where SwiftBridge itself is about 6. SwiftBridge is under the\n\
     MIT licence; the helper has a component under the LGPL 2.1 built in\n\
     (apple-codesign-quick). `swiftbridge install --remove` takes the helper\n\
     away again.",
);

/// What the user has to know before the helper is downloaded or used: a
/// heading and what goes under it. `{server}` is where the anisette server's
/// address goes.
const WARNINGS: [(&str, &str); 6] = [
    (
        "It is unofficial",
        "Apple offers no way to do this from Windows. The helper is built on the\n\
         open-source isideload library and has nothing to do with Apple.",
    ),
    (
        "It uses Apple services that are not public",
        "It signs in to Apple's undocumented developer services and presents itself\n\
         to them as Xcode on a Mac. Apple does not support this, and can change or\n\
         close those services at any time.",
    ),
    (
        "A server that is neither yours nor Apple's takes part",
        "Apple wants \"this is a Mac\" data with a sign-in. A third-party (anisette)\n\
         server makes it: {server}\n\
         It sees your IP address and a made-up machine identifier. It does not see\n\
         your Apple ID or your password. At times it is slow or does not answer.",
    ),
    (
        "You choose a team after sign-in",
        "You can use a personal team or a paid team. On the team you confirm,\n\
         the helper can register this iPhone as a development device and\n\
         request a development certificate, an app ID and an app group.\n\
         It adds the team ID to the app's bundle ID. Only use a company team\n\
         if you have permission to make these changes.",
    ),
    (
        "Free personal teams have limits",
        "On a free team, install again after 7 days. You can have 3 such apps\n\
         on a phone at a time and register 10 new app IDs in 7 days.",
    ),
    LICENCE,
];

/// What is said under the warnings, whatever the helper's state.
const CREDENTIALS: &str =
    "The helper asks for your Apple ID, its password and the code Apple sends,\n\
     here in this terminal. SwiftBridge does not see them, and they go to\n\
     Apple only.";

const MANUAL_WARNINGS: [(&str, &str); 3] = [
    (
        "Signing happens on this PC",
        "Use your own Apple Development certificate and private key (.p12)\n\
         and an iOS development profile (.mobileprovision) for this app and\n\
         iPhone. Keep both files outside the project. The helper uses an\n\
         unofficial signing library. It does not sign in to Apple, contact\n\
         an anisette server or register anything on your team.",
    ),
    (
        "Only sign an app you trust",
        "The helper asks for the .p12 password in this terminal. It can\n\
         remember the files' locations and, only if you choose, that password\n\
         in Windows Credential Manager. It sends the signed app, including\n\
         its profile, to the iPhone over USB. Your private key stays here.",
    ),
    LICENCE,
];

impl Signing {
    fn warnings(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Automatic | Self::Personal => &WARNINGS,
            Self::Manual => &MANUAL_WARNINGS,
        }
    }

    fn agreement(self, memory: &mut memory::Memory) -> &mut u32 {
        match self {
            Self::Automatic | Self::Personal => &mut memory.sideload_notice,
            Self::Manual => &mut memory.developer_notice,
        }
    }
}

/// Why the warnings are being shown.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Why {
    /// The helper is not on this PC and would be downloaded.
    Download,
    /// The helper is there, but nobody agreed to it on this PC.
    Use,
    /// The text has changed since the user agreed.
    Changed,
}

/// The warnings as lines of plain text, with what comes before and after.
fn notice(method: Signing, why: Why, server: &str) -> Vec<String> {
    let lead = match why {
        Why::Download => {
            "Putting an app on an iPhone takes a helper program that is not part of\n\
             SwiftBridge and is not on this PC yet. Before it is downloaded, this is\n\
             what you should know about it."
        }
        Why::Use => {
            "Putting an app on an iPhone takes a helper program that is not part of\n\
             SwiftBridge. Before it is used, this is what you should know about it."
        }
        Why::Changed => {
            "What there is to know about the sideload helper has changed since you\n\
             agreed to it. This is how it stands now."
        }
    };
    let mut lines: Vec<String> = lead.lines().map(str::to_string).collect();
    for &(heading, body) in method.warnings() {
        lines.push(String::new());
        lines.push(heading.to_string());
        lines.extend(
            body.replace("{server}", server)
                .lines()
                .map(|line| format!("  {line}")),
        );
    }
    if method != Signing::Manual {
        lines.push(String::new());
        lines.extend(CREDENTIALS.lines().map(str::to_string));
    }
    lines
}

/// The question under the warnings. Only `yes` is taken as a yes.
fn question(why: Why) -> &'static str {
    match why {
        Why::Download => "Type yes to download the helper and go on, anything else to stop:",
        Why::Use | Why::Changed => "Type yes to go on, anything else to stop:",
    }
}

/// Everything `ready` needs from outside itself, so that a test can stand in
/// for each part of it.
struct Setting<'a> {
    method: Signing,
    /// Whether a person is at a terminal, to read the warnings and answer.
    terminal: bool,
    source: &'a Source,
    /// The system this runs on, when versions are published for it.
    platform: Option<&'a Platform>,
    /// The folder the programs are installed in.
    dir: &'a Path,
    /// The version of the running program, which the helper has to match.
    version: &'a Version,
    /// A helper built from source, named by `SWIFTBRIDGE_SIDELOAD`.
    local: Option<PathBuf>,
    /// Whether this copy of the program was built from source.
    from_source: bool,
    /// The number of the warning text the user agreed to; 0 for none.
    agreed: u32,
    /// The anisette server the helper is going to ask.
    server: &'a str,
    /// Returns a version only for helpers that support both signing modes.
    reports: &'a dyn Fn(&Path) -> Option<Version>,
    /// Asks a question at the terminal and gives back what was typed.
    ask: &'a dyn Fn(&str) -> String,
    /// Keeps the number of the warning text the user agreed to.
    remember: &'a dyn Fn(u32),
}

/// How getting the helper ready ended.
#[derive(Debug, PartialEq)]
enum Ready {
    /// The helper is at this path, and the user has agreed to it.
    Go(PathBuf),
    /// The user did not say yes. Nothing was downloaded.
    Declined,
}

/// The error for a run without a terminal.
fn needs_a_terminal() -> anyhow::Error {
    ui::hinted(
        "`swiftbridge install` has to be run by you, in a terminal",
        "It asks before it downloads anything, and before it signs your app.\n\
         A script or an AI agent cannot do that for you. Nothing was downloaded or installed.",
    )
}

// The published 0.7.0 helper and some local builds have the same version
// number but understand different install arguments. Probe without an IPA.
fn signing_version(helper: &Path) -> Option<Version> {
    let mut command = Command::new(helper);
    command.arg("--signing-protocol").stdin(Stdio::null());
    proc::quiet(&mut command);
    let out = command.output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse_protocol(std::str::from_utf8(&out.stdout).ok()?)
}

fn parse_protocol(reply: &str) -> Option<Version> {
    Version::parse(
        reply
            .trim()
            .strip_prefix("swiftbridge-sideload signing-v1 ")?,
    )
}

fn check_local(setting: &Setting, file: &Path) -> Result<()> {
    if (setting.reports)(file).as_ref() != Some(setting.version) {
        return Err(ui::hinted(
            format!(
                "The local helper does not support signing with SwiftBridge {}",
                setting.version
            ),
            format!("Rebuild the sideload helper from this checkout and check {LOCAL}."),
        ));
    }
    Ok(())
}

/// Makes sure the helper is there and the user has agreed to it, asking and
/// downloading where needed.
fn ready(setting: &Setting) -> Result<Ready> {
    // First of all: without a person to read and answer, nothing happens.
    if !setting.terminal {
        return Err(needs_a_terminal());
    }

    // Never replace a helper someone built themselves.
    if let Some(local) = &setting.local {
        if !local.is_file() {
            return Err(ui::hinted(
                format!("{LOCAL} points at {}, and there is no file there", local.display()),
                "Build the helper with `cargo build --release` in the sideload folder, or unset the variable.",
            ));
        }
        if setting.agreed != NOTICE && !agrees(setting, Why::Use) {
            return Ok(Ready::Declined);
        }
        check_local(setting, local)?;
        return Ok(Ready::Go(local.clone()));
    }

    let Some(platform) = setting.platform else {
        return Err(ui::hinted(
            "The sideload helper is only published for Windows (x64)",
            format!("On this system, build it from the sideload folder and point {LOCAL} at it."),
        ));
    };
    let helper = setting.dir.join(platform.file(HELPER));
    let installed = helper.is_file();
    if !installed && setting.from_source {
        return Err(ui::hinted(
            "This copy of SwiftBridge was built from source, and no helper is published for it",
            format!(
                "Build the helper as well: `cargo build --release --manifest-path sideload/Cargo.toml`\n\
                 Then set {LOCAL} to sideload\\target\\release\\swiftbridge-sideload.exe"
            ),
        ));
    }

    if setting.agreed != NOTICE {
        let why = match (installed, setting.agreed) {
            (false, _) => Why::Download,
            (true, 0) => Why::Use,
            (true, _) => Why::Changed,
        };
        if !agrees(setting, why) {
            return Ok(Ready::Declined);
        }
    }

    if !installed {
        let spinner = ui::spinner(format!(
            "Downloading the sideload helper for {}",
            setting.version
        ));
        let fetched = fetch(setting, platform);
        spinner.finish_and_clear();
        fetched?;
        ui::ok(format!(
            "Added {}  {}",
            platform.file(HELPER),
            style("checked against the release's SHA-256 list").dim()
        ));
    } else if setting.from_source {
        check_local(setting, &helper)?;
    } else if (setting.reports)(&helper).as_ref() != Some(setting.version) {
        let spinner = ui::spinner(format!(
            "Updating the sideload helper to {}",
            setting.version
        ));
        let fetched = fetch(setting, platform);
        spinner.finish_and_clear();
        fetched.with_context(|| format!(
            "Could not get a compatible sideload helper for {}. Nothing was signed. Reconnect and run `sb install` again.",
            setting.version
        ))?;
        ui::ok(format!(
            "Updated the sideload helper to {}",
            setting.version
        ));
    }
    Ok(Ready::Go(helper))
}

/// Shows the warnings and asks. A yes is remembered at once, with the number
/// of the text it was said to.
fn agrees(setting: &Setting, why: Why) -> bool {
    println!();
    for line in notice(setting.method, why, setting.server) {
        // A heading is the one kind of line that starts a paragraph of its own.
        let heading = setting
            .method
            .warnings()
            .iter()
            .any(|(heading, _)| *heading == line);
        if heading {
            println!("  {}", style(line).bold());
        } else {
            println!("  {line}");
        }
    }
    println!();
    let typed = (setting.ask)(question(why));
    if typed.trim().eq_ignore_ascii_case("yes") {
        (setting.remember)(NOTICE);
        println!();
        return true;
    }
    println!();
    ui::info(match why {
        Why::Download => "Stopped. Nothing was downloaded or installed.",
        Why::Use | Why::Changed => "Stopped. Nothing was signed or installed.",
    });
    println!();
    false
}

/// Downloads the helper for the running version into the programs' folder.
fn fetch(setting: &Setting, platform: &Platform) -> Result<PathBuf> {
    let version = setting.version;
    let release = update::release_of(setting.source, version, Duration::from_secs(30))?.ok_or_else(|| {
        ui::hinted(
            format!("Version {version} is not among the published versions, so there is no helper to download for it"),
            "`swiftbridge update` brings you to a published version.",
        )
    })?;
    if release.address(&platform.asset(HELPER)).is_none() {
        return Err(ui::hinted(
            format!("Version {version} was published without the sideload helper"),
            "`swiftbridge update` may bring a version that has it. Sideloadly installs an .ipa as well.",
        ));
    }
    update::add(
        setting.source,
        &release,
        platform,
        setting.dir,
        HELPER,
        |file| {
            match (setting.reports)(file) {
            Some(found) if &found == version => Ok(()),
            Some(found) => Err(anyhow::anyhow!("it reported {found} where {version} was expected")),
            None => Err(anyhow::anyhow!("the helper did not confirm support for automatic and manual signing. Use a matching release of SwiftBridge and its helper")),
        }
        },
    )
}

/// The `.ipa` of the newest build that brought one back, with the build's
/// number.
pub fn newest_ipa(dir: &Path) -> Option<(u64, PathBuf)> {
    fs::read_dir(dir.join(".swiftbridge").join("builds"))
        .ok()?
        .filter_map(|item| {
            let item = item.ok()?;
            let number: u64 = item.file_name().to_str()?.parse().ok()?;
            Some((number, build::find_ipa(&item.path())?))
        })
        .max_by_key(|(number, _)| *number)
}

/// The `.ipa` to install: the one named, or the newest a build brought back.
fn pick_ipa(dir: &Path, named: Option<&Path>) -> Result<PathBuf> {
    let Some(path) = named else {
        return newest_ipa(dir).map(|(_, path)| path).ok_or_else(|| {
            ui::hinted(
                "There is no .ipa to install in this folder",
                "Run `swiftbridge build --ipa` first, or name a file: `swiftbridge install App.ipa`.",
            )
        });
    };
    if !path.is_file() {
        return Err(ui::hinted(
            format!("There is no file at {}", path.display()),
            "Leave the path out to take the newest .ipa a build brought back.",
        ));
    }
    if !path
        .extension()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("ipa"))
    {
        return Err(ui::hinted(
            format!("{} is not an .ipa", path.display()),
            "`swiftbridge build --ipa` brings one back.",
        ));
    }
    Ok(path.to_path_buf())
}

/// Whether a person is at a terminal: one that shows what is printed and
/// passes on what is typed. A program started by the MCP server never is.
fn at_a_terminal() -> bool {
    std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::env::var_os(proc::WINDOWLESS).is_none()
}

/// The helper built from source that `SWIFTBRIDGE_SIDELOAD` names, if any.
fn local_helper() -> Option<PathBuf> {
    std::env::var_os(LOCAL)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Prints a question and reads the line typed in answer.
fn ask_at_the_terminal(question: &str) -> String {
    print!("  {} {question} ", style("?").cyan().bold());
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    answer.trim().to_string()
}

pub fn run(args: InstallArgs) -> Result<()> {
    if args.remove {
        return remove();
    }
    let terminal = at_a_terminal();
    if !terminal {
        return Err(needs_a_terminal());
    }

    let here = std::env::current_dir().context("cannot read the current folder")?;
    let ipa = pick_ipa(&here, args.ipa.as_deref())?;
    let shown = ipa
        .strip_prefix(&here)
        .unwrap_or(&ipa)
        .display()
        .to_string();
    ui::title("install", &shown);
    let method = match (args.method, args.anisette.is_some()) {
        (Some(Signing::Manual), true) => {
            return Err(ui::hinted(
                "Only automatic signing uses an anisette server",
                "Leave out --anisette to sign with your certificate and profile.",
            ));
        }
        (Some(method), _) => method,
        (None, true) => Signing::Automatic,
        (None, false) => {
            let mut labels: Vec<_> = METHODS
                .into_iter()
                .map(|(_, name, about)| format!("{name:<21}{about}"))
                .collect();
            labels.push("Cancel".to_string());
            let choice = Select::with_theme(&ui::theme())
                .with_prompt("How do you want to sign the app?")
                .items(&labels)
                .default(0)
                .report(false)
                .interact_opt()
                .context("could not read your choice")?;
            let Some(&(method, _, _)) = choice.and_then(|i| METHODS.get(i)) else {
                return Ok(());
            };
            method
        }
    };

    let dir = update::home()?;
    let source = Source::github();
    let platform = Platform::this();
    let version = Version::current();
    let setting = Setting {
        method,
        terminal,
        source: &source,
        platform: platform.as_ref(),
        dir: &dir,
        version: &version,
        local: local_helper(),
        from_source: update::built_from_source(&dir),
        agreed: *method.agreement(&mut memory::load()),
        server: args.anisette.as_deref().unwrap_or(ANISETTE),
        reports: &signing_version,
        ask: &ask_at_the_terminal,
        remember: &|number| memory::update(|memory| *method.agreement(memory) = number),
    };
    let helper = match ready(&setting)? {
        Ready::Go(helper) => helper,
        Ready::Declined => return Ok(()),
    };

    // From here the helper has the terminal. Only the app and these options
    // go on its command line.
    println!();
    let status = helper_command(&helper, &ipa, method, &args)
        .status()
        .with_context(|| format!("cannot run {}", helper.display()))?;
    if !status.success() {
        // The helper has said what went wrong, in its own words.
        println!();
        return Err(ui::reported());
    }
    println!();
    Ok(())
}

fn helper_command(helper: &Path, ipa: &Path, method: Signing, args: &InstallArgs) -> Command {
    let mut command = Command::new(helper);
    // Select the method explicitly. An outdated helper must stop before
    // signing in if it cannot honor the user's choice.
    command.arg("install").arg(ipa).arg(match method {
        Signing::Automatic => "--automatic",
        Signing::Manual => "--manual",
        Signing::Personal => "--personal",
    });
    if let Some(udid) = &args.udid {
        command.arg("--udid").arg(udid);
    }
    if method != Signing::Manual {
        if let Some(server) = &args.anisette {
            command.arg("--anisette").arg(server);
        }
    }
    if args.verbose {
        command.arg("--verbose");
    }
    command
}

// ---------------------------------------------------------------------------
// Taking it away again
// ---------------------------------------------------------------------------

/// What `swiftbridge install --remove` found and did.
#[derive(Debug, PartialEq)]
struct Removed {
    /// Whether a downloaded helper was there and is gone now.
    helper: bool,
    /// Whether the helper's stored secrets were cleared.
    secrets: Secrets,
}

#[derive(Debug, PartialEq)]
enum Secrets {
    Cleared,
    /// The user was asked, or could not be, and they are still there.
    Kept,
    /// The helper said it could not clear them.
    Failed,
    /// There is no helper to clear them with.
    NoHelper,
}

/// Removes the downloaded helper from `dir` and forgets the consent.
///
/// `offer` asks whether the helper's stored secrets should go too, and
/// `clear` has the helper remove them: it is the helper that knows where they
/// are, so that happens before the helper itself goes. A helper named by
/// `SWIFTBRIDGE_SIDELOAD` is somebody's own build and is left where it is.
fn remove_in(
    dir: &Path,
    file: &str,
    local: Option<&Path>,
    offer: &dyn Fn() -> bool,
    clear: &dyn Fn(&Path) -> bool,
    forget: &dyn Fn(),
) -> Removed {
    let downloaded = dir.join(file);
    let tool = local
        .filter(|local| local.is_file())
        .map(Path::to_path_buf)
        .or_else(|| downloaded.is_file().then(|| downloaded.clone()));
    let secrets = match &tool {
        None => Secrets::NoHelper,
        Some(tool) if offer() => {
            if clear(tool) {
                Secrets::Cleared
            } else {
                Secrets::Failed
            }
        }
        Some(_) => Secrets::Kept,
    };

    let was_there = downloaded.is_file();
    let gone = was_there && fs::remove_file(&downloaded).is_ok();
    // What an update that was cut off left beside it goes as well, or the
    // next start would take it for a helper that went missing and put it back.
    let leftovers = [format!("{file}.old-"), format!("{file}.new-")];
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if leftovers.iter().any(|start| name.starts_with(start)) {
            let _ = fs::remove_file(entry.path());
        }
    }
    forget();
    Removed {
        helper: gone,
        secrets,
    }
}

fn remove() -> Result<()> {
    ui::title("install", "taking the sideload helper away");
    println!();
    let dir = update::home()?;
    let file = format!("{HELPER}{}", std::env::consts::EXE_SUFFIX);
    let local = local_helper();
    let terminal = at_a_terminal();
    let was_there = dir.join(&file).is_file();

    let offer = || {
        terminal
            && Confirm::with_theme(&ui::theme())
                .with_prompt("Also clear what it kept in the Windows Credential Manager?")
                .default(true)
                .interact()
                .unwrap_or(false)
    };
    let clear = |tool: &Path| {
        // The helper lists what it removes, in its own words.
        println!();
        let done = Command::new(tool)
            .args(["forget", "--yes"])
            .stdin(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        println!();
        done
    };
    let forget = || {
        memory::update(|memory| {
            memory.sideload_notice = 0;
            memory.developer_notice = 0;
        })
    };
    let removed = remove_in(&dir, &file, local.as_deref(), &offer, &clear, &forget);

    if removed.helper {
        ui::ok(format!("Removed {file} from {}", dir.display()));
    } else if was_there {
        ui::fail(format!("Could not remove {}", dir.join(&file).display()));
        ui::hint("Close any window it is still running in, and try again.");
    } else {
        ui::info("The sideload helper is not installed");
    }
    if let Some(local) = &local {
        ui::info(format!(
            "{LOCAL} names a helper you built yourself; it was left alone"
        ));
        ui::hint(local.display().to_string());
    }
    ui::ok("Forgot that you agreed to its warnings; next time they are shown again");
    let by_hand = "Windows Credential Manager › Windows Credentials: the entries whose names end in .swiftbridge-sideload";
    match removed.secrets {
        Secrets::Cleared => ui::ok("Cleared what it kept in the Windows Credential Manager"),
        Secrets::Kept => {
            ui::info("What it kept in the Windows Credential Manager was left there");
            ui::hint("This can include saved settings for manual signing.");
            ui::hint(format!("To remove it by hand: {by_hand}"));
        }
        Secrets::Failed => {
            ui::warn("The helper could not clear what it kept in the Windows Credential Manager");
            ui::hint(format!("To remove it by hand: {by_hand}"));
        }
        Secrets::NoHelper => {
            ui::hint(format!(
                "If a helper was ever used on this PC, what it kept is in the {by_hand}"
            ));
        }
    }
    ui::hint("Your own signing files and anything registered with Apple stay as they are.");
    println!();
    if was_there && !removed.helper {
        return Err(ui::reported());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// For `swiftbridge doctor` and the menu
// ---------------------------------------------------------------------------

/// The helper on this PC, when there is one: the one `SWIFTBRIDGE_SIDELOAD`
/// names, or the downloaded one.
fn present_helper() -> Option<PathBuf> {
    let downloaded = || {
        let file = format!("{HELPER}{}", std::env::consts::EXE_SUFFIX);
        update::home().ok().map(|dir| dir.join(file))
    };
    local_helper()
        .or_else(downloaded)
        .filter(|helper| helper.is_file())
}

/// The part of `swiftbridge doctor` about the iPhone. It prints nothing when
/// the helper is not installed: someone who never asked for it has nothing
/// to check.
pub fn doctor() {
    let Some(helper) = present_helper() else {
        return;
    };
    ui::section("iPhone");
    let current = Version::current();
    match signing_version(&helper) {
        Some(version) if version == current => ui::ok(format!("Sideload helper {version}")),
        Some(version) => {
            ui::warn(format!(
                "Sideload helper {version}, where SwiftBridge is at {current}"
            ));
            ui::hint("`swiftbridge update` brings them level.");
        }
        None => {
            ui::warn("The sideload helper could not confirm support for both signing methods");
            ui::hint("Run `sb install` to get a compatible helper, or rebuild your local helper.");
            return;
        }
    }

    // Apple's own service is how a PC reaches an iPhone on a cable. The
    // helper asks it, and answers in one line.
    let mut command = Command::new(&helper);
    command.arg("check").stdin(Stdio::null());
    proc::quiet(&mut command);
    match command.output() {
        Ok(out) if out.status.success() => {
            let said = String::from_utf8_lossy(&out.stdout);
            ui::ok(
                said.lines()
                    .next()
                    .unwrap_or("Apple's device service answers")
                    .trim(),
            );
        }
        _ => {
            ui::warn("Apple's device service cannot be reached, so no iPhone can be seen");
            ui::hint(
                "It comes with the \"Apple Devices\" app from the Microsoft Store, or with iTunes.",
            );
            ui::hint("Open that app, plug the iPhone in, and check again. Builds do not need it.");
        }
    }
}

/// Run the build only if the user chose a method and there was no .ipa yet.
pub fn from_menu(dir: &Path, ipa: Option<PathBuf>, method: Signing) -> Result<Mood> {
    if !at_a_terminal() {
        return Err(needs_a_terminal());
    }
    let ipa = match ipa {
        Some(ipa) => ipa,
        None => {
            build::run(BuildArgs {
                release: true,
                device: None,
                both_displays: false,
                ipa: true,
                no_open: false,
                yes: false,
            })?;
            let Some((_, ipa)) = newest_ipa(dir) else {
                return Ok(Mood::Calm);
            };
            ipa
        }
    };
    run(InstallArgs {
        ipa: Some(ipa),
        method: Some(method),
        udid: None,
        anisette: None,
        verbose: false,
        remove: false,
    })?;
    Ok(Mood::Calm)
}

/// Says after a build that brought back an `.ipa` how it gets onto a phone.
pub fn after_build() {
    ui::info("The .ipa is not signed, so an iPhone does not take it as it is.");
    ui::hint(
        "`swiftbridge install` lets you choose how to sign it and puts it on your iPhone over USB.",
    );
    ui::hint("Sign in and choose a personal or paid team, or sign manually with local files.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::update::tests::{
        contents, installed, pairs, published, published_with_helper, stand, version, PLATFORM,
    };
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    /// What a test hands to `ready`, and what it can look at afterwards.
    struct Scene {
        dir: PathBuf,
        version: Version,
        method: Signing,
        terminal: bool,
        local: Option<PathBuf>,
        from_source: bool,
        agreed: u32,
        /// What is typed at the question. `None` means nobody may be asked.
        typed: Option<&'static str>,
        /// The version an installed helper reports. A downloaded one always
        /// reports the version that was asked for.
        installed_reports: Option<Version>,
        asked: RefCell<Vec<String>>,
        remembered: Cell<Option<u32>>,
    }

    impl Scene {
        fn new(name: &str) -> Scene {
            Scene {
                dir: installed(&format!("install-{name}")),
                version: version("0.3.0"),
                method: Signing::Automatic,
                terminal: true,
                local: None,
                from_source: false,
                agreed: 0,
                typed: None,
                installed_reports: None,
                asked: RefCell::new(Vec::new()),
                remembered: Cell::new(None),
            }
        }

        fn helper(&self) -> PathBuf {
            self.dir.join("swiftbridge-sideload.bin")
        }

        fn ready(&self, source: &Source) -> Result<Ready> {
            let reports = |file: &Path| {
                // The stand-in's programs are text: their name and their tag.
                let text = fs::read_to_string(file).ok()?;
                match text.rsplit_once(' ') {
                    Some((_, tag)) if tag.starts_with('v') => Version::parse(tag),
                    _ => self.installed_reports.clone(),
                }
            };
            let ask = |question: &str| {
                self.asked.borrow_mut().push(question.to_string());
                self.typed
                    .expect("nobody should have been asked")
                    .to_string()
            };
            let remember = |number: u32| self.remembered.set(Some(number));
            ready(&Setting {
                method: self.method,
                terminal: self.terminal,
                source,
                platform: Some(&PLATFORM),
                dir: &self.dir,
                version: &self.version,
                local: self.local.clone(),
                from_source: self.from_source,
                agreed: self.agreed,
                server: ANISETTE,
                reports: &reports,
                ask: &ask,
                remember: &remember,
            })
        }

        fn done(self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    /// A stand-in that has nothing: any request to it fails. A test that
    /// passes against it has shown that nothing was asked of GitHub.
    fn silent() -> crate::commands::update::tests::Stand {
        stand(|_| HashMap::new())
    }

    #[test]
    fn a_yes_downloads_the_helper_for_this_version_and_is_remembered() {
        let github = stand(|base| published_with_helper(base, &["v0.3.0", "v0.4.0"]));
        let scene = Scene {
            typed: Some("yes"),
            ..Scene::new("accepted")
        };

        assert_eq!(
            scene.ready(&github.source).unwrap(),
            Ready::Go(scene.helper())
        );
        // The running version's helper, not the newest one, and nothing else
        // in the folder was touched or left behind.
        assert_eq!(
            contents(&scene.dir),
            pairs(&[
                ("sb.bin", "sb old"),
                ("settings.json", "mine"),
                ("swiftbridge-sideload.bin", "swiftbridge-sideload v0.3.0"),
                ("swiftbridge.bin", "swiftbridge old"),
            ])
        );
        assert_eq!(scene.remembered.get(), Some(NOTICE));
        assert_eq!(*scene.asked.borrow(), [question(Why::Download)]);
        scene.done();
    }

    #[test]
    fn switching_to_manual_asks_again_but_reuses_the_existing_helper() {
        let github = silent();
        let mut memory = memory::Memory::default();
        *Signing::Automatic.agreement(&mut memory) = NOTICE;
        let mut scene = Scene {
            method: Signing::Manual,
            agreed: *Signing::Manual.agreement(&mut memory),
            typed: Some("no"),
            ..Scene::new("switch-to-manual")
        };
        fs::write(scene.helper(), "swiftbridge-sideload v0.3.0").unwrap();
        let before = contents(&scene.dir);
        assert_eq!(scene.ready(&github.source).unwrap(), Ready::Declined);
        assert_eq!(scene.remembered.get(), None);
        scene.typed = Some("yes");
        assert_eq!(
            scene.ready(&github.source).unwrap(),
            Ready::Go(scene.helper())
        );
        assert_eq!(scene.remembered.get(), Some(NOTICE));
        assert_eq!(
            *scene.asked.borrow(),
            [question(Why::Use), question(Why::Use)]
        );
        assert_eq!(contents(&scene.dir), before);
        scene.done();
    }

    #[test]
    fn anything_but_a_yes_downloads_nothing_and_is_not_remembered() {
        for typed in ["", "y", "no", "yes please", "ok"] {
            let github = silent();
            let scene = Scene {
                typed: Some(typed),
                ..Scene::new("declined")
            };
            let before = contents(&scene.dir);

            assert_eq!(
                scene.ready(&github.source).unwrap(),
                Ready::Declined,
                "typed `{typed}`"
            );
            assert_eq!(contents(&scene.dir), before);
            assert_eq!(scene.remembered.get(), None);
            assert_eq!(scene.asked.borrow().len(), 1);
            scene.done();
        }
    }

    #[test]
    fn a_yes_is_a_yes_however_it_is_typed() {
        let github = stand(|base| published_with_helper(base, &["v0.3.0"]));
        let scene = Scene {
            typed: Some("  YES "),
            ..Scene::new("shouted")
        };
        assert_eq!(
            scene.ready(&github.source).unwrap(),
            Ready::Go(scene.helper())
        );
        scene.done();
    }

    #[test]
    fn without_a_terminal_nothing_is_asked_downloaded_or_agreed() {
        // Whether the helper is missing, there, or agreed to before: a
        // script or an agent gets no further than this.
        for (there, agreed) in [(false, 0), (true, 0), (true, NOTICE), (false, NOTICE)] {
            let github = stand(|base| published_with_helper(base, &["v0.3.0"]));
            let scene = Scene {
                terminal: false,
                agreed,
                ..Scene::new("no-terminal")
            };
            if there {
                fs::write(scene.helper(), "swiftbridge-sideload v0.3.0").unwrap();
            }
            let before = contents(&scene.dir);

            let err = scene.ready(&github.source).unwrap_err();
            assert!(err.to_string().contains("in a terminal"), "{err:#}");
            assert!(ui::plain(&err).contains("Nothing was downloaded or installed"));
            assert_eq!(contents(&scene.dir), before);
            assert_eq!(scene.remembered.get(), None);
            assert!(scene.asked.borrow().is_empty());
            scene.done();
        }
    }

    #[test]
    fn a_download_that_does_not_match_its_checksum_is_not_kept() {
        let github = stand(|base| {
            let mut pages = published_with_helper(base, &["v0.3.0"]);
            // Tampered with after the list of checksums was made.
            pages.insert(
                format!("/dl/v0.3.0/{}", PLATFORM.asset(HELPER)),
                b"something else".to_vec(),
            );
            pages
        });
        let scene = Scene {
            typed: Some("yes"),
            ..Scene::new("tampered")
        };
        let before = contents(&scene.dir);

        let err = scene.ready(&github.source).unwrap_err();
        assert!(
            err.to_string().contains("does not match its checksum"),
            "{err:#}"
        );
        assert_eq!(contents(&scene.dir), before);
        assert!(!scene.helper().exists());
        scene.done();
    }

    #[test]
    fn a_helper_that_does_not_start_is_not_kept() {
        let github = stand(|base| {
            let mut pages = published_with_helper(base, &["v0.3.0"]);
            // What the release calls 0.3.0 says it is something else.
            let name = PLATFORM.asset(HELPER);
            let body = b"swiftbridge-sideload v0.2.0".to_vec();
            let sums = format!("{}  {name}\n", update::sha256(&body));
            pages.insert(format!("/dl/v0.3.0/{name}"), body);
            pages.insert("/dl/v0.3.0/SHA256SUMS".to_string(), sums.into_bytes());
            pages
        });
        let scene = Scene {
            typed: Some("yes"),
            ..Scene::new("wrong-version")
        };
        let before = contents(&scene.dir);

        let err = scene.ready(&github.source).unwrap_err();
        assert!(
            format!("{err:#}").contains("did not start, so it was not kept"),
            "{err:#}"
        );
        assert_eq!(contents(&scene.dir), before);
        scene.done();
    }

    #[test]
    fn a_helper_that_is_there_and_agreed_to_is_used_as_it_is() {
        let github = silent();
        let scene = Scene {
            agreed: NOTICE,
            ..Scene::new("present")
        };
        fs::write(scene.helper(), "swiftbridge-sideload v0.3.0").unwrap();
        let before = contents(&scene.dir);

        assert_eq!(
            scene.ready(&github.source).unwrap(),
            Ready::Go(scene.helper())
        );
        assert_eq!(contents(&scene.dir), before);
        assert!(scene.asked.borrow().is_empty());
        assert_eq!(scene.remembered.get(), None);
        scene.done();
    }

    #[test]
    fn a_changed_warning_asks_again_without_downloading_again() {
        let github = silent();
        let scene = Scene {
            agreed: NOTICE + 1,
            typed: Some("yes"),
            ..Scene::new("changed")
        };
        fs::write(scene.helper(), "swiftbridge-sideload v0.3.0").unwrap();

        assert_eq!(
            scene.ready(&github.source).unwrap(),
            Ready::Go(scene.helper())
        );
        assert_eq!(*scene.asked.borrow(), [question(Why::Changed)]);
        assert_eq!(scene.remembered.get(), Some(NOTICE));
        scene.done();

        // And a no to the new text leaves the helper unused.
        let scene = Scene {
            agreed: NOTICE + 1,
            typed: Some("no"),
            ..Scene::new("changed-no")
        };
        fs::write(scene.helper(), "swiftbridge-sideload v0.3.0").unwrap();
        assert_eq!(scene.ready(&github.source).unwrap(), Ready::Declined);
        assert_eq!(scene.remembered.get(), None);
        scene.done();
    }

    #[test]
    fn a_helper_left_at_another_version_is_brought_level() {
        let github = stand(|base| published_with_helper(base, &["v0.2.0", "v0.3.0"]));
        let scene = Scene {
            agreed: NOTICE,
            ..Scene::new("behind")
        };
        fs::write(scene.helper(), "swiftbridge-sideload v0.2.0").unwrap();

        assert_eq!(
            scene.ready(&github.source).unwrap(),
            Ready::Go(scene.helper())
        );
        assert_eq!(
            fs::read_to_string(scene.helper()).unwrap(),
            "swiftbridge-sideload v0.3.0"
        );
        // Agreed to before, so not asked again.
        assert!(scene.asked.borrow().is_empty());
        scene.done();

        // An older helper must never be given a signing request, even offline.
        let github = silent();
        let scene = Scene {
            agreed: NOTICE,
            version: version("0.8.0"),
            ..Scene::new("behind-offline")
        };
        fs::write(scene.helper(), "swiftbridge-sideload v0.7.0").unwrap();
        let err = scene.ready(&github.source).unwrap_err();
        assert!(err.to_string().contains("Nothing was signed"));
        assert_eq!(
            fs::read_to_string(scene.helper()).unwrap(),
            "swiftbridge-sideload v0.7.0"
        );
        let github = stand(|base| published_with_helper(base, &["v0.8.0"]));
        assert_eq!(
            scene.ready(&github.source).unwrap(),
            Ready::Go(scene.helper())
        );
        assert_eq!(
            fs::read_to_string(scene.helper()).unwrap(),
            "swiftbridge-sideload v0.8.0"
        );
        scene.done();
    }

    #[test]
    fn a_version_without_a_helper_says_so() {
        // Published, but before the helper existed.
        let github = stand(|base| published(base, &["v0.3.0"]));
        let scene = Scene {
            typed: Some("yes"),
            ..Scene::new("no-helper")
        };
        let before = contents(&scene.dir);
        let err = scene.ready(&github.source).unwrap_err();
        assert!(
            err.to_string()
                .contains("published without the sideload helper"),
            "{err:#}"
        );
        assert_eq!(contents(&scene.dir), before);
        scene.done();

        // Not published at all.
        let github = stand(|base| published_with_helper(base, &["v0.4.0"]));
        let scene = Scene {
            typed: Some("yes"),
            ..Scene::new("unpublished")
        };
        let err = scene.ready(&github.source).unwrap_err();
        assert!(
            err.to_string().contains("not among the published versions"),
            "{err:#}"
        );
        assert!(!scene.helper().exists());
        scene.done();
    }

    #[test]
    fn a_matching_version_alone_does_not_confirm_signing_support() {
        assert!(parse_protocol("swiftbridge-sideload 0.7.0").is_none());
        assert!(parse_protocol("swiftbridge-sideload signing-v2 0.7.0").is_none());
        assert_eq!(
            parse_protocol("swiftbridge-sideload signing-v1 0.7.0\r\n"),
            Some(version("0.7.0"))
        );
    }

    #[test]
    fn a_helper_built_from_source_is_used_and_nothing_is_downloaded() {
        let github = silent();
        let scene = Scene {
            typed: Some("yes"),
            from_source: true,
            ..Scene::new("local")
        };
        let built = scene.dir.join("built-by-hand.bin");
        fs::write(&built, "my own build").unwrap();
        let mut scene = Scene {
            local: Some(built.clone()),
            installed_reports: Some(version("0.3.0")),
            ..scene
        };

        assert_eq!(scene.ready(&github.source).unwrap(), Ready::Go(built));
        // Building it oneself does not replace hearing what it does.
        assert_eq!(*scene.asked.borrow(), [question(Why::Use)]);
        assert_eq!(scene.remembered.get(), Some(NOTICE));
        assert!(!scene.helper().exists());
        scene.agreed = NOTICE;
        scene.installed_reports = None;
        assert!(scene.ready(&github.source).is_err());
        assert_eq!(
            fs::read_to_string(scene.local.as_ref().unwrap()).unwrap(),
            "my own build"
        );
        scene.done();

        let scene = Scene {
            local: Some(PathBuf::from("nowhere.bin")),
            ..Scene::new("local-missing")
        };
        let err = scene.ready(&github.source).unwrap_err();
        assert!(err.to_string().contains(LOCAL), "{err:#}");
        scene.done();
    }

    #[test]
    fn a_copy_built_from_source_is_pointed_at_the_variable() {
        let github = silent();
        let scene = Scene {
            from_source: true,
            ..Scene::new("from-source")
        };
        let err = scene.ready(&github.source).unwrap_err();
        assert!(err.to_string().contains("built from source"), "{err:#}");
        assert!(ui::plain(&err).contains(LOCAL));
        assert!(scene.asked.borrow().is_empty());
        scene.done();
    }

    #[test]
    fn removal_takes_the_helper_and_the_consent_away() {
        let dir = installed("install-remove");
        let helper = dir.join("swiftbridge-sideload.bin");
        fs::write(&helper, "the helper").unwrap();
        fs::write(
            dir.join("swiftbridge-sideload.bin.old-7"),
            "left by an update",
        )
        .unwrap();
        let cleared_with = RefCell::new(None);
        let forgotten = Cell::new(false);

        let removed = remove_in(
            &dir,
            "swiftbridge-sideload.bin",
            None,
            &|| true,
            &|tool| {
                // The helper clears its own secrets, so it is still there.
                assert!(tool.is_file());
                *cleared_with.borrow_mut() = Some(tool.to_path_buf());
                true
            },
            &|| forgotten.set(true),
        );
        assert_eq!(
            removed,
            Removed {
                helper: true,
                secrets: Secrets::Cleared
            }
        );
        assert_eq!(*cleared_with.borrow(), Some(helper));
        assert!(forgotten.get());
        assert_eq!(
            contents(&dir),
            pairs(&[
                ("sb.bin", "sb old"),
                ("settings.json", "mine"),
                ("swiftbridge.bin", "swiftbridge old")
            ])
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn removal_leaves_the_secrets_when_the_user_says_so() {
        let dir = installed("install-remove-keep");
        fs::write(dir.join("swiftbridge-sideload.bin"), "the helper").unwrap();
        let forgotten = Cell::new(false);

        let removed = remove_in(
            &dir,
            "swiftbridge-sideload.bin",
            None,
            &|| false,
            &|_| panic!("nothing was to be cleared"),
            &|| forgotten.set(true),
        );
        assert_eq!(
            removed,
            Removed {
                helper: true,
                secrets: Secrets::Kept
            }
        );
        assert!(forgotten.get());
        assert!(!dir.join("swiftbridge-sideload.bin").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn removal_without_a_helper_still_forgets_the_consent() {
        let dir = installed("install-remove-none");
        let before = contents(&dir);
        let forgotten = Cell::new(false);

        let removed = remove_in(
            &dir,
            "swiftbridge-sideload.bin",
            None,
            &|| panic!("there is nothing to offer"),
            &|_| panic!("there is nothing to clear with"),
            &|| forgotten.set(true),
        );
        assert_eq!(
            removed,
            Removed {
                helper: false,
                secrets: Secrets::NoHelper
            }
        );
        assert!(forgotten.get());
        assert_eq!(contents(&dir), before);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn removal_leaves_a_helper_built_from_source_where_it_is() {
        let dir = installed("install-remove-local");
        let built = dir.join("built-by-hand.bin");
        fs::write(&built, "my own build").unwrap();

        let removed = remove_in(
            &dir,
            "swiftbridge-sideload.bin",
            Some(&built),
            &|| true,
            &|_| true,
            &|| {},
        );
        assert_eq!(
            removed,
            Removed {
                helper: false,
                secrets: Secrets::Cleared
            }
        );
        assert!(built.is_file());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_newest_ipa_a_build_brought_back_is_taken() {
        let dir = installed("install-ipa");
        let builds = dir.join(".swiftbridge").join("builds");
        for (number, files) in [
            ("7", vec!["Demo.ipa", "screenshot.png"]),
            ("12", vec!["Demo.ipa"]),
            ("31", vec!["screenshot.png"]),
        ] {
            fs::create_dir_all(builds.join(number)).unwrap();
            for file in files {
                fs::write(builds.join(number).join(file), number).unwrap();
            }
        }
        // Build 31 is newer but made no .ipa; 12 comes after 7 as a number.
        assert_eq!(
            newest_ipa(&dir),
            Some((12, builds.join("12").join("Demo.ipa")))
        );
        assert_eq!(
            pick_ipa(&dir, None).unwrap(),
            builds.join("12").join("Demo.ipa")
        );

        // A file that is named is the one that is taken.
        let named = builds.join("7").join("Demo.ipa");
        assert_eq!(pick_ipa(&dir, Some(&named)).unwrap(), named);
        let err = pick_ipa(&dir, Some(&builds.join("7").join("screenshot.png"))).unwrap_err();
        assert!(err.to_string().contains("is not an .ipa"), "{err:#}");
        let err = pick_ipa(&dir, Some(&dir.join("Missing.ipa"))).unwrap_err();
        assert!(err.to_string().contains("There is no file at"), "{err:#}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn with_no_ipa_it_says_how_to_get_one() {
        let dir = installed("install-no-ipa");
        let err = pick_ipa(&dir, None).unwrap_err();
        assert!(err.to_string().contains("no .ipa to install"), "{err:#}");
        assert!(ui::plain(&err).contains("swiftbridge build --ipa"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn each_method_has_its_own_consent_and_manual_signing_has_no_login_prompt() {
        let mut memory = memory::Memory::default();
        *Signing::Manual.agreement(&mut memory) = NOTICE;
        assert_eq!(*Signing::Automatic.agreement(&mut memory), 0);
        assert_eq!(memory.developer_notice, NOTICE);
        let text = notice(Signing::Manual, Why::Download, "https://example.test").join("\n");
        for needed in [
            ".p12",
            ".mobileprovision",
            "Credential Manager",
            "LGPL 2.1",
            "on this PC",
        ] {
            assert!(text.contains(needed));
        }
        assert!(!text.contains("example.test"));
        assert!(!text.contains("asks for your Apple ID"));
        assert!(
            text.lines().all(|line| line.chars().count() <= 76),
            "{text}"
        );
    }

    #[test]
    fn the_helper_is_told_exactly_which_method_to_use() {
        let args = InstallArgs {
            ipa: None,
            method: None,
            udid: Some("phone".to_string()),
            anisette: Some("server".to_string()),
            verbose: false,
            remove: false,
        };
        let command =
            |method| helper_command(Path::new("helper"), Path::new("My App.ipa"), method, &args);
        assert!(command(Signing::Manual).get_args().eq([
            "install",
            "My App.ipa",
            "--manual",
            "--udid",
            "phone",
        ]));
        assert!(command(Signing::Automatic).get_args().eq([
            "install",
            "My App.ipa",
            "--automatic",
            "--udid",
            "phone",
            "--anisette",
            "server",
        ]));
        assert!(command(Signing::Personal).get_args().eq([
            "install",
            "My App.ipa",
            "--personal",
            "--udid",
            "phone",
            "--anisette",
            "server",
        ]));
    }

    #[test]
    fn the_warnings_say_everything_there_is_to_know() {
        let text = notice(Signing::Automatic, Why::Download, "https://example.test").join("\n");
        for needed in [
            "not part of",
            "unofficial",
            "undocumented",
            "Xcode",
            "third-party (anisette)",
            "https://example.test",
            "your IP address",
            "does not see",
            "personal team or a paid team",
            "team you confirm",
            "bundle ID",
            "development device",
            "development certificate",
            "app ID",
            "7 days",
            "3 such apps",
            "About 13 MB",
            "LGPL 2.1",
            "apple-codesign-quick",
            "--remove",
            "SwiftBridge does not see them",
        ] {
            assert!(
                text.contains(needed),
                "the warnings no longer mention `{needed}`"
            );
        }
        // Narrow enough for the narrowest terminal the menu draws in.
        assert!(
            text.lines().all(|line| line.chars().count() <= 76),
            "{text}"
        );
        assert!(question(Why::Download).contains("download"));
    }

    /// Someone who agreed did so to this text. When it changes, `NOTICE` has
    /// to go up, so that everyone is shown the new one and asked again.
    #[test]
    fn a_changed_warning_text_needs_a_new_number() {
        let mut text = String::new();
        for (heading, body) in WARNINGS.into_iter().chain(MANUAL_WARNINGS) {
            text.push_str(&format!("{heading}\n{body}\n"));
        }
        text.push_str(CREDENTIALS);
        let agreed_to = (NOTICE, update::sha256(text.as_bytes()));
        assert_eq!(
            agreed_to,
            (
                3,
                "124a33fd9b0e2efb0a2b1eebeb311e57651b624f599df565fec63a21310a8904".to_string()
            ),
            "the warning text changed: raise NOTICE, then put the new pair here"
        );
    }
}
