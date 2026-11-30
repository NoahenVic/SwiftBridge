//! Terminal styling: wordmark, status lines, spinners and panels.

use console::{measure_text_width, style};
use indicatif::{ProgressBar, ProgressStyle};
use std::fmt::{self, Display};
use std::time::Duration;

/// Swift orange, through pink, to purple.
const GRADIENT: [(u8, u8, u8); 3] = [(240, 81, 56), (255, 55, 95), (191, 90, 242)];

/// "SWIFT BRIDGE" as two rows of half-block glyphs, one entry per letter.
const WORDMARK: [(&str, &str); 11] = [
    ("█▀", "▄█"),
    ("█ █ █", "▀▄▀▄▀"),
    ("█", "█"),
    ("█▀▀", "█▀ "),
    ("▀█▀", " █ "),
    ("█▄▄", "█▄█"),
    ("█▀█", "█▀▄"),
    ("█", "█"),
    ("█▀▄", "█▄▀"),
    ("█▀▀", "█▄█"),
    ("█▀▀", "██▄"),
];

/// Index of the first letter of the second word, which gets a wider gap.
const SECOND_WORD: usize = 5;

fn gradient_at(position: f32) -> (u8, u8, u8) {
    let scaled = position.clamp(0.0, 1.0) * (GRADIENT.len() - 1) as f32;
    let index = (scaled.floor() as usize).min(GRADIENT.len() - 2);
    let blend = scaled - index as f32;
    let (from, to) = (GRADIENT[index], GRADIENT[index + 1]);
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * blend).round() as u8;
    (mix(from.0, to.0), mix(from.1, to.1), mix(from.2, to.2))
}

/// Colors `text` left to right with the brand gradient.
pub fn gradient(text: &str) -> String {
    if !console::colors_enabled() {
        return text.to_string();
    }
    let last = text.chars().count().saturating_sub(1).max(1) as f32;
    let mut out = String::with_capacity(text.len() * 12);
    for (i, ch) in text.chars().enumerate() {
        if ch == ' ' {
            out.push(ch);
            continue;
        }
        let (r, g, b) = gradient_at(i as f32 / last);
        out.push_str(&format!("\x1b[38;2;{r};{g};{b}m{ch}"));
    }
    out.push_str("\x1b[0m");
    out
}

pub fn banner() {
    let (mut top, mut bottom) = (String::new(), String::new());
    for (i, (upper, lower)) in WORDMARK.iter().enumerate() {
        if i > 0 {
            let gap = if i == SECOND_WORD { "   " } else { " " };
            top.push_str(gap);
            bottom.push_str(gap);
        }
        top.push_str(upper);
        bottom.push_str(lower);
    }
    println!();
    println!("  {}", gradient(&top));
    println!("  {}", gradient(&bottom));
    println!(
        "  {}",
        style(format!(
            "Build native iOS apps from Windows  ·  v{}",
            env!("CARGO_PKG_VERSION")
        ))
        .dim()
    );
    println!();
}

/// Shown when the CLI runs without a command.
pub fn overview() {
    println!(
        "  {}  swiftbridge {}",
        style("Usage").bold(),
        style("<command>").dim()
    );

    section("Commands");
    let commands = [
        ("create <name>", "Create a new SwiftUI app project"),
        ("build", "Build on a macOS runner and fetch a simulator screenshot"),
        ("doctor", "Check that this machine is ready"),
    ];
    for (name, about) in commands {
        let pad = " ".repeat(15usize.saturating_sub(name.len()));
        println!("    {}{pad}{about}", style(name).cyan().bold());
    }

    section("Get started");
    for line in ["swiftbridge create MyApp", "cd MyApp", "swiftbridge build"] {
        println!("    {}", code(line));
    }

    println!();
    println!(
        "  {}",
        style("Run `swiftbridge <command> --help` for options.").dim()
    );
    println!();
}

/// Heading printed at the start of a command.
pub fn title(command: &str, detail: &str) {
    println!();
    println!(
        "  {}  {}",
        gradient(&format!("◆ swiftbridge {command}")),
        style(detail).dim()
    );
}

