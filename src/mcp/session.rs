//! A live simulator session, as the server holds it.
//!
//! The session itself is `swiftbridge sim`, run beside the server. That
//! command keeps the session's token and serves the viewer on this machine;
//! everything here goes through that viewer's address, exactly as the page in
//! the browser does. So the server never holds the token either.

use super::job::Job;
use super::picture::Picture;
use crate::commands::build;
use crate::commands::sim::{self, Ask, Rebuilt, Reply};
use crate::{proc, ui};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;

/// How often the Mac is asked how it is. It ends a session that nobody has
/// asked anything for three minutes, and an agent can think for longer.
const KEEP_ALIVE: Duration = Duration::from_secs(40);
/// The longest a fresh picture of the screen is waited for.
const PICTURE_LIMIT: Duration = Duration::from_secs(25);
/// The longest `swiftbridge sim` is given to end the session by itself.
const STOP_LIMIT: Duration = Duration::from_secs(45);
/// The most text the simulator takes in one go.
const TEXT_AT_ONCE: usize = 200;
/// The largest reply read from the viewer; a picture is far smaller.
const MAX_REPLY: u64 = 16 * 1024 * 1024;
/// How long an open session is held back for the simulator to start
/// describing its screen. Measured on 3-core Macs: 7 to 37 seconds, and once
/// three minutes.
const WAKE_LIMIT: Duration = Duration::from_secs(40);
/// Time a rebuilt app is given to start before its screen is asked about.
const LAUNCH: Duration = Duration::from_millis(2500);
/// The longest a rebuilt app is waited for to show something.
const APP_SHOWS: Duration = Duration::from_secs(12);
/// For how long something that changes nothing is asked again when the Mac
/// does not answer, and how long is waited in between. The first answer of
/// a Mac that is out of reach can itself take 25 seconds; then it is not
/// asked again.
const READ_PATIENCE: Duration = Duration::from_secs(12);
const READ_PAUSE: Duration = Duration::from_secs(2);
/// The longest macOS's report of a crash is waited for, once the app is
/// known to have stopped.
const CRASH_REPORT: Duration = Duration::from_secs(8);
/// How many lines of what the app printed are passed on with the news that
/// it stopped right after it was started.
const STOPPED_LINES: usize = 20;
/// The longest a line of what the app printed is passed on as, in characters.
const LONGEST_LINE: usize = 400;
/// What the Mac hands out of what the app printed: the end of it, of this
/// many bytes at most.
const MOST_KEPT: usize = 60_000;
/// What the session is doing between opening and being handed out.
const WAKING: &str = "Get ready to name what is on the screen";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// Waiting for a Mac, or building the app on it.
    Starting,
    /// The simulator can be seen and touched.
    Live,
    Ended,
}

pub struct Session {
    dir: PathBuf,
    job: Job,
    source: OnceLock<Option<build::LiveSource>>,
    screen: OnceLock<Screen>,
    /// Whether the open session has been made ready for use.
    ready: AtomicBool,
    rebuild: Mutex<Rebuild>,
}

/// Where a rebuild inside the session stands.
enum Rebuild {
    Never,
    Running {
        since: Instant,
        doing: String,
    },
    /// Done, with what the app left behind when it stopped right after it
    /// was started.
    Done(Rebuilt, Option<Box<AppLog>>),
    Failed(String),
}

/// How the last rebuild went, in words.
pub struct Report {
    pub text: String,
    pub failed: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Rebuild {
    /// How the rebuild went or is going, in words. Nothing when there has
    /// not been one.
    fn report(&self) -> Option<Report> {
        let (text, failed) = match self {
            Rebuild::Never => return None,
            Rebuild::Running { since, doing } => (
                format!(
                    "The app is being rebuilt ({}, {} so far).",
                    doing.replace("  ·  ", ": "),
                    ui::duration(since.elapsed().as_secs())
                ),
                false,
            ),
            Rebuild::Done(rebuilt, Some(left)) if rebuilt.errors.is_empty() => (
                format!(
                    "{}, but the app stopped right after it was started ({}).\n{}",
                    if rebuilt.built { "The change built" } else { "The app was started again" },
                    rebuilt.what(),
                    left.describe(STOPPED_LINES, None)
                ),
                true,
            ),
            Rebuild::Done(rebuilt, _) if rebuilt.errors.is_empty() && rebuilt.restarted => (
                format!(
                    "No files had changed. The app had stopped, and was started again ({}@{}).",
                    rebuilt.branch, rebuilt.sha
                ),
                false,
            ),
            Rebuild::Done(rebuilt, _) if rebuilt.errors.is_empty() && !rebuilt.built => (
                format!(
                    "No files had changed. The simulator runs {}@{}.",
                    rebuilt.branch, rebuilt.sha
                ),
                false,
            ),
            Rebuild::Done(rebuilt, _) if rebuilt.errors.is_empty() => (
                format!(
                    "The app was rebuilt and started again in {}: {} to send the change, {} for the Mac \
                     to build and start it ({}).",
                    ui::duration(rebuilt.seconds),
                    ui::duration(rebuilt.sending),
                    ui::duration(rebuilt.seconds.saturating_sub(rebuilt.sending)),
                    rebuilt.what()
                ),
                false,
            ),
            // Not the code's doing, so not called a change that did not
            // build: an agent that reads that goes looking for a mistake
            // in what it wrote, and there is none to find.
            Rebuild::Done(rebuilt, _) if rebuilt.mac => (
                format!(
                    "The Mac could not rebuild the app, and that is not the change's doing ({}). The change \
                     is pushed, and the app from before is still running. Call sim_reload again to have it \
                     built.\n{}",
                    rebuilt.what(),
                    indented(&rebuilt.errors)
                ),
                true,
            ),
            Rebuild::Done(rebuilt, _) => (
                format!(
                    "The change did not build ({}). The app from before is still running.\n{}",
                    rebuilt.what(),
                    indented(&rebuilt.errors)
                ),
                true,
            ),
            Rebuild::Failed(why) => (format!("The simulator could not be updated: {why}"), true),
        };
        Some(Report { text, failed })
    }
}

impl Session {
    /// Starts `swiftbridge sim` with `args` for the project in `dir`.
    pub fn start(program: &Path, dir: &Path, args: &[String]) -> Result<Arc<Session>> {
        let session = Arc::new(Session {
            dir: dir.to_path_buf(),
            job: Job::start(program, dir, args)?,
            source: OnceLock::new(),
            screen: OnceLock::new(),
            ready: AtomicBool::new(false),
            rebuild: Mutex::new(Rebuild::Never),
        });
        let attending = Arc::clone(&session);
        thread::spawn(move || attending.attend());
        Ok(session)
    }

    /// Waits for the session to open, then keeps it from being closed for
    /// lack of interest.
    fn attend(&self) {
        while self.job.running() && self.screen.get().is_none() {
            let lines = self.job.lines();
            // The CLI may have just created the repository. Record the
            // destination as soon as the first sync names its branch.
            if self.source.get().is_none() {
                if let Some(branch) = lines.iter().find_map(|line| branch_in(line)) {
                    let _ = self
                        .source
                        .set(build::LiveSource::new(&self.dir, branch).ok());
                }
            }
            if let Some(address) = lines.iter().find_map(|line| sim::viewer_in(line)) {
                let _ = self.screen.set(Screen::new(address));
            }
            thread::sleep(Duration::from_millis(200));
        }
        let Some(screen) = self.screen.get() else {
            return;
        };
        // The device describes its screen only after somebody has asked for
        // it, and takes some seconds to start, in which a small Mac is too
        // busy to take a picture. So it is asked now, and the session is
        // handed out when it has started or has been given long enough: then
        // the first picture and the first sim_elements both find it ready.
        let began = Instant::now();
        while self.job.running() && began.elapsed() < WAKE_LIMIT {
            match screen.get("elements") {
                // It has started, or this session cannot say at all.
                Ok(reply) if matches!(reply.status, 200 | 404 | 502) => break,
                // Not yet, or the Mac did not answer.
                _ => thread::sleep(Duration::from_secs(1)),
            }
        }
        self.ready.store(true, Ordering::Relaxed);
        let mut asked: Option<Instant> = None;
        while self.job.running() {
            if asked.is_none_or(|at| at.elapsed() >= KEEP_ALIVE) {
                let _ = screen.learn();
                asked = Some(Instant::now());
            }
            thread::sleep(Duration::from_millis(500));
        }
    }

    pub fn job(&self) -> &Job {
        &self.job
    }

    pub fn phase(&self) -> Phase {
        if !self.job.running() {
            Phase::Ended
        } else if self.screen.get().is_some() && self.ready.load(Ordering::Relaxed) {
            Phase::Live
        } else {
            Phase::Starting
        }
    }

    /// The simulator's screen, when the session is open.
    pub fn screen(&self) -> Result<&Screen> {
        match (self.phase(), self.screen.get()) {
            (Phase::Live, Some(screen)) => Ok(screen),
            (Phase::Ended, _) => bail!("The session has ended. Open a new one with sim_start."),
            _ => bail!("The session is still starting. Call sim_status to wait for it."),
        }
    }

    /// The branch the session was started from, as the line about syncing
    /// names it: "Source synced  2 files changed · main@1a2b3c4".
    fn branch(&self) -> Option<String> {
        self.job.lines().iter().find_map(|line| branch_in(line))
    }

    /// What `swiftbridge sim` has printed that is worth passing on.
    pub fn progress(&self) -> Vec<String> {
        let mut lines = current(
            self.job
                .lines()
                .into_iter()
                .filter(|line| worth_telling(line))
                .collect(),
        );
        // The run's own steps are done, and the session is not handed out yet.
        if self.job.running() && self.screen.get().is_some() && !self.ready.load(Ordering::Relaxed)
        {
            lines.retain(|line| !names_a_step_in_progress(line));
            lines.push(ui::doing(WAKING));
        }
        lines
    }

    /// Whether the session ended because something went wrong.
    pub fn failed(&self) -> bool {
        self.job.ended() == Some(false)
    }

    /// The session's state in a few lines.
    pub fn describe(&self) -> String {
        match self.phase() {
            Phase::Starting => format!(
                "The session is starting ({} so far). This usually takes 5 to 12 minutes: \
                 GitHub hands out a Mac, which builds the app and starts the simulator. \
                 A line that starts with {} names what is going on now. \
                 Call sim_status to wait for it.\n{}",
                ui::duration(self.job.age().as_secs()),
                ui::DOING,
                indented(&self.progress()),
            ),
            Phase::Live => {
                let mut text = "The simulator is live".to_string();
                if let Some(screen) = self.screen.get() {
                    // The Mac is asked about itself: right after the session
                    // opens it has not been yet, and whether the app still
                    // runs is only known as of the last time.
                    let _ = screen.learn();
                    let facts = lock(&screen.facts);
                    if !facts.device.is_empty() {
                        text.push_str(&format!(": {}", facts.device));
                    }
                    text.push('.');
                    if let Some(ends) = facts.ends {
                        let left = ends.saturating_duration_since(Instant::now()).as_secs();
                        text.push_str(&format!(" It closes by itself in {}.", ui::duration(left)));
                    }
                }
                // Which app this is: an agent may work on several projects,
                // and the other sim_ tools do not take one.
                text.push_str(&format!(" It runs the project in {}", self.dir.display()));
                match self.branch() {
                    Some(branch) => text.push_str(&format!(", branch {branch}.")),
                    None => text.push('.'),
                }
                if let Some(report) = self.rebuild_report() {
                    text.push('\n');
                    text.push_str(&report.text);
                }
                text
            }
            Phase::Ended if self.failed() => {
                let lines = self.progress();
                let from = lines.len().saturating_sub(40);
                format!(
                    "The session ended with an error.\n{}",
                    indented(&lines[from..])
                )
            }
            Phase::Ended => "The local session has ended.".to_string(),
        }
    }

