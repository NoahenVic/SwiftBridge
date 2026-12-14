//! The tools the server offers, and what each one does.

use super::job::Job;
use super::picture::Picture;
use super::session::{current, worth_telling, Phase, Session, Waited};
use crate::commands::build;
use crate::{config, proc, ui};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How long a tool waits for something slow when it is not told how long.
/// Short enough for clients that give up on a call after a minute.
const DEFAULT_WAIT: u64 = 50;
const LONGEST_WAIT: u64 = 300;
/// How long a session stays open when it is not told how long, in minutes.
const DEFAULT_MINUTES: u64 = 15;
/// Time the app is given to react to a touch before its picture is taken.
const SETTLE: Duration = Duration::from_millis(700);
/// How long an element is waited for when the call does not say, and at most.
const DEFAULT_WAIT_FOR: f64 = 15.0;
const LONGEST_WAIT_FOR: f64 = 50.0;
/// The most text typed by one call.
const LONGEST_TEXT: usize = 2000;
/// How many lines of what the app printed `sim_logs` gives, when it is not
/// told, and at most.
const DEFAULT_LOG_LINES: f64 = 40.0;
const MOST_LOG_LINES: f64 = 200.0;
/// What is said with a picture, or with the session's state, when the app
/// in it is no longer running.
/// For how long a tap by label looks for an element that is not there yet.
/// The demo's sign-in takes 7 to 9 seconds to show its tabs on a 3-core Mac.
const LABEL_PATIENCE: Duration = Duration::from_secs(10);

const APP_STOPPED: &str = "The app is not running: it stopped or crashed, so the simulator shows \
what is left without it. sim_logs says what it printed and why it stopped. sim_reload starts it \
again, with your changes when there are any.";
/// What a new app can start as: the names `swiftbridge create --template` takes.
const TEMPLATES: [&str; 2] = ["swiftui", "demo"];

/// What the server tells a client about itself and how to use it.
pub const INSTRUCTIONS: &str = "SwiftBridge builds and runs iOS apps from a computer that is not a Mac, \
on GitHub's macOS runners. Use `build` to check that a project compiles; it returns a screenshot of the \
app in the iOS Simulator. To try the app out, open one live session with `sim_start` and keep using it: \
look with `sim_screenshot`, or with `sim_elements`, which lists what is on the screen by name and \
where; act with `sim_tap`, `sim_swipe`, `sim_type` and `sim_press`; when a screen takes a moment \
to arrive, `sim_wait` waits for an element by its label instead of guessing how long. When the \
app misbehaves or is gone from the screen, `sim_logs` gives what it printed and, after a crash, why and \
where it crashed. After \
editing the app's source call `sim_reload`, which rebuilds the app inside the open session in a quarter of \
a minute to three minutes, depending on the Mac and on how much changed. \
A session takes 5 to 12 minutes to start, so do not open a new one for every change. \
Positions are pixels in the newest screenshot, measured from its top-left corner; `sim_tap` also \
takes the label of an element instead. A tool that has to \
wait returns after about 50 seconds with what has happened so far; call `sim_status` or `build_status` \
to keep waiting. Building and sessions commit the project's changes and push them to its GitHub \
repository, and use the user's GitHub Actions minutes when that repository is private. Call `sim_end` \
when you are done, so the Mac is released.";

/// One call of a tool, as the client sees it while it runs.
pub struct Call<'a> {
    /// Set when the client no longer wants the answer.
    pub cancelled: &'a AtomicBool,
    /// Tells the client what is happening.
    pub progress: &'a dyn Fn(&str),
}

/// What a tool answers.
pub struct Answer {
    pub text: String,
    pub picture: Option<Picture>,
    pub failed: bool,
}

impl Answer {
    fn ok(text: impl Into<String>) -> Answer {
        Answer {
            text: text.into(),
            picture: None,
            failed: false,
        }
    }

    fn failed(text: impl Into<String>) -> Answer {
        Answer {
            failed: true,
            ..Answer::ok(text)
        }
    }

    /// Adds a picture of the screen, and what its positions mean.
    fn showing(mut self, picture: Picture) -> Answer {
        if let Some((width, height)) = picture.size() {
            self.text.push_str(&format!(
                "\nThe screenshot is {width} by {height} pixels. Positions are pixels in it, from its top-left corner."
            ));
        }
        self.picture = Some(picture);
        self
    }
}

/// A build that was started here.
struct Building {
    job: Job,
    dir: PathBuf,
}

pub struct Tools {
    /// This program, to run its other commands with.
    program: PathBuf,
    /// The folder the server was started in: the project, unless a tool is
    /// told otherwise.
    home: PathBuf,
    building: Mutex<Option<Arc<Building>>>,
    session: Mutex<Option<Arc<Session>>>,
}

