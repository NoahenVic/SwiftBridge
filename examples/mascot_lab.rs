//! Mascot lab: a playground for the SwiftBridge mascot.
//!
//! Try moods, animations and speeds here before they go into the CLI. It draws
//! with the same code the CLI uses, so what you see is what you would get.
//!
//! Run it with `cargo mascot`.

#[path = "../src/mascot.rs"]
mod mascot;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::{cursor, execute, terminal};
use mascot::{Actor, Mood, Rgb};
use std::io::{self, Write};
use std::time::{Duration, Instant};

const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";

/// Steps a real build goes through, shown one after another while "working".
const STEPS: [&str; 6] = [
    "Waiting for a macOS runner",
    "Generate Xcode project",
    "Compile",
    "Boot simulator",
    "Install and launch",
    "Capture screenshot",
];
const SECONDS_PER_STEP: f32 = 3.0;

/// How fast the text beside the mascot is typed in, in characters per second.
const TYPING_SPEED: f32 = 70.0;

struct Lab {
    actor: Actor,
    speed: f32,
    /// How many characters of the text beside the mascot are showing.
    typed: f32,
    /// Seconds since "working" was switched on.
    worked: f32,
    /// Seconds until the mascot flies back in after flying out.
    returning: Option<f32>,
}

impl Lab {
    fn new() -> Lab {
        Lab {
            actor: Actor::new(Mood::Calm),
            speed: 1.0,
            typed: 0.0,
            worked: 0.0,
            returning: None,
        }
    }

    fn set_mood(&mut self, mood: Mood) {
        if mood != self.actor.mood() {
            self.actor.set_mood(mood);
            // The text changes with the mood, so type the new text in.
            self.typed = 0.0;
        }
    }

    fn step_mood(&mut self, by: usize) {
        let at = Mood::ALL
            .iter()
            .position(|mood| *mood == self.actor.mood())
            .unwrap_or(0);
        self.set_mood(Mood::ALL[(at + by) % Mood::ALL.len()]);
    }

    fn toggle_working(&mut self) {
        let working = !self.actor.is_working();
        self.actor.set_working(working);
        self.worked = 0.0;
    }

    fn change_speed(&mut self, factor: f32) {
        self.speed = (self.speed * factor).clamp(0.125, 4.0);
    }

    fn advance(&mut self, seconds: f32) {
        let seconds = seconds * self.speed;
        self.actor.tick(seconds);
        self.typed += seconds * TYPING_SPEED;
        self.worked += seconds;

        // After a fly-out, bring the mascot back so the lab is never empty.
        if self.actor.is_gone() {
            let left = self.returning.unwrap_or(0.7) - seconds;
            if left <= 0.0 {
                self.actor.fly_in();
                self.returning = None;
            } else {
                self.returning = Some(left);
            }
        }
    }
}

/// Sample text for each mood: a headline and a detail line.
fn sample(mood: Mood) -> (&'static str, &'static str) {
    match mood {
        Mood::Calm => ("SwiftBridge", "Ready when you are"),
        Mood::Waiting => ("Waiting for a Mac", "Queued on GitHub Actions"),
        Mood::Success => ("Build succeeded", "MyApp is running in the simulator"),
        Mood::Failure => ("Build failed", "2 errors in ContentView.swift"),
    }
}

fn paint(text: &str, (r, g, b): Rgb) -> String {
    format!("\x1b[1;38;2;{r};{g};{b}m{text}{RESET}")
}

fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

