//! Terminal styling: wordmark, mascot banner, status lines, spinners and panels.

use crate::mascot::{self, Mood, Pose, Rgb};
use console::{measure_text_width, style, Style};
use dialoguer::theme::ColorfulTheme;
use indicatif::{ProgressBar, ProgressStyle};
use std::fmt::{self, Display};
use std::io::{IsTerminal, Write};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// The sky blues of the SwiftBridge icon, from deep to pale.
const GRADIENT: [(u8, u8, u8); 3] = [(0, 110, 240), (38, 170, 255), (120, 208, 255)];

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

/// Columns needed to show the mascot beside the wordmark.
pub const BANNER_WIDTH: usize = 72;

/// Extra lines to print if the user presses Ctrl+C right now.
static INTERRUPT_NOTE: Mutex<Option<String>> = Mutex::new(None);

/// True when a person is at the keyboard, so prompts can be shown.
pub fn is_interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

/// True when the output is a colour terminal wide enough for the mascot, and
/// animation has not been switched off.
pub fn can_animate() -> bool {
    let term = console::Term::stdout();
    console::colors_enabled()
        && term.is_term()
        && term.size().1 as usize >= BANNER_WIDTH
        && std::env::var_os("SWIFTBRIDGE_NO_ANIMATION").is_none()
}

pub fn set_interrupt_note(note: Option<String>) {
    if let Ok(mut slot) = INTERRUPT_NOTE.lock() {
        *slot = note;
    }
}

type Hook = Box<dyn Fn() + Send>;

/// Something to run if the user presses Ctrl+C right now, before exiting.
static INTERRUPT_HOOK: Mutex<Option<Hook>> = Mutex::new(None);

pub fn set_interrupt_hook(hook: Option<Hook>) {
    if let Ok(mut slot) = INTERRUPT_HOOK.lock() {
        *slot = hook;
    }
}

/// Makes Ctrl+C leave the terminal tidy: prompts and animations hide the
/// cursor, and without this it would stay hidden after an interruption.
pub fn install_interrupt_handler() {
    let _ = ctrlc::set_handler(|| {
        let _ = crossterm::terminal::disable_raw_mode();
        let _ = console::Term::stderr().show_cursor();
        eprintln!();
        eprintln!("  {}", style("Stopped.").dim());
        if let Ok(slot) = INTERRUPT_NOTE.lock() {
            if let Some(note) = slot.as_ref() {
                for line in note.lines() {
                    eprintln!("  {}", style(line).dim());
                }
            }
        }
        if let Ok(slot) = INTERRUPT_HOOK.lock() {
            if let Some(hook) = slot.as_ref() {
                hook();
            }
        }
        std::process::exit(130);
    });
}

/// The look shared by every prompt.
pub fn theme() -> ColorfulTheme {
    let mark = |text: &str| style(text.to_string()).for_stderr();
    ColorfulTheme {
        prompt_prefix: mark("  ?").cyan().bold(),
        prompt_suffix: mark("›").dim(),
        success_prefix: mark("  ✓").green().bold(),
        success_suffix: mark("·").dim(),
        error_prefix: mark("  ✗").red().bold(),
        active_item_prefix: mark("  ❯").cyan().bold(),
        inactive_item_prefix: mark("   "),
        active_item_style: Style::new().for_stderr().cyan().bold(),
        values_style: Style::new().for_stderr().cyan(),
        ..ColorfulTheme::default()
    }
}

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
    gradient_reveal(text, usize::MAX)
}