/// The description of every tool, as `tools/list` gives it.
pub fn list() -> Value {
    let project = json!({
        "type": "string",
        "description": "The app's folder: the one that holds swiftbridge.toml. Leave out when the server was started in that folder, as it is when the client was. When in doubt, give the full path."
    });
    let wait = json!({
        "type": "number",
        "description": "How long to wait before answering with what has happened so far, in seconds. 50 when left out, 300 at most."
    });
    let device = json!({
        "type": "string",
        "description": "The simulator to run on, for example \"iPhone 17 Pro\". Leave out to use the project's own choice."
    });
    let repository = json!({
        "type": "boolean",
        "description": "Create a private GitHub repository for the project if it has none. Ask the user before setting this."
    });
    let look = json!({
        "type": "boolean",
        "description": "Answer with a screenshot taken just after. On unless set to false."
    });
    let x = |what: &str| json!({ "type": "number", "description": format!("{what}, in pixels from the left edge of the newest screenshot.") });
    let y = |what: &str| json!({ "type": "number", "description": format!("{what}, in pixels from the top edge of the newest screenshot.") });

    let tool = |name: &str,
                title: &str,
                description: &str,
                properties: Value,
                required: &[&str],
                read_only: bool| {
        json!({
            "name": name,
            "title": title,
            "description": description,
            "inputSchema": { "type": "object", "properties": properties, "required": required },
            "annotations": { "title": title, "readOnlyHint": read_only, "openWorldHint": true },
        })
    };

    json!([
        tool(
            "doctor",
            "Check this machine",
            "Checks that git and the GitHub CLI are installed, that the user is signed in to GitHub, and that the project is in order. Start here when another tool fails for a reason that is not in the app's code.",
            json!({ "project": project }),
            &[],
            true,
        ),
        tool(
            "create_app",
            "Create a new iOS app",
            "Creates a new SwiftUI app project in a folder of its own: source, an Xcode project description and the build workflow. It starts as one empty screen, or as the demo app when `template` is demo. Nothing is sent to GitHub until the app is first built.",
            json!({
                "name": { "type": "string", "description": "The app's name, for example MyApp: letters and digits, starting with a letter." },
                "folder": { "type": "string", "description": "The folder to make the app's folder in. Leave out to use the folder the server was started in." },
                "bundle_id": { "type": "string", "description": "The bundle identifier, for example com.example.MyApp. Leave out for a default." },
                "template": { "type": "string", "enum": TEMPLATES, "description": "What the app starts as. swiftui (the default) is one screen, ready for your own code. demo is a finished app about SwiftBridge: a sign-in screen and four tabs, with its icon and its mascot." },
            }),
            &["name"],
            false,
        ),
        tool(
            "build",
            "Build the app",
            "Builds the app on a macOS runner and runs it once in the iOS Simulator. Commits the project's changes and pushes them to its GitHub repository first. Answers with the compiler's errors when the build fails, and with a screenshot of the running app when it succeeds. A build takes 2 to 5 minutes. If it is still running after the wait, call build_status. With `ipa` it also brings back an unsigned .ipa for a real iPhone. Tell the user where the file is and leave signing and installation to them. They can choose automatic or manual signing with `swiftbridge install` in their own terminal. There is no tool for this. Never ask for signing files or credentials.",
            json!({ "project": project, "release": { "type": "boolean", "description": "Build the Release configuration instead of Debug." }, "ipa": { "type": "boolean", "description": "Also build for a real iPhone and bring back an unsigned .ipa. Adds a second compile to the build. Leave out unless the user wants the app on their own phone." }, "device": device, "both_displays": { "type": "boolean", "description": "For iPhone Duo, also save separate outer and inner screenshots. The preview remains the outer display." }, "create_repository": repository, "wait_seconds": wait }),
            &[],
            false,
        ),
        tool(
            "build_status",
            "Wait for the build",
            "Waits for the build that `build` started and answers with its result, or with how far it is. Answers at once when the build is done.",
            json!({ "wait_seconds": wait }),
            &[],
            true,
        ),
        tool(
            "sim_start",
            "Open a live simulator",
            "Opens a live session: the app running in the iOS Simulator on a macOS runner, which the other sim_ tools can see and touch. Puts SwiftBridge's session files in the project first (a workflow and two helper files under .github, renewed when they are from another version), then commits the project's changes and pushes them to its GitHub repository. Starting usually takes 5 to 12 minutes: the session opens only once the simulator lists and pictures its screen quickly, which a small Mac takes up to four minutes to get to, and that wait is not taken from the session's minutes. When it is not done within the wait, call sim_status, which names the step that is going on. Only one session is open at a time. Answers with a screenshot once the simulator is live.",
            json!({
                "project": project,
                "minutes": { "type": "number", "description": "The longest the session may stay open once the simulator is live, from 1 to 30 minutes. 15 when left out. The time it takes to start does not count. A session cannot be made longer afterwards, so ask for 30 when you mean to change the app and reload it: a reload and getting back to the screen you were on takes about two minutes." },
                "device": device,
                "create_repository": repository,
                "open_viewer": { "type": "boolean", "description": "Also open the live simulator in the user's browser, so they can watch and touch it too." },
                "wait_seconds": wait,
            }),
            &[],
            false,
        ),
        tool(
            "sim_status",
            "Check the session",
            "Says where the session stands: starting, live (with the time it has left and how the last rebuild went) or ended. While the session is starting or the app is being rebuilt, waits for that to finish first.",
            json!({ "wait_seconds": wait }),
            &[],
            true,
        ),
        tool(
            "sim_screenshot",
            "Look at the simulator",
            "Takes a picture of the simulator as it is now. Positions for sim_tap and sim_swipe are pixels in the newest picture.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "sim_elements",
            "List what is on the screen",
            "Lists what the app shows, by name: each button, field, switch, tab and piece of text, with what it holds and where to tap it in the newest screenshot's pixels. Use it to find where to tap without guessing from a picture, and to check that a screen has arrived before acting on it. It reads what the app tells iOS accessibility, so something the app only draws is not listed; sim_screenshot shows that. An element marked as behind the tab bar cannot be tapped where it is: swipe the list up first.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "sim_wait",
            "Wait for an element",
            "Waits until an element with this label is on the screen, or with `gone` until none is, and answers as soon as that is so. Use it after an action whose result takes a moment, such as signing in or loading, instead of guessing how long to wait. When the time is up it answers with an error and with what is on the screen. On a slow Mac one look at the screen can take many seconds, so the answer may come later than `seconds`.",
            json!({
                "label": { "type": "string", "description": "The label to wait for, as sim_elements lists it. Capitals do not matter, and part of a label will do." },
                "gone": { "type": "boolean", "description": "Wait until no element with this label is left, instead of until one is there." },
                "seconds": { "type": "number", "description": "The longest to wait, from 1 to 50 seconds. 15 when left out." },
                "screenshot": { "type": "boolean", "description": "Also answer with a screenshot. Off unless set to true." },
            }),
            &["label"],
            true,
        ),
        tool(
            "sim_logs",
            "Read what the app printed",
            "Gives what the app has printed since it was last started (print, NSLog and its log messages), whether it is still running, and after a crash why and where it crashed: the kind of crash, the message of a fatal error, and the calls it was in. Use it when the app misbehaves, shows the home screen instead of itself, or stops right after a rebuild. Among the errors, a message that was written many times is given once, where it was written last, with how often.",
            json!({
                "lines": { "type": "number", "description": "How many of the last lines to give, of what it printed and of what it wrote as errors, from 1 to 200. 40 when left out." },
                "containing": { "type": "string", "description": "Give only the lines that have these words in them, whatever their capitals. The system writes messages of its own among the app's errors, so use this to find the app's: a word from the message, or the category of its Logger." },
            }),
            &[],
            true,
        ),
        tool(
            "sim_tap",
            "Tap",
            "Taps the simulator's screen: at a position taken from the newest screenshot, or on the element that `label` names. Give `x` and `y`, or `label`. When no element has that label yet, the tap looks again for about 10 seconds before it gives up (longer on a slow Mac, where one look takes seconds), so a screen that is just arriving, or a field that was just typed into, needs no sim_wait first.",
            json!({
                "x": x("Where to tap"),
                "y": y("Where to tap"),
                "label": { "type": "string", "description": "The label of the element to tap, as sim_elements lists it, for example \"Sign in\". Capitals do not matter, and a field without a label goes by its placeholder. Used instead of x and y." },
                "screenshot": look,
            }),
            &[],
            false,
        ),
        tool(
            "sim_swipe",
            "Swipe",
            "Drags a finger across the simulator's screen. To scroll a list down, swipe from low on the screen to high.",
            json!({
                "x1": x("Where the finger goes down"), "y1": y("Where the finger goes down"),
                "x2": x("Where the finger lifts"), "y2": y("Where the finger lifts"),
                "seconds": { "type": "number", "description": "How long the swipe takes, from 0.05 to 3 seconds. 0.3 when left out." },
                "screenshot": look,
            }),
            &["x1", "y1", "x2", "y2"],
            false,
        ),
        tool(
            "sim_type",
            "Type text",
            "Types into the focused field. Tap it first. A line break presses Return. With `replace`, the field is cleared first. Omit text to clear it only. Accents and emoji may use the simulator clipboard. iOS may ask for paste permission, capitalise or correct a word. Use test data and check the field with sim_elements before retrying.",
            json!({
                "text": { "type": "string", "description": "The text to type, up to 2000 characters." },
                "replace": { "type": "boolean", "description": "Empty the field before typing, so that the text replaces what it holds." },
                "screenshot": look,
            }),
            &[],
            false,
        ),
        tool(
            "sim_press",
            "Press a key",
            "Presses a key: return, tab or delete on the keyboard, or home, which leaves the app for the home screen.",
            json!({
                "key": { "type": "string", "enum": ["return", "tab", "delete", "home"], "description": "The key to press: return, tab, delete, or home." },
                "times": { "type": "number", "description": "How many times to press it, up to 50. Once when left out." },
                "screenshot": look,
            }),
            &["key"],
            false,
        ),
        tool(
            "sim_reload",
            "Rebuild the app in the session",
            "Call this after editing the app's source. Commits the project's changes, pushes them to its GitHub repository, rebuilds the app inside the open session and starts it again. That takes from a quarter of a minute to three minutes, depending on the Mac and on how much changed, against the 5 to 12 minutes of a new session. Answers with the compiler's errors when the change does not build, and with a screenshot, taken once the new app shows its screen, when it does. The new app starts from its first screen, and what the old one held in memory is gone. A change that does not build stays committed and pushed; the app from before keeps running. When the Mac could not rebuild the app for a reason that is not in the code, the answer says so: call sim_reload again then, and leave the code as it is.",
            json!({ "wait_seconds": wait }),
            &[],
            false,
        ),
        tool(
            "sim_open_viewer",
            "Show the simulator to the user",
            "Opens the live simulator in the user's browser, so they can watch what happens and touch it themselves.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "sim_end",
            "End the session",
            "Ends the live session and releases the Mac. Call it when you are done; a session that is left open keeps a Mac busy until its time runs out.",
            json!({}),
            &[],
            false,
        ),
    ])
}