pub fn section(name: &str) {
    println!();
    println!("  {}", style(name).bold());
}

pub fn ok(msg: impl Display) {
    println!("  {} {msg}", style("✓").green().bold());
}

pub fn warn(msg: impl Display) {
    println!("  {} {msg}", style("!").yellow().bold());
}

pub fn fail(msg: impl Display) {
    println!("  {} {msg}", style("✗").red().bold());
}

pub fn info(msg: impl Display) {
    println!("  {} {msg}", style("›").cyan().bold());
}

pub fn hint(msg: impl Display) {
    println!("    {}", style(msg).dim());
}

/// Styles a command the user can type.
pub fn code(text: &str) -> String {
    style(text).cyan().to_string()
}

/// One finished build step, aligned with its duration.
pub fn step(good: bool, name: &str, secs: Option<u64>) -> String {
    let mark = if good {
        style("✓").green().bold()
    } else {
        style("✗").red().bold()
    };
    let pad = " ".repeat(30usize.saturating_sub(measure_text_width(name)));
    let time = secs.map(duration).unwrap_or_default();
    format!("  {mark} {name}{pad} {}", style(time).dim())
}

pub fn duration(secs: u64) -> String {
    if secs >= 60 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

pub fn spinner(msg: impl Into<String>) -> ProgressBar {
    let bar = ProgressBar::new_spinner();
    bar.set_style(
        ProgressStyle::with_template("  {spinner:.magenta} {msg} {elapsed:.dim}")
            .expect("spinner template is valid")
            .tick_strings(&["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏", " "]),
    );
    bar.set_message(msg.into());
    bar.enable_steady_tick(Duration::from_millis(80));
    bar
}

#[derive(Clone, Copy)]
pub enum Tone {
    Good,
    Bad,
}

/// A rounded box with a title and aligned key/value rows.
pub fn panel(title: &str, rows: &[(&str, String)], tone: Tone) {
    let paint = |text: String| match tone {
        Tone::Good => style(text).green(),
        Tone::Bad => style(text).red(),
    };

    let key_width = rows
        .iter()
        .map(|(key, _)| measure_text_width(key))
        .max()
        .unwrap_or(0);
    let lines: Vec<String> = rows
        .iter()
        .map(|(key, value)| {
            let pad = " ".repeat(key_width - measure_text_width(key));
            format!("{}{pad}  {value}", style(key).dim())
        })
        .collect();

    let title_width = measure_text_width(title);
    let inner = lines
        .iter()
        .map(|line| measure_text_width(line))
        .max()
        .unwrap_or(0)
        .max(title_width + 2);
    let width = inner + 4;

    let fill = "─".repeat(width - title_width - 3);
    println!(
        "  {}{}{}",
        paint("╭─ ".to_string()),
        style(title).bold(),
        paint(format!(" {fill}╮"))
    );
    for line in &lines {
        let pad = " ".repeat(inner - measure_text_width(line));
        println!(
            "  {}  {line}{pad}  {}",
            paint("│".to_string()),
            paint("│".to_string())
        );
    }
    println!("  {}", paint(format!("╰{}╯", "─".repeat(width))));
}

/// An error that carries advice on how to fix it.
#[derive(Debug)]
pub struct Hinted {
    msg: String,
    hint: String,
}

impl Display for Hinted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Hinted {}

pub fn hinted(msg: impl Into<String>, hint: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(Hinted {
        msg: msg.into(),
        hint: hint.into(),
    })
}

pub fn error(err: &anyhow::Error) {
    eprintln!();
    eprintln!(
        "  {} {}",
        style("✗").red().bold(),
        style(err.to_string()).bold()
    );
    for cause in err.chain().skip(1) {
        eprintln!("    {}", style(cause.to_string()).dim());
    }
    if let Some(hinted) = err.chain().find_map(|cause| cause.downcast_ref::<Hinted>()) {
        for line in hinted.hint.lines() {
            eprintln!("    {}", style(line).dim());
        }
    }
    eprintln!();
}
