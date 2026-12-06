//! The mascot in action: beside a status line while something is running, and
//! reacting when it succeeds or fails.

use crate::mascot::{self, Actor, Mood, Rgb};
use crate::ui::{self, Region};
use console::style;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const FRAME: Duration = Duration::from_millis(40);

/// Characters per second at which result text is typed in.
const TYPING_SPEED: f32 = 70.0;

/// A reaction is cut short after this long, whatever state it is in.
const LONGEST_REACTION: Duration = Duration::from_secs(5);

/// The mascot working beside a status line, redrawn by a background thread so
/// it keeps moving while the caller waits on the network.
///
/// When the output cannot be animated (piped, no colour, too narrow) it shows
/// nothing while running, and plain lines pass straight through.
pub struct Live {
    running: Option<Running>,
}

struct Running {
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

struct Shared {
    actor: Actor,
    message: String,
    started: Instant,
    /// Lines waiting to be printed above the mascot.
    above: Vec<String>,
    region: Region,
}

impl Shared {
    fn paint(&mut self) {
        let elapsed = self.started.elapsed().as_secs_f32();
        // A band of light keeps sweeping over the message while it works.
        let base = mascot::mix(self.actor.accent(), (200, 200, 200), 0.35);
        let text = [
            mascot::shimmer_text(&self.message, base, elapsed / 1.6, true),
            style(ui::duration(elapsed as u64)).dim().to_string(),
        ];
        let mut lines = vec![String::new()];
        lines.extend(ui::beside(&self.actor.lines(true), &text));

        let above = std::mem::take(&mut self.above);
        self.region.paint(&above, &lines);
    }
}

impl Live {
    pub fn start(message: &str, mood: Mood) -> Live {
        if !ui::can_animate() {
            return Live { running: None };
        }
        let mut actor = Actor::new(mood);
        actor.clouds = false;
        actor.set_working(true);

        let shared = Arc::new(Mutex::new(Shared {
            actor,
            message: message.to_string(),
            started: Instant::now(),
            above: Vec::new(),
            region: Region::default(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let _ = console::Term::stdout().hide_cursor();

        let thread = {
            let (shared, stop) = (Arc::clone(&shared), Arc::clone(&stop));
            thread::spawn(move || {
                let mut last = Instant::now();
                while !stop.load(Ordering::Relaxed) {
                    if let Ok(mut shared) = shared.lock() {
                        let now = Instant::now();
                        shared.actor.tick((now - last).as_secs_f32());
                        last = now;
                        shared.paint();
                    }
                    thread::sleep(FRAME);
                }
            })
        };
        Live {
            running: Some(Running {
                shared,
                stop,
                thread,
            }),
        }
    }

    fn with(&self, change: impl FnOnce(&mut Shared)) {
        if let Some(running) = &self.running {
            if let Ok(mut shared) = running.shared.lock() {
                change(&mut shared);
            }
        }
    }

    /// Whether there is a status line that shows what is going on.
    pub fn animated(&self) -> bool {
        self.running.is_some()
    }

    pub fn set_message(&self, message: &str) {
        self.with(|shared| {
            if shared.message != message {
                shared.message = message.to_string();
            }
        });
    }

    /// Changes the mascot's mood; it blends across.
    pub fn set_mood(&self, mood: Mood) {
        self.with(|shared| shared.actor.set_mood(mood));
    }

    /// Prints a line that stays on screen, above the mascot.
    pub fn println(&self, line: impl Into<String>) {
        let line = line.into();
        if self.running.is_some() {
            self.with(|shared| shared.above.push(line));
        } else {
            println!("{line}");
        }
    }

    /// Stops the background thread and hands back what it was drawing.
    fn halt(self) -> Option<Shared> {
        let running = self.running?;
        running.stop.store(true, Ordering::Relaxed);
        let _ = running.thread.join();
        Arc::try_unwrap(running.shared).ok()?.into_inner().ok()
    }

    /// Removes the mascot, keeping any lines printed above it.
    pub fn clear(self) {
        if let Some(mut shared) = self.halt() {
            let above = std::mem::take(&mut shared.above);
            shared.region.paint(&above, &[]);
            let _ = console::Term::stdout().show_cursor();
        }
    }

    /// Ends with the mascot reacting in `mood`, and leaves it on screen beside
    /// the headline and detail.
    pub fn finish(self, mood: Mood, headline: &str, detail: &str) {
        match self.halt() {
            Some(mut shared) => {
                let above = std::mem::take(&mut shared.above);
                play(
                    &mut shared.actor,
                    &mut shared.region,
                    above,
                    mood,
                    headline,
                    detail,
                );
                let _ = console::Term::stdout().show_cursor();
            }
            None => plain(mood, headline, detail),
        }
    }
}

/// Shows the mascot reacting in `mood` beside a headline and detail, for a
/// result that had no live status before it.
pub fn react(mood: Mood, headline: &str, detail: &str) {
    if !ui::can_animate() {
        return plain(mood, headline, detail);
    }
    let term = console::Term::stdout();
    let _ = term.hide_cursor();
    let mut actor = Actor::resting(Mood::Calm);
    actor.clouds = false;
    play(
        &mut actor,
        &mut Region::default(),
        Vec::new(),
        mood,
        headline,
        detail,
    );
    let _ = term.show_cursor();
}

/// Runs a change of mood to its end, typing the text in beside the mascot,
/// then leaves a still picture behind.
fn play(
    actor: &mut Actor,
    region: &mut Region,
    mut above: Vec<String>,
    mood: Mood,
    headline: &str,
    detail: &str,
) {
    actor.set_working(false);
    actor.set_mood(mood);

    let letters = headline.chars().count() + detail.chars().count();
    let began = Instant::now();
    let mut last = began;
    loop {
        let now = Instant::now();
        actor.tick((now - last).as_secs_f32());
        last = now;

        let typed = (began.elapsed().as_secs_f32() * TYPING_SPEED) as usize;
        let lines = result(&actor.lines(true), actor.accent(), headline, detail, typed);
        region.paint(&above, &lines);
        above.clear();

        let done = !actor.is_busy() && typed >= letters;
        if done || began.elapsed() > LONGEST_REACTION {
            break;
        }
        thread::sleep(Duration::from_millis(33));
    }
    let lines = result(
        &actor.still(true),
        mood.accent(),
        headline,
        detail,
        usize::MAX,
    );
    region.paint(&[], &lines);
}

/// The mascot with the first `typed` characters of the result text beside it.
fn result(art: &[String], color: Rgb, headline: &str, detail: &str, typed: usize) -> Vec<String> {
    let shown_headline: String = headline.chars().take(typed).collect();
    let shown_detail: String = detail
        .chars()
        .take(typed.saturating_sub(headline.chars().count()))
        .collect();
    let text = [
        ui::accent(&shown_headline, color),
        style(shown_detail).dim().to_string(),
    ];
    let mut lines = vec![String::new()];
    lines.extend(ui::beside(art, &text));
    lines
}

/// The result as one plain line, for output that cannot be animated.
fn plain(mood: Mood, headline: &str, detail: &str) {
    let line = format!("{}  {}", style(headline).bold(), style(detail).dim());
    println!();
    match mood {
        Mood::Success => ui::ok(line),
        Mood::Failure => ui::fail(line),
        Mood::Calm | Mood::Waiting => ui::info(line),
    }
}