fn screen(lab: &Lab) -> Vec<String> {
    let actor = &lab.actor;
    let accent = actor.accent();
    let mut lines = vec![
        String::new(),
        format!(
            "  {BOLD}SwiftBridge mascot lab{RESET}  {DIM}try moods and animations before they go into the CLI{RESET}"
        ),
        String::new(),
    ];

    // The mascot, with sample text typed in beside its second and third rows.
    let (headline, detail) = sample(actor.mood());
    let typed = lab.typed as usize;
    let headline: String = headline.chars().take(typed).collect();
    let detail: String = detail
        .chars()
        .take(typed.saturating_sub(headline.chars().count()))
        .collect();
    let text = [paint(&headline, accent), format!("{DIM}{detail}{RESET}")];
    for (row, art) in actor.lines(true).iter().enumerate() {
        match row.checked_sub(1).and_then(|i| text.get(i)) {
            Some(text) => lines.push(format!("    {art}    {text}")),
            None => lines.push(format!("    {art}")),
        }
    }
    lines.push(String::new());

    // The status line the CLI would show during a build.
    if actor.is_working() {
        let frames = actor.spinner_frames(true);
        let frame = &frames[(lab.worked / 0.08) as usize % frames.len()];
        let step = STEPS[(lab.worked / SECONDS_PER_STEP) as usize % STEPS.len()];
        let base = mascot::mix(accent, (200, 200, 200), 0.35);
        let label = mascot::shimmer_text(step, base, lab.worked / 1.6, true);
        lines.push(format!(
            "    {frame} {label} {DIM}{}s{RESET}",
            lab.worked as u32
        ));
    } else {
        lines.push(format!("    {DIM}press w to see it working{RESET}"));
    }
    lines.push(String::new());

    let moods: Vec<String> = Mood::ALL
        .iter()
        .enumerate()
        .map(|(i, mood)| {
            if *mood == actor.mood() {
                paint(&format!("{} {}", i + 1, mood.name()), accent)
            } else {
                format!("{DIM}{} {}{RESET}", i + 1, mood.name())
            }
        })
        .collect();
    lines.push(format!("  {BOLD}Mood{RESET}     {}", moods.join("   ")));
    lines.push(format!(
        "  {BOLD}Motion{RESET}   working {}   shimmer {}   breathing {}   clouds {}",
        on_off(actor.is_working()),
        on_off(actor.shimmer),
        on_off(actor.breathing),
        on_off(actor.clouds),
    ));
    lines.push(format!("  {BOLD}Speed{RESET}    {:.2}x", lab.speed));
    lines.push(String::new());

    let keys: [&[(&str, &str)]; 2] = [
        &[
            ("1-4 ← →", "mood"),
            ("r", "replay mood"),
            ("f", "fly in"),
            ("o", "fly out"),
            ("w", "working"),
        ],
        &[
            ("s", "shimmer"),
            ("b", "breathing"),
            ("c", "clouds"),
            ("- +", "speed"),
            ("q", "quit"),
        ],
    ];
    for row in keys {
        let row: Vec<String> = row
            .iter()
            .map(|(key, what)| format!("{BOLD}{key}{RESET} {DIM}{what}{RESET}"))
            .collect();
        lines.push(format!("  {}", row.join("   ")));
    }
    lines
}

fn draw(out: &mut impl Write, lab: &Lab) -> io::Result<()> {
    // Build the whole frame first and write it once, so it does not flicker.
    let mut frame = String::from("\x1b[H");
    for line in screen(lab) {
        frame.push_str(&line);
        frame.push_str("\x1b[K\r\n");
    }
    frame.push_str("\x1b[J");
    out.write_all(frame.as_bytes())?;
    out.flush()
}

fn run(out: &mut impl Write) -> io::Result<()> {
    let mut lab = Lab::new();
    let mut last = Instant::now();

    loop {
        let now = Instant::now();
        lab.advance((now - last).as_secs_f32());
        last = now;
        draw(out, &lab)?;

        if !event::poll(Duration::from_millis(33))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
            KeyCode::Char('q') | KeyCode::Esc => break,
            KeyCode::Char('1') => lab.set_mood(Mood::Calm),
            KeyCode::Char('2') => lab.set_mood(Mood::Waiting),
            KeyCode::Char('3') => lab.set_mood(Mood::Success),
            KeyCode::Char('4') => lab.set_mood(Mood::Failure),
            KeyCode::Right => lab.step_mood(1),
            KeyCode::Left => lab.step_mood(Mood::ALL.len() - 1),
            KeyCode::Char('r') | KeyCode::Enter => {
                lab.actor.replay();
                lab.typed = 0.0;
            }
            KeyCode::Char('f') => lab.actor.fly_in(),
            KeyCode::Char('o') => lab.actor.fly_out(),
            KeyCode::Char('w') => lab.toggle_working(),
            KeyCode::Char('s') => lab.actor.shimmer = !lab.actor.shimmer,
            KeyCode::Char('b') => lab.actor.breathing = !lab.actor.breathing,
            KeyCode::Char('c') => lab.actor.clouds = !lab.actor.clouds,
            KeyCode::Char('-') | KeyCode::Char('_') | KeyCode::Down => lab.change_speed(0.8),
            KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Up => lab.change_speed(1.25),
            _ => {}
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let mut out = io::stdout();
    terminal::enable_raw_mode()?;
    execute!(out, terminal::EnterAlternateScreen, cursor::Hide)?;

    let result = run(&mut out);

    // Always hand the terminal back as it was, even after an error.
    execute!(out, cursor::Show, terminal::LeaveAlternateScreen)?;
    terminal::disable_raw_mode()?;
    result
}
