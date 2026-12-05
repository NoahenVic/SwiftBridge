//! Command-line interface definition.

use clap::builder::styling::{AnsiColor, Effects, Styles};
use clap::{Args, Parser, Subcommand, ValueEnum};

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
    /// Check that this machine is ready
    Doctor,
}

#[derive(Args)]
pub struct SimArgs {
    /// Longest the session may stay open, in minutes (1 to 30)
    #[arg(long, value_name = "N", default_value_t = 10)]
    pub minutes: u32,

    /// Simulator to run on, for example "iPhone 16 Pro"
    #[arg(long, value_name = "NAME")]
    pub device: Option<String>,

    /// Do not open the viewer in a browser
    #[arg(long)]
    pub no_open: bool,

    /// Do not rebuild the app in the session when your files change
    #[arg(long)]
    pub no_watch: bool,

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

    /// Project template
    #[arg(long, value_enum, default_value_t = Template::Swiftui)]
    pub template: Template,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Template {
    Swiftui,
}

#[derive(Args)]
pub struct BuildArgs {
    /// Build the Release configuration instead of Debug
    #[arg(long)]
    pub release: bool,

    /// Simulator to run on, for example "iPhone 16 Pro"
    #[arg(long, value_name = "NAME")]
    pub device: Option<String>,

    /// Do not open the screenshot when the build finishes
    #[arg(long)]
    pub no_open: bool,

    /// Skip prompts; a missing GitHub repository is created as private
    #[arg(long, short = 'y')]
    pub yes: bool,
}