    /// Sends the project's changes to the session and has the app rebuilt
    /// there, on a thread of its own. Does nothing while a rebuild is going.
    pub fn rebuild(self: &Arc<Self>) -> Result<()> {
        let screen = self.screen()?.clone();
        let source = self.source.get().cloned().flatten().ok_or_else(|| {
            anyhow!("could not confirm the original branch and Git destination for this session")
        })?;
        {
            let mut state = lock(&self.rebuild);
            if matches!(*state, Rebuild::Running { .. }) {
                return Ok(());
            }
            *state = Rebuild::Running {
                since: Instant::now(),
                doing: "Sending your changes".to_string(),
            };
        }
        let session = Arc::clone(self);
        thread::spawn(move || {
            let going = || session.job.running();
            let doing = |what: &str| {
                if let Rebuild::Running { doing, .. } = &mut *lock(&session.rebuild) {
                    *doing = what.to_string();
                }
            };
            let result = sim::send_changes(&session.dir, &source, &screen, &going, &doing);
            // The new app has been started, which is not yet an app that
            // shows its screen: a picture taken now is of a white one. Nor
            // is it an app that stays: one that crashes as it starts is
            // gone by the time its screen would have shown.
            let mut stopped = None;
            if matches!(&result, Ok(Some(rebuilt)) if rebuilt.errors.is_empty() && (rebuilt.built || rebuilt.restarted))
            {
                doing("Waiting for the app to show its screen");
                screen.wait_for_app(&going);
                stopped = screen.stopped_after_start(&going);
            }
            *lock(&session.rebuild) = match result {
                Ok(Some(rebuilt)) => Rebuild::Done(rebuilt, stopped.map(Box::new)),
                Ok(None) => {
                    Rebuild::Failed("the session ended before the rebuild was done".to_string())
                }
                Err(err) => Rebuild::Failed(ui::plain(&err)),
            };
        });
        Ok(())
    }

    pub fn rebuilding(&self) -> bool {
        matches!(*lock(&self.rebuild), Rebuild::Running { .. })
    }

    /// How the newest rebuild went or is going, when there has been one.
    pub fn rebuild_report(&self) -> Option<Report> {
        lock(&self.rebuild).report()
    }

    /// Opens the viewer in the user's browser.
    pub fn open_viewer(&self) -> Result<()> {
        build::open(self.screen()?.base.as_ref());
        Ok(())
    }

    /// Ends the session and says how that went.
    pub fn end(&self) -> String {
        if !self.job.running() {
            return "The session had already ended.".to_string();
        }
        // The command ends the session cleanly when its viewer asks it to.
        if let Some(screen) = self.screen.get() {
            let _ = screen.post("stop", b"{}");
            if let Some(ok) = self.job.wait(STOP_LIMIT) {
                return if ok {
                    "The local session ended and the stop request was accepted.".to_string()
                } else {
                    self.describe()
                };
            }
        }
        // Still starting, or not answering: it is stopped from here.
        self.job.kill();
        let _ = self.job.wait(Duration::from_secs(5));
        match self.clean_up() {
            Ok(()) => "The local session stopped. Any identified GitHub run was already finished or cancellation was requested.".to_string(),
            Err(error) => format!("The local session stopped. {error}"),
        }
    }