/// Like `gradient`, but shows only the first `visible` characters. Colours are
/// placed as if the whole text were there, so they stay put as it is revealed.
fn gradient_reveal(text: &str, visible: usize) -> String {
    if !console::colors_enabled() {
        return text.chars().take(visible).collect();
    }
    let last = text.chars().count().saturating_sub(1).max(1) as f32;
    let mut out = String::with_capacity(text.len() * 12);
    for (i, ch) in text.chars().enumerate().take(visible) {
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

/// Bold text in one of the mascot's colours.
pub fn accent(text: &str, (r, g, b): Rgb) -> String {
    if console::colors_enabled() {
        format!("\x1b[1;38;2;{r};{g};{b}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

/// Puts lines of text beside the mascot, starting at its second row.
pub fn beside(art: &[String], text: &[String]) -> Vec<String> {
    art.iter()
        .enumerate()
        .map(
            |(row, art)| match row.checked_sub(1).and_then(|i| text.get(i)) {
                Some(line) => format!("  {art}  {line}"),
                None => format!("  {art}"),
            },
        )
        .collect()
}

/// The wordmark and tagline, revealed left to right (`reveal` 0..1).
pub fn banner_text(reveal: f32) -> Vec<String> {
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
    let tagline = format!(
        "Build native iOS apps from Windows  ·  v{}",
        env!("CARGO_PKG_VERSION")
    );

    let shown = |text: &str| (text.chars().count() as f32 * reveal).ceil() as usize;
    let partial_tagline: String = tagline.chars().take(shown(&tagline)).collect();
    vec![
        gradient_reveal(&top, shown(&top)),
        gradient_reveal(&bottom, shown(&bottom)),
        style(partial_tagline).dim().to_string(),
    ]
}

/// The still banner: the mascot at rest beside the wordmark, or the wordmark
/// alone when the terminal is too narrow for both.
pub fn banner() {
    let term = console::Term::stdout();
    let fits = !term.is_term() || term.size().1 as usize >= BANNER_WIDTH;

    println!();
    if fits {
        let art = mascot::frame(Mood::Calm, Pose::REST, console::colors_enabled());
        for line in beside(&art, &banner_text(1.0)) {
            println!("{line}");
        }
    } else {
        for line in banner_text(1.0) {
            println!("  {line}");
        }
    }
    println!();
}

/// A block of lines at the end of the output that is redrawn in place, which
/// is what lets the mascot move.
#[derive(Default)]
pub struct Region {
    drawn: usize,
}

impl Region {
    /// Replaces the block with `lines`. Anything in `above` is printed first
    /// and stays on screen, pushing the block down.
    pub fn paint(&mut self, above: &[String], lines: &[String]) {
        // A line that wraps would throw off the count of rows to redraw.
        let width = (console::Term::stdout().size().1 as usize).saturating_sub(1);

        // Build the whole frame and write it once, so it does not flicker.
        let mut frame = String::new();
        if self.drawn > 0 {
            frame.push_str(&format!("\x1b[{}A", self.drawn));
        }
        for line in above.iter().chain(lines) {
            frame.push('\r');
            frame.push_str(&console::truncate_str(line, width, "…"));
            frame.push_str("\x1b[K\r\n");
        }
        frame.push_str("\x1b[J");

        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(frame.as_bytes());
        let _ = stdout.flush();
        self.drawn = lines.len();
    }

    /// Removes the block from the screen.
    pub fn erase(&mut self) {
        self.paint(&[], &[]);
    }
}

/// Shown when the CLI runs without a command and nobody is at the keyboard.
pub fn overview() {
    println!(
        "  {}  swiftbridge {}   {}",
        style("Usage").bold(),
        style("<command>").dim(),
        style("or the short name: sb <command>").dim()
    );

    section("Commands");
    let commands = [
        ("(no command)", "Open the interactive menu"),
        ("create [name]", "Create a new SwiftUI app project"),
        (
            "build",
            "Build on a macOS runner and fetch a simulator screenshot",
        ),
        (
            "sim",
            "Open a live simulator you can see and touch (prototype)",
        ),
        ("device [name]", "Choose the simulator this app runs on"),
        (
            "install [ipa]",
            "Put an app on your own iPhone, over USB (optional part)",
        ),
        (
            "publish",
            "Upload to TestFlight or submit for App Store review",
        ),
        ("doctor", "Check that this machine is ready"),
        ("update", "Install the newest version of SwiftBridge"),
        ("mcp", "Let an AI agent build and drive the simulator"),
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
    println!("{}", ok_line(msg));
}

pub fn warn(msg: impl Display) {
    println!("  {} {msg}", style("!").yellow().bold());
}

pub fn fail(msg: impl Display) {
    println!("{}", fail_line(msg));
}

pub fn info(msg: impl Display) {
    println!("{}", info_line(msg));
}

pub fn hint(msg: impl Display) {
    println!("    {}", style(msg).dim());
}

pub fn ok_line(msg: impl Display) -> String {
    format!("  {} {msg}", style("✓").green().bold())
}

pub fn fail_line(msg: impl Display) -> String {
    format!("  {} {msg}", style("✗").red().bold())
}

pub fn info_line(msg: impl Display) -> String {
    format!("  {} {msg}", style("›").cyan().bold())
}

/// Styles a command the user can type.
pub fn code(text: &str) -> String {
    style(text).cyan().to_string()
}

/// Starts the line that names a step in progress.
pub const DOING: &str = "…";

/// The step that is going on now, for output that has no status line.
pub fn doing(name: &str) -> String {
    format!("  {} {name}", style(DOING).dim())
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

/// A one-line spinner for short waits: a small contrail climbing past.
pub fn spinner(msg: impl Into<String>) -> ProgressBar {
    // Spinners draw on stderr, so that is the stream whose colour support counts.
    static FRAMES: OnceLock<Vec<String>> = OnceLock::new();
    let frames = FRAMES.get_or_init(|| {
        let mut frames = mascot::spinner_frames(Mood::Calm, console::colors_enabled_stderr());
        // indicatif shows the last frame once a spinner has finished.
        frames.push(" ".repeat(mascot::SPINNER_CELLS));
        frames
    });
    let frames: Vec<&str> = frames.iter().map(String::as_str).collect();

    let bar = ProgressBar::new_spinner();
    bar.set_style(
        ProgressStyle::with_template("  {spinner} {msg} {elapsed:.dim}")
            .expect("spinner template is valid")
            .tick_strings(&frames),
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

/// A failure the command has already explained on screen. It still makes the
/// program exit with an error code, but nothing more is printed for it.
#[derive(Debug)]
pub struct Reported;

impl Display for Reported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the command failed")
    }
}

impl std::error::Error for Reported {}

pub fn reported() -> anyhow::Error {
    anyhow::Error::new(Reported)
}

/// An error as plain text: what went wrong, why, and any advice it carries.
pub fn plain(err: &anyhow::Error) -> String {
    let mut lines = vec![err.to_string()];
    lines.extend(err.chain().skip(1).map(|cause| cause.to_string()));
    if let Some(hinted) = err.chain().find_map(|cause| cause.downcast_ref::<Hinted>()) {
        lines.extend(hinted.hint.lines().map(str::to_string));
    }
    lines.join("\n")
}

pub fn error(err: &anyhow::Error) {
    if err.chain().any(|cause| cause.is::<Reported>()) {
        return;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spinner_accepts_coloured_mascot_frames() {
        console::set_colors_enabled_stderr(true);
        let bar = spinner("working");
        for _ in 0..40 {
            bar.tick();
        }
        bar.finish_and_clear();
    }

    #[test]
    fn banner_text_is_revealed_and_fits_beside_the_mascot() {
        let width = |reveal: f32| -> usize {
            let art = mascot::frame(Mood::Calm, Pose::REST, false);
            beside(&art, &banner_text(reveal))
                .iter()
                .map(|line| measure_text_width(line))
                .max()
                .unwrap_or(0)
        };
        assert!(width(0.2) < width(0.6));
        assert!(width(0.6) < width(1.0));
        assert!(width(1.0) <= BANNER_WIDTH);
    }

    #[test]
    fn a_reported_error_prints_nothing_more() {
        assert!(reported().chain().any(|cause| cause.is::<Reported>()));
        assert!(!hinted("a", "b").chain().any(|cause| cause.is::<Reported>()));
    }
}