/// Whether there is a tool of this name.
pub fn has(name: &str) -> bool {
    list()
        .as_array()
        .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == name))
}

fn text<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args[name]
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn flag(args: &Value, name: &str, default: bool) -> bool {
    args[name].as_bool().unwrap_or(default)
}

fn number(args: &Value, name: &str) -> Result<f64> {
    args[name]
        .as_f64()
        .filter(|number| number.is_finite())
        .ok_or_else(|| anyhow!("`{name}` is needed, and must be a number."))
}

fn wait(args: &Value) -> Duration {
    let seconds = args["wait_seconds"].as_f64().unwrap_or(DEFAULT_WAIT as f64);
    Duration::from_secs_f64(seconds.clamp(0.0, LONGEST_WAIT as f64))
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What a command printed, as one text without the terminal's indentation.
fn printed(lines: &[String]) -> String {
    lines
        .iter()
        .map(|line| line.strip_prefix("  ").unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The number of the newest build that the lines name, as in "Build #5".
fn build_number(lines: &[String]) -> Option<u64> {
    lines.iter().rev().find_map(|line| {
        let digits: String = line
            .split_once("Build #")?
            .1
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse().ok()
    })
}

/// What to do next, for failures that the agent can help the user out of.
fn advice(lines: &[String]) -> &'static str {
    if lines.iter().any(|line| line.contains("not on GitHub yet")) {
        "\n\nThis project has no GitHub repository yet. Ask the user whether a private one may be \
         created for it, then call this again with create_repository set to true."
    } else if lines
        .iter()
        .any(|line| line.contains("not signed in to GitHub"))
    {
        "\n\nThe user has to sign in themselves: ask them to run `gh auth login` in a terminal."
    } else {
        ""
    }
}

/// Waits while `busy` says so, for `limit` at most, telling the client each
/// new line that `job` prints.
fn follow(call: &Call, job: &Job, limit: Duration, busy: &dyn Fn() -> bool) {
    let until = Instant::now() + limit;
    let mut told = job.lines().len();
    loop {
        let lines = job.lines();
        for line in lines.iter().skip(told).filter(|line| worth_telling(line)) {
            (call.progress)(line.trim());
        }
        told = lines.len();
        if !busy() || Instant::now() >= until || call.cancelled.load(Ordering::Relaxed) {
            return;
        }
        thread::sleep(Duration::from_millis(150));
    }
}

impl Tools {
    pub fn new(program: PathBuf, home: PathBuf) -> Tools {
        Tools {
            program,
            home,
            building: Mutex::new(None),
            session: Mutex::new(None),
        }
    }

    /// Runs the tool called `name`. A tool that cannot do what it was asked
    /// answers with the reason, for the agent to act on.
    pub fn call(&self, name: &str, args: &Value, call: &Call) -> Answer {
        let answer = match name {
            "doctor" => self.doctor(args, call),
            "create_app" => self.create_app(args, call),
            "build" => self.build(args, call),
            "build_status" => self.build_status(args, call),
            "sim_start" => self.sim_start(args, call),
            "sim_status" => self.sim_status(args, call),
            "sim_screenshot" => self.sim_screenshot(),
            "sim_elements" => self.sim_elements(),
            "sim_wait" => self.sim_wait(args, call),
            "sim_logs" => self.sim_logs(args),
            "sim_tap" => self.sim_tap(args),
            "sim_swipe" => self.sim_swipe(args),
            "sim_type" => self.sim_type(args),
            "sim_press" => self.sim_press(args),
            "sim_reload" => self.sim_reload(args, call),
            "sim_open_viewer" => self.sim_open_viewer(),
            "sim_end" => self.sim_end(),
            _ => Err(anyhow!("There is no tool called {name}.")),
        };
        answer.unwrap_or_else(|err| Answer::failed(ui::plain(&err)))
    }

    /// Ends what is still running, when the client goes away.
    pub fn shut_down(&self) {
        if let Some(session) = self.session() {
            if session.phase() != Phase::Ended {
                session.end();
            }
        }
        if let Some(building) = self.building().filter(|building| building.job.running()) {
            // Nobody is left to fetch the result, so the run is not kept.
            building.job.kill();
            if let Some((slug, id)) = building
                .job
                .lines()
                .iter()
                .find_map(|line| build::run_in(line))
            {
                let _ = proc::exec("gh", &["run", "cancel", &id, "--repo", &slug], None);
            }
        }
    }

    fn building(&self) -> Option<Arc<Building>> {
        lock(&self.building).clone()
    }

    fn session(&self) -> Option<Arc<Session>> {
        lock(&self.session).clone()
    }

    /// The session, for a tool that needs one.
    fn open_session(&self) -> Result<Arc<Session>> {
        self.session()
            .ok_or_else(|| anyhow!("No session is open. Open one with sim_start."))
    }

    /// The folder a tool was pointed at, or the one the server started in.
    fn folder(&self, args: &Value, name: &str) -> Result<PathBuf> {
        let dir = match text(args, name) {
            Some(given) if Path::new(given).is_absolute() => PathBuf::from(given),
            Some(given) => self.home.join(given),
            None => self.home.clone(),
        };
        if !dir.is_dir() {
            bail!("{} is not a folder.", dir.display());
        }
        Ok(dir)
    }

    /// The project a tool was pointed at.
    fn project(&self, args: &Value) -> Result<PathBuf> {
        let dir = self.folder(args, "project")?;
        if !dir.join(config::FILE).exists() {
            return Err(ui::hinted(
                format!("There is no SwiftBridge project in {}.", dir.display()),
                "Give the app's folder as `project`: the one that holds swiftbridge.toml. \
                 A new app is made with create_app.",
            ));
        }
        Ok(dir)
    }

    /// Runs one of this program's commands to its end and answers with what
    /// it printed.
    fn run(
        &self,
        dir: &Path,
        command: &[String],
        call: &Call,
        limit: Duration,
    ) -> Result<(Vec<String>, bool)> {
        let job = Job::start(&self.program, dir, command)?;
        follow(call, &job, limit, &|| job.running());
        match job.ended() {
            Some(succeeded) => Ok((job.lines(), succeeded)),
            None => {
                job.kill();
                bail!("`swiftbridge {}` did not finish in time.", command[0])
            }
        }
    }

    fn doctor(&self, args: &Value, call: &Call) -> Result<Answer> {
        let dir = self.folder(args, "project")?;
        let (lines, succeeded) =
            self.run(&dir, &["doctor".to_string()], call, Duration::from_secs(90))?;
        let text = format!("{}{}", printed(&lines), advice(&lines));
        Ok(if succeeded {
            Answer::ok(text)
        } else {
            Answer::failed(text)
        })
    }

    fn create_app(&self, args: &Value, call: &Call) -> Result<Answer> {
        let name =
            text(args, "name").ok_or_else(|| anyhow!("`name` is needed: the app's name."))?;
        config::validate_app_name(name)?;
        let folder = self.folder(args, "folder")?;
        let mut command = vec![
            "create".to_string(),
            name.to_string(),
            "--dir".to_string(),
            folder.to_string_lossy().to_string(),
        ];
        if let Some(bundle_id) = text(args, "bundle_id") {
            command.extend(["--bundle-id".to_string(), bundle_id.to_string()]);
        }
        if let Some(template) = text(args, "template") {
            if !TEMPLATES.contains(&template) {
                bail!("`template` must be one of: {}.", TEMPLATES.join(", "));
            }
            command.extend(["--template".to_string(), template.to_string()]);
        }
        let (lines, succeeded) = self.run(&self.home, &command, call, Duration::from_secs(60))?;
        if !succeeded {
            return Ok(Answer::failed(printed(&lines)));
        }
        // What it prints ends with commands for a person to type.
        let made: Vec<String> = lines
            .into_iter()
            .take_while(|line| line.trim() != "Next")
            .collect();
        Ok(Answer::ok(format!(
            "{}\n\nThe app's folder is {}. Give that as `project` to the other tools.",
            printed(&made),
            folder.join(name).display()
        )))
    }

    fn build(&self, args: &Value, call: &Call) -> Result<Answer> {
        if let Some(building) = self.building().filter(|building| building.job.running()) {
            follow(call, &building.job, wait(args), &|| building.job.running());
            let mut answer = Self::built(&building);
            answer.text = format!(
                "A build was already running; this is that one.\n{}",
                answer.text
            );
            return Ok(answer);
        }
        let dir = self.project(args)?;
        let mut command = vec!["build".to_string(), "--no-open".to_string()];
        if flag(args, "release", false) {
            command.push("--release".to_string());
        }
        if flag(args, "ipa", false) {
            command.push("--ipa".to_string());
        }
        if flag(args, "both_displays", false) {
            command.push("--both-displays".to_string());
        }
        if let Some(device) = text(args, "device") {
            command.extend(["--device".to_string(), device.to_string()]);
        }
        if flag(args, "create_repository", false) {
            command.push("--yes".to_string());
        }
        let building = Arc::new(Building {
            job: Job::start(&self.program, &dir, &command)?,
            dir,
        });
        *lock(&self.building) = Some(Arc::clone(&building));
        follow(call, &building.job, wait(args), &|| building.job.running());
        Ok(Self::built(&building))
    }

    fn build_status(&self, args: &Value, call: &Call) -> Result<Answer> {
        let Some(building) = self.building() else {
            return Ok(Answer::ok(
                "No build has been started. Start one with build.",
            ));
        };
        follow(call, &building.job, wait(args), &|| building.job.running());
        Ok(Self::built(&building))
    }

    /// Where a build stands, or how it ended.
    fn built(building: &Building) -> Answer {
        let lines = current(building.job.lines());
        let text = printed(&lines);
        match building.job.ended() {
            None => Answer::ok(format!(
                "The build is still running ({} so far). Call build_status to wait for it.\n{text}",
                ui::duration(building.job.age().as_secs())
            )),
            Some(false) => Answer::failed(format!("{text}{}", advice(&lines))),
            Some(true) => {
                let folder = build_number(&lines).map(|number| {
                    building
                        .dir
                        .join(".swiftbridge")
                        .join("builds")
                        .join(number.to_string())
                });
                let Some(folder) = folder else {
                    return Answer::ok(text);
                };
                // A small picture when the workflow made one, or else the
                // full-size screenshot when that is not too large to send.
                let picture = ["screenshot.jpg", "screenshot.png"]
                    .iter()
                    .find_map(|name| Picture::read(&folder.join(name)));
                match picture {
                    Some(picture) => {
                        let mut answer = Answer::ok(text);
                        answer.picture = Some(picture);
                        answer
                    }
                    None => Answer::ok(format!(
                        "{text}\nThe screenshot is too large to show here. It is in {}.",
                        folder.display()
                    )),
                }
            }
        }
    }

    fn sim_start(&self, args: &Value, call: &Call) -> Result<Answer> {
        if let Some(session) = self
            .session()
            .filter(|session| session.phase() != Phase::Ended)
        {
            follow(call, session.job(), wait(args), &|| {
                session.phase() == Phase::Starting
            });
            let mut answer = Self::session_state(&session, true);
            answer.text = format!(
                "A session is already open; this is that one.\n{}",
                answer.text
            );
            return Ok(answer);
        }
        let dir = self.project(args)?;
        let minutes = args["minutes"]
            .as_f64()
            .unwrap_or(DEFAULT_MINUTES as f64)
            .clamp(1.0, 30.0) as u64;
        // The app is rebuilt when sim_reload asks, not whenever a file is
        // saved, so that a rebuild never starts halfway through an edit.
        // An agent reads the screen's list, which a device takes a while to
        // start giving: the session is to open once it does so quickly.
        let mut command = vec![
            "sim".to_string(),
            "--no-watch".to_string(),
            "--settle".to_string(),
            "--minutes".to_string(),
            minutes.to_string(),
        ];
        if !flag(args, "open_viewer", false) {
            command.push("--no-open".to_string());
        }
        if let Some(device) = text(args, "device") {
            command.extend(["--device".to_string(), device.to_string()]);
        }
        if flag(args, "create_repository", false) {
            command.push("--yes".to_string());
        }
        let session = Session::start(&self.program, &dir, &command)?;
        *lock(&self.session) = Some(Arc::clone(&session));
        follow(call, session.job(), wait(args), &|| {
            session.phase() == Phase::Starting
        });
        Ok(Self::session_state(&session, true))
    }

    fn sim_status(&self, args: &Value, call: &Call) -> Result<Answer> {
        let Some(session) = self.session() else {
            return Ok(Answer::ok(
                "No session has been started. Open one with sim_start.",
            ));
        };
        let busy = || {
            session.phase() == Phase::Starting
                || (session.phase() == Phase::Live && session.rebuilding())
        };
        let waited = busy();
        follow(call, session.job(), wait(args), &busy);
        Ok(Self::session_state(&session, waited && !busy()))
    }

    /// Where the session stands, with a picture of the screen when `look`
    /// is set and there is a screen to look at.
    fn session_state(session: &Session, look: bool) -> Answer {
        let text = session.describe();
        match session.phase() {
            Phase::Ended if session.failed() => {
                Answer::failed(format!("{text}{}", advice(&session.progress())))
            }
            Phase::Live if look => Self::looking(session, text),
            // Describing the session has asked the Mac whether the app runs.
            Phase::Live if session.screen().is_ok_and(|screen| screen.app_stopped()) => {
                Answer::ok(format!("{text}\n{APP_STOPPED}"))
            }
            _ => Answer::ok(text),
        }
    }

    /// An answer with a picture of the screen as it is now.
    fn looking(session: &Session, text: String) -> Answer {
        match session
            .screen()
            .and_then(|screen| screen.look().map(|picture| (picture, screen.app_stopped())))
        {
            // The Mac says along with the picture when the app is gone from it.
            Ok((picture, true)) => Answer::ok(format!("{text}\n{APP_STOPPED}")).showing(picture),
            Ok((picture, false)) => Answer::ok(text).showing(picture),
            // What the text says was done all the same.
            Err(err) => Answer::ok(format!(
                "{text}\nThat much is done, but no screenshot could be taken just now: {err}"
            )),
        }
    }

    /// The answer to something that was done to the screen.
    fn acted(session: &Session, args: &Value, what: String) -> Answer {
        if !flag(args, "screenshot", true) {
            return Answer::ok(what);
        }
        thread::sleep(SETTLE);
        Self::looking(session, what)
    }

    fn sim_screenshot(&self) -> Result<Answer> {
        let session = self.open_session()?;
        let picture = session.screen()?.look()?;
        Ok(Answer::ok("The simulator's screen as it is now.").showing(picture))
    }

    fn sim_elements(&self) -> Result<Answer> {
        let session = self.open_session()?;
        let seen = session.screen()?.elements()?;
        let (width, height) = seen.picture;
        let count = match seen.elements.len() {
            0 => return Ok(Answer::ok(seen.nothing())),
            1 => "1 thing is".to_string(),
            n => format!("{n} things are"),
        };
        Ok(Answer::ok(format!(
            "{count} on the screen. Each position is where a tap on the element lands, in pixels \
             of the newest screenshot ({width} by {height}), followed by the element's size. Tap \
             one with sim_tap, by that position or by its label.\n{}",
            seen.describe()
        )))
    }

    fn sim_wait(&self, args: &Value, call: &Call) -> Result<Answer> {
        let session = self.open_session()?;
        let label = text(args, "label")
            .ok_or_else(|| anyhow!("`label` is needed: the label of the element to wait for."))?;
        let gone = flag(args, "gone", false);
        let seconds = args["seconds"]
            .as_f64()
            .unwrap_or(DEFAULT_WAIT_FOR)
            .clamp(1.0, LONGEST_WAIT_FOR);
        let going = || session.phase() == Phase::Live && !call.cancelled.load(Ordering::Relaxed);
        let Waited {
            met,
            after,
            seen,
            trouble,
        } = session
            .screen()?
            .wait_for(label, gone, Duration::from_secs_f64(seconds), &going);
        let after = ui::duration(after.as_secs());
        if !met {
            let trouble_free = trouble.is_none();
            let now = match (&seen, trouble) {
                (_, Some(trouble)) => format!("The screen could not be read at the end: {trouble}"),
                (Some(seen), None) if seen.more && !gone => format!(
                    "But {} This was listed:\n{}",
                    crate::mcp::session::CUT_SHORT,
                    seen.describe()
                ),
                (Some(seen), None) => format!("This is on the screen now:\n{}", seen.describe()),
                (None, None) => "The screen could not be read.".to_string(),
            };
            let cut = seen.as_ref().is_some_and(|seen| seen.more) && trouble_free;
            let what = match (gone, cut) {
                (true, _) => "is still on the screen",
                (false, true) => "was not found",
                (false, false) => "is not on the screen",
            };
            return Ok(Answer::failed(format!(
                "\"{label}\" {what} after {after}. {now}"
            )));
        }
        let what = match seen.as_ref().map(|seen| seen.matching(label)) {
            Some(found) if !gone => format!(
                "\"{label}\" is on the screen, after {after}:\n{}",
                found
                    .iter()
                    .map(|element| element.describe())
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
            _ => format!("\"{label}\" is no longer on the screen, after {after}."),
        };
        Ok(if flag(args, "screenshot", false) {
            Self::looking(&session, what)
        } else {
            Answer::ok(what)
        })
    }

    fn sim_logs(&self, args: &Value) -> Result<Answer> {
        let session = self.open_session()?;
        let lines = args["lines"]
            .as_f64()
            .unwrap_or(DEFAULT_LOG_LINES)
            .clamp(1.0, MOST_LOG_LINES) as usize;
        let log = session.screen()?.logs()?;
        Ok(Answer::ok(log.describe(lines, text(args, "containing"))))
    }

    fn sim_tap(&self, args: &Value) -> Result<Answer> {
        let session = self.open_session()?;
        let screen = session.screen()?;
        let what = match text(args, "label") {
            Some(label) => {
                // The list is read before anything is sent.
                let going = || session.phase() == Phase::Live;
                let seen = screen
                    .looked_for(label, LABEL_PATIENCE, &going)
                    .map_err(|err| anyhow!("{err} Nothing was tapped."))?;
                let element = seen.named(label)?;
                if element.covered {
                    bail!(
                        "{} lies behind the tab bar, where a tap would open a tab instead. Swipe the \
                         list up first, with sim_swipe from the middle of the screen to a third from \
                         its top, and tap it then.",
                        element.name()
                    );
                }
                screen.tap(element.x, element.y)?;
                format!(
                    "Tapped {} at ({}, {}).",
                    element.name(),
                    element.x,
                    element.y
                )
            }
            None if args["x"].is_null() && args["y"].is_null() => {
                bail!("Say where to tap: `x` and `y`, or the `label` of an element.")
            }
            None => {
                let (x, y) = (number(args, "x")?, number(args, "y")?);
                screen.tap(x, y)?;
                format!("Tapped at ({x}, {y}).")
            }
        };
        Ok(Self::acted(&session, args, what))
    }

    fn sim_swipe(&self, args: &Value) -> Result<Answer> {
        let session = self.open_session()?;
        let from = (number(args, "x1")?, number(args, "y1")?);
        let to = (number(args, "x2")?, number(args, "y2")?);
        let seconds = args["seconds"].as_f64().unwrap_or(0.3).clamp(0.05, 3.0);
        session.screen()?.swipe(from, to, seconds)?;
        Ok(Self::acted(
            &session,
            args,
            format!(
                "Swiped from ({}, {}) to ({}, {}).",
                from.0, from.1, to.0, to.1
            ),
        ))
    }

    fn sim_type(&self, args: &Value) -> Result<Answer> {
        let session = self.open_session()?;
        // Not trimmed: a space or a line break may be all there is to type.
        let typed = args["text"].as_str().unwrap_or_default();
        let replace = flag(args, "replace", false);
        if typed.is_empty() && !replace {
            bail!("`text` is needed: what to type. To only empty the field, set `replace` and leave the text out.");
        }
        let length = typed.chars().count();
        if typed
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t' | '\u{8}'))
        {
            bail!("The text contains an unsupported control character. No input was sent.");
        }
        if length > LONGEST_TEXT {
            bail!("That is {length} characters; one call types {LONGEST_TEXT} at most.");
        }
        let screen = session.screen()?;
        if replace {
            screen.clear().map_err(|err| match typed.is_empty() {
                true => err,
                false => anyhow!("{err} The text was not typed."),
            })?;
        }
        if !typed.is_empty() {
            screen.type_text(typed).map_err(|err| match replace {
                true => anyhow!("The field was emptied. {err}"),
                false => err,
            })?;
        }
        let emptied = if replace {
            "Emptied the field and typed"
        } else {
            "Typed"
        };
        let what = match length {
            0 => "Emptied the field.".to_string(),
            1 => format!("{emptied} 1 character."),
            n => format!("{emptied} {n} characters."),
        };
        Ok(Self::acted(&session, args, what))
    }

    fn sim_press(&self, args: &Value) -> Result<Answer> {
        let session = self.open_session()?;
        let key = text(args, "key").unwrap_or_default().to_ascii_lowercase();
        let times = args["times"].as_f64().unwrap_or(1.0).clamp(1.0, 50.0) as usize;
        let screen = session.screen()?;
        match key.as_str() {
            "return" | "enter" => screen.type_text(&"\n".repeat(times))?,
            "tab" => screen.type_text(&"\t".repeat(times))?,
            "delete" | "backspace" => screen.type_text(&"\u{8}".repeat(times))?,
            "home" => screen.home()?,
            _ => bail!("`key` is needed, and must be one of: return, tab, delete, home."),
        }
        let what = match (key.as_str(), times) {
            ("home", _) => "Pressed home.".to_string(),
            (key, 1) => format!("Pressed {key}."),
            (key, times) => format!("Pressed {key} {times} times."),
        };
        Ok(Self::acted(&session, args, what))
    }

    fn sim_reload(&self, args: &Value, call: &Call) -> Result<Answer> {
        let session = self.open_session()?;
        session.rebuild()?;
        let busy = || session.phase() == Phase::Live && session.rebuilding();
        follow(call, session.job(), wait(args), &busy);
        if session.phase() == Phase::Ended {
            return Ok(Self::session_state(&session, false));
        }
        let Some(report) = session.rebuild_report() else {
            bail!("The rebuild did not start.");
        };
        if session.rebuilding() {
            return Ok(Answer::ok(format!(
                "{} Call sim_status to wait for it.",
                report.text
            )));
        }
        if report.failed {
            return Ok(Answer::failed(report.text));
        }
        // The rebuild has waited for the new app to show its screen.
        thread::sleep(SETTLE);
        Ok(Self::looking(&session, report.text))
    }

    fn sim_open_viewer(&self) -> Result<Answer> {
        self.open_session()?.open_viewer()?;
        Ok(Answer::ok(
            "The live simulator is open in the user's browser.",
        ))
    }

    fn sim_end(&self) -> Result<Answer> {
        let Some(session) = self.session() else {
            return Ok(Answer::ok("No session was open."));
        };
        Ok(Answer::ok(session.end()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|line| line.to_string()).collect()
    }

    fn tools(home: &Path) -> Tools {
        Tools::new(PathBuf::from("no-such-program-here"), home.to_path_buf())
    }

    fn quietly(tools: &Tools, name: &str, args: Value) -> Answer {
        let call = Call {
            cancelled: &AtomicBool::new(false),
            progress: &|_| {},
        };
        tools.call(name, &args, &call)
    }

    #[test]
    fn every_tool_is_described_the_way_a_client_expects() {
        let list = list();
        let tools = list.as_array().unwrap();
        let mut names = Vec::new();
        for tool in tools {
            let name = tool["name"].as_str().unwrap();
            assert!(
                name.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{name}"
            );
            assert!(tool["description"].as_str().unwrap().len() > 40, "{name}");
            assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
            let properties = tool["inputSchema"]["properties"].as_object().unwrap();
            for (property, schema) in properties {
                assert!(schema["type"].is_string(), "{name}.{property}");
            }
            for required in tool["inputSchema"]["required"].as_array().unwrap() {
                assert!(
                    properties.contains_key(required.as_str().unwrap()),
                    "{name}"
                );
            }
            names.push(name);
        }
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len());
        assert!(has("sim_tap") && !has("sim_fly"));
    }

    #[test]
    fn every_tool_in_the_list_can_be_called() {
        // In a folder without a project, and with no program to run, every
        // tool declines in its own words; none is unknown.
        let home = std::env::temp_dir();
        let tools = tools(&home);
        for tool in list().as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let answer = quietly(&tools, name, json!({ "project": "no-such-folder-here" }));
            assert!(
                !answer.text.contains("There is no tool"),
                "{name}: {}",
                answer.text
            );
            assert!(!answer.text.is_empty(), "{name}");
        }
        assert!(quietly(&tools, "sim_fly", json!({}))
            .text
            .contains("There is no tool"));
    }

    #[test]
    fn tools_that_need_a_session_say_how_to_get_one() {
        let home = std::env::temp_dir();
        let tools = tools(&home);
        for name in [
            "sim_screenshot",
            "sim_elements",
            "sim_wait",
            "sim_logs",
            "sim_tap",
            "sim_swipe",
            "sim_type",
            "sim_press",
            "sim_reload",
            "sim_open_viewer",
        ] {
            let answer = quietly(&tools, name, json!({ "x": 1, "y": 1 }));
            assert!(answer.failed, "{name}");
            assert!(answer.text.contains("sim_start"), "{name}: {}", answer.text);
        }
        // By its label too, a tap needs a session first.
        let answer = quietly(&tools, "sim_tap", json!({ "label": "Sign in" }));
        assert!(
            answer.failed && answer.text.contains("sim_start"),
            "{}",
            answer.text
        );
        assert!(!quietly(&tools, "sim_status", json!({})).failed);
        assert!(!quietly(&tools, "sim_end", json!({})).failed);
        assert!(!quietly(&tools, "build_status", json!({})).failed);
    }

    #[test]
    fn a_folder_without_a_project_is_refused_with_advice() {
        let home =
            std::env::temp_dir().join(format!("swiftbridge-mcp-test-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let tools = tools(&home);
        for name in ["build", "sim_start"] {
            let answer = quietly(&tools, name, json!({}));
            assert!(answer.failed, "{name}");
            assert!(
                answer.text.contains("no SwiftBridge project"),
                "{}",
                answer.text
            );
            assert!(answer.text.contains("create_app"), "{}", answer.text);
        }
        let answer = quietly(&tools, "build", json!({ "project": "missing" }));
        assert!(answer.text.contains("is not a folder"), "{}", answer.text);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_new_app_starts_from_a_template_that_exists() {
        // The names offered to an agent are the ones `create` takes.
        use crate::cli::Template;
        use clap::ValueEnum;
        let known: Vec<String> = Template::value_variants()
            .iter()
            .filter_map(|template| template.to_possible_value())
            .map(|value| value.get_name().to_string())
            .collect();
        assert_eq!(known, TEMPLATES);

        let home =
            std::env::temp_dir().join(format!("swiftbridge-mcp-template-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let tools = tools(&home);
        let answer = quietly(
            &tools,
            "create_app",
            json!({ "name": "MyApp", "template": "flutter" }),
        );
        assert!(answer.failed);
        assert!(answer.text.contains("swiftui, demo"), "{}", answer.text);
        assert!(!home.join("MyApp").exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_wait_is_kept_within_its_limits() {
        assert_eq!(wait(&json!({})), Duration::from_secs(DEFAULT_WAIT));
        assert_eq!(wait(&json!({ "wait_seconds": 5 })), Duration::from_secs(5));
        assert_eq!(
            wait(&json!({ "wait_seconds": 9999 })),
            Duration::from_secs(LONGEST_WAIT)
        );
        assert_eq!(wait(&json!({ "wait_seconds": -3 })), Duration::ZERO);
        assert_eq!(
            wait(&json!({ "wait_seconds": "soon" })),
            Duration::from_secs(DEFAULT_WAIT)
        );
    }

    #[test]
    fn the_newest_build_number_is_read_from_the_output() {
        let output = lines(&[
            "  ✓ Build #4 started  https://github.com/owner/name/actions/runs/1",
            "  ✓ Build #5 started  https://github.com/owner/name/actions/runs/2",
            "  ╭─ Build #5 ─────╮",
        ]);
        assert_eq!(build_number(&output), Some(5));
        assert_eq!(build_number(&lines(&["  ✓ Source synced"])), None);
    }

    #[test]
    fn output_loses_the_terminals_indentation_and_nothing_else() {
        let output = lines(&["  ✓ Source synced", "    a hint", "no indentation"]);
        assert_eq!(
            printed(&output),
            "✓ Source synced\n  a hint\nno indentation"
        );
    }

    #[test]
    fn a_project_that_is_not_on_github_leads_to_a_question_for_the_user() {
        let output = lines(&["  ✗ This project is not on GitHub yet"]);
        assert!(advice(&output).contains("create_repository"));
        assert!(advice(&lines(&["  ✗ You are not signed in to GitHub"])).contains("gh auth login"));
        assert_eq!(advice(&lines(&["  ✗ Build failed"])), "");
    }

    #[test]
    fn a_picture_comes_with_what_its_positions_mean() {
        let picture = Picture {
            kind: "image/jpeg".to_string(),
            data: super::super::picture::tests::jpeg(456, 972),
        };
        let answer = Answer::ok("Tapped at (10, 20).").showing(picture);
        assert!(answer
            .text
            .starts_with("Tapped at (10, 20).\nThe screenshot is 456 by 972 pixels."));
        assert!(answer.picture.is_some() && !answer.failed);
    }
}