    /// Does what `swiftbridge sim` does when it ends: cancels the run and
    /// removes the session's secret from the repository.
    fn clean_up(&self) -> Result<()> {
        // A retry can have a different run ID. Cancel the last one shown.
        if let Some((slug, id)) = self
            .job
            .lines()
            .iter()
            .rev()
            .filter(|line| line.contains("Session") && line.contains(" started  "))
            .find_map(|line| build::run_in(line))
        {
            return sim::release(&self.dir, &slug, Some(&id), self.job.pid);
        }
        // Stopped before a run was known. The secret may be there already.
        let origin = proc::exec("git", &["remote", "get-url", "origin"], Some(&self.dir));
        if let Some(slug) = origin
            .ok()
            .filter(|out| out.ok)
            .and_then(|out| build::parse_slug(&out.stdout))
        {
            sim::release(&self.dir, &slug, None, self.job.pid)?;
            bail!("No run ID was printed. Check https://github.com/{slug}/actions if startup was interrupted.");
        }
        bail!("Could not verify the GitHub run status.")
    }
}

/// The branch that a line about syncing names.
fn branch_in(line: &str) -> Option<String> {
    let synced = line.split_once("Source synced")?.1;
    let (branch, _) = synced.rsplit_once(" · ")?.1.rsplit_once('@')?;
    let branch = branch.trim();
    (!branch.is_empty()).then(|| branch.to_string())
}

/// Whether the line names a step that was going on when it was printed.
fn names_a_step_in_progress(line: &str) -> bool {
    line.trim_start().starts_with(ui::DOING)
}

/// What was printed, without the steps that were going on once and are over:
/// a line that names a step in progress holds only while it is the last one.
pub fn current(mut lines: Vec<String>) -> Vec<String> {
    let last = lines.len().saturating_sub(1);
    let mut at = 0;
    lines.retain(|line| {
        at += 1;
        at - 1 == last || !names_a_step_in_progress(line)
    });
    lines
}

/// Lines that are for a person at a terminal, or that give the viewer's
/// address, are not passed on.
pub fn worth_telling(line: &str) -> bool {
    sim::viewer_in(line).is_none() && !line.contains("Ctrl+C") && !line.contains("Save a file")
}

fn indented(lines: &[String]) -> String {
    lines
        .iter()
        .map(|line| format!("  {}", line.trim()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What is known about the simulator from the Mac's own description.
#[derive(Default)]
struct Facts {
    known: bool,
    /// Whether positions are fractions of the picture. Otherwise they are
    /// the device's points.
    fractions: bool,
    /// The device's size in points, for when positions are points.
    points: (f64, f64),
    /// As in "iPhone 17 Pro · iOS 26.5 · 3-core Mac".
    device: String,
    /// When the session closes by itself.
    ends: Option<Instant>,
}

/// Something on the screen that has a name or can be touched.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// What it is, as in "button" or "text field".
    pub kind: String,
    pub label: String,
    /// What it holds, for those that hold something: a field's text, a
    /// switch's 1 or 0.
    pub value: String,
    /// Where a tap on it lands, in the last picture's pixels: the place the
    /// element names for that, or else its middle.
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub disabled: bool,
    pub selected: bool,
    pub focused: bool,
    /// Whether it lies behind the tab bar, where a tap lands on the bar.
    pub covered: bool,
}

impl Element {
    /// What it goes by: its label, or what it holds when it has none. An
    /// empty field has no label, and holds the words that say what to type.
    fn called(&self) -> &str {
        match self.label.is_empty() {
            true => &self.value,
            false => &self.label,
        }
    }

    /// As in `button "Sign in"`, with what it holds when it holds something:
    /// `text field = "Email"`, `slider "Volume" = "40%"`.
    pub fn name(&self) -> String {
        let mut name = self.kind.clone();
        if !self.label.is_empty() {
            name.push_str(&format!(" \"{}\"", self.label));
        }
        if !self.value.is_empty() {
            name.push_str(&format!(" = \"{}\"", self.value));
        }
        name
    }

    /// One line that says what it is, what it holds and where.
    pub fn describe(&self) -> String {
        let mut line = self.name();
        line.push_str(&format!(
            " at ({}, {}), {} by {}",
            self.x, self.y, self.width, self.height
        ));
        for (set, word) in [
            (self.selected, "selected"),
            (self.focused, "has the keyboard"),
            (self.disabled, "disabled"),
            (self.covered, "behind the tab bar"),
        ] {
            if set {
                line.push_str(&format!(", {word}"));
            }
        }
        line
    }
}

/// What to say of something that was not found in a list that is not the
/// whole screen. A slow Mac cuts its list off after ten seconds, and what
/// comes last on a screen, such as its tabs, is then missing.
pub const CUT_SHORT: &str =
    "the list of the screen was cut short, so it may be there all the same. \
                             Look with sim_screenshot, or ask again in a moment.";

/// What is on the screen at one moment.
pub struct Elements {
    pub elements: Vec<Element>,
    /// Whether there was more than is listed.
    pub more: bool,
    /// The size of the picture that the positions are pixels in.
    pub picture: (u32, u32),
    /// For how many seconds the simulator has been asked without ever
    /// describing anything, when that is why nothing is listed. An empty
    /// list then says little: the screen may have no names, or the
    /// simulator may not have started describing it.
    pub silent: Option<u64>,
}

impl Elements {
    /// What to tell an agent when nothing is listed.
    pub fn nothing(&self) -> String {
        match self.silent {
            Some(seconds) => format!(
                "The simulator has described nothing on its screen in the {seconds} seconds since it \
                 was first asked, so what is there cannot be told by name. Either the app tells iOS \
                 accessibility nothing about its screen, or the simulator has not started describing \
                 it, which on a small Mac can take minutes. Work from sim_screenshot, and ask again \
                 later."
            ),
            None => "Nothing on the screen has a name. The app may draw its screen without telling \
                     iOS accessibility what is on it, or the screen may still be changing. \
                     Look with sim_screenshot."
                .to_string(),
        }
    }

    /// The one element that `label` names. Capitals do not matter. A name
    /// that is only part of a label will do when no label is that name
    /// exactly. When it fits several elements, one that can be reached is
    /// taken before one behind the tab bar, one that can be used before one
    /// that cannot, and one made to be touched before one that is only
    /// read, such as a text or a heading. A name that still
    /// fits several is refused, since a tap on the wrong one cannot be
    /// taken back.
    pub fn named(&self, label: &str) -> Result<&Element> {
        let mut found = self.matching(label);
        if self.elements.is_empty() {
            bail!(
                "\"{}\" could not be looked for. {}",
                label.trim(),
                self.nothing()
            );
        }
        if found.is_empty() && self.more {
            bail!(
                "Nothing that could be listed is called \"{}\", but {} This was listed:\n{}",
                label.trim(),
                CUT_SHORT,
                self.describe()
            );
        }
        if found.is_empty() {
            bail!(
                "Nothing on the screen is called \"{}\". This is what is there:\n{}",
                label.trim(),
                self.describe()
            );
        }
        let narrowings: [fn(&Element) -> bool; 3] = [
            |element| !element.covered,
            |element| !element.disabled,
            |element| {
                !matches!(
                    element.kind.as_str(),
                    "text" | "image" | "heading" | "element"
                )
            },
        ];
        for keep in narrowings {
            let fewer: Vec<&Element> = found
                .iter()
                .copied()
                .filter(|element| keep(element))
                .collect();
            if !fewer.is_empty() {
                found = fewer;
            }
        }
        match found.as_slice() {
            [only] => Ok(*only),
            several => {
                bail!(
                "\"{}\" fits {} things on the screen. Tap the one you mean by its position:\n{}",
                label.trim(),
                several.len(),
                several.iter().map(|element| element.describe()).collect::<Vec<_>>().join("\n")
            )
            }
        }
    }

    /// The elements that `label` fits: those called exactly that, or else
    /// those with that in their name. Capitals do not matter.
    pub fn matching(&self, label: &str) -> Vec<&Element> {
        let wanted = label.trim().to_lowercase();
        let all = || self.elements.iter();
        let mut found: Vec<&Element> = all()
            .filter(|element| element.called().to_lowercase() == wanted)
            .collect();
        if found.is_empty() && !wanted.is_empty() {
            found = all()
                .filter(|element| element.called().to_lowercase().contains(&wanted))
                .collect();
        }
        found
    }

    /// Every element on a line of its own.
    pub fn describe(&self) -> String {
        if self.elements.is_empty() {
            return "(nothing with a name)".to_string();
        }
        let mut lines: Vec<String> = self.elements.iter().map(Element::describe).collect();
        if self.more {
            lines.push("(and more, which is not listed)".to_string());
        }
        lines.join("\n")
    }
}

/// What the app has printed, and why it stopped when it has.
pub struct AppLog {
    /// Whether the app runs, when the Mac could tell.
    pub running: Option<bool>,
    /// Whether what it prints is kept. It is for an app that the session
    /// started, and not for one started by a tap on its icon.
    pub watched: bool,
    /// The end of what it printed.
    pub output: String,
    /// The end of what it wrote as errors, its log messages among them.
    pub errors: String,
    pub crash: Option<Crash>,
}

/// macOS's report of the app stopping, in short.
pub struct Crash {
    /// The kind of stop, as in "EXC_BREAKPOINT SIGTRAP".
    pub kind: String,
    /// What the app said as it stopped, such as a fatal error's message.
    pub said: Vec<String>,
    /// Where it was, the newest call first.
    pub frames: Vec<String>,
    /// When, as the report writes it.
    pub at: String,
}

impl AppLog {
    /// Everything in words, with the last `lines` lines of what was
    /// printed: of all of it, or of the lines that have `containing` in
    /// them, whatever its capitals.
    pub fn describe(&self, lines: usize, containing: Option<&str>) -> String {
        let containing = containing.map(str::trim).filter(|words| !words.is_empty());
        let with = containing
            .map(|words| format!(" with \"{words}\" in it"))
            .unwrap_or_default();
        let mut text = match self.running {
            Some(true) => "The app is running.",
            Some(false) => "The app is not running: it stopped or crashed.",
            None => "Whether the app is running could not be told.",
        }
        .to_string();
        if let Some(crash) = &self.crash {
            let again = if self.running == Some(true) {
                ", and was started again since"
            } else {
                ""
            };
            let kind = if crash.kind.is_empty() {
                "the report does not say how"
            } else {
                crash.kind.as_str()
            };
            let at = if crash.at.is_empty() {
                String::new()
            } else {
                format!(" at {}", crash.at)
            };
            text.push_str(&format!("\nIt crashed{at}{again}: {kind}."));
            if !crash.said.is_empty() {
                text.push_str(&format!("\n{}", indented(&crash.said)));
            }
            if !crash.frames.is_empty() {
                text.push_str(&format!(
                    "\nWhere it was, the newest call first:\n{}",
                    indented(&crash.frames)
                ));
            }
        } else if self.running == Some(false) {
            // Seen in sessions: the first report came 5 minutes after the
            // crash, with the Mac out of reach for half a minute of that,
            // and the next one after 16 seconds.
            text.push_str(
                "\nIf it crashed, macOS has not written its report of that yet, which says where in \
                 the code it was. The first one in a session can take 5 minutes, later ones less \
                 than half a minute: ask again then. A fatal error's own message is in what the \
                 app wrote as errors, below.",
            );
        }
        let (printed, of) = last_lines(&self.output, lines, containing);
        match printed.len() {
            0 => text.push_str(&format!("\nIt has printed nothing{with}.")),
            shown => text.push_str(&format!(
                "\nWhat it printed{with} ({}):\n{}",
                counted(shown, of),
                indented(&printed)
            )),
        }
        let (errors, of) = last_lines(&once(&self.errors), lines, containing);
        if !errors.is_empty() {
            text.push_str(&format!(
                "\nWhat it wrote as errors{with}, its log messages among them ({}):\n{}",
                counted(errors.len(), of),
                indented(&errors)
            ));
        } else if containing.is_some() {
            text.push_str(&format!("\nIt has written nothing as an error{with}."));
        }
        if !self.watched && self.running == Some(true) {
            text.push_str(
                "\nThe app was started from the home screen, and what it has printed since then is \
                 not kept: the lines above are from before.",
            );
        }
        text
    }
}

/// The last `most` lines of a text that are not empty and have `containing`
/// in them, each cut to a length that can be read, and whether the text had
/// more of them.
fn last_lines(text: &str, most: usize, containing: Option<&str>) -> (Vec<String>, bool) {
    let wanted = containing.map(str::to_lowercase);
    let all: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .filter(|line| {
            wanted
                .as_ref()
                .is_none_or(|wanted| line.to_lowercase().contains(wanted))
        })
        .collect();
    let from = all.len().saturating_sub(most);
    let lines = all[from..]
        .iter()
        .map(|line| match line.char_indices().nth(LONGEST_LINE) {
            Some((end, _)) => format!("{}…", &line[..end]),
            None => line.to_string(),
        })
        .collect();
    // The Mac hands out the end of a long text only, so the first line may
    // itself be the rest of a longer one.
    (lines, from > 0 || text.len() >= MOST_KEPT)
}

/// A log line without what differs between two writings of one message:
/// the time and the process at its start, and addresses in memory.
fn message(line: &str) -> String {
    // "2026-12-06 14:55:14.558756+0000 Skyline[4601:34467] the message"
    let said = match line.split_once("] ") {
        Some((start, said))
            if start.starts_with(|first: char| first.is_ascii_digit()) && start.contains('[') =>
        {
            said
        }
        _ => line,
    };
    let mut plain = String::with_capacity(said.len());
    let mut letters = said.chars().peekable();
    let mut before = ' ';
    while let Some(letter) = letters.next() {
        // An address begins a word: "0x1149dc600", and not the "0x" in "10x20".
        let begins = !before.is_alphanumeric();
        before = letter;
        plain.push(letter);
        if begins && letter == '0' && letters.peek() == Some(&'x') {
            plain.push('x');
            letters.next();
            while letters.peek().is_some_and(char::is_ascii_hexdigit) {
                letters.next();
            }
        }
    }
    plain
}

/// What is kept free at the end of a line for how often it was written.
const COUNT_ROOM: usize = 40;

/// The lines of a text with each message in it once, where it was written
/// last, and how often it was written when that is more than once. The
/// system writes the same two lines among an app's errors at every key that
/// is pressed, and they bury what the app wrote itself.
fn once(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    let mut written: std::collections::HashMap<String, (usize, usize)> =
        std::collections::HashMap::new();
    for (at, line) in lines.iter().enumerate() {
        let known = written.entry(message(line)).or_insert((0, at));
        *known = (known.0 + 1, at);
    }
    let mut kept = String::with_capacity(text.len());
    for (at, line) in lines.iter().enumerate() {
        match written[&message(line)] {
            (1, _) => kept.push_str(line),
            (times, last) if last == at => {
                // The count is the point of the line, so a long one is cut
                // here, before the count, and not after it with the rest.
                let shown = match line.char_indices().nth(LONGEST_LINE - COUNT_ROOM) {
                    Some((end, _)) => format!("{}…", &line[..end]),
                    None => line.to_string(),
                };
                kept.push_str(&format!("{shown}  ({times} times, this the last)"));
            }
            _ => continue,
        }
        kept.push('\n');
    }
    kept
}

fn counted(shown: usize, of_more: bool) -> String {
    match (shown, of_more) {
        (1, false) => "1 line".to_string(),
        (shown, false) => format!("{shown} lines"),
        (1, true) => "the last line".to_string(),
        (shown, true) => format!("the last {shown} lines"),
    }
}

/// The Mac gave no answer to something.
#[derive(Debug)]
pub struct Away {
    /// Whether what was asked can have reached the Mac, and so have been
    /// done, all the same.
    pub may_be_done: bool,
}

impl std::fmt::Display for Away {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "The Mac did not answer just now. A small runner can drop out for a minute or two; \
             wait a little and try again.",
        )
    }
}

impl std::error::Error for Away {}

/// How a wait for an element ended.
pub struct Waited {
    /// Whether what was waited for came about.
    pub met: bool,
    pub after: Duration,
    /// The screen as it was last read, when it could be read at all.
    pub seen: Option<Elements>,
    /// Why the screen could not be read, the last time it could not.
    pub trouble: Option<String>,
}

/// The simulator's screen, seen and touched through the viewer's address.
#[derive(Clone)]
pub struct Screen {
    /// The viewer's address, which ends in a slash.
    base: String,
    agent: ureq::Agent,
    facts: Arc<Mutex<Facts>>,
    /// The size of the picture that positions are given in: the last one
    /// handed out.
    shown: Arc<Mutex<Option<(u32, u32)>>>,
    /// Whether the app was no longer running the last time the Mac said.
    stopped: Arc<AtomicBool>,
}

impl Ask for Screen {
    fn get(&self, path: &str) -> Result<Reply> {
        Self::read(self.agent.get(&self.address(path)).call())
    }

    fn post(&self, path: &str, body: &[u8]) -> Result<Reply> {
        Self::read(
            self.agent
                .post(&self.address(path))
                .set("Content-Type", "application/json")
                .send_bytes(body),
        )
    }
}

/// Validate before clearing the field or sending any prefix. The agent
/// counts Unicode scalars, but a paste boundary must also preserve a
/// combining accent, emoji modifier or Windows line ending.
fn text_parts(text: &str) -> Result<Vec<(&str, usize)>> {
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t' | '\u{8}'))
    {
        bail!("The text contains an unsupported control character. No input was sent.");
    }
    let mut parts = Vec::new();
    let (mut start, mut count) = (0, 0);
    for (offset, cluster) in text.grapheme_indices(true) {
        let size = cluster.chars().count();
        if size > TEXT_AT_ONCE {
            bail!("One character exceeds the simulator's input limit. No input was sent.");
        }
        if count + size > TEXT_AT_ONCE {
            parts.push((&text[start..offset], count));
            start = offset;
            count = 0;
        }
        count += size;
    }
    if count > 0 {
        parts.push((&text[start..], count));
    }
    Ok(parts)
}

impl Screen {
    pub fn new(address: &str) -> Screen {
        Screen {
            base: address.to_string(),
            agent: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(5))
                .timeout(Duration::from_secs(35))
                .build(),
            facts: Arc::default(),
            shown: Arc::default(),
            stopped: Arc::default(),
        }
    }

    /// Whether the app was no longer running the last time the Mac said: with
    /// the newest picture, or when it was asked about itself.
    pub fn app_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    fn address(&self, path: &str) -> String {
        format!("{}{}", self.base, path.trim_start_matches('/'))
    }

    fn read(result: std::result::Result<ureq::Response, ureq::Error>) -> Result<Reply> {
        let response = match result {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(ureq::Error::Transport(transport)) => {
                bail!("the session is not answering: {}", transport.kind())
            }
        };
        let status = response.status();
        let kind = response.content_type().to_string();
        let frame = response.header("X-Frame").map(str::to_string);
        let app = response.header(sim::APP_HEADER).map(str::to_string);
        let mut body = Vec::new();
        response
            .into_reader()
            .take(MAX_REPLY)
            .read_to_end(&mut body)
            .map_err(|_| anyhow!("the session's answer was cut short"))?;
        Ok(Reply {
            status,
            kind,
            frame,
            app,
            body,
        })
    }

