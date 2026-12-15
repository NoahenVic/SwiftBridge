//! Command-line interface definition.

use clap::builder::styling::{AnsiColor, Effects, Styles};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

fn styles() -> Styles {
    Styles::styled()
        .header(AnsiColor::BrightBlue.on_default() | Effects::BOLD)
        .usage(AnsiColor::BrightBlue.on_default() | Effects::BOLD)
        .literal(AnsiColor::BrightCyan.on_default() | Effects::BOLD)
        .placeholder(AnsiColor::BrightBlack.on_default())
        .error(AnsiColor::BrightRed.on_default() | Effects::BOLD)
        .valid(AnsiColor::BrightGreen.on_default())
        .invalid(AnsiColor::BrightRed.on_default())
}

#[derive(Parser)]
#[command(
    name = "swiftbridge",
    version,
    about = "Build native iOS apps from Windows, on GitHub's macOS runners.",
    styles = styles(),
    disable_help_subcommand = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Create a new iOS app project
    Create(CreateArgs),
    /// Build on a macOS runner and fetch a simulator screenshot
    Build(BuildArgs),
    /// Open a live simulator you can see and touch (prototype)
    Sim(SimArgs),
    /// Choose the simulator this app runs on
    Device(DeviceArgs),
    /// Put an app on your own iPhone, over USB (an optional part, asks first)
    Install(InstallArgs),
    /// Upload to TestFlight or submit an existing build for App Store review
    Publish(PublishArgs),
    /// Check that this machine is ready
    Doctor,
    /// Install the newest version of SwiftBridge
    Update(UpdateArgs),
    /// Let an AI agent build and drive the simulator (an MCP server)
    Mcp,
}

#[derive(Args, Default)]
pub struct PublishArgs {
    #[command(subcommand)]
    pub action: Option<PublishAction>,
}

#[derive(Subcommand)]
pub enum PublishAction {
    /// Check the project and app icon offline without changing anything
    Check,
    /// Reuse an iSideload or project ID, or register a new ID and connect the app
    Setup,
    /// Show recent iOS builds and the App Store review state
    Status,
    /// Build a release on GitHub, sign it with Xcode and upload it to Apple
    Testflight {
        /// Override the suggested build number
        #[arg(long, value_name = "NUMBER")]
        build: Option<String>,
        /// Add the processed build to an existing internal TestFlight group
        #[arg(long, value_name = "NAME")]
        group: Option<String>,
    },
    /// Choose an uploaded build and submit it for review with manual release
    #[command(alias = "app-store")]
    Appstore {
        /// Select an existing build of this app version
        #[arg(long, value_name = "NUMBER")]
        build: Option<String>,
        /// Attach the build and stop before sending anything to App Review
        #[arg(long)]
        prepare_only: bool,
    },
    /// Request public release of an approved iOS version after confirmation
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Signing {
    #[value(alias = "auto")]
    Automatic,
    #[value(alias = "developer")]
    Manual,
    // Older local builds offered --method personal. Keep its free-team
    // restriction even when both kinds of team belong to the same Apple ID.
    #[value(hide = true)]
    Personal,
}

#[derive(Args)]
pub struct InstallArgs {
    /// The .ipa to install [default: the newest one a build brought back]
    #[arg(value_name = "APP.IPA")]
    pub ipa: Option<PathBuf>,

    /// Sign in and choose a team, or use local signing files [default: ask]
    #[arg(long, value_enum)]
    pub method: Option<Signing>,

    /// Which iPhone, when more than one is on a cable
    #[arg(long, value_name = "UDID")]
    pub udid: Option<String>,

    /// Use automatic signing with a different anisette server
    #[arg(long, value_name = "URL")]
    pub anisette: Option<String>,

    /// Show the signing library's own progress lines
    #[arg(long)]
    pub verbose: bool,

    /// Take the sideload helper away again, and forget that you agreed to it
    #[arg(long, conflicts_with_all = ["ipa", "method", "udid", "anisette", "verbose"])]
    pub remove: bool,
}

#[derive(Args)]
pub struct UpdateArgs {
    /// Only say whether a newer version is out
    #[arg(long)]
    pub check: bool,

    /// Take beta versions into account as well
    #[arg(long)]
    pub beta: bool,
}

#[derive(Args)]
pub struct DeviceArgs {
    /// Simulator to use, for example "iPhone 17 Pro" (chosen from a list when left out)
    pub name: Option<String>,

    /// Let the Mac pick its newest iPhone Pro
    #[arg(long)]
    pub auto: bool,
}

#[derive(Args, Default)]
pub struct SimArgs {
    /// Reopen this project's running viewer without starting a new session
    #[arg(long, exclusive = true)]
    pub resume: bool,

    /// Start a new session even if a matching viewer is running
    #[arg(long)]
    pub fresh: bool,

    /// Try a faster start on iPhone 17 Pro, iOS 26.5 (one macos-26 job, requires Xcode 26 compatibility)
    #[arg(long, conflicts_with = "device")]
    pub fast: bool,

    /// Longest a new session may stay open, in minutes (1 to 30, default 10)
    #[arg(long, value_name = "N")]
    pub minutes: Option<u32>,

    /// Simulator to run on, for example "iPhone 16 Pro"
    #[arg(long, value_name = "NAME")]
    pub device: Option<String>,

    /// Do not open the viewer in a browser
    #[arg(long)]
    pub no_open: bool,

    /// Do not rebuild the app in the session when your files change
    #[arg(long)]
    pub no_watch: bool,

    /// Stream smaller video at up to 30 fps on a limited connection
    #[arg(long)]
    pub low_bandwidth: bool,

    /// Measure video and visible changes in the color demo (local report)
    #[arg(long)]
    pub benchmark: bool,

    /// Open the session only once the simulator lists and pictures its
    /// screen quickly, which a small Mac takes a minute or two to get to.
    /// For a program that reads the screen; the MCP server asks for it
    #[arg(long)]
    pub settle: bool,

    /// Skip prompts; a missing GitHub repository is created as private
    #[arg(long, short = 'y')]
    pub yes: bool,
}

#[derive(Args)]
pub struct CreateArgs {
    /// App name, for example MyApp (asked for when left out)
    pub name: Option<String>,

    /// Bundle identifier [default: com.example.<NAME>]
    #[arg(long, value_name = "ID")]
    pub bundle_id: Option<String>,

    /// Folder to create the app's folder in [default: the current folder]
    #[arg(long, value_name = "FOLDER")]
    pub dir: Option<PathBuf>,

    /// What the app starts as [default: swiftui]
    #[arg(long, value_enum, value_name = "TEMPLATE")]
    pub template: Option<Template>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Template {
    /// One screen, ready for your own code
    Swiftui,
    /// A finished app about SwiftBridge: four tabs, its icon and its mascot
    Demo,
}

#[derive(Args)]
pub struct BuildArgs {
    /// Build the Release configuration instead of Debug
    #[arg(long)]
    pub release: bool,

    /// Simulator to run on, for example "iPhone 16 Pro"
    #[arg(long, value_name = "NAME")]
    pub device: Option<String>,

    /// Capture outer and inner screenshots on an iPhone Duo
    #[arg(long)]
    pub both_displays: bool,

    /// Also build for a real iPhone and bring back an unsigned .ipa, which
    /// a sideloading tool signs and installs
    #[arg(long)]
    pub ipa: bool,

    /// Do not open the screenshot when the build finishes
    #[arg(long)]
    pub no_open: bool,

    /// Skip prompts; a missing GitHub repository is created as private
    #[arg(long, short = 'y')]
    pub yes: bool,
}