    /// Turns the ways the simulator can decline into words.
    fn accepted(reply: Result<Reply>) -> Result<Reply> {
        let reply = reply?;
        match reply.status {
            200 | 204 => Ok(reply),
            410 if reply.device_lost() => Err(sim::DeviceLost.into()),
            sim::AWAY => {
                // Unless it is said that nothing was sent, something may have been.
                let sent = serde_json::from_slice::<Value>(&reply.body)
                    .ok()
                    .and_then(|body| body["sent"].as_bool());
                Err(Away {
                    may_be_done: sent != Some(false),
                }
                .into())
            }
            400 => {
                let why = serde_json::from_slice::<Value>(&reply.body)
                    .ok()
                    .and_then(|body| body["error"].as_str().map(str::to_string))
                    .unwrap_or_else(|| "bad request".to_string());
                bail!("The simulator refused that: {why}.")
            }
            status => bail!("The simulator did not accept that (status {status})."),
        }
    }

    /// Asks for something that changes nothing, and again when the Mac does
    /// not answer: a small Mac drops out for moments, and asking twice does
    /// no harm. Only while the answers come back soon, though: after a long
    /// wait for nothing, whoever asked is told instead.
    fn ask_again(&self, path: &str) -> Result<Reply> {
        let began = Instant::now();
        loop {
            let reply = self.get(path);
            let away = matches!(&reply, Ok(reply) if reply.status == sim::AWAY);
            if !away || began.elapsed() + READ_PAUSE >= READ_PATIENCE {
                return reply;
            }
            thread::sleep(READ_PAUSE);
        }
    }

    /// Asks the Mac to describe the simulator, and remembers the answer.
    fn learn(&self) -> Result<()> {
        let reply = Self::accepted(self.get("info"))?;
        let info: Value = serde_json::from_slice(&reply.body)
            .map_err(|_| anyhow!("the simulator's description could not be read"))?;
        let mac = info["cores"]
            .as_u64()
            .filter(|cores| *cores > 0)
            .map(|cores| format!("{cores}-core Mac"));
        let device = [
            info["device"].as_str(),
            info["runtime"].as_str(),
            mac.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        if let Some(running) = info["app_running"].as_bool() {
            self.stopped.store(!running, Ordering::Relaxed);
        }
        let mut facts = lock(&self.facts);
        facts.known = true;
        facts.fractions = info["mode"] == "window";
        facts.points = (
            info["width"].as_f64().unwrap_or(0.0),
            info["height"].as_f64().unwrap_or(0.0),
        );
        facts.device = device;
        facts.ends = info["seconds_left"]
            .as_u64()
            .map(|seconds| Instant::now() + Duration::from_secs(seconds));
        Ok(())
    }

    /// A picture of the screen as it is now.
    ///
    /// The Mac only takes pictures while somebody asks for them, so the
    /// newest one it has may be minutes old, and the next may have been
    /// under way before this was called. The one after that is asked for.
    pub fn look(&self) -> Result<Picture> {
        let until = Instant::now() + PICTURE_LIMIT;
        let first = Self::accepted(self.ask_again("frame?after=0"))?;
        let after = match first.status {
            200 => {
                first
                    .frame
                    .as_deref()
                    .and_then(|number| number.parse::<u64>().ok())
                    .unwrap_or(0)
                    + 1
            }
            _ => 0,
        };
        loop {
            let reply = Self::accepted(self.ask_again(&format!("frame?after={after}")))?;
            if reply.status == 200 {
                let picture = Picture {
                    kind: reply.kind,
                    data: reply.body,
                };
                let Some(size) = picture.size() else {
                    bail!("The simulator sent a picture that could not be read.");
                };
                *lock(&self.shown) = Some(size);
                // The Mac says along with a picture when the app in it has stopped.
                self.stopped.store(
                    reply.app.as_deref() == Some(sim::APP_STOPPED),
                    Ordering::Relaxed,
                );
                return Ok(picture);
            }
            if Instant::now() >= until {
                bail!("The simulator sent no picture of its screen. Try again in a moment.");
            }
        }
    }

    /// Turns a position in the last picture's pixels into what the
    /// simulator takes: a fraction of the picture, or the device's points.
    fn place(&self, x: f64, y: f64) -> Result<(f64, f64)> {
        let shown = *lock(&self.shown);
        let (width, height) = match shown {
            Some(size) => size,
            // No picture was handed out yet, so its size is not known.
            None => self.look()?.size().unwrap_or((1, 1)),
        };
        let (width, height) = (f64::from(width), f64::from(height));
        if !(0.0..=width).contains(&x) || !(0.0..=height).contains(&y) {
            bail!(
                "({x}, {y}) is outside the screenshot, which is {width} by {height} pixels. \
                 Positions are pixels in the newest screenshot, from its top-left corner."
            );
        }
        if !lock(&self.facts).known {
            self.learn()?;
        }
        let facts = lock(&self.facts);
        let (across, down) = if facts.fractions {
            (1.0, 1.0)
        } else {
            facts.points
        };
        let round = |value: f64| (value * 10_000.0).round() / 10_000.0;
        Ok((round(x / width * across), round(y / height * down)))
    }

    /// What is on the screen by name, with positions in the last picture's
    /// pixels, as `tap` takes them.
    pub fn elements(&self) -> Result<Elements> {
        let shown = *lock(&self.shown);
        let (width, height) = match shown {
            Some(size) => size,
            // No picture was handed out yet, so its size is not known.
            None => self.look()?.size().unwrap_or((1, 1)),
        };
        let reply = self.ask_again("elements")?;
        if reply.status == 404 {
            bail!("This session cannot list what is on the screen.");
        }
        let body = serde_json::from_slice::<Value>(&reply.body).ok();
        // The Mac answered, but had no list to give.
        if let Some(why) = body.as_ref().and_then(|body| body["error"].as_str()) {
            match reply.status {
                503 => bail!(
                    "The simulator is still getting ready to say what is on its screen. It does that \
                     once in a session, which can take half a minute. Ask again in a few seconds, \
                     or look with sim_screenshot meanwhile."
                ),
                502 => bail!(
                    "The simulator could not say what is on its screen: {why}. Look with sim_screenshot instead."
                ),
                _ => {}
            }
        }
        Self::accepted(Ok(reply))?;
        let body =
            body.ok_or_else(|| anyhow!("the list of what is on the screen could not be read"))?;

        if !lock(&self.facts).known {
            self.learn()?;
        }
        let facts = lock(&self.facts);
        // The reverse of `place`: from fractions of the picture, or the
        // device's points, to the picture's pixels.
        let (across, down) = if facts.fractions {
            (1.0, 1.0)
        } else {
            facts.points
        };
        let (across, down) = (
            f64::from(width) / across.max(f64::MIN_POSITIVE),
            f64::from(height) / down.max(f64::MIN_POSITIVE),
        );
        let listed = body["elements"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let elements = listed
            .iter()
            .filter_map(|element| {
                let number =
                    |name: &str| element[name].as_f64().filter(|number| number.is_finite());
                let (width, height) = (number("width")? * across, number("height")? * down);
                let middle = (
                    number("x")? * across + width / 2.0,
                    number("y")? * down + height / 2.0,
                );
                // An element may name the place where a touch should land.
                let touch = match (number("touch_x"), number("touch_y")) {
                    (Some(x), Some(y)) => (x * across, y * down),
                    _ => middle,
                };
                Some(Element {
                    kind: element["kind"].as_str().unwrap_or_default().to_string(),
                    label: element["label"].as_str().unwrap_or_default().to_string(),
                    value: element["value"].as_str().unwrap_or_default().to_string(),
                    x: touch.0.round(),
                    y: touch.1.round(),
                    width: width.round(),
                    height: height.round(),
                    disabled: element["disabled"] == true,
                    selected: element["selected"] == true,
                    focused: element["focused"] == true,
                    covered: element["covered"] == true,
                })
            })
            .collect();
        Ok(Elements {
            elements,
            more: body["more"] == true,
            picture: (width, height),
            silent: body["silent"].as_u64(),
        })
    }

    /// The screen's list for finding `label` in. When nothing on it fits,
    /// the screen is read again for as long as `patience`: one that is
    /// still arriving, or that names nothing while it changes, has the
    /// element a moment later. The list that comes back is the last one
    /// read, with or without the element.
    pub fn looked_for(
        &self,
        label: &str,
        patience: Duration,
        going: &dyn Fn() -> bool,
    ) -> Result<Elements> {
        let seen = self.elements()?;
        if !seen.matching(label).is_empty() {
            return Ok(seen);
        }
        Ok(self
            .wait_for(label, false, patience, going)
            .seen
            .unwrap_or(seen))
    }

    /// Waits until an element that `label` fits is on the screen, or with
    /// `gone` until none is, for as long as `limit` and `going` allow. A
    /// screen that cannot be read at the moment is asked about again: the
    /// Mac may have dropped out, or not be describing its screen yet.
    pub fn wait_for(
        &self,
        label: &str,
        gone: bool,
        limit: Duration,
        going: &dyn Fn() -> bool,
    ) -> Waited {
        let began = Instant::now();
        let mut seen = None;
        let mut trouble: Option<String>;
        loop {
            match self.elements() {
                Ok(now) => {
                    let met = now.matching(label).is_empty() == gone;
                    seen = Some(now);
                    trouble = None;
                    if met {
                        return Waited {
                            met,
                            after: began.elapsed(),
                            seen,
                            trouble,
                        };
                    }
                }
                Err(err) => trouble = Some(err.to_string()),
            }
            if began.elapsed() >= limit || !going() {
                return Waited {
                    met: false,
                    after: began.elapsed(),
                    seen,
                    trouble,
                };
            }
            thread::sleep(Duration::from_millis(600));
        }
    }

    /// Waits until the app that was just started has something on its
    /// screen, so that the picture taken next is not of an app that has yet
    /// to draw. The app's first elements are the sign of that. When the
    /// simulator cannot say what is on its screen, the wait at the start has
    /// to do.
    pub fn wait_for_app(&self, going: &dyn Fn() -> bool) {
        thread::sleep(LAUNCH);
        let began = Instant::now();
        while going() && began.elapsed() < APP_SHOWS {
            let Ok(reply) = self.get("elements") else {
                return;
            };
            if reply.status != 200 {
                return;
            }
            let listed = serde_json::from_slice::<Value>(&reply.body)
                .ok()
                .and_then(|body| body["elements"].as_array().map(Vec::len))
                .unwrap_or(0);
            if listed > 0 {
                return;
            }
            thread::sleep(Duration::from_millis(500));
        }
    }

    /// What the app has printed, whether it runs, and why it stopped.
    pub fn logs(&self) -> Result<AppLog> {
        let reply = self.ask_again("logs")?;
        if reply.status == 404 {
            bail!("This session cannot say what the app printed.");
        }
        let body = serde_json::from_slice::<Value>(&reply.body).ok();
        if reply.status == 502 {
            let why = body
                .as_ref()
                .and_then(|body| body["error"].as_str())
                .unwrap_or("the Mac could not read it");
            bail!("What the app printed could not be read: {why}. Try again in a moment.");
        }
        Self::accepted(Ok(reply))?;
        let body = body.ok_or_else(|| anyhow!("what the app printed could not be read"))?;
        let words = |value: &Value| value.as_str().unwrap_or_default().to_string();
        let lines = |value: &Value| -> Vec<String> {
            value
                .as_array()
                .map(|lines| {
                    lines
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        let crash = &body["crash"];
        let log = AppLog {
            running: body["running"].as_bool(),
            watched: body["watched"].as_bool().unwrap_or(true),
            output: words(&body["output"]),
            errors: words(&body["errors"]),
            crash: crash.is_object().then(|| Crash {
                kind: words(&crash["kind"]),
                said: lines(&crash["said"]),
                frames: lines(&crash["frames"]),
                at: words(&crash["at"]),
            }),
        };
        if let Some(running) = log.running {
            self.stopped.store(!running, Ordering::Relaxed);
        }
        Ok(log)
    }

    /// What the app left behind, when it has stopped by the time its first
    /// screen should be there: an app that crashes as it starts. macOS
    /// writes its report of a crash some seconds after it, so that is
    /// waited for a little.
    pub fn stopped_after_start(&self, going: &dyn Fn() -> bool) -> Option<AppLog> {
        let mut left = self.logs().ok().filter(|log| log.running == Some(false))?;
        let began = Instant::now();
        while left.crash.is_none() && going() && began.elapsed() < CRASH_REPORT {
            thread::sleep(Duration::from_secs(1));
            match self.logs() {
                Ok(log) if log.running == Some(false) => left = log,
                // It runs after all, or the Mac did not say.
                Ok(_) => return None,
                Err(_) => break,
            }
        }
        Some(left)
    }

    pub fn tap(&self, x: f64, y: f64) -> Result<()> {
        let (x, y) = self.place(x, y)?;
        self.send("tap", &json!({ "x": x, "y": y }), "tap")
    }

    pub fn swipe(&self, from: (f64, f64), to: (f64, f64), seconds: f64) -> Result<()> {
        let (x1, y1) = self.place(from.0, from.1)?;
        let (x2, y2) = self.place(to.0, to.1)?;
        self.send(
            "swipe",
            &json!({ "x1": x1, "y1": y1, "x2": x2, "y2": y2, "seconds": seconds }),
            "swipe",
        )
    }

    /// Types text into whatever has the keyboard. A line break presses
    /// Return, a tab presses Tab and a backspace character deletes.
    pub fn type_text(&self, text: &str, replace: bool) -> Result<()> {
        let parts = text_parts(text)?;
        if replace {
            self.clear().map_err(|err| match text.is_empty() {
                true => err,
                false => anyhow!("{err} The text was not typed."),
            })?;
        }
        let mut typed = 0;
        for (part, size) in parts {
            if let Err(err) = self.send("type", &json!({ "text": part }), "text") {
                // Text goes in parts, and the parts before this one arrived.
                let error = match typed {
                    0 => err,
                    typed => anyhow!("The first {typed} characters were typed. Then: {err}"),
                };
                return Err(if replace {
                    anyhow!("The field was emptied. {error}")
                } else {
                    error
                });
            }
            typed += size;
        }
        Ok(())
    }

    /// Empties the field that has the keyboard.
    pub fn clear(&self) -> Result<()> {
        let reply = self.post("clear", b"{}")?;
        if reply.status == 404 {
            bail!("This session cannot empty a field. Press delete with sim_press instead.");
        }
        Self::done(Ok(reply), "emptying of the field")
    }

    pub fn home(&self) -> Result<()> {
        self.send("home", &json!({}), "press of home")
    }

    /// Sends something that changes the simulator: once, never again by
    /// itself, since a tap that arrives twice is two taps.
    fn send(&self, path: &str, body: &Value, what: &str) -> Result<()> {
        let reply = self.post(path, body.to_string().as_bytes());
        // Even a customized agent's error may echo a rejected value.
        if path == "type" && reply.as_ref().is_ok_and(|r| r.status == 400) {
            bail!("The simulator refused the text. Check the field before trying again.");
        }
        Self::done(reply, what)
    }

    /// Whether what was sent was done. When the Mac did not answer, that
    /// is not always known, and whoever asked has to hear which it is.
    fn done(reply: Result<Reply>, what: &str) -> Result<()> {
        match Self::accepted(reply) {
            Ok(_) => Ok(()),
            Err(err) => match err.downcast_ref::<Away>() {
                Some(away) if away.may_be_done => bail!(
                    "The Mac did not answer after the {what} was sent, so it may or may not have \
                     happened. A small runner can drop out for a minute or two. Look with \
                     sim_screenshot or sim_elements before sending it again: sent twice, it could do \
                     something else."
                ),
                Some(_) => bail!(
                    "The Mac could not be reached, so the {what} was not sent and nothing has \
                     changed. A small runner can drop out for a minute or two: wait a little and \
                     send it again."
                ),
                None => Err(err),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::picture::tests::jpeg;
    use super::*;
    use tiny_http::{Header, Response, Server};

    #[test]
    fn a_lost_simulator_is_not_a_retryable_tunnel_failure() {
        let reply = Reply {
            status: 410,
            kind: "application/json".into(),
            body: br#"{"code":"simulator_unavailable"}"#.to_vec(),
            frame: None,
            app: None,
        };
        let error = Screen::accepted(Ok(reply)).err().unwrap();
        assert!(error.is::<sim::DeviceLost>());
        assert!(error.to_string().contains("fresh runner"));
    }

    /// Stands in for the viewer that `swiftbridge sim` serves. Returns its
    /// address and everything it is asked, as "METHOD path body".
    fn viewer(
        mode: &'static str,
        size: (u16, u16),
        points: (u32, u32),
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let server = Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = String::new();
                let _ = request.as_reader().read_to_string(&mut body);
                let url = request.url().to_string();
                let path = url.strip_prefix("/abc123/").unwrap_or("?").to_string();
                seen.lock().unwrap().push(
                    format!("{} {path} {body}", request.method())
                        .trim()
                        .to_string(),
                );

                let json = |text: String| {
                    Response::from_string(text).with_header(
                        Header::from_bytes("Content-Type", "application/json").unwrap(),
                    )
                };
                // In the mode "crashed" the app has stopped, and every answer says so.
                let crashed = mode == "crashed";
                // How often this has been asked, this time included.
                let times = |start: &str| {
                    seen.lock()
                        .unwrap()
                        .iter()
                        .filter(|line| line.starts_with(start))
                        .count()
                };
                let sending = request.method().as_str() == "POST";
                let lost = || {
                    json(r#"{"error":"the simulator is not reachable"}"#.to_string())
                        .with_status_code(sim::AWAY)
                };
                let _ = if mode == "echo" && path == "type" {
                    request.respond(
                        json(r#"{"error":"private text"}"#.to_owned()).with_status_code(400),
                    )
                } else if (mode == "lost" && sending)
                    || (mode == "halfway" && sending && times("POST") >= 2)
                {
                    // The Mac did not answer, and may have done what was asked.
                    request.respond(lost())
                } else if mode == "unreached" && sending {
                    // The Mac was never reached.
                    request.respond(json(sim::NOT_SENT.to_string()).with_status_code(sim::AWAY))
                } else if mode == "flaky" && path == "elements" && times("GET elements") < 3 {
                    // Out of reach for a moment: the third time it answers.
                    request.respond(lost())
                } else if path == "info" {
                    request.respond(json(format!(
                        r#"{{"mode":"{}","width":{},"height":{},"device":"iPhone 17 Pro",
                            "runtime":"iOS 26.5","cores":3,"seconds_left":600,"app_running":{}}}"#,
                        if crashed { "window" } else { mode },
                        points.0,
                        points.1,
                        !crashed
                    )))
                } else if let Some(after) = path.strip_prefix("frame?after=") {
                    // There is always a picture newer than the one named.
                    let number = after.parse::<u64>().unwrap() + 1;
                    let mut picture = Response::from_data(jpeg(size.0, size.1))
                        .with_header(Header::from_bytes("Content-Type", "image/jpeg").unwrap())
                        .with_header(Header::from_bytes("X-Frame", number.to_string()).unwrap());
                    if crashed {
                        picture =
                            picture.with_header(Header::from_bytes("X-App", "stopped").unwrap());
                    }
                    request.respond(picture)
                } else if path == "logs" && crashed {
                    request.respond(json(
                        r#"{"running":false,"watched":true,
                            "output":"Notes: 2 so far\nAdding a note called crash\n",
                            "errors":"Skyline/NotesView.swift:41: Fatal error: A note cannot be called crash\n",
                            "crash":{"kind":"EXC_BREAKPOINT SIGTRAP","at":"2026-12-06 14:20:11.00 +0000",
                                "said":["Skyline/NotesView.swift:41: Fatal error: A note cannot be called crash"],
                                "frames":["libswiftCore.dylib  _assertionFailure(_:_:file:line:flags:)",
                                    "Skyline  NotesView.add() (NotesView.swift:41)"]}}"#
                            .to_string(),
                    ))
                } else if path == "logs" && mode == "blind" {
                    request.respond(
                        json(r#"{"error":"what the app printed could not be read"}"#.to_string())
                            .with_status_code(502),
                    )
                } else if path == "logs" && mode == "points" {
                    // A session whose files are from before there was such a thing.
                    request.respond(Response::from_string("not found").with_status_code(404))
                } else if path == "logs" {
                    request.respond(json(
                        r#"{"running":true,"watched":true,"output":"","errors":"","crash":null}"#
                            .to_string(),
                    ))
                } else if path == "elements" && mode == "waking" {
                    request.respond(
                        json(
                            r#"{"error":"the device is not describing its screen yet"}"#
                                .to_string(),
                        )
                        .with_status_code(503),
                    )
                } else if path == "elements" && mode == "arriving" && times("GET elements") < 3 {
                    request.respond(json(r#"{"elements":[],"more":false}"#.to_string()))
                } else if path == "elements" && mode == "silent" {
                    request.respond(json(
                        r#"{"elements":[],"more":false,"silent":95}"#.to_string(),
                    ))
                } else if path == "elements" && mode == "blind" {
                    request.respond(
                        json(r#"{"error":"what is on the screen could not be read"}"#.to_string())
                            .with_status_code(502),
                    )
                } else if path == "elements" && mode == "window" {
                    request.respond(json(
                        r#"{"elements":[
                            {"kind":"switch","label":"Clouds","value":"1","x":0.1,"y":0.1,"width":0.8,"height":0.05,"touch_x":0.8,"touch_y":0.125},
                            {"kind":"text field","label":"","value":"Email","x":0.1,"y":0.5,"width":0.8,"height":0.05,"focused":true},
                            {"kind":"button","label":"Sign in","value":"","x":0.25,"y":0.5,"width":0.5,"height":0.1,"disabled":true},
                            {"kind":"button","label":"broken","value":"","x":"left","y":0.5,"width":0.5,"height":0.1},
                            {"kind":"button","label":"update","value":"","x":0.1,"y":0.9,"width":0.8,"height":0.06,"covered":true}
                        ],"more":true}"#
                            .to_string(),
                    ))
                } else if path == "elements" {
                    request.respond(json(
                        r#"{"elements":[{"kind":"button","label":"Sign in","value":"","x":20,"y":301,"width":360,"height":50}],"more":false}"#
                            .to_string(),
                    ))
                } else if path == "away" {
                    request.respond(
                        json(r#"{"error":"the simulator is not reachable"}"#.to_string())
                            .with_status_code(sim::AWAY),
                    )
                } else if body.contains("\"x\":0.0") {
                    request.respond(
                        json(r#"{"error":"position out of range"}"#.to_string())
                            .with_status_code(400),
                    )
                } else {
                    request.respond(json(r#"{"ok":true}"#.to_string()))
                };
            }
        });
        (format!("http://127.0.0.1:{port}/abc123/"), asked)
    }

    #[test]
    fn a_picture_is_one_taken_after_it_was_asked_for() {
        let (address, asked) = viewer("window", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        let picture = screen.look().unwrap();
        assert_eq!(picture.kind, "image/jpeg");
        assert_eq!(picture.size(), Some((400, 800)));
        // The newest picture was number 1, so the one after number 2 is taken.
        assert_eq!(
            *asked.lock().unwrap(),
            ["GET frame?after=0", "GET frame?after=2"]
        );
    }

    #[test]
    fn a_tap_in_pixels_becomes_a_fraction_of_the_window() {
        let (address, asked) = viewer("window", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        screen.look().unwrap();
        screen.tap(100.0, 600.0).unwrap();
        screen.swipe((200.0, 700.0), (200.0, 100.0), 0.3).unwrap();
        let asked = asked.lock().unwrap();
        assert!(
            asked.contains(&r#"POST tap {"x":0.25,"y":0.75}"#.to_string()),
            "{asked:?}"
        );
        assert!(
            asked.contains(
                &r#"POST swipe {"seconds":0.3,"x1":0.5,"x2":0.5,"y1":0.875,"y2":0.125}"#
                    .to_string()
            ),
            "{asked:?}"
        );
    }

    #[test]
    fn a_tap_in_pixels_becomes_points_when_the_simulator_counts_in_points() {
        // A picture at half the device's size in points.
        let (address, asked) = viewer("points", (201, 437), (402, 874));
        let screen = Screen::new(&address);
        screen.look().unwrap();
        screen.tap(100.5, 218.5).unwrap();
        let asked = asked.lock().unwrap();
        assert!(
            asked.contains(&r#"POST tap {"x":201.0,"y":437.0}"#.to_string()),
            "{asked:?}"
        );
    }

    #[test]
    fn a_tap_before_any_picture_first_learns_the_pictures_size() {
        let (address, asked) = viewer("window", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        screen.tap(200.0, 400.0).unwrap();
        let asked = asked.lock().unwrap();
        assert_eq!(asked[0], "GET frame?after=0");
        assert_eq!(asked.last().unwrap(), r#"POST tap {"x":0.5,"y":0.5}"#);
    }

    #[test]
    fn a_position_outside_the_picture_is_refused_here() {
        let (address, asked) = viewer("window", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        screen.look().unwrap();
        let refused = screen.tap(401.0, 10.0).unwrap_err().to_string();
        assert!(refused.contains("outside the screenshot"), "{refused}");
        assert!(!asked
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("POST")));
    }

    #[test]
    fn long_text_is_typed_in_parts_the_simulator_takes() {
        let (address, asked) = viewer("window", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        screen.type_text(&"é".repeat(450), false).unwrap();
        let asked = asked.lock().unwrap();
        let lengths: Vec<usize> = asked
            .iter()
            .filter_map(|line| line.strip_prefix("POST type "))
            .map(|body| {
                serde_json::from_str::<Value>(body).unwrap()["text"]
                    .as_str()
                    .unwrap()
                    .chars()
                    .count()
            })
            .collect();
        assert_eq!(lengths, [200, 200, 50]);
    }

    #[test]
    fn text_chunks_preserve_accents_emojis_and_windows_line_endings() {
        let (address, asked) = viewer("window", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        let prefix = "a".repeat(TEXT_AT_ONCE - 1);
        for cluster in ["e\u{301}", "👋🏽", "👩‍💻", "🇧🇪", "\r\n"] {
            let suffix = format!("{cluster} België");
            screen
                .type_text(&format!("{prefix}{suffix}"), false)
                .unwrap();
            let mut messages = asked.lock().unwrap();
            let parts: Vec<_> = messages
                .iter()
                .filter_map(|line| line.strip_prefix("POST type "))
                .map(|body| {
                    serde_json::from_str::<Value>(body).unwrap()["text"]
                        .as_str()
                        .unwrap()
                        .to_owned()
                })
                .collect();
            assert_eq!(parts, [prefix.clone(), suffix]);
            messages.clear();
        }
    }

    #[test]
    fn invalid_input_never_empties_a_field_or_echoes_its_contents() {
        let (address, asked) = viewer("window", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        for invalid in [
            format!("private {}\0", "a".repeat(220)),
            format!("private e{}", "\u{301}".repeat(200)),
        ] {
            let problem = screen.type_text(&invalid, true).unwrap_err().to_string();
            assert!(!problem.contains("private") && problem.contains("No input was sent"));
        }
        assert!(asked.lock().unwrap().is_empty());
        let (address, _) = viewer("echo", (400, 800), (400, 800));
        let issue = Screen::new(&address)
            .type_text("private text", false)
            .unwrap_err()
            .to_string();
        assert!(issue.contains("refused") && !issue.contains("private"));
    }

    #[test]
    fn a_refusal_and_a_mac_out_of_reach_are_put_into_words() {
        let (address, _) = viewer("window", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        screen.look().unwrap();
        let refused = screen.tap(0.0, 0.0).unwrap_err().to_string();
        assert!(refused.contains("position out of range"), "{refused}");
        let away = Screen::accepted(screen.get("away"))
            .err()
            .unwrap()
            .to_string();
        assert!(away.contains("did not answer"), "{away}");
    }

    #[test]
    fn what_is_on_the_screen_comes_in_the_pictures_pixels() {
        let (address, asked) = viewer("window", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        let seen = screen.elements().unwrap();
        // The picture's size was not known, so one was taken first.
        assert_eq!(asked.lock().unwrap()[0], "GET frame?after=0");
        assert_eq!(seen.picture, (400, 800));
        assert!(seen.more);
        // The one whose position could not be read is left out.
        assert_eq!(seen.elements.len(), 4);
        assert_eq!(
            seen.elements[3].describe(),
            "button \"update\" at (200, 744), 320 by 48, behind the tab bar"
        );

        let button = &seen.elements[2];
        assert_eq!(
            (button.x, button.y, button.width, button.height),
            (200.0, 440.0, 200.0, 80.0)
        );
        assert!(button.disabled && !button.focused);
        assert_eq!(
            button.describe(),
            "button \"Sign in\" at (200, 440), 200 by 80, disabled"
        );
        assert_eq!(
            seen.elements[1].describe(),
            "text field = \"Email\" at (200, 420), 320 by 40, has the keyboard"
        );
        assert!(seen.describe().ends_with("(and more, which is not listed)"));
        // A switch says where to touch it, which is not its middle.
        assert_eq!(
            seen.elements[0].describe(),
            "switch \"Clouds\" = \"1\" at (320, 100), 320 by 40"
        );

        // A tap on an element's middle lands where the simulator has it.
        screen.tap(button.x, button.y).unwrap();
        assert_eq!(
            asked.lock().unwrap().last().unwrap(),
            r#"POST tap {"x":0.5,"y":0.55}"#
        );
    }

    #[test]
    fn what_is_on_the_screen_in_points_comes_in_pixels_too() {
        // A picture at half the device's size in points.
        let (address, _) = viewer("points", (201, 437), (402, 874));
        let screen = Screen::new(&address);
        screen.look().unwrap();
        let seen = screen.elements().unwrap();
        let button = &seen.elements[0];
        assert_eq!(
            (button.x, button.y, button.width, button.height),
            (100.0, 163.0, 180.0, 25.0)
        );
        assert!(!seen.more);
    }

    #[test]
    fn a_screen_that_cannot_be_read_says_what_to_do_instead() {
        let (address, _) = viewer("blind", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        let refused = screen.elements().err().unwrap().to_string();
        assert!(refused.contains("could not be read"), "{refused}");
        assert!(refused.contains("sim_screenshot"), "{refused}");

        // A device that has not started describing its screen is another
        // matter: that passes by itself.
        let (address, _) = viewer("waking", (400, 800), (400, 800));
        let waking = Screen::new(&address).elements().err().unwrap().to_string();
        assert!(waking.contains("still getting ready"), "{waking}");
        assert!(waking.contains("Ask again"), "{waking}");
    }

    #[test]
    fn an_element_is_waited_for_until_it_is_there_or_the_time_is_up() {
        let (address, asked) = viewer("window", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        // One that is there is found at once, by part of its name too.
        let found = screen.wait_for("sign", false, Duration::from_secs(5), &|| true);
        assert!(found.met && found.after < Duration::from_secs(2));
        assert_eq!(found.seen.unwrap().matching("sign").len(), 1);
        // One that is not there is waited for until the time is up, and the
        // screen as it was last read comes with the answer.
        let before = asked.lock().unwrap().len();
        let missing = screen.wait_for("Sign out", false, Duration::from_millis(1500), &|| true);
        assert!(!missing.met && missing.after >= Duration::from_millis(1500));
        assert!(missing.seen.is_some() && missing.trouble.is_none());
        assert!(
            asked.lock().unwrap().len() - before >= 2,
            "it was asked about more than once"
        );
        // Waiting for it to be gone is the other way round.
        assert!(
            screen
                .wait_for("Sign out", true, Duration::from_secs(5), &|| true)
                .met
        );
        assert!(
            !screen
                .wait_for("Sign in", true, Duration::from_millis(700), &|| true)
                .met
        );
        // A session that has ended is not waited on.
        let ended = screen.wait_for("Sign out", false, Duration::from_secs(30), &|| false);
        assert!(!ended.met && ended.after < Duration::from_secs(2));

        // A screen that cannot be read is asked about again, and the reason
        // is kept for the answer.
        let (address, _) = viewer("waking", (400, 800), (400, 800));
        let waking =
            Screen::new(&address).wait_for("Sign in", false, Duration::from_millis(900), &|| true);
        assert!(!waking.met && waking.seen.is_none());
        assert!(waking.trouble.unwrap().contains("still getting ready"));
    }

    #[test]
    fn a_label_is_looked_for_again_while_the_screen_arrives() {
        // The screen names nothing the first two times it is read, as one
        // does that is changing. A tap by label used to fail on the first.
        let (address, asked) = viewer("arriving", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        let seen = screen
            .looked_for("Sign in", Duration::from_secs(10), &|| true)
            .unwrap();
        assert_eq!(
            seen.named("sign in").unwrap().describe(),
            "button \"Sign in\" at (200, 326), 360 by 50"
        );
        let reads = |asked: &Arc<Mutex<Vec<String>>>| {
            asked
                .lock()
                .unwrap()
                .iter()
                .filter(|line| line.as_str() == "GET elements")
                .count()
        };
        assert_eq!(reads(&asked), 3);

        // One that is there is read once, and nothing is waited for.
        let (address, asked) = viewer("points", (201, 437), (402, 874));
        let began = Instant::now();
        let seen = Screen::new(&address)
            .looked_for("Sign in", Duration::from_secs(10), &|| true)
            .unwrap();
        assert!(seen.named("Sign in").is_ok() && began.elapsed() < Duration::from_secs(2));
        assert_eq!(reads(&asked), 1);

        // One that never comes: the patience runs out, and the list read
        // last is what the answer is made from.
        let began = Instant::now();
        let seen = Screen::new(&address)
            .looked_for("Sign out", Duration::from_millis(1200), &|| true)
            .unwrap();
        assert!(
            began.elapsed() >= Duration::from_millis(1200)
                && began.elapsed() < Duration::from_secs(5)
        );
        let none = seen.named("Sign out").unwrap_err().to_string();
        assert!(
            none.starts_with("Nothing on the screen is called \"Sign out\""),
            "{none}"
        );

        // A session that has ended is not waited on, and a screen that
        // cannot be read at all is an error, as before.
        let began = Instant::now();
        assert!(Screen::new(&address)
            .looked_for("Sign out", Duration::from_secs(30), &|| false)
            .is_ok());
        assert!(began.elapsed() < Duration::from_secs(3));
        let (address, _) = viewer("blind", (400, 800), (400, 800));
        assert!(Screen::new(&address)
            .looked_for("Sign in", Duration::from_secs(1), &|| true)
            .is_err());
    }

    #[test]
    fn a_list_that_was_cut_short_is_not_taken_for_the_whole_screen() {
        // The stand-in's list says that there is more than it lists.
        let (address, _) = viewer("window", (400, 800), (400, 800));
        let seen = Screen::new(&address).elements().unwrap();
        assert!(seen.more);
        let none = seen.named("Notes").unwrap_err().to_string();
        assert!(
            none.starts_with("Nothing that could be listed is called \"Notes\", but the list"),
            "{none}"
        );
        assert!(none.contains("it may be there all the same"), "{none}");
        // What is in the list is found as ever.
        assert!(seen.named("Clouds").is_ok());
    }

    #[test]
    fn a_field_is_emptied_where_the_session_can() {
        let (address, asked) = viewer("window", (400, 800), (400, 800));
        Screen::new(&address).clear().unwrap();
        assert_eq!(asked.lock().unwrap().last().unwrap(), "POST clear {}");
    }

    #[test]
    fn the_branch_is_read_from_the_line_about_syncing() {
        assert_eq!(
            branch_in("  ✓ Source synced  2 files changed · agent-trial@3a9ef70").as_deref(),
            Some("agent-trial")
        );
        assert_eq!(
            branch_in("  ✓ Source synced  no local changes · feature/sign-in@1a2b3c4").as_deref(),
            Some("feature/sign-in")
        );
        assert_eq!(
            branch_in("  ✓ Session #39 started  https://github.com/o/n/actions/runs/1"),
            None
        );
        assert_eq!(branch_in("  ✓ Source synced"), None);
    }

    #[test]
    fn a_step_in_progress_is_named_only_while_it_is_the_last_line() {
        let lines = |text: &[&str]| text.iter().map(|line| line.to_string()).collect::<Vec<_>>();
        let printed = lines(&[
            "  ✓ Source synced",
            "  … Compile",
            "  ✓ Compile                        58s",
            "  … Boot simulator",
        ]);
        assert_eq!(
            current(printed.clone()),
            lines(&[
                "  ✓ Source synced",
                "  ✓ Compile                        58s",
                "  … Boot simulator"
            ])
        );
        // Once anything follows it, the step is over.
        let mut done = printed;
        done.push("  ✓ Boot simulator                 2m 10s".to_string());
        assert!(current(done).iter().all(|line| !line.contains('…')));
        assert!(current(Vec::new()).is_empty());
        // The line is the one the commands print.
        assert!(names_a_step_in_progress(&ui::doing("Compile")));
    }

    #[test]
    fn a_rebuilt_app_is_waited_for_until_it_shows_something() {
        // One that lists its elements is not waited for beyond its start.
        let (address, asked) = viewer("window", (400, 800), (400, 800));
        let began = Instant::now();
        Screen::new(&address).wait_for_app(&|| true);
        assert!(began.elapsed() >= LAUNCH && began.elapsed() < LAUNCH + Duration::from_secs(5));
        assert_eq!(asked.lock().unwrap().as_slice(), ["GET elements"]);

        // A simulator that cannot say is asked once, and not waited for.
        let (address, asked) = viewer("waking", (400, 800), (400, 800));
        let began = Instant::now();
        Screen::new(&address).wait_for_app(&|| true);
        assert!(began.elapsed() < LAUNCH + Duration::from_secs(5));
        assert_eq!(asked.lock().unwrap().len(), 1);

        // A session that has ended is not asked at all.
        let (address, asked) = viewer("window", (400, 800), (400, 800));
        Screen::new(&address).wait_for_app(&|| false);
        assert!(asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_simulator_that_never_described_anything_is_not_taken_for_an_empty_screen() {
        let (address, _) = viewer("silent", (400, 800), (400, 800));
        let seen = Screen::new(&address).elements().unwrap();
        assert!(seen.elements.is_empty());
        assert_eq!(seen.silent, Some(95));
        let nothing = seen.nothing();
        assert!(
            nothing.contains("described nothing on its screen in the 95 seconds"),
            "{nothing}"
        );
        assert!(nothing.contains("has not started"), "{nothing}");
        assert!(!nothing.contains("has a name"), "{nothing}");
        // A tap by name says the same, and not that the name is missing.
        let unfound = seen.named("Sign in").unwrap_err().to_string();
        assert!(
            unfound.starts_with("\"Sign in\" could not be looked for."),
            "{unfound}"
        );
        assert!(unfound.contains("ask again"), "{unfound}");

        // One that has described a screen before does have an empty screen.
        let empty = screenful(Vec::new());
        assert!(empty
            .nothing()
            .starts_with("Nothing on the screen has a name."));
        let unfound = empty.named("Sign in").unwrap_err().to_string();
        assert!(
            unfound.contains("Nothing on the screen has a name."),
            "{unfound}"
        );
    }

    #[test]
    fn what_the_app_printed_and_why_it_stopped_is_told_in_words() {
        let (address, _) = viewer("crashed", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        assert!(!screen.app_stopped());
        let log = screen.logs().unwrap();
        assert_eq!(log.running, Some(false));
        // Asking for what it printed is also learning that it has stopped.
        assert!(screen.app_stopped());
        let told = log.describe(40, None);
        assert_eq!(
            told,
            "The app is not running: it stopped or crashed.\n\
             It crashed at 2026-12-06 14:20:11.00 +0000: EXC_BREAKPOINT SIGTRAP.\n  \
             Skyline/NotesView.swift:41: Fatal error: A note cannot be called crash\n\
             Where it was, the newest call first:\n  \
             libswiftCore.dylib  _assertionFailure(_:_:file:line:flags:)\n  \
             Skyline  NotesView.add() (NotesView.swift:41)\n\
             What it printed (2 lines):\n  Notes: 2 so far\n  Adding a note called crash\n\
             What it wrote as errors, its log messages among them (1 line):\n  \
             Skyline/NotesView.swift:41: Fatal error: A note cannot be called crash"
        );
        // Only the end of it, when less is asked for than there is.
        let short = log.describe(1, None);
        assert!(
            short.contains("What it printed (the last line):\n  Adding a note called crash\n"),
            "{short}"
        );
        assert!(!short.contains("2 so far"), "{short}");
        // Only the lines with some words in them, whatever their capitals.
        let some = log.describe(40, Some(" SO FAR "));
        assert!(
            some.contains("What it printed with \"SO FAR\" in it (1 line):\n  Notes: 2 so far\n"),
            "{some}"
        );
        assert!(
            some.ends_with("It has written nothing as an error with \"SO FAR\" in it."),
            "{some}"
        );
        let none = log.describe(40, Some("zebra"));
        assert!(
            none.contains("It has printed nothing with \"zebra\" in it."),
            "{none}"
        );

        // An app that runs and has said nothing.
        let (address, _) = viewer("window", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        assert_eq!(
            screen.logs().unwrap().describe(40, None),
            "The app is running.\nIt has printed nothing."
        );
        assert!(!screen.app_stopped());
        // One that was started from the home screen after a crash.
        let again = AppLog {
            running: Some(true),
            watched: false,
            output: "before\n".to_string(),
            errors: String::new(),
            crash: Some(Crash {
                kind: String::new(),
                said: Vec::new(),
                frames: Vec::new(),
                at: String::new(),
            }),
        }
        .describe(40, None);
        assert!(
            again.contains("It crashed, and was started again since: the report does not say how."),
            "{again}"
        );
        // One that has stopped, and of which macOS has written nothing yet.
        let fresh = AppLog {
            running: Some(false),
            watched: true,
            output: String::new(),
            errors: "Skyline/NotesView.swift:41: Fatal error: no\n".to_string(),
            crash: None,
        }
        .describe(40, None);
        assert!(
            fresh.contains("has not written its report of that yet"),
            "{fresh}"
        );
        assert!(
            fresh.ends_with("(1 line):\n  Skyline/NotesView.swift:41: Fatal error: no"),
            "{fresh}"
        );
        assert!(
            again.ends_with("is not kept: the lines above are from before."),
            "{again}"
        );

        // A Mac that cannot read it, and a session from before it could.
        let (address, _) = viewer("blind", (400, 800), (400, 800));
        let unread = Screen::new(&address).logs().err().unwrap().to_string();
        assert!(
            unread.contains("could not be read") && unread.contains("Try again"),
            "{unread}"
        );
        let (address, _) = viewer("points", (201, 437), (402, 874));
        let old = Screen::new(&address).logs().err().unwrap().to_string();
        assert_eq!(old, "This session cannot say what the app printed.");
    }

    #[test]
    fn something_that_changes_nothing_is_asked_again_when_the_mac_drops_out() {
        let (address, asked) = viewer("flaky", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        screen.look().unwrap();
        let seen = screen.elements().unwrap();
        assert_eq!(seen.elements.len(), 1);
        let times = asked
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.as_str() == "GET elements")
            .count();
        assert_eq!(times, 3);
    }

    #[test]
    fn a_tap_is_sent_once_and_says_whether_it_can_have_happened() {
        // The Mac did not answer: the tap may have arrived.
        let (address, asked) = viewer("lost", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        screen.look().unwrap();
        let unsure = screen.tap(100.0, 600.0).unwrap_err().to_string();
        assert!(
            unsure.contains("after the tap was sent, so it may or may not have happened"),
            "{unsure}"
        );
        assert!(
            unsure.contains("Look with sim_screenshot or sim_elements before sending it again"),
            "{unsure}"
        );
        // It was sent once, and not again.
        let taps = asked
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("POST tap"))
            .count();
        assert_eq!(taps, 1);
        let unsure = screen.clear().unwrap_err().to_string();
        assert!(
            unsure.contains("after the emptying of the field was sent"),
            "{unsure}"
        );

        // The Mac was never reached: nothing happened, and that is said.
        let (address, asked) = viewer("unreached", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        screen.look().unwrap();
        let unsent = screen
            .swipe((200.0, 700.0), (200.0, 100.0), 0.3)
            .unwrap_err()
            .to_string();
        assert!(
            unsent.contains("so the swipe was not sent and nothing has changed"),
            "{unsent}"
        );
        let unsent = screen.home().unwrap_err().to_string();
        assert!(
            unsent.contains("the press of home was not sent"),
            "{unsent}"
        );
        let posts = asked
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("POST"))
            .count();
        assert_eq!(posts, 2);
    }

    #[test]
    fn text_that_stops_halfway_says_how_much_was_typed() {
        // The first part arrives, the second one finds the Mac gone.
        let (address, asked) = viewer("halfway", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        let stopped = screen
            .type_text(&"a".repeat(TEXT_AT_ONCE + 5), false)
            .unwrap_err()
            .to_string();
        assert!(
            stopped.starts_with(&format!(
                "The first {TEXT_AT_ONCE} characters were typed. Then: The Mac did not answer after the text was sent"
            )),
            "{stopped}"
        );
        assert_eq!(
            asked
                .lock()
                .unwrap()
                .iter()
                .filter(|line| line.starts_with("POST type"))
                .count(),
            2
        );
    }

    #[test]
    fn a_picture_of_a_stopped_app_says_so() {
        let (address, _) = viewer("crashed", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        screen.look().unwrap();
        assert!(screen.app_stopped());
        // And so does the Mac's description of itself.
        let screen = Screen::new(&address);
        screen.learn().unwrap();
        assert!(screen.app_stopped());
        // An app that crashed as it started is found gone, with its report.
        let left = screen.stopped_after_start(&|| true).unwrap();
        assert_eq!(left.crash.unwrap().kind, "EXC_BREAKPOINT SIGTRAP");

        let (address, _) = viewer("window", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        screen.look().unwrap();
        screen.learn().unwrap();
        assert!(!screen.app_stopped());
        assert!(screen.stopped_after_start(&|| true).is_none());
    }

    #[test]
    fn long_output_is_cut_to_its_last_lines() {
        let (lines, more) = last_lines("one\n\n  two  \nthree\n", 2, None);
        assert_eq!(lines, ["  two", "three"]);
        assert!(more);
        let (lines, more) = last_lines("one\ntwo\n", 5, None);
        assert_eq!((lines.len(), more), (2, false));
        let (lines, more) = last_lines("One\ntwo\nthree\n", 5, Some("O"));
        assert_eq!(
            (lines, more),
            (vec!["One".to_string(), "two".to_string()], false)
        );
        // What the Mac handed out was itself only the end.
        let (_, more) = last_lines(&"x".repeat(MOST_KEPT), 5, None);
        assert!(more);
        let (lines, _) = last_lines(&"é".repeat(LONGEST_LINE + 10), 5, None);
        assert_eq!(lines[0].chars().count(), LONGEST_LINE + 1);
        assert!(lines[0].ends_with('…'));
        assert_eq!(counted(1, false), "1 line");
        assert_eq!(counted(3, true), "the last 3 lines");
    }

    #[test]
    fn a_rebuild_that_the_mac_failed_is_not_called_a_change_that_did_not_build() {
        let rebuilt = |errors: &[&str], mac: bool| Rebuilt {
            branch: "agent-trial".to_string(),
            sha: "73dc4c1".to_string(),
            changed: 1,
            errors: errors.iter().map(|line| line.to_string()).collect(),
            mac,
            seconds: 80,
            sending: 6,
            built: false,
            restarted: false,
        };
        // Session #53: the build tool did not find the simulator the app
        // was running on, and the answer sent the agent to look at its code.
        let device = "xcodebuild: error: Unable to find a device matching the provided destination specifier:";
        let report = Rebuild::Done(rebuilt(&[device], true), None)
            .report()
            .unwrap();
        assert!(report.failed);
        assert!(
            report.text.starts_with(
                "The Mac could not rebuild the app, and that is not the change's doing \
                 (1 file changed \u{b7} agent-trial@73dc4c1)."
            ),
            "{}",
            report.text
        );
        assert!(
            report.text.contains("Call sim_reload again"),
            "{}",
            report.text
        );
        assert!(
            report.text.ends_with(&format!("\n  {device}")),
            "{}",
            report.text
        );
        assert!(!report.text.contains("did not build"), "{}", report.text);

        // The compiler's complaint is still the change's.
        let code = "Sources/Skyline/NotesView.swift:41:9: error: cannot find 'x' in scope";
        let report = Rebuild::Done(rebuilt(&[code], false), None)
            .report()
            .unwrap();
        assert!(
            report.failed
                && report
                    .text
                    .starts_with("The change did not build (1 file changed"),
            "{}",
            report.text
        );
        assert!(!report.text.contains("sim_reload again"));
        assert!(Rebuild::Never.report().is_none());
    }

    #[test]
    fn a_message_written_many_times_is_shown_once() {
        // The app's errors as session #47 had them: the keyboard's two
        // lines at every key, and the app's own line after them.
        let haptic = |at: u32| {
            format!(
                "2026-12-06 14:55:14.{at}+0000 Skyline[4601:34467] [UIKBFeedbackGenerator] \
                 <_UIKBFeedbackGenerator: 0x1149dc600>: Error creating CHHapticPattern\n\
                 2026-12-06 14:55:14.{at}+0000 Skyline[4601:34467]        CHHapticPattern.mm:487   Failed to read\n"
            )
        };
        let mut errors: String = (558756..558772).map(haptic).collect();
        errors.push_str("2026-12-06 14:55:14.762178+0000 Skyline[4601:19438] [notes] there were 0 notes before this one\n");
        errors
            .push_str("Skyline/NotesView.swift:110: Fatal error: A note cannot be called crash\n");
        errors.push_str(
            "2026-12-06 14:55:15.000001+0000 Skyline[4601:19438] Skyline/NotesView.swift:110: Fatal error: A note cannot be called crash\n",
        );
        let kept = once(&errors);
        let lines: Vec<&str> = kept.lines().collect();
        assert_eq!(lines.len(), 4, "{kept}");
        assert!(
            lines[0].contains("558771") && lines[0].ends_with("(16 times, this the last)"),
            "{kept}"
        );
        assert!(
            lines[1].contains("CHHapticPattern.mm:487")
                && lines[1].ends_with("(16 times, this the last)")
        );
        assert!(lines[2].ends_with("[notes] there were 0 notes before this one"));
        assert!(
            lines[3].starts_with("2026-12-06 14:55:15.000001")
                && lines[3].ends_with("(2 times, this the last)")
        );

        // A long line keeps its count: seen in session #50, where the
        // keyboard's lines, 411 characters each, had theirs cut off.
        let long = format!("[k] {}\n", "y".repeat(500));
        let (lines, _) = last_lines(&once(&long.repeat(3)), 5, None);
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].ends_with("…  (3 times, this the last)"),
            "{}",
            lines[0]
        );
        assert!(lines[0].chars().count() <= LONGEST_LINE);

        // Two messages that differ in what they say stay two, and so does
        // an address that is part of another word.
        assert_eq!(once("[a] 1 note\n[a] 2 notes\n").lines().count(), 2);
        assert_eq!(
            message("at 0x1149dc600 and 0xFF, box 10x20"),
            "at 0x and 0x, box 10x20"
        );
        assert_eq!(
            message("2026-12-06 14:55:14.5+0000 App[1:2] hello"),
            "hello"
        );
        assert_eq!(message("[notes] hello"), "[notes] hello");

        // The app's log, as the tool gives it.
        let log = AppLog {
            running: Some(true),
            watched: true,
            output: String::new(),
            errors,
            crash: None,
        };
        let said = log.describe(40, None);
        assert!(said.contains("(4 lines)"), "{said}");
        assert!(
            said.contains("there were 0 notes before this one"),
            "{said}"
        );
    }

    fn element(kind: &str, label: &str, value: &str) -> Element {
        Element {
            kind: kind.to_string(),
            label: label.to_string(),
            value: value.to_string(),
            x: 10.0,
            y: 20.0,
            width: 30.0,
            height: 40.0,
            disabled: false,
            selected: false,
            focused: false,
            covered: false,
        }
    }

    fn screenful(elements: Vec<Element>) -> Elements {
        Elements {
            elements,
            more: false,
            picture: (400, 800),
            silent: None,
        }
    }

    #[test]
    fn an_element_is_found_by_what_it_is_called() {
        let seen = screenful(vec![
            element("text", "Sign in", ""),
            element("button", "Sign in", ""),
            element("button", "Sign in with Apple", ""),
            element("text field", "", "Email"),
            element("image", "Lock", ""),
            Element {
                disabled: true,
                ..element("button", "Delete", "")
            },
            element("button", "Delete", ""),
            element("button", "Cancel", ""),
            element("button", "Cancel", ""),
            element("heading", "Commands", ""),
            element("tab", "Commands", ""),
            Element {
                covered: true,
                ..element("button", "update", "")
            },
            element("text", "update", ""),
            Element {
                covered: true,
                ..element("button", "doctor", "")
            },
        ]);
        // The whole name before a part of it, and the button before the text.
        assert_eq!(seen.named("sign in").unwrap(), &seen.elements[1]);
        assert_eq!(seen.named("with Apple").unwrap(), &seen.elements[2]);
        // A field without a label goes by what it holds.
        assert_eq!(seen.named(" Email ").unwrap(), &seen.elements[3]);
        // A picture is found when nothing else has the name.
        assert_eq!(seen.named("lock").unwrap(), &seen.elements[4]);
        // The one that can be used, not the one that cannot.
        assert_eq!(seen.named("Delete").unwrap(), &seen.elements[6]);
        // The tab, not the heading of the screen it opens.
        assert_eq!(seen.named("commands").unwrap(), &seen.elements[10]);
        // The one that can be reached, even if it is only a text, before
        // the one behind the tab bar. One that is only there is still found.
        assert_eq!(seen.named("update").unwrap(), &seen.elements[12]);
        let behind = seen.named("doctor").unwrap();
        assert!(behind.covered);
        assert!(
            behind.describe().ends_with(", behind the tab bar"),
            "{}",
            behind.describe()
        );

        let several = seen.named("Cancel").unwrap_err().to_string();
        assert!(several.contains("fits 2 things"), "{several}");
        assert!(
            several.contains("button \"Cancel\" at (10, 20), 30 by 40"),
            "{several}"
        );

        let none = seen.named("Sign out").unwrap_err().to_string();
        assert!(
            none.contains("Nothing on the screen is called \"Sign out\""),
            "{none}"
        );
        assert!(none.contains("text field = \"Email\""), "{none}");
    }

    #[test]
    fn a_session_that_is_gone_says_so() {
        // Nothing listens on this address.
        let server = Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        drop(server);
        let screen = Screen::new(&format!("http://127.0.0.1:{port}/abc123/"));
        let gone = screen.look().err().unwrap().to_string();
        assert!(gone.contains("not answering"), "{gone}");
    }

    #[test]
    fn the_mac_describes_the_simulator() {
        let (address, _) = viewer("window", (400, 800), (400, 800));
        let screen = Screen::new(&address);
        screen.learn().unwrap();
        let facts = lock(&screen.facts);
        assert!(facts.known && facts.fractions);
        assert_eq!(facts.device, "iPhone 17 Pro · iOS 26.5 · 3-core Mac");
        assert!(facts.ends.is_some());
    }

    #[test]
    fn lines_for_a_person_at_a_terminal_are_not_passed_on() {
        assert!(worth_telling("  ✓ Start macOS runner             12s"));
        assert!(!worth_telling(
            "  › Viewer  http://127.0.0.1:62647/279a8a12eea1e488f08e19b4/"
        ));
        assert!(!worth_telling(
            "    End it from the viewer, or press Ctrl+C here."
        ));
        assert!(!worth_telling(
            "    Save a file and the app is rebuilt in this session."
        ));
    }
}
