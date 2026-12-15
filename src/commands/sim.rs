//! `swiftbridge sim`: a live simulator session you can see and touch.
//!
//! A workflow on a macOS runner builds the app, runs it in the iOS Simulator
//! and starts a small agent beside it. The agent is reached through a tunnel
//! and answers only requests that carry this session's secret token. Here on
//! the user's machine, a local page shows the simulator's screen and sends
//! clicks and keys back; the token never leaves this process.
//!
//! This is a prototype: expect a few frames a second and a short delay.

use crate::cli::SimArgs;
use crate::commands::artifact::Artifact;
use crate::commands::build::{self, LiveSource, Run, Watched};
use crate::commands::device;
use crate::config::{self, Config};
use crate::live::Live;
use crate::mascot::Mood;
use crate::{proc, ui};
use anyhow::{anyhow, bail, Context, Result};
use console::style;
use serde_json::Value;
use std::fs;
use std::io::{IsTerminal, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tiny_http::{Header, Method, Request, Response, Server};

mod launch;
#[cfg(test)]
mod relay_test;
mod resume;
#[cfg(test)]
mod watch_tests;
#[cfg(windows)]
mod windows_changes;

pub(crate) use launch::release;

const WORKFLOW: &str = "swiftbridge-sim.yml";
const ARTIFACT: &str = "swiftbridge-session";
const SECRET: &str = "SWIFTBRIDGE_SESSION_TOKEN";
/// The workflow step during which the session is open.
const OPEN_STEP: &str = "Keep session open";

/// Only replace an exact earlier template. The SHA-256 values are for LF
/// copies from published releases (v0.2.0 through v0.8.0) and the original
/// Xcode 27 preview, before window streaming changed.
const SESSION_FILES: [(&str, &str, &[&str]); 3] = [
    (
        ".github/workflows/swiftbridge-sim.yml",
        include_str!("../../templates/sim.yml"),
        &[
            "540edaff7fe43cec47debbca2c8226cfadb5ce75b3620023561be6d10bda092b",
            "0298bc36be314a5297314a9b2ceb5f57b29aced9f9b64f61b08c4b49a2b0d59d",
            "6f8aa6dfac19a2690278fc024874fd5e0d181ece87dd18ff391723dec6c58dfd",
            "b0b26bdf13945d4505fbd98813aad5a8dc6145c2fb38df5eb66a6beab4c86d95",
            "9cca796ca7619c61d0165b9d5da3ced988aceacf97c999dd174b2f260c540638",
            "015dc4de54389d3aa9db4c8f72ca0c8bdfbd9aa748c19cac5b45b0fe66c170cc",
            "60a52805f819ade92620959c3d31d838ead3e94fa4a82d0bb6957e5446be16ea",
            "3fcd467ccfc8bbc33dc820fa0e6bba5990b7abda65f94c7748ceda8d1b98c2eb",
            "d87c7e21757a0c3923983687d2d6af8577cd41ca45cb6d6e184c99665e8a283d",
            "cb55901226cf8e2a2a285db6a47b6c463bb98f6b016338d28acfa846c4d013a3",
            "67f3a3c36523dfa74a5978c52a2a961725a12ebaa0ad8c167d4ba2660c581718",
            "a81ffca08d71841544299fbfb6b845c98d93f4c586b7427cc309bbb62d59dd49",
            "c1955f31833c6ea98a14ec341c25e714035cfab63a73593f81fe13296c838676",
            "ef73c8b214fd1547ba280b3a519df89adc72da4d2b9cdcb24e58ce44402290e6",
            "32736440c8fa6ed005908996a25c27dcc0b4701afd1d2bb9a854f3fa2336be2d",
        ],
    ),
    (
        ".github/swiftbridge/sim_agent.py",
        include_str!("../../templates/sim_agent.py"),
        &[
            "af27f195c24d90ab6b95ffba321d41401f7af1cbba01a96e1892e045ca84ddce",
            "ac30add88374ca3f85b3f561f144a53e3cf01d7124a13505e45b75c8c7f02f5b",
            "cc004806bea972b91211a0500fe5ecddda803a17a9a77852cf075fed79f01ea0",
            "2b72a33756f200c16d574ea398bea615e563af1a2069ae34ee7bad9202f077bc",
            "3008372b7fe75e8c8eb4f13e731c923064581a3a77e94285ad70243a731f2a21",
            "0feb3110379903608512ec8efb52965ba62cd2450fa1d7c17b61f4b30edd2162",
            "5dffc785aae5dc3f187f06444eb099a8127c0fc26a9b7b68c6a7f32136eb4c2c",
            "be54fa66bb99e842b4f6623b75caadd482cd249f80369d52a2420c831a599149",
            "1f06701856695fb22caec770db74989919f23963d196b51b69409d88b3173068",
            "c8036119d03682e44a5e030792819361f703d7a477af6e7b4bef8f885120c256",
            "9ab78e5dc3a70ee90b66cc7e37e91482c2a1ef0abc31749dcdc011eb2f430830",
            "d5ed21bc1d7627d242d5586e136bb90fdab859284fc77cb5e6fc9ffa18f3b853",
            "9a6ad28691db9e828877061cdb8a1ee4d07094dd8fad270f35785b9f902dd0a8",
            "7c2551a6ac837a0d7f59a4058a8f0cac8f5a361f60f3ebadbf1311d7425d65cd",
            "09608acc4cd95aa91dfc783a920cd208dc05da9414cf067e65a9697b5b94f7bd",
            "a0dd7bf1c41a19eb2a9e7e51386490baafcf02b61d9c97b6bd78da4b100e3f7e",
            "f40029ec2548f3eebbb26a0643992918fffe34db6293cf2f9522daba9204ddbd",
            "662014435c930df30d35e58a979f630a7fd4e9c578c5248d02e13451813dda62",
            "397648923172da922d5f413317e1e2fbcb8df5289184add77f7e58bc40274e3c",
            "776ac2890ee45899dfd2b0379e1ec0bf3876a0fee4197f5eae72e769980ec45c",
            "1c31762abb68bb0fa1920a0b1bdc138e8c2ddb33f85a17293ab8da658fdf7849",
            "4beef571dcea3ed4741ad1abccd76721e5b604e9e8c9ded610ec58bb98e88660",
            "95c17065d4edea4687d83abe24cdba164192d9fbd6b46e3e9930f04eadbd195c",
            "33ffe417f4c2c9884aa7a9bcf05efea383e3ee2b52b1b8853be69c9d8376ad8f",
            "7364781f9060fade724935669729f904de42b2cd970a5f6f02b2bfc99ec6eb40",
            "2a06a8f8d55b393dffa570631dd6d09cd74550d2e098676fd753c1a1c7a160a2",
            "6fd4cbe086ec93766b376e9fa04709d8ec4e230dd5db26cb5a0099fffef90ac6",
            "91253b53f3a5ce9bf41fc2ff3ad729507b91c8967e74659c22355ffda7caae85",
        ],
    ),
    (
        ".github/swiftbridge/sim_screen.swift",
        include_str!("../../templates/sim_screen.swift"),
        &[
            "8f275861802f2215fdb15b10924fe20ae4e110235e15f289089099b81b99cac7",
            "46b9fcbb51a43d271b0d1140f9f34c945e9d5ceb660e0436da884b03541404e6",
            "11fbec599632808aa43f17a5fc18690d9a16f76ca0acc8025b6c96e079cb3b17",
            "1fa6b94e664acfe53596abc4130fbfb11fbc796fb5a51d8a4ca73fb8c0f04b9b",
            "aba6192f60db5916de8e5a402020a3b556bc2870088589cf951e4e2eb59ab0c4",
            "cb9d01548e472a22aa51f53e48372f8d6d6cb6c61b7a75f3518da0d3f6647e43",
            "65bec6692b85c6e16d9f436bc2f2ceb88f924d166116272ecebb0ce9b2f045f9",
            "eb4d2b1674cf062298a594bd6803eae8b6f31d2e70f5889bb110db72cc152db7",
            "66fa0077abdfcb635687650b7864edcb6b654e18c1577ddfd8c2d3dde5a41a95",
            "9d28144281153a055f204feec391f0a563eaa3ab18ca3be0869b4d8bfa03b0e7",
        ],
    ),
];
const VIEWER: &str = include_str!("../../templates/viewer.html");
const INITIAL_INFO: &str = "X-SwiftBridge-Initial";

/// The largest reply accepted from the agent; a frame is far smaller.
const MAX_REPLY: u64 = 16 * 1024 * 1024;
/// The largest request body accepted from the viewer page.
const MAX_BODY: usize = 4096;
/// "t " and 200 four-byte Unicode scalars in base64.
const MAX_INPUT: usize = 2 + 4 * (200_usize * 4).div_ceil(3);
/// How long the Mac may go without answering before the session counts as
/// lost. A small Mac that loses its connection is back within a minute or
/// two: measured, 17 to 108 seconds. So this is generous.
const LOST_AFTER: Duration = Duration::from_secs(240);
/// How long it may be silent before the terminal says so.
const SLOW_AFTER: Duration = Duration::from_secs(8);
/// What the viewer page is answered when the Mac did not answer. The page
/// takes it to mean "out of reach for now", and keeps asking.
pub(crate) const AWAY: u16 = 504;
/// What is answered with that status when it is certain that what was asked
/// never reached the Mac.
pub(crate) const NOT_SENT: &str = r#"{"error":"the simulator is not reachable","sent":false}"#;
/// The header in which the Mac says, along with a picture, that the app is
/// no longer running.
pub(crate) const APP_HEADER: &str = "X-App";
/// What that header holds then.
pub(crate) const APP_STOPPED: &str = "stopped";
/// How the line that says where the viewer is begins. `swiftbridge mcp` runs
/// this command and reads the address from that line.
const VIEWER_LABEL: &str = "Viewer  ";
/// How often the project is checked for changes while a session is open.
const WATCH_EVERY: Duration = Duration::from_millis(600);
/// Time an editor is given to finish saving before a change is sent.
const SETTLE: Duration = Duration::from_millis(180);
/// The longest a rebuild inside the session is waited for.
const REBUILD_LIMIT: Duration = Duration::from_secs(900);

pub fn run(args: SimArgs) -> Result<()> {
    let started = SystemTime::now();
    let dir = std::env::current_dir().context("cannot read the current folder")?;
    let cfg = Config::load(&dir)?;
    let (runner, device) = if args.fast {
        ("macos-26", "iPhone 17 Pro")
    } else {
        let device = args
            .device
            .as_deref()
            .map(str::trim)
            .unwrap_or(&cfg.build.device);
        (cfg.build.runner.as_str(), device)
    };
    if !device.is_empty() {
        config::validate_device(device)?;
    }
    let minutes = args.minutes.unwrap_or(10).clamp(1, 30);

    ui::title("sim", &format!("{} · live simulator", cfg.app.name));
    println!();
    let interactive = ui::is_interactive() && std::io::stdout().is_terminal();
    let automatic = resume::automatic(&args, interactive);
    if args.resume || automatic {
        if resume::reopen(&dir, &cfg, &args)? {
            return Ok(());
        }
        if args.resume {
            return Err(ui::hinted(
                "No active simulator found for this project and branch",
                "Keep the original terminal open. Run 'sb sim' to start a new session.",
            ));
        }
    }
    crate::memory::remember_app(&dir);
    if args.fast {
        ui::info("Fast start uses iPhone 17 Pro on iOS 26.5 for this session. The app must build with Xcode 26.");
    }
    build::check_runner(runner);

    if !proc::exec("gh", &["auth", "status"], None)?.ok {
        return Err(ui::hinted(
            "You are not signed in to GitHub",
            "Run `gh auth login`, then try again.",
        ));
    }
    // Said with their number, because the line about syncing counts them
    // among the files that changed.
    match install_session_files(&dir)? {
        0 => {}
        written => ui::ok(format!(
            "Added the simulator session files to this project  {}",
            style(format!(
                "{written} under .github, counted with your own changes below"
            ))
            .dim()
        )),
    }

    let slug = build::ensure_repository(&dir, &cfg, args.yes)?;
    let mut launch = launch::Launch::acquire(&dir, &slug)?;
    // The other terminal may have registered between our first check
    // and acquiring the repository lock. Don't sync or dispatch twice.
    if automatic && resume::reopen(&dir, &cfg, &args)? {
        return Ok(());
    }
    let (source, commit) = build::sync_source(&dir, &slug)?;
    let branch = source.branch.clone();
    let source = (!args.no_watch).then_some(source);

    let token = random_hex(32)?;
    launch.store(&slug, &token)?;
    let pid = std::process::id();

    // Benchmarks always measure a fresh start. MCP manages its own viewer.
    let slot = if args.benchmark || args.settle {
        None
    } else {
        resume::Slot::new(&dir, &cfg, &slug, &branch)
    };
    let mut fields = vec![
        format!("scheme={}", cfg.scheme()),
        format!("device={device}"),
        format!("runner={runner}"),
        format!("minutes={minutes}"),
        format!("settle={}", args.settle),
    ];
    // Omit optional inputs on ordinary starts for older default branches.
    if args.fast {
        fields.push("fast=true".to_string());
    }
    if args.low_bandwidth {
        fields.push("low_bandwidth=true".to_string());
    }
    let mut attempt = 1;
    let launched = loop {
        let request = build::new_request_id(&commit);
        if let Err(error) = launch.track(&request) {
            launch.remove(&slug);
            break Err(error.context("could not register the simulator request"));
        }
        // Even when GitHub rejects the dispatch or never returns its ID, a
        // session secret was already stored. The launch lock is still held.
        {
            let (slug, slot, request) = (slug.clone(), slot.clone(), request.clone());
            ui::set_interrupt_hook(Some(Box::new(move || {
                if let Some(slot) = &slot {
                    slot.clear();
                }
                if let Err(error) = launch::cancel_request(&slug, &request) {
                    eprintln!("{error}");
                }
                if !launch::delete_secret(&slug) {
                    eprintln!("{}", launch::secret_warning(&slug));
                }
            })));
        }
        let bar = ui::spinner("Starting the simulator session on GitHub Actions".to_string());
        let dispatched = build::start_run(&slug, &branch, WORKFLOW, &fields, &request, true);
        bar.finish_and_clear();
        let mut run = match dispatched {
            Ok(run) => run,
            Err(error) => {
                if !error.is::<build::DispatchUnconfirmed>() {
                    launch.remove(&slug);
                } else if let Err(cleanup) = launch.abandon(&slug, &request) {
                    ui::warn(cleanup);
                }
                break Err(error);
            }
        };
        // However this ends, the Mac must be released and the token removed.
        {
            let (dir, slug, id, slot) = (dir.clone(), slug.clone(), run.id.clone(), slot.clone());
            ui::set_interrupt_hook(Some(Box::new(move || {
                if let Some(slot) = &slot {
                    slot.clear();
                }
                if let Err(error) = release(&dir, &slug, Some(&id), pid) {
                    eprintln!("{error}");
                }
            })));
        }
        let label = if run.number == 0 {
            "Session".to_string()
        } else {
            format!("Session #{}", run.number)
        };
        ui::ok(format!("{label} started  {}", style(&run.url).dim()));
        // The MCP parent can now recover the ID from the line above.
        if let Err(error) = launch.track("") {
            ui::warn(format!(
                "Could not update the simulator launch record. {error}"
            ));
        }
        drop(launch);
        if run.number == 0 {
            run.created_at = proc::exec(
                "gh",
                &[
                    "api",
                    &format!("repos/{slug}/actions/runs/{}", run.id),
                    "--jq",
                    ".created_at",
                ],
                None,
            )
            .ok()
            .filter(|out| out.ok)
            .map(|out| out.stdout);
        }
        let live = Live::start("Waiting for a macOS runner", Mood::Waiting);
        let may_retry = !args.fast && attempt < build::RUNNER_ATTEMPTS;
        let result = session(
            &dir,
            &slug,
            source.as_ref(),
            &run,
            &token,
            &args,
            device,
            live,
            may_retry,
            started,
            slot.as_ref(),
        );
        // GitHub sometimes has no Mac to give. The token is still in place,
        // unless a newer session has replaced this one in the meantime.
        if matches!(&result, Err(err) if err.is::<NoRunner>()) {
            launch = match launch::Launch::acquire(&dir, &slug) {
                Ok(guard) => guard,
                Err(error) => break Err(error),
            };
            if !launch.belongs_to(pid) {
                break Err(anyhow!("a newer simulator session replaced this request"));
            }
            build::announce_retry(attempt);
            attempt += 1;
            continue;
        }

        break Ok((run, result));
    };
    ui::set_interrupt_hook(None);
    if let Some(slot) = slot {
        slot.clear();
    }
    // Let the workflow record a confirmed device failure before it exits.
    let (run, result) = launched?;
    let cancel = match &result {
        Ok(true) => None,
        Err(err) if err.is::<DeviceLost>() => None,
        _ => Some(run.id.as_str()),
    };
    if let Err(error) = release(&dir, &slug, cancel, pid) {
        if result.is_ok() {
            return Err(error);
        }
        ui::warn(error);
    }
    result.map(|_| ())
}

/// The session failed only because GitHub gave it no runner.
#[derive(Debug)]
struct NoRunner;

impl std::fmt::Display for NoRunner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GitHub had no macOS runner free")
    }
}

impl std::error::Error for NoRunner {}

#[derive(Debug)]
pub(crate) struct DeviceLost;

impl std::fmt::Display for DeviceLost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The simulator stopped or its runtime disappeared. Start a new session on a fresh runner.")
    }
}

impl std::error::Error for DeviceLost {}

/// Runs the session from the runner starting up to the viewer closing.
/// Returns whether the agent confirmed that it stopped.
#[allow(clippy::too_many_arguments)]
fn session(
    dir: &Path,
    slug: &str,
    source: Option<&LiveSource>,
    run: &Run,
    token: &str,
    args: &SimArgs,
    wanted: &str,
    live: Live,
    may_retry: bool,
    started: SystemTime,
    slot: Option<&resume::Slot>,
) -> Result<bool> {
    let watched = match build::watch(slug, run, &live, Some(OPEN_STEP)) {
        Ok(watched) => watched,
        Err(err) => {
            live.clear();
            return Err(err);
        }
    };
    let Watched::Reached(job) = watched else {
        if may_retry && build::had_no_runner(slug, run) {
            live.clear();
            return Err(anyhow::Error::new(NoRunner));
        }
        live.set_message("Reading the log");
        let (lines, _) = build::explain_failure(slug, run);
        let detail = if lines.is_empty() {
            "No reason was given; the link below has the full run"
        } else {
            "The reason is shown above"
        };
        for line in lines {
            live.println(line);
        }
        live.finish(Mood::Failure, "The session could not start", detail);
        println!();
        println!("  {}", style(&run.url).dim());
        println!();
        return Err(ui::reported());
    };

    live.set_message("Connecting to the simulator");
    let connecting = Instant::now();
    let connected = (|| -> Result<(Remote, Value, Server)> {
        let remote = Remote::new(&session_address(slug, run, args.fast)?, token);
        let info = remote.wait_until_ready()?;
        let server = Server::http("127.0.0.1:0")
            .map_err(|err| anyhow!("cannot start the local viewer: {err}"))?;
        Ok((remote, info, server))
    })();
    let (remote, info, server) = match connected {
        Ok(connected) => connected,
        Err(err) => {
            live.clear();
            return Err(err);
        }
    };

    // The viewer's address contains a random key, so no other page or program
    // on this machine can drive the simulator by guessing it.
    let Some(port) = server.server_addr().to_ip().map(|address| address.port()) else {
        live.clear();
        bail!("cannot find the local viewer's port");
    };
    let ready_at = Instant::now();
    let mut startup = startup_times(run, &job, started);
    if args.fast {
        startup["fast"] = true.into();
    }
    startup["connect_ms"] = (connecting.elapsed().as_millis() as u64).into();
    let seconds = info["seconds_left"].as_u64().unwrap_or(600);
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let device_watch = info["device_watch"].as_bool() == Some(true);
    let viewer = Arc::new(Viewer {
        remote: remote.clone(),
        startup,
        initial: Default::default(),
        key: random_hex(12)?,
        resume: slot.and_then(|slot| match slot.publish(port, seconds, args) {
            Ok(nonce) => Some(nonce),
            Err(_) => {
                // This session can still run. Do not leave it marked as starting.
                slot.clear();
                None
            }
        }),
        host: format!("127.0.0.1:{port}"),
        ended: AtomicBool::new(false),
        silence: Mutex::new(Silence::default()),
    });
    let mut address = format!("http://{}/{}/", viewer.host, viewer.key);
    if args.benchmark {
        address.push_str("#benchmark");
    }

    // How large a Mac GitHub handed out says a lot about how smooth the
    // session will be, so it is shown next to the device.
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
    live.set_mood(Mood::Success);
    live.println(ui::ok_line(format!(
        "Simulator connected  {}",
        style(device).dim()
    )));
    if let Some(seconds) = viewer.startup["queue_s"].as_u64() {
        live.println(format!(
            "    {}",
            style(format!(
                "Runner wait {} · viewer connection {:.1} s",
                ui::duration(seconds),
                connecting.elapsed().as_secs_f32()
            ))
            .dim()
        ));
    }
    if let Some(note) = device::mismatch(wanted, info["device"].as_str()) {
        live.println(format!("  {} {note}", style("!").yellow().bold()));
    }
    live.println(viewer_line(&address));
    if viewer.resume.is_some() {
        live.println(ui::info_line(
            "Reopen the viewer from this folder with 'sb sim --resume'.",
        ));
    }
    live.println(format!(
        "    {}",
        style("End it from the viewer, or press Ctrl+C here.").dim()
    ));
    if !args.no_open {
        viewer.prepare_open(info, ready_at);
        build::open(address.as_ref());
    }

    // While the session is open, saved changes are sent to it and the app is
    // rebuilt in place, which takes seconds instead of a new session.
    let (tell, updates) = mpsc::channel();
    let watching = Arc::new(AtomicBool::new(source.is_some()));
    if let Some(source) = source {
        live.println(format!(
            "    {}",
            style("Save a file and the app is rebuilt in this session.").dim()
        ));
        let (dir, remote, watching) = (dir.to_path_buf(), remote.clone(), Arc::clone(&watching));
        let source = source.clone();
        thread::spawn(move || watch_source(&dir, &source, &remote, &watching, &tell));
    }
    let mut busy: Option<String> = None;

    let mut lost = false;
    let mut last_probe = Instant::now();
    let mut seen = remote.info_generation();
    while !viewer.ended.load(Ordering::Relaxed) && Instant::now() < deadline {
        // A visible viewer already polls /info. Cover --no-open and idle
        // clients without extending the Mac's idle deadline or blocking input.
        if device_watch && last_probe.elapsed() >= Duration::from_secs(15) {
            last_probe = Instant::now();
            let now = remote.info_generation();
            if seen == now && remote.device_lost.get().is_none() {
                let probe = remote.clone();
                thread::spawn(move || {
                    let _ = probe.get("/health");
                });
            }
            seen = now;
        }
        // Give a background tab one status poll to show the error and
        // acknowledge it with /stop. An unattended CLI will still exit.
        if let Some(at) = remote.device_lost.get() {
            watching.store(false, Ordering::Relaxed);
            if at.elapsed() >= Duration::from_secs(35) {
                break;
            }
        }
        let silent = viewer.silent_for();
        if silent >= LOST_AFTER {
            lost = true;
            break;
        }
        while let Ok(update) = updates.try_recv() {
            match update {
                Update::Line(line) => live.println(line),
                Update::Busy(now) => busy = now,
                Update::Mood(mood) => live.set_mood(mood),
            }
        }
        let left = deadline.saturating_duration_since(Instant::now()).as_secs();
        live.set_message(&match &busy {
            _ if remote.device_lost.get().is_some() => DeviceLost.to_string(),
            _ if silent >= SLOW_AFTER => format!(
                "The Mac is slow to answer, waiting for it  ·  {} left",
                ui::duration(left)
            ),
            Some(doing) => format!("{doing}  ·  {} left", ui::duration(left)),
            None => format!(
                "Simulator is live in your browser  ·  {} left",
                ui::duration(left)
            ),
        });
        match server.recv_timeout(Duration::from_millis(250)) {
            Ok(Some(request)) => {
                // Frames wait for the next picture, so each request gets its
                // own thread and touches are never stuck behind one.
                let viewer = Arc::clone(&viewer);
                thread::spawn(move || handle(request, &viewer));
            }
            Ok(None) => {}
            Err(_) => break,
        }
    }

    viewer.ended.store(true, Ordering::Relaxed);
    watching.store(false, Ordering::Relaxed);
    if lost {
        live.println(ui::fail_line(format!(
            "The Mac stopped answering  {}",
            style(format!(
                "nothing for {}",
                ui::duration(LOST_AFTER.as_secs())
            ))
            .dim()
        )));
    }
    let stopped = remote
        .post("/stop", b"{}")
        .map(|reply| reply.status == 200)
        .unwrap_or(false);
    if remote.device_lost.get().is_some() {
        live.clear();
        return Err(DeviceLost.into());
    }
    live.finish(
        Mood::Calm,
        "Viewer closed",
        if stopped {
            "The Mac accepted the stop request"
        } else {
            "Requesting cancellation on GitHub"
        },
    );
    println!();
    Ok(stopped)
}

/// The line that says where the viewer is.
fn viewer_line(address: &str) -> String {
    ui::info_line(format!("{VIEWER_LABEL}{address}"))
}

/// The viewer's address, when `line` is the one that gives it. Only an
/// address on this machine, with a key, counts.
pub(crate) fn viewer_in(line: &str) -> Option<&str> {
    let address = line.split_once(VIEWER_LABEL)?.1.trim();
    let address = address.strip_suffix("#benchmark").unwrap_or(address);
    let rest = address.strip_prefix("http://127.0.0.1:")?;
    let (port, key) = rest.strip_suffix('/')?.split_once('/')?;
    let valid = port.parse::<u16>().is_ok()
        && !key.is_empty()
        && key.chars().all(|c| c.is_ascii_hexdigit());
    valid.then_some(address)
}

/// Keep GitHub's queue and step durations on its own clock. Only numbers
/// from known steps go to the viewer, never URLs, job logs or credentials.
fn startup_times(run: &Run, job: &Value, started: SystemTime) -> Value {
    let mut times = serde_json::json!({});
    if let Ok(started) = started.duration_since(UNIX_EPOCH) {
        times["started_at_ms"] = (started.as_millis() as u64).into();
    }
    let steps = job["steps"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let assigned = steps
        .iter()
        .find(|step| step["name"] == "Set up job")
        .and_then(|step| step["started_at"].as_str())
        .or_else(|| job["started_at"].as_str());
    if let Some(seconds) = build::seconds_between(run.created_at.as_deref(), assigned) {
        times["queue_s"] = seconds.into();
    }
    if let Some(stamp) = assigned.and_then(build::parse_timestamp) {
        times["assigned_at_ms"] = (stamp * 1000).into();
    }
    for step in steps {
        if step["conclusion"] != "success" {
            continue;
        }
        let key = match step["name"].as_str().unwrap_or_default() {
            "Restore the session's tools"
            | "Install the session's tools"
            | "Restore the window helper" => "tools_s",
            "Generate Xcode project" | "Pick a simulator" => "prepare_s",
            "Boot, install and launch" => "boot_install_s",
            "Install and launch" => "install_s",
            "Open the Simulator window" | "Start remote control" => "controls_s",
            "Get the video ready" | "Start the session's agent" => "video_s",
            "Wait for the simulator to answer quickly" => "settle_s",
            "Open session" | "Share session address" => "share_s",
            _ => continue,
        };
        if let Some(seconds) =
            build::seconds_between(step["started_at"].as_str(), step["completed_at"].as_str())
        {
            times[key] = (times[key].as_u64().unwrap_or(0) + seconds).into();
        }
    }
    times
}

/// What the source watcher tells the session's main loop.
enum Update {
    /// A line to keep on screen.
    Line(String),
    /// What is happening right now, or `None` when nothing is.
    Busy(Option<String>),
    Mood(Mood),
}

/// Git alone gives the same status on consecutive writes to the same file.
/// Use its list (so ignored files stay ignored) and stat only those paths.
#[derive(Debug, PartialEq)]
struct Pending {
    branch: String,
    entries: String,
    files: Vec<Option<(SystemTime, u64)>>,
}

impl Pending {
    fn saved(&self) -> Option<SystemTime> {
        self.files
            .iter()
            .flatten()
            .map(|(time, _)| *time)
            .max()
            .filter(|time| time.elapsed().is_ok_and(|age| age < REBUILD_LIMIT))
    }
}

fn pending_changes(dir: &Path) -> Option<Pending> {
    #[cfg(test)]
    relay_test::STATUS_CHECKS.fetch_add(1, Ordering::Relaxed);
    let out = proc::run(
        "git",
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--branch",
            "-z",
            "--no-renames",
            "--untracked-files=all",
        ],
        Some(dir),
    )
    .ok()?;
    let (header, entries) = out.split_once('\0')?;
    let branch = header.strip_prefix("## ")?.split("...").next()?.to_owned();
    let files = entries
        .split_terminator('\0')
        .map(|record| {
            let file = dir.join(record.get(3..)?).symlink_metadata().ok()?;
            Some((file.modified().ok()?, file.len()))
        })
        .collect();
    Some(Pending {
        branch,
        entries: entries.to_owned(),
        files,
    })
}

fn transient_push(error: &str) -> bool {
    let message = error.to_ascii_lowercase();
    [
        "could not resolve host",
        "couldn't resolve host",
        "failed to connect",
        "couldn't connect to server",
        "connection reset",
        "connection was reset",
        "connection aborted",
        "connection timed out",
        "operation timed out",
        "timeout was reached",
        "operation too slow",
        "network is unreachable",
        "http 500",
        "http 502",
        "http 503",
        "http 504",
        "returned error: 500",
        "returned error: 502",
        "returned error: 503",
        "returned error: 504",
    ]
    .iter()
    .any(|cause| message.contains(cause))
}

/// Once a save is visible, check for the end of the burst at the shorter
/// settle interval. Never restart the full idle delay between quick saves.
fn settled_save(
    dir: &Path,
    branch: &str,
    watching: &AtomicBool,
    mut pending: Pending,
) -> Option<Pending> {
    while watching.load(Ordering::Relaxed)
        && pending.branch == branch
        && !pending.entries.is_empty()
    {
        thread::sleep(SETTLE);
        if !watching.load(Ordering::Relaxed) {
            return None;
        }
        let latest = pending_changes(dir)?;
        if latest == pending {
            return Some(pending);
        }
        pending = latest;
    }
    None
}

/// One watcher syncs local saves. One worker follows the latest revision on
/// the Mac, even if a previous build or a call through the tunnel is stalled.
fn watch_source(
    dir: &Path,
    source: &LiveSource,
    remote: &Remote,
    watching: &AtomicBool,
    tell: &Sender<Update>,
) {
    thread::scope(|scope| {
        let (send, receive) = mpsc::channel();
        scope.spawn(move || follow_builds(receive, remote, watching, tell));
        watch_saves(dir, source, watching, tell, send);
    });
}

fn watch_saves(
    dir: &Path,
    source: &LiveSource,
    watching: &AtomicBool,
    tell: &Sender<Update>,
    send: Sender<Synced>,
) {
    let branch = source.branch.as_str();
    let mut failed = None;
    let mut queued = None;
    #[cfg(windows)]
    let mut changes = windows_changes::Changes::new(dir);
    while watching.load(Ordering::Relaxed) {
        let pending = if let Some(newer) = queued.take() {
            newer
        } else {
            #[cfg(windows)]
            changes.wait(watching);
            #[cfg(not(windows))]
            thread::sleep(WATCH_EVERY);
            if !watching.load(Ordering::Relaxed) {
                break;
            }
            let Some(pending) = pending_changes(dir) else {
                continue;
            };
            if pending.entries.is_empty() || pending.branch != branch {
                failed = None;
                continue;
            }
            if failed.as_ref() == Some(&pending) {
                continue;
            }
            let Some(stable) = settled_save(dir, branch, watching, pending) else {
                continue;
            };
            stable
        };
        let _ = tell.send(Update::Mood(Mood::Waiting));
        let _ = tell.send(Update::Busy(Some("Sending your changes".into())));
        let began = Instant::now();
        let mut pause = Duration::from_secs(1);
        let result = build::sync_on_branch(dir, Some(source), |err| {
            if !transient_push(err) || began.elapsed() >= LOST_AFTER {
                return false;
            }
            let _ = tell.send(Update::Busy(Some(
                "Waiting for GitHub to accept your changes".into(),
            )));
            // Back off network requests, but keep watching locally so a new
            // edit doesn't wait up to eight seconds behind a stale push.
            let until = Instant::now() + pause;
            pause = (pause * 2).min(Duration::from_secs(8));
            while watching.load(Ordering::Relaxed) && Instant::now() < until {
                thread::sleep(WATCH_EVERY.min(until.saturating_duration_since(Instant::now())));
                let Some(current) = pending_changes(dir) else {
                    continue;
                };
                if current.branch != branch {
                    return false;
                }
                if !current.entries.is_empty() {
                    queued = settled_save(dir, branch, watching, current);
                    if queued.is_some() {
                        return false;
                    }
                }
            }
            watching.load(Ordering::Relaxed) && began.elapsed() < LOST_AFTER
        });
        match result {
            Ok(revision) => {
                failed = None;
                if send
                    .send(Synced::new(revision, began, pending.saved()))
                    .is_err()
                {
                    break;
                }
            }
            // The next sync pushes both commits together. Only its outcome
            // should reach the terminal.
            Err(_) if queued.is_some() => failed = None,
            Err(err) => {
                failed = Some(pending);
                report_sync_error(tell, err);
            }
        }
    }
}

fn report_sync_error(tell: &Sender<Update>, err: anyhow::Error) {
    let _ = tell.send(Update::Busy(None));
    let _ = tell.send(Update::Line(ui::fail_line(format!(
        "Could not update the simulator  {}",
        style(err).dim()
    ))));
    let _ = tell.send(Update::Mood(Mood::Failure));
}

fn follow_builds(
    receive: mpsc::Receiver<Synced>,
    remote: &dyn Ask,
    watching: &AtomicBool,
    tell: &Sender<Update>,
) {
    let doing = |what: &str| {
        let _ = tell.send(Update::Busy(Some(what.to_string())));
    };
    let mut next = None;
    while let Some(change) = next.take().or_else(|| receive.recv().ok()) {
        let mut going = || {
            if let Some(newest) = receive.try_iter().last() {
                next = Some(newest);
            }
            next.is_none() && watching.load(Ordering::Relaxed)
        };
        let result = follow(change, remote, &mut going, &doing);
        if !going() {
            continue;
        }
        match result {
            Ok(Some(rebuilt)) => {
                let _ = tell.send(Update::Busy(None));
                let _ = tell.send(Update::Mood(report_rebuild(rebuilt, tell)));
            }
            Ok(None) => {}
            Err(err) => report_sync_error(tell, err),
        }
    }
}

fn report_rebuild(rebuilt: Rebuilt, tell: &Sender<Update>) -> Mood {
    let detail = style(rebuilt.what()).dim();
    if rebuilt.errors.is_empty() {
        let what = match (rebuilt.built, rebuilt.restarted) {
            (true, _) => format!("App updated in {}", ui::duration(rebuilt.seconds)),
            (false, true) => "The app had stopped and was started again".to_string(),
            (false, false) => "Nothing had changed".to_string(),
        };
        let _ = tell.send(Update::Line(ui::ok_line(format!("{what}  {detail}"))));
        return Mood::Success;
    }
    let _ = tell.send(Update::Line(ui::fail_line(format!(
        "{}  {detail}",
        rebuilt.failure()
    ))));
    for line in &rebuilt.errors {
        let _ = tell.send(Update::Line(format!("    {}", style(line).dim())));
    }
    if rebuilt.mac {
        let _ = tell.send(Update::Line(format!(
            "    {}",
            style("That is not your change's doing. It is built with the next thing you save.")
                .dim()
        )));
    }
    Mood::Failure
}

/// How a rebuild inside a session went.
pub(crate) struct Rebuilt {
    pub(crate) branch: String,
    pub(crate) sha: String,
    /// How many files had changed.
    pub(crate) changed: usize,
    /// Why the new code did not build. Empty when it did.
    pub(crate) errors: Vec<String>,
    /// Whether the reason lies with the Mac and not with the code: its
    /// build tool did not find the simulator, say. The same code may build
    /// when it is asked for again.
    pub(crate) mac: bool,
    /// How long it took, from sending the changes to the app starting again.
    pub(crate) seconds: u64,
    /// How much of that went into committing the changes, pushing them and
    /// reaching the Mac. The rest was the Mac building and starting the app.
    pub(crate) sending: u64,
    /// Whether the Mac built the app. It does not when the code it was
    /// asked to build is the code that is installed.
    pub(crate) built: bool,
    /// Whether the app had stopped and was started again as it was.
    pub(crate) restarted: bool,
}

impl Rebuilt {
    /// What was built, as in "2 files changed · main@1a2b3c4".
    pub(crate) fn what(&self) -> String {
        let files = match self.changed {
            // Built all the same, from commits that were made before.
            0 => "nothing new to commit".to_string(),
            1 => "1 file changed".to_string(),
            n => format!("{n} files changed"),
        };
        format!("{files} · {}@{}", self.branch, self.sha)
    }

    /// What to call a rebuild that did not put a new app on the simulator.
    pub(crate) fn failure(&self) -> &'static str {
        if self.mac {
            "The Mac could not rebuild the app"
        } else {
            "Your change did not build"
        }
    }
}

struct Synced {
    revision: (String, String, usize),
    began: Instant,
    timings: Value,
}

impl Synced {
    fn new(revision: (String, String, usize), began: Instant, saved: Option<SystemTime>) -> Self {
        let sync = began.elapsed();
        let mut timings = serde_json::json!({"sync_ms": sync.as_millis()});
        if let Some(saved) = saved {
            if let (Ok(epoch), Ok(age)) = (saved.duration_since(UNIX_EPOCH), saved.elapsed()) {
                timings["saved_at_ms"] = (epoch.as_millis() as u64).into();
                timings["detection_ms"] = (age.saturating_sub(sync).as_millis() as u64).into();
            }
        }
        Self {
            revision,
            began,
            timings,
        }
    }
}

/// Commits and pushes the project's changes, asks the session to rebuild the
/// app from them and waits until it has. `going` says whether the result is
/// still wanted, and `doing` is told what is happening. Returns `None` when
/// the result stopped being wanted before the rebuild was done.
pub(crate) fn send_changes(
    dir: &Path,
    source: &LiveSource,
    agent: &dyn Ask,
    going: &dyn Fn() -> bool,
    doing: &dyn Fn(&str),
) -> Result<Option<Rebuilt>> {
    let began = Instant::now();
    doing("Sending your changes");
    let revision = build::sync_on_branch(dir, Some(source), |_| false)?;
    follow(
        Synced::new(revision, began, None),
        agent,
        &mut || going(),
        doing,
    )
}

fn follow(
    change: Synced,
    agent: &dyn Ask,
    going: &mut dyn FnMut() -> bool,
    doing: &dyn Fn(&str),
) -> Result<Option<Rebuilt>> {
    let Synced {
        revision: (branch, sha, changed),
        began,
        mut timings,
    } = change;
    timings["id"] = random_hex(12)?.into();
    let synced_ms = timings["sync_ms"].as_u64().unwrap_or(0);
    // The Mac can be out of reach for a moment, and the change is already on
    // GitHub by now, so it is asked until it answers.
    let asked = Instant::now();
    let reply = loop {
        if !going() {
            return Ok(None);
        }
        // Include local queue and retry time before the request the Mac
        // accepts. A lost reply still retries with the same id.
        timings["delivery_wait_ms"] = (began.elapsed().as_millis() as u64)
            .saturating_sub(synced_ms)
            .into();
        let body = serde_json::to_vec(&timings)?;
        let seen = agent.info_generation();
        match agent.post("/reload", &body) {
            Ok(reply) if reply.status != AWAY => break reply,
            Err(err) if asked.elapsed() >= LOST_AFTER => return Err(err),
            Ok(_) if asked.elapsed() >= LOST_AFTER => {
                bail!("the simulator is not reachable")
            }
            _ => {
                if !going() {
                    return Ok(None);
                }
                doing("Waiting for the Mac to take your changes");
                for _ in 0..20 {
                    thread::sleep(Duration::from_millis(100));
                    if !going() {
                        return Ok(None);
                    }
                    // A viewer has already received a healthy /info. No
                    // extra network probe is necessary to resume delivery.
                    if agent.info_generation() != seen {
                        break;
                    }
                }
            }
        }
    };
    if reply.device_lost() {
        return Err(DeviceLost.into());
    }
    if reply.status != 200 {
        bail!("the session cannot rebuild (status {})", reply.status);
    }
    let sending = began.elapsed().as_secs();
    let number = serde_json::from_slice::<Value>(&reply.body)
        .ok()
        .and_then(|reply| reply["build"].as_u64())
        .filter(|number| *number > 0)
        .context("the Mac did not give this rebuild a number")?;

    let report = loop {
        if !going() {
            return Ok(None);
        }
        if began.elapsed() > REBUILD_LIMIT {
            bail!("the rebuild did not finish");
        }
        for _ in 0..5 {
            thread::sleep(Duration::from_millis(100));
            if !going() {
                return Ok(None);
            }
        }
        let Ok(reply) = agent.get("/info") else {
            continue;
        };
        if reply.device_lost() {
            return Err(DeviceLost.into());
        }
        let Ok(info) = serde_json::from_slice::<Value>(&reply.body) else {
            continue;
        };
        let report = info["build"].clone();
        if !report.is_object() {
            continue;
        }
        if report["finished"].as_u64().unwrap_or(0) >= number {
            break report;
        }
        let stage = report["stage"].as_str().unwrap_or_default();
        let stage = if stage.is_empty() {
            "Rebuilding"
        } else {
            stage
        };
        doing(&format!("Rebuilding  ·  {stage}"));
    };

    let (errors, mac) = failure_in(&report);
    // A Mac that does not say what it did built whenever something changed.
    let did = report["did"].as_str();
    Ok(Some(Rebuilt {
        branch,
        sha,
        changed,
        errors,
        mac,
        seconds: began.elapsed().as_secs(),
        sending,
        built: did.map_or(changed > 0, |did| did == "built"),
        restarted: did == Some("started"),
    }))
}

/// Why a rebuild failed, from the Mac's report of it: the lines that say so,
/// none when it did not fail, and whether the Mac holds itself and not the
/// code to be the reason. A Mac from before it could tell never does.
fn failure_in(report: &Value) -> (Vec<String>, bool) {
    let errors: Vec<String> = report["errors"]
        .as_array()
        .map(|lines| {
            lines
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mac = !errors.is_empty() && report["mac"].as_bool().unwrap_or(false);
    (errors, mac)
}

/// Check the whole set before writing anything. A customized helper must
/// stop the upgrade even if the workflow that depends on it is missing.
fn install_session_files(dir: &Path) -> Result<usize> {
    install_files(dir, &SESSION_FILES)
}

/// A dual-display build drives Device Hub without installing a live agent or tunnel.
pub(super) fn install_screen_helper(dir: &Path) -> Result<usize> {
    install_files(dir, &SESSION_FILES[2..])
}

fn install_files(dir: &Path, files: &[(&str, &str, &[&str])]) -> Result<usize> {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let mut updates = Vec::new();
    for &(path, contents, previous) in files {
        let target = dir.join(path);
        build::check_generated_path(dir, &target)?;
        let exists = target.try_exists()?;
        if exists {
            let current = fs::read_to_string(&target)
                .with_context(|| {
                    format!("Cannot read {path}. Check the file before starting a session.")
                })?
                .replace("\r\n", "\n");
            if current == contents {
                continue;
            }
            let digest = format!("{:x}", Sha256::digest(current.as_bytes()));
            if !previous.contains(&digest.as_str()) {
                bail!("Found local changes in {path}. Save a copy outside the project, then move the customized file aside before running the simulator. No session files were changed.");
            }
        }
        updates.push((target, contents, exists));
    }
    let changed = usize::from(build::install_runtime(dir)?) + updates.len();
    for (target, contents, exists) in updates {
        fs::create_dir_all(target.parent().unwrap())?;
        if exists {
            fs::write(&target, contents)?;
        } else {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)?
                .write_all(contents.as_bytes())?;
        }
    }
    Ok(changed)
}

fn random_hex(bytes: usize) -> Result<String> {
    let mut buffer = vec![0u8; bytes];
    getrandom::getrandom(&mut buffer)
        .map_err(|err| anyhow!("cannot generate a random token: {err}"))?;
    Ok(buffer.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn session_details(download: &Artifact) -> Result<Value> {
    let path = download.path().join("session.json");
    let meta = path
        .symlink_metadata()
        .context("the session's address is missing")?;
    // A tunnel URL and a device list normally fit in a few kilobytes.
    if !meta.is_file() || meta.len() > 256 * 1024 {
        bail!("the session address file is invalid");
    }
    let text = fs::read_to_string(path).context("the session's address could not be read")?;
    serde_json::from_str(&text).context("the session's address could not be read")
}

/// Read the address the workflow uploads once the session is open.
fn session_address(slug: &str, run: &Run, fast: bool) -> Result<String> {
    let download = Artifact::fetch(
        &std::env::temp_dir(),
        slug,
        &run.id,
        ARTIFACT,
        10,
        Duration::from_secs(2),
    )?;
    let details = session_details(&download)?;
    let address = details["url"].as_str().unwrap_or_default().to_string();
    // The token is sent to this address, so it must be a tunnel and nothing else.
    if !is_tunnel_address(&address) {
        bail!("the session reported an address that is not a Cloudflare tunnel");
    }
    // The pinned older image cannot describe the project's regular devices.
    if !fast {
        device::learn(&details);
    }
    Ok(address)
}

/// True for `https://<name>.trycloudflare.com` and nothing else.
fn is_tunnel_address(address: &str) -> bool {
    let Some(host) = address.strip_prefix("https://") else {
        return false;
    };
    let Some(name) = host.strip_suffix(".trycloudflare.com") else {
        return false;
    };
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A reply from the agent, passed on to the viewer page.
pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) kind: String,
    pub(crate) frame: Option<String>,
    /// What the Mac says of the app along with a picture: "stopped" when
    /// it is no longer running.
    pub(crate) app: Option<String>,
    pub(crate) body: Vec<u8>,
}

impl Reply {
    pub(crate) fn device_lost(&self) -> bool {
        self.status == 410
            && serde_json::from_slice::<Value>(&self.body)
                .is_ok_and(|body| body["code"] == "simulator_unavailable")
    }
}

/// The Mac gave no answer.
#[derive(Debug)]
pub(crate) struct Lost {
    why: String,
    /// Whether what was asked can have reached the Mac all the same. It
    /// cannot when no connection was made, or when the tunnel says that the
    /// Mac's end of it is not there. After a wait that ran out it can: the
    /// Mac may have done what was asked and been too slow to say so.
    pub(crate) may_have_arrived: bool,
}

impl std::fmt::Display for Lost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the simulator is not reachable: {}", self.why)
    }
}

impl std::error::Error for Lost {}

/// Whether a failure to get an answer leaves open that the Mac was reached.
fn may_have_arrived(kind: ureq::ErrorKind) -> bool {
    !matches!(
        kind,
        ureq::ErrorKind::Dns
            | ureq::ErrorKind::ConnectionFailed
            | ureq::ErrorKind::InvalidUrl
            | ureq::ErrorKind::UnknownScheme
            | ureq::ErrorKind::InvalidProxyUrl
            | ureq::ErrorKind::ProxyConnect
            | ureq::ErrorKind::ProxyUnauthorized
    )
}

/// Whether the tunnel's own error leaves that open. With these it says that
/// it could not reach the Mac's end at all; a 502 or a wait that ran out
/// says less.
fn tunnel_may_have_delivered(status: u16) -> bool {
    !matches!(status, 521..=523 | 530)
}

/// A way to ask the session's agent something: through the tunnel, as this
/// command does, or through the viewer that this command serves, as
/// `swiftbridge mcp` does.
pub(crate) trait Ask {
    fn get(&self, path: &str) -> Result<Reply>;
    fn post(&self, path: &str, body: &[u8]) -> Result<Reply>;
    /// The CLI's viewer and file watcher share one remote. Other clients
    /// can retain the timed retry when they have no independent viewer.
    fn info_generation(&self) -> usize {
        0
    }
}

impl Ask for Remote {
    fn get(&self, path: &str) -> Result<Reply> {
        Remote::get(self, path)
    }

    fn post(&self, path: &str, body: &[u8]) -> Result<Reply> {
        Remote::post(self, path, body)
    }

    fn info_generation(&self) -> usize {
        self.healthy_info.load(Ordering::Relaxed)
    }
}

/// The agent on the runner, reached through the tunnel.
#[derive(Clone)]
struct Remote {
    base: String,
    bearer: String,
    agent: ureq::Agent,
    healthy_info: Arc<AtomicUsize>,
    device_lost: Arc<OnceLock<Instant>>,
}

impl Remote {
    fn new(base: &str, token: &str) -> Remote {
        Remote {
            base: base.to_string(),
            bearer: format!("Bearer {token}"),
            healthy_info: Arc::new(AtomicUsize::new(0)),
            device_lost: Arc::default(),
            agent: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(10))
                .timeout(Duration::from_secs(25))
                .build(),
        }
    }

    fn get(&self, path: &str) -> Result<Reply> {
        let mut request = self.agent.get(&format!("{}{path}", self.base));
        if matches!(path, "/info" | "/health") {
            request = request.timeout(Duration::from_secs(8));
        }
        let reply = self.read(request.set("Authorization", &self.bearer).call())?;
        if path == "/info" && reply.status == 200 {
            self.healthy_info.fetch_add(1, Ordering::Relaxed);
        }
        Ok(reply)
    }

    fn post(&self, path: &str, body: &[u8]) -> Result<Reply> {
        let request = self.agent.post(&format!("{}{path}", self.base));
        self.read(
            request
                .set("Authorization", &self.bearer)
                .set("Content-Type", "application/json")
                .send_bytes(body),
        )
    }

    fn read(&self, result: std::result::Result<ureq::Response, ureq::Error>) -> Result<Reply> {
        let response = match result {
            Ok(response) => response,
            // An error status still has a body worth passing on.
            Err(ureq::Error::Status(_, response)) => response,
            // Only the kind of failure is passed on. The error itself names
            // the tunnel's address, which is not for the terminal or a log.
            Err(ureq::Error::Transport(transport)) => {
                return Err(Lost {
                    why: transport.kind().to_string(),
                    may_have_arrived: may_have_arrived(transport.kind()),
                }
                .into());
            }
        };
        let status = response.status();
        let kind = response.content_type().to_string();
        if from_tunnel(status, &kind) {
            return Err(Lost {
                why: format!("the tunnel has lost it (status {status})"),
                may_have_arrived: tunnel_may_have_delivered(status),
            }
            .into());
        }
        let frame = response.header("X-Frame").map(str::to_string);
        let app = response.header(APP_HEADER).map(str::to_string);
        let mut body = Vec::new();
        response
            .into_reader()
            .take(MAX_REPLY)
            .read_to_end(&mut body)
            .context("the simulator's reply was cut short")?;
        let reply = Reply {
            status,
            kind,
            frame,
            app,
            body,
        };
        if reply.device_lost() {
            self.device_lost.get_or_init(Instant::now);
        }
        Ok(reply)
    }

    /// Opens one of the agent's WebSockets through the same tunnel: `/video`
    /// for the picture, `/input` for touches and keys.
    fn open_socket(
        &self,
        path: &str,
    ) -> Result<tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>>
    {
        use tungstenite::client::IntoClientRequest;

        let address = format!("{}{path}", self.base.replacen("https://", "wss://", 1));
        #[cfg(test)]
        let address = address.replacen("http://127.0.0.1:", "ws://127.0.0.1:", 1);
        let mut request = address
            .into_client_request()
            .context("the session's address is not valid")?;
        let bearer = self
            .bearer
            .parse::<tungstenite::http::HeaderValue>()
            .context("the session token cannot be sent")?;
        request.headers_mut().insert("Authorization", bearer);
        // Bound the TCP, TLS and WebSocket handshakes as well as later
        // reads. A black-holed handshake used to strand a relay indefinitely.
        use std::net::{TcpStream, ToSocketAddrs};
        let host = request.uri().host().context("missing simulator host")?;
        let port = request.uri().port_u16().unwrap_or(443);
        let deadline = Instant::now() + Duration::from_secs(8);
        let tcp = (host, port)
            .to_socket_addrs()?
            .find_map(|address| {
                let left = deadline.checked_duration_since(Instant::now())?;
                TcpStream::connect_timeout(&address, left.min(Duration::from_secs(3))).ok()
            })
            .context("the simulator connection timed out")?;
        tcp.set_nodelay(true)?;
        tcp.set_read_timeout(Some(Duration::from_secs(8)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(8)))?;
        let connected = tcp.try_clone()?;
        let (socket, _) = tungstenite::client_tls(request, tcp)
            .map_err(|_| anyhow!("the simulator did not open the socket"))?;
        // A still video stream has a ping every two seconds. A text paste
        // may take longer than that while the simulator clipboard syncs.
        connected.set_read_timeout(Some(Duration::from_secs(if path == "/video" {
            10
        } else {
            25
        })))?;
        Ok(socket)
    }

    /// Waits for the tunnel to start answering, and returns the agent's
    /// description of the simulator.
    fn wait_until_ready(&self) -> Result<Value> {
        let mut last_error = String::new();
        // A new tunnel's name takes a few seconds to become reachable.
        for attempt in 0..30 {
            if attempt > 0 {
                thread::sleep(Duration::from_secs(2));
            }
            match self.get("/info") {
                Ok(reply) if reply.status == 200 => {
                    let info: Value = serde_json::from_slice(&reply.body)
                        .context("the simulator's description could not be read")?;
                    if info["seconds_left"].as_u64() == Some(0) {
                        bail!("the simulator session expired before the viewer could connect");
                    }
                    return Ok(info);
                }
                Ok(reply) if reply.status == 401 => {
                    bail!("the simulator rejected this session's token")
                }
                Ok(reply) if reply.device_lost() => {
                    let _ = self.post("/stop", b"{}");
                    return Err(DeviceLost.into());
                }
                Ok(reply) => last_error = format!("status {}", reply.status),
                Err(err) => last_error = err.to_string(),
            }
        }
        bail!("could not connect to the simulator: {last_error}")
    }
}

/// Whether an answer came from the tunnel and not from the Mac behind it.
///
/// A Mac that is starved for a few seconds loses its connection to Cloudflare
/// and takes up to a minute to get it back. Until then Cloudflare answers in
/// its place, with a status of its own or a gateway error that is a web page
/// where the agent's are JSON. Such an answer says nothing about the session
/// except that it cannot be reached right now.
fn from_tunnel(status: u16, kind: &str) -> bool {
    matches!(status, 520..=530) || (matches!(status, 502..=504) && !kind.contains("json"))
}

/// What the local viewer page talks to.
struct Viewer {
    remote: Remote,
    startup: Value,
    /// One status reply already fetched by startup or resume. Only a
    /// newly opened page can use it, never a recovery probe or MCP call.
    initial: Mutex<Option<(Instant, Value)>>,
    /// Random part of the viewer's address.
    key: String,
    /// A separate ticket can only ask this process to reopen its viewer.
    resume: Option<String>,
    /// The only `Host` header accepted.
    host: String,
    ended: AtomicBool,
    /// Whether the Mac has stopped answering, and since when.
    silence: Mutex<Silence>,
}

impl Viewer {
    fn prepare_open(&self, info: Value, received: Instant) {
        if let Ok(mut initial) = self.initial.lock() {
            *initial = Some((received, info));
        }
    }

    fn initial_info(&self) -> Option<Vec<u8>> {
        if self.remote.device_lost.get().is_some() {
            return None;
        }
        let (received, mut info) = self.initial.lock().ok()?.take()?;
        let age = received.elapsed();
        let seconds = info["seconds_left"].as_u64()?;
        // A normal page asks every two seconds. If the browser took that
        // long to launch, the session is ending, or input depends on the
        // device's current size in points, ask the agent again.
        if age >= Duration::from_secs(2)
            || seconds <= 2
            || self.ended.load(Ordering::Relaxed)
            || info["mode"] != "window"
        {
            return None;
        }
        info["seconds_left"] = (seconds - age.as_secs()).into();
        info["startup"] = self.startup.clone();
        serde_json::to_vec(&info).ok()
    }

    fn info(&self) -> Result<Reply> {
        // A background tab may wake after the agent has released the Mac.
        if self.remote.device_lost.get().is_some() {
            return Ok(Reply {
                status: 410,
                kind: "application/json".into(),
                frame: None,
                app: None,
                body: br#"{"code":"simulator_unavailable"}"#.to_vec(),
            });
        }
        let mut reply = self.remote.get("/info")?;
        if reply.status == 200 {
            if let Ok(Value::Object(mut object)) = serde_json::from_slice(&reply.body) {
                object.insert("startup".into(), self.startup.clone());
                reply.body = serde_json::to_vec(&object)?;
            }
        }
        Ok(reply)
    }

    /// Notes whether a request to the Mac was answered.
    fn heard(&self, answered: bool) {
        if let Ok(mut silence) = self.silence.lock() {
            silence.heard(answered, Instant::now());
        }
    }

    /// How long the Mac has gone without answering anything.
    fn silent_for(&self) -> Duration {
        self.silence
            .lock()
            .map(|silence| silence.lasted(Instant::now()))
            .unwrap_or_default()
    }
}

/// Keeps track of a Mac that has stopped answering. Silence starts with the
/// first request that fails and ends with the first that is answered, so a
/// session nobody is looking at, which sends no requests, is never taken
/// for a lost one.
#[derive(Default)]
struct Silence {
    since: Option<Instant>,
}

impl Silence {
    fn heard(&mut self, answered: bool, now: Instant) {
        if answered {
            self.since = None;
        } else if self.since.is_none() {
            self.since = Some(now);
        }
    }

    fn lasted(&self, now: Instant) -> Duration {
        self.since
            .map(|since| now.saturating_duration_since(since))
            .unwrap_or_default()
    }
}

/// The viewer page. When working on its design, set `SWIFTBRIDGE_VIEWER` to
/// a file and that file is served instead, so a reload shows each change
/// without rebuilding or starting a new session.
fn viewer_page() -> Vec<u8> {
    std::env::var_os("SWIFTBRIDGE_VIEWER")
        .and_then(|path| fs::read(path).ok())
        .unwrap_or_else(|| VIEWER.as_bytes().to_vec())
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("header is plain text")
}

fn send(request: Request, status: u16, kind: &str, body: Vec<u8>, extra: Option<Header>) {
    send_with(request, status, kind, body, extra.into_iter().collect());
}

fn send_with(request: Request, status: u16, kind: &str, body: Vec<u8>, extra: Vec<Header>) {
    let kind = if kind.is_empty() {
        "application/octet-stream"
    } else {
        kind
    };
    let mut response = Response::from_data(body)
        .with_status_code(status)
        .with_header(header("Content-Type", kind))
        .with_header(header("Cache-Control", "no-store"));
    for extra in extra {
        response = response.with_header(extra);
    }
    let _ = request.respond(response);
}

/// Serves one request from the viewer page: the page itself, or a call that
/// is passed on to the agent with the session's token added.
fn handle(request: Request, viewer: &Viewer) {
    handle_with_opener(request, viewer, |url| build::try_open(url.as_ref()).is_ok());
}

fn handle_with_opener(mut request: Request, viewer: &Viewer, open: impl FnOnce(&str) -> bool) {
    let not_found =
        |request: Request| send(request, 404, "text/plain", b"not found".to_vec(), None);

    // Only the address this session handed out is served, and only under its
    // own host name, which keeps other web pages from reaching it.
    let right_host = request
        .headers()
        .iter()
        .any(|h| h.field.equiv("Host") && h.value.as_str() == viewer.host);
    if right_host && resume::accepts(&request, viewer.resume.as_deref()) {
        return resume::answer(request, viewer, open);
    }
    let url = request.url().to_string();
    let prefix = format!("/{}/", viewer.key);
    let Some(rest) = url.strip_prefix(&prefix).filter(|_| right_host) else {
        return not_found(request);
    };
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let method = request.method().clone();

    let reply = match (&method, path) {
        (Method::Get, "") => {
            return send(
                request,
                200,
                "text/html; charset=utf-8",
                viewer_page(),
                None,
            );
        }
        (Method::Get, "video") => return relay_video(request, viewer),
        (Method::Get, "benchmark.js") => {
            return send(
                request,
                200,
                "text/javascript; charset=utf-8",
                include_bytes!("../../templates/viewer_benchmark.js").to_vec(),
                None,
            );
        }
        (Method::Get, "input") => return relay_input(request, viewer),
        (Method::Get, "info") => {
            if request
                .headers()
                .iter()
                .any(|h| h.field.equiv(INITIAL_INFO) && h.value.as_str() == "1")
            {
                if let Some(body) = viewer.initial_info() {
                    // This is a local answer, not evidence that the tunnel
                    // has recovered or a pending rebuild should be retried.
                    return send(
                        request,
                        200,
                        "application/json",
                        body,
                        Some(header(INITIAL_INFO, "1")),
                    );
                }
            }
            viewer.info()
        }
        (Method::Get, "frame-time") => {
            let Some(stamp) = query
                .strip_prefix("us=")
                .and_then(|n| n.parse::<u64>().ok())
            else {
                return not_found(request);
            };
            viewer.remote.get(&format!("/frame-time?us={stamp}"))
        }
        (Method::Get, "elements") => viewer.remote.get("/elements"),
        (Method::Get, "logs") => viewer.remote.get("/logs"),
        (Method::Get, "frame") => {
            let (query, changes) = match query.strip_suffix("&changes=1") {
                Some(query) => (query, "&changes=1"),
                None => (query, ""),
            };
            let after: u64 = query
                .strip_prefix("after=")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            viewer.remote.get(&format!("/frame?after={after}{changes}"))
        }
        (Method::Post, "stop") => {
            // The main loop tells the agent to stop once it sees this.
            viewer.ended.store(true, Ordering::Relaxed);
            return send(request, 200, "application/json", b"{}".to_vec(), None);
        }
        (Method::Post, "tap" | "swipe" | "type" | "clear" | "home" | "tune" | "reload") => {
            let mut body = Vec::new();
            let read = request
                .as_reader()
                .take(MAX_BODY as u64 + 1)
                .read_to_end(&mut body);
            if read.is_err() || body.len() > MAX_BODY {
                return send(request, 400, "text/plain", b"bad request".to_vec(), None);
            }
            viewer.remote.post(&format!("/{path}"), &body)
        }
        _ => return not_found(request),
    };

    // Any answer from the Mac, even a refusal, shows it is still there.
    viewer.heard(reply.is_ok());
    match reply {
        Ok(reply) => {
            let extra = [("X-Frame", reply.frame), (APP_HEADER, reply.app)]
                .into_iter()
                .filter_map(|(name, value)| value.map(|value| header(name, &value)))
                .collect();
            send_with(request, reply.status, &reply.kind, reply.body, extra);
        }
        // Whoever asked is told when it is certain that the Mac was not
        // reached: then a tap that was asked for has not happened.
        Err(err) => send(
            request,
            AWAY,
            "application/json",
            match err.downcast_ref::<Lost>() {
                Some(lost) if !lost.may_have_arrived => NOT_SENT.as_bytes().to_vec(),
                _ => br#"{"error":"the simulator is not reachable"}"#.to_vec(),
            },
            None,
        ),
    }
}

/// Carries the video from the agent to the viewer page.
///
/// The page opens a WebSocket here; this opens one to the agent, with the
/// session's token, and passes every message along. The page therefore gets
/// video pushed to it without ever holding the token.
fn relay_video(request: Request, viewer: &Viewer) {
    // Connect to the agent first, so the page is only told "yes" when there
    // is video to give it. Until then it keeps asking for single pictures.
    let Some((mut page, mut agent)) = join_sockets(request, viewer, "/video") else {
        return;
    };

    let mut checked = Instant::now();
    while !viewer.ended.load(Ordering::Relaxed) {
        match agent.read() {
            Ok(message) if message.is_binary() || message.is_text() => {
                if page.send(message).is_err() {
                    break;
                }
            }
            Ok(message) if message.is_close() => break,
            Ok(_) => {}
            Err(_) => break,
        }
        // The browser starts a close handshake when a tab goes away. A
        // write-only relay never reads that close and can keep downloading
        // video and refreshing the Mac's idle timer indefinitely. Probe
        // only the loopback socket. Browsers answer these automatically.
        if checked.elapsed() >= Duration::from_secs(2) {
            use tungstenite::Message;
            if page.send(Message::Ping(Vec::new())).is_err()
                || !matches!(page.read(), Ok(Message::Pong(_)))
            {
                break;
            }
            viewer.heard(true);
            checked = Instant::now();
        }
    }
    let _ = page.close(None);
    let _ = agent.close(None);
}

/// Carries touches and keys from the viewer page to the agent as they
/// happen, over one connection that stays open, so nothing waits for a new
/// request to be set up.
fn relay_input(request: Request, viewer: &Viewer) {
    let Some((mut page, mut agent)) = join_sockets(request, viewer, "/input") else {
        return;
    };
    while !viewer.ended.load(Ordering::Relaxed) {
        match page.read() {
            Ok(tungstenite::Message::Text(command)) => {
                if command.len() > MAX_INPUT {
                    break;
                }
                let needs_reply = command.starts_with("t ")
                    || command == "ping"
                    || (command.starts_with("u ") && command.split(' ').count() == 4);
                if agent.send(tungstenite::Message::Text(command)).is_err() {
                    break;
                }
                // Text may be refused (for example if the simulator clipboard
                // did not sync). Never retry it or echo the user's text.
                if needs_reply {
                    let Some(ack) = input_reply(&mut agent) else {
                        break;
                    };
                    viewer.heard(true);
                    if page.send(ack).is_err() {
                        break;
                    }
                }
            }
            Ok(message) if message.is_close() => break,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let _ = page.close(None);
    let _ = agent.close(None);
}

fn input_reply<S: std::io::Read + std::io::Write>(
    agent: &mut tungstenite::WebSocket<S>,
) -> Option<tungstenite::Message> {
    use tungstenite::Message;
    loop {
        match agent.read().ok()? {
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Text(answer)
                if matches!(answer.as_str(), "typed" | "refused" | "pong")
                    || valid_touch_reply(&answer) =>
            {
                return Some(Message::Text(answer));
            }
            _ => return None,
        }
    }
}

fn valid_touch_reply(text: &str) -> bool {
    let mut parts = text.split(' ');
    parts.next() == Some("touch")
        && parts
            .next()
            .is_some_and(|id| (1..=9).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()))
        && matches!(parts.next(), Some("ok" | "refused"))
        && parts.next().is_none()
}

type PageSocket = tungstenite::WebSocket<Box<dyn tiny_http::ReadWrite + Send>>;
type AgentSocket = tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>;

/// Answers the page's request for a WebSocket by opening the matching one on
/// the agent, with the session's token, and accepting the page's. The page is
/// refused when the agent cannot be reached, and tries again later.
fn join_sockets(
    request: Request,
    viewer: &Viewer,
    path: &str,
) -> Option<(PageSocket, AgentSocket)> {
    let refuse = |request: Request, status: u16| {
        send(
            request,
            status,
            "text/plain",
            b"not available".to_vec(),
            None,
        )
    };
    let key = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Sec-WebSocket-Key"))
        .map(|h| h.value.as_str().to_string());
    let Some(key) = key else {
        refuse(request, 400);
        return None;
    };
    let Ok(agent) = viewer.remote.open_socket(path) else {
        refuse(request, 502);
        return None;
    };

    let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
    let response = Response::empty(101).with_header(header("Sec-WebSocket-Accept", &accept));
    let stream = request.upgrade("websocket", response);
    let page =
        tungstenite::WebSocket::from_raw_socket(stream, tungstenite::protocol::Role::Server, None);
    Some((page, agent))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_wait_and_step_timings_exclude_skipped_steps_and_private_job_data() {
        let run = Run {
            id: "1".into(),
            number: 2,
            url: "private".into(),
            created_at: Some("2026-03-04T23:59:59Z".into()),
        };
        let job = serde_json::json!({"url": "private", "steps": [
            {"name":"Set up job", "started_at":"2026-03-05T00:00:12Z"},
            {"name":"Install the session's tools","conclusion":"success",
             "started_at":"2026-03-05T00:00:15Z","completed_at":"2026-03-05T00:00:20Z"},
            {"name":"Restore the window helper","conclusion":"success",
             "started_at":"2026-03-05T00:00:20Z","completed_at":"2026-03-05T00:00:22Z"},
            {"name":"Start remote control","conclusion":"skipped",
             "started_at":"2026-03-05T00:00:28Z","completed_at":"2026-03-05T00:00:31Z"},
            {"name":"Boot, install and launch","conclusion":"success",
             "started_at":"2026-03-05T00:00:31Z","completed_at":"2026-03-05T00:01:41Z"},
        ]});
        let result = startup_times(&run, &job, UNIX_EPOCH + Duration::from_secs(999));
        assert_eq!(result["queue_s"], 13);
        assert_eq!(result["tools_s"], 7);
        assert_eq!(result["boot_install_s"], 70);
        assert!(result.get("install_s").is_none());
        assert_eq!(result["started_at_ms"], 999_000);
        assert!(result["assigned_at_ms"].is_u64());
        assert!(result.get("controls_s").is_none());
        assert!(!result.to_string().contains("private"));
    }

    #[test]
    fn watcher_distinguishes_saves_to_the_same_path_and_respects_git() {
        let root = std::env::temp_dir().join(format!("sb-save-{}", random_hex(12).unwrap()));
        fs::create_dir(&root).unwrap();
        let git = |args: &[&str]| proc::run("git", args, Some(&root)).unwrap();
        git(&["init", "--quiet", "-b", "demo"]);
        fs::write(root.join(".gitignore"), "build/\n").unwrap();
        git(&["add", ".gitignore"]);
        git(&[
            "-c",
            "user.name=Demo",
            "-c",
            "user.email=demo@example.invalid",
            "commit",
            "-qm",
            "Start",
        ]);
        fs::create_dir(root.join("build")).unwrap();
        fs::write(root.join("build/out.txt"), "running").unwrap();
        assert!(pending_changes(&root).unwrap().entries.is_empty());
        let path = root.join("Belgische cafés.swift");
        fs::write(&path, "red").unwrap();
        let initial = pending_changes(&root).unwrap();
        assert_eq!(initial.branch, "demo");
        assert!(initial.saved().is_some());
        assert_eq!(initial.files.len(), 1);
        fs::write(&path, "blue").unwrap();
        let next = pending_changes(&root).unwrap();
        assert_eq!(initial.entries, next.entries);
        assert_ne!(initial, next);
        git(&["remote", "add", "origin", "."]);
        let other = LiveSource::new(&root, "other".into()).unwrap();
        assert!(build::sync_on_branch(&root, Some(&other), |_| false).is_err());
        assert_eq!(pending_changes(&root).unwrap(), next);
        fs::remove_dir_all(&root).unwrap();
    }

    fn change(sha: &str) -> Synced {
        let saved = SystemTime::now() - Duration::from_secs(2);
        Synced::new(("demo".into(), sha.into(), 1), Instant::now(), Some(saved))
    }

    fn answer(status: u16, body: &str) -> Reply {
        Reply {
            status,
            kind: "application/json".into(),
            frame: None,
            app: None,
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn a_healthy_viewer_reply_wakes_the_same_pending_rebuild() {
        use std::cell::{Cell, RefCell};
        #[derive(Default)]
        struct Returning {
            replies: Cell<usize>,
            requests: RefCell<Vec<Value>>,
        }
        impl Ask for Returning {
            fn info_generation(&self) -> usize {
                self.replies.get()
            }

            fn post(&self, path: &str, body: &[u8]) -> Result<Reply> {
                assert_eq!(path, "/reload");
                let mut requests = self.requests.borrow_mut();
                requests.push(serde_json::from_slice(body)?);
                if requests.len() == 1 {
                    // A viewer succeeds just as our POST's reply is lost.
                    self.replies.set(1);
                    return Ok(answer(AWAY, "{}"));
                }
                Ok(answer(200, r#"{"build":1}"#))
            }

            fn get(&self, path: &str) -> Result<Reply> {
                assert_eq!(path, "/info");
                Ok(answer(200, r#"{"build":{"finished":1,"did":"built"}}"#))
            }
        }
        let agent = Returning::default();
        let mut checks = 0;
        // A full timed retry takes 20 checks. Stop sooner, independent
        // of how fast the machine running the test is.
        let mut going = || {
            checks += 1;
            checks < 15
        };
        let result = follow(change("one"), &agent, &mut going, &|_| {}).unwrap();
        assert!(result.unwrap().built);
        let requests = agent.requests.into_inner();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0]["id"], requests[1]["id"]);
        assert!(requests[1]["delivery_wait_ms"].as_u64().unwrap() >= 90);
    }

    #[test]
    fn a_stalled_request_yields_to_the_latest_save_without_replaying_the_queue() {
        use std::cell::RefCell;
        struct Interrupted {
            saves: RefCell<Option<Sender<Synced>>>,
            requests: RefCell<Vec<Value>>,
        }
        impl Ask for Interrupted {
            fn post(&self, path: &str, body: &[u8]) -> Result<Reply> {
                assert_eq!(path, "/reload");
                self.requests
                    .borrow_mut()
                    .push(serde_json::from_slice(body)?);
                if let Some(saves) = self.saves.take() {
                    saves.send(change("two")).unwrap();
                    saves.send(change("three")).unwrap();
                    return Ok(answer(AWAY, "{}"));
                }
                Ok(answer(200, r#"{"build":2}"#))
            }
            fn get(&self, path: &str) -> Result<Reply> {
                assert_eq!(path, "/info");
                Ok(answer(200, r#"{"build":{"finished":2,"did":"built"}}"#))
            }
        }
        let (send, receive) = mpsc::channel();
        send.send(change("one")).unwrap();
        let agent = Interrupted {
            saves: RefCell::new(Some(send)),
            requests: RefCell::default(),
        };
        let (tell, updates) = mpsc::channel();
        follow_builds(receive, &agent, &AtomicBool::new(true), &tell);
        let requests = agent.requests.into_inner();
        assert_eq!(requests.len(), 2);
        assert_ne!(requests[0]["id"], requests[1]["id"]);
        assert_eq!(requests[0]["id"].as_str().unwrap().len(), 24);
        assert!(requests[1]["detection_ms"].as_u64().unwrap() >= 1900);
        assert!(requests
            .iter()
            .all(|body| body.get("branch").is_none() && body.get("sha").is_none()));
        let lines: Vec<_> = updates
            .try_iter()
            .filter_map(|u| match u {
                Update::Line(s) => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("demo@three"));
        assert!(transient_push(
            "fatal: unable to access: Could not resolve host: github.com"
        ));
        assert!(!transient_push("non-fast-forward"));
        assert!(!transient_push("denied (403)"));
    }

    #[test]
    fn silence_lasts_from_the_first_failure_to_the_next_answer() {
        let start = Instant::now();
        let later = |seconds| start + Duration::from_secs(seconds);
        let mut silence = Silence::default();
        assert_eq!(silence.lasted(later(100)), Duration::ZERO);

        silence.heard(false, later(10));
        silence.heard(false, later(40));
        assert_eq!(silence.lasted(later(70)), Duration::from_secs(60));

        silence.heard(true, later(71));
        assert_eq!(silence.lasted(later(500)), Duration::ZERO);

        silence.heard(false, later(600));
        assert_eq!(silence.lasted(later(605)), Duration::from_secs(5));
    }

    #[test]
    fn only_a_confirmed_loss_ends_the_session_for_all_clients() {
        let gone = r#"{"code":"simulator_unavailable","error":"private agent text"}"#;
        assert!(!answer(410, "<html>gone</html>").device_lost());
        assert!(!answer(410, r#"{"error":"gone"}"#).device_lost());
        assert!(!answer(AWAY, gone).device_lost());
        let server = Server::http("127.0.0.1:0").unwrap();
        let remote = Remote::new(&format!("http://{}", server.server_addr()), "secret");
        let watcher = remote.clone();
        thread::scope(|scope| {
            scope.spawn(|| {
                for (path, status, body) in [
                    ("/health", 200, "{}"),
                    ("/info", 410, gone),
                    ("/stop", 200, "{}"),
                ] {
                    let request = server
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap()
                        .unwrap();
                    assert_eq!(request.url(), path);
                    request
                        .respond(tiny_http::Response::from_string(body).with_status_code(status))
                        .unwrap();
                }
            });
            assert_eq!(watcher.get("/health").unwrap().status, 200);
            assert_eq!(remote.info_generation(), 0);
            assert!(watcher.device_lost.get().is_none());
            let error = remote.wait_until_ready().unwrap_err();
            assert!(error.is::<DeviceLost>());
            assert!(error.to_string().contains("fresh runner"));
            assert!(!error.to_string().contains("private"));
            assert!(watcher.device_lost.get().is_some());
        });
    }

    #[test]
    fn a_session_that_has_already_expired_is_not_ready() {
        let server = Server::http("127.0.0.1:0").unwrap();
        let remote = Remote::new(&format!("http://{}", server.server_addr()), "secret");
        thread::scope(|scope| {
            scope.spawn(|| {
                for body in [
                    r#"{"seconds_left":0}"#,
                    r#"{"seconds_left":42}"#,
                    r#"{"device":"older"}"#,
                ] {
                    let request = server
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap()
                        .unwrap();
                    assert_eq!(request.url(), "/info");
                    request
                        .respond(tiny_http::Response::from_string(body))
                        .unwrap();
                }
            });
            let error = remote.wait_until_ready().unwrap_err().to_string();
            assert!(error.contains("expired"));
            assert_eq!(remote.wait_until_ready().unwrap()["seconds_left"], 42);
            assert_eq!(remote.wait_until_ready().unwrap()["device"], "older");
        });
    }

    #[test]
    fn answers_from_the_tunnel_are_not_taken_for_the_mac() {
        // Cloudflare's own statuses, and its gateway errors, which are pages.
        assert!(from_tunnel(530, "text/html"));
        assert!(from_tunnel(524, "text/plain"));
        assert!(from_tunnel(502, "text/html"));
        // The agent's refusals, which are JSON, and everything ordinary.
        assert!(!from_tunnel(502, "application/json"));
        assert!(!from_tunnel(503, "application/json"));
        assert!(!from_tunnel(200, "text/html"));
        assert!(!from_tunnel(401, "application/json"));
    }

    #[test]
    fn maximum_unicode_text_fits_and_only_known_replies_reach_the_browser() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        use std::io::Cursor;
        use tungstenite::{protocol::Role, WebSocket};
        assert_eq!(
            format!("t {}", STANDARD.encode("🚀".repeat(200))).len(),
            MAX_INPUT
        );
        for (frame, expected) in [
            (&b"\x81\x05typed"[..], Some("typed")),
            (&b"\x81\x07refused"[..], Some("refused")),
            (&b"\x81\x04pong"[..], Some("pong")),
            (&b"\x81\x07private"[..], None),
        ] {
            let mut socket =
                WebSocket::from_raw_socket(Cursor::new(frame.to_vec()), Role::Client, None);
            assert_eq!(
                input_reply(&mut socket)
                    .map(|m| m.into_text().unwrap())
                    .as_deref(),
                expected
            );
        }
    }

    #[test]
    fn input_relay_keeps_a_touch_heartbeat_and_text_replies_in_order() {
        use std::net::{TcpListener, TcpStream};
        use tungstenite::Message;
        let host = TcpListener::bind("127.0.0.1:0").unwrap();
        let mac = host.local_addr().unwrap();
        let proxy = Server::http("127.0.0.1:0").unwrap();
        let local = proxy.server_addr().to_ip().unwrap();
        let wait = Duration::from_secs(5);
        let messages = ["d 0.5 0.2", "u 0.5 0.2", "ping", "t YQ=="];
        thread::scope(|scope| {
            scope.spawn(move || {
                let (stream, _) = host.accept().unwrap();
                stream.set_read_timeout(Some(wait)).unwrap();
                let mut agent = tungstenite::accept(stream).unwrap();
                for expected in messages {
                    let message = agent.read().unwrap().into_text().unwrap();
                    assert_eq!(message, expected);
                    match message.as_str() {
                        "ping" => agent.send(Message::Text("pong".into())).unwrap(),
                        "t YQ==" => agent.send(Message::Text("typed".into())).unwrap(),
                        _ => {}
                    }
                }
                assert!(agent.read().unwrap().is_close());
            });
            scope.spawn(move || {
                let viewer = Viewer {
                    remote: Remote::new(&format!("ws://{mac}"), "test"),
                    startup: Value::Null,
                    initial: Default::default(),
                    key: "test".into(),
                    resume: None,
                    host: local.to_string(),
                    ended: AtomicBool::new(false),
                    silence: Mutex::new(Silence::default()),
                };
                handle(proxy.recv_timeout(wait).unwrap().unwrap(), &viewer);
            });
            let stream = TcpStream::connect(local).unwrap();
            stream.set_read_timeout(Some(wait)).unwrap();
            let (mut client, _) =
                tungstenite::client(format!("ws://{local}/test/input"), stream).unwrap();
            for command in messages {
                client.send(Message::Text(command.into())).unwrap();
            }
            assert_eq!(client.read().unwrap().into_text().unwrap(), "pong");
            assert_eq!(client.read().unwrap().into_text().unwrap(), "typed");
            client.close(None).unwrap();
        });
    }

    #[test]
    fn only_a_new_window_page_can_use_the_recent_status_once() {
        let viewer = Viewer {
            remote: Remote::new("http://127.0.0.1:1", "test"),
            startup: serde_json::json!({"queue_s": 15}),
            initial: Default::default(),
            key: "test".into(),
            resume: None,
            host: "127.0.0.1:1".into(),
            ended: Default::default(),
            silence: Default::default(),
        };
        let status = |mode: &str, seconds| serde_json::json!({"mode":mode, "seconds_left":seconds});
        let now = Instant::now();
        viewer.prepare_open(status("window", 45), now - Duration::from_secs(1));
        let first: Value = serde_json::from_slice(&viewer.initial_info().unwrap()).unwrap();
        assert_eq!(first["seconds_left"], 44);
        assert_eq!(first["startup"]["queue_s"], 15);
        assert!(viewer.initial_info().is_none());
        for (mode, left, age) in [("window", 40, 2), ("webdriver", 40, 0), ("window", 2, 0)] {
            viewer.prepare_open(status(mode, left), now - Duration::from_secs(age));
            assert!(viewer.initial_info().is_none());
        }
        viewer.prepare_open(status("window", 45), now);
        viewer.ended.store(true, Ordering::Relaxed);
        assert!(viewer.initial_info().is_none());
    }

    #[test]
    fn the_viewer_knows_the_status_for_a_mac_out_of_reach() {
        assert!(VIEWER.contains(&format!("const AWAY = {AWAY};")));
        assert!(VIEWER.contains(INITIAL_INFO));
    }

    #[test]
    fn overlapping_session_downloads_are_private_and_clean_up_only_their_own_files() {
        let current = Artifact::new(&std::env::temp_dir()).unwrap();
        let file = current.path().join("session.json");
        fs::write(&file, br#"{"url":"https://demo.trycloudflare.com"}"#).unwrap();
        let older = Artifact::new(&std::env::temp_dir()).unwrap();
        let folder = older.path().to_owned();
        assert_ne!(folder, current.path());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(folder.metadata().unwrap().permissions().mode() & 0o077, 0);
        }
        let partial = folder.join("session.json");
        assert!(session_details(&older).is_err());
        fs::write(&partial, "{").unwrap();
        assert!(session_details(&older).is_err());
        fs::write(&partial, format!("{}null", " ".repeat(256 * 1024))).unwrap();
        assert!(session_details(&older).is_err());
        drop(older);
        assert!(!folder.exists());
        assert_eq!(
            session_details(&current).unwrap()["url"],
            "https://demo.trycloudflare.com"
        );
        drop(current);
        assert!(!file.exists());
    }

    #[test]
    fn a_custom_session_file_stops_the_whole_upgrade_before_any_write() {
        let root = std::env::temp_dir().join(format!("sb-session-{}", random_hex(12).unwrap()));
        fs::create_dir(&root).unwrap();
        for path in SESSION_FILES
            .iter()
            .map(|file| file.0)
            .chain([build::RUNTIME_FILE])
        {
            let target = root.join(path);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(&target, "# my changes\r\n").unwrap();
            let error = install_session_files(&root).unwrap_err();
            assert!(error.to_string().contains(path), "{error}");
            assert_eq!(fs::read_to_string(&target).unwrap(), "# my changes\r\n");
            fs::remove_file(target).unwrap();
            for (file, _, _) in SESSION_FILES {
                assert!(!root.join(file).exists());
            }
            assert!(!root.join(build::RUNTIME_FILE).exists());
        }
        assert_eq!(install_session_files(&root).unwrap(), 4);
        for (file, contents, _) in SESSION_FILES {
            let target = root.join(file);
            assert_eq!(fs::read_to_string(&target).unwrap(), contents);
            fs::write(target, contents.replace('\n', "\r\n")).unwrap();
        }
        assert_eq!(install_session_files(&root).unwrap(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_workflow_uses_every_session_file() {
        let workflow = SESSION_FILES[0].1;
        assert!(workflow.contains(build::RUNTIME_FILE));
        for (path, _, _) in &SESSION_FILES[1..] {
            assert!(
                workflow.contains(path),
                "the workflow never mentions {path}"
            );
        }
    }

    #[test]
    fn the_screens_elements_are_read_where_the_probe_found_them() {
        // The helper lists the Simulator's window, the agent picks the
        // device's screen out of it by the name macOS gives that part, and
        // serves the result at the address the viewer passes on.
        let (agent, helper) = (SESSION_FILES[1].1, SESSION_FILES[2].1);
        assert!(helper.contains(r#"case "elements", "toolbar":"#));
        assert!(helper.contains(r#"screenElements(hostOnly: command == "toolbar")"#));
        assert!(helper
            .contains(r#"if hostOnly && axText(axValue(element, "AXSubrole")) == deviceScreen"#));
        assert!(helper.contains(r#"let deviceScreen = "iOSContentGroup""#));
        assert!(agent.contains(r#"[HELPER, "elements"]"#));
        assert!(agent.contains(r#"DEVICE_SCREEN = "iOSContentGroup""#));
        assert!(agent.contains(r#"url.path == "/elements""#));
    }

    #[test]
    fn only_cloudflare_tunnels_are_trusted_with_the_token() {
        assert!(is_tunnel_address(
            "https://quiet-river-12.trycloudflare.com"
        ));
        assert!(!is_tunnel_address(
            "http://quiet-river-12.trycloudflare.com"
        ));
        assert!(!is_tunnel_address("https://trycloudflare.com"));
        assert!(!is_tunnel_address(
            "https://evil.example/x.trycloudflare.com"
        ));
        assert!(!is_tunnel_address("https://a.trycloudflare.com/path"));
        assert!(!is_tunnel_address(
            "https://a.trycloudflare.com.evil.example"
        ));
        assert!(!is_tunnel_address("https://user@a.trycloudflare.com"));
    }

    #[test]
    fn the_viewer_line_gives_its_address_back() {
        let address = "http://127.0.0.1:62647/279a8a12eea1e488f08e19b4/";
        assert_eq!(viewer_in(&viewer_line(address)), Some(address));
        assert_eq!(
            viewer_in(&viewer_line(&format!("{address}#benchmark"))),
            Some(address)
        );
        // Nothing but a keyed address on this machine is taken for one.
        assert_eq!(
            viewer_in("  \u{203a} Viewer  http://127.0.0.1:62647/"),
            None
        );
        assert_eq!(
            viewer_in("  \u{203a} Viewer  http://example.com:80/abc/"),
            None
        );
        assert_eq!(
            viewer_in("  \u{203a} Viewer  http://127.0.0.1:80/not-hex/"),
            None
        );
        assert_eq!(viewer_in("  \u{2713} Simulator ready  iPhone 17 Pro"), None);
    }

    #[test]
    fn measuring_the_demo_never_enables_watching_or_opening_the_viewer() {
        use crate::cli::{Cli, Command};
        use clap::Parser;
        for enabled in [false, true] {
            let mut args = vec!["sb", "sim", "--no-watch", "--no-open"];
            if enabled {
                args.push("--benchmark");
            }
            let Some(Command::Sim(sim)) = Cli::try_parse_from(args).unwrap().command else {
                panic!("expected simulator");
            };
            assert!(sim.no_watch && sim.no_open);
            assert_eq!(sim.benchmark, enabled);
        }
    }

    #[test]
    fn a_lost_answer_says_whether_the_mac_can_have_been_reached() {
        // No connection, or a tunnel without its other end: nothing arrived.
        assert!(!may_have_arrived(ureq::ErrorKind::ConnectionFailed));
        assert!(!may_have_arrived(ureq::ErrorKind::Dns));
        assert!(!tunnel_may_have_delivered(530));
        assert!(!tunnel_may_have_delivered(522));
        // A wait that ran out, or an answer cut off: it may have.
        assert!(may_have_arrived(ureq::ErrorKind::Io));
        assert!(tunnel_may_have_delivered(524));
        assert!(tunnel_may_have_delivered(502));
        let lost = Lost {
            why: "timed out".to_string(),
            may_have_arrived: true,
        };
        assert_eq!(
            lost.to_string(),
            "the simulator is not reachable: timed out"
        );
        assert_eq!(
            serde_json::from_str::<Value>(NOT_SENT).unwrap()["sent"],
            false
        );
    }

    #[test]
    fn a_rebuild_says_what_it_was_built_from() {
        let mut rebuilt = Rebuilt {
            branch: "main".to_string(),
            sha: "1a2b3c4".to_string(),
            changed: 1,
            errors: Vec::new(),
            mac: false,
            seconds: 12,
            sending: 3,
            built: true,
            restarted: false,
        };
        assert_eq!(rebuilt.what(), "1 file changed \u{b7} main@1a2b3c4");
        rebuilt.changed = 0;
        assert_eq!(rebuilt.what(), "nothing new to commit \u{b7} main@1a2b3c4");
        rebuilt.changed = 3;
        assert_eq!(rebuilt.what(), "3 files changed \u{b7} main@1a2b3c4");

        // Whose doing a failure was.
        assert_eq!(rebuilt.failure(), "Your change did not build");
        rebuilt.mac = true;
        assert_eq!(rebuilt.failure(), "The Mac could not rebuild the app");
    }

    #[test]
    fn a_failed_rebuild_says_whose_doing_it_was() {
        let report = |text: &str| serde_json::from_str::<Value>(text).unwrap();
        // The compiler's complaint about the code, from a Mac that says
        // whose doing it was and from one that does not yet.
        let code = r#"{"state":"failed","errors":["Sources/A.swift:3:5: error: cannot find 'x' in scope"],"mac":false}"#;
        assert_eq!(
            failure_in(&report(code)),
            (
                vec!["Sources/A.swift:3:5: error: cannot find 'x' in scope".to_string()],
                false
            )
        );
        let older = r#"{"state":"failed","errors":["Sources/A.swift:3:5: error: cannot find 'x' in scope"]}"#;
        assert!(!failure_in(&report(older)).1);
        // The Mac's build tool did not find the simulator.
        let device = r#"{"state":"failed","errors":["xcodebuild: error: Unable to find a device matching the provided destination specifier:"],"mac":true}"#;
        let (errors, mac) = failure_in(&report(device));
        assert!(mac && errors.len() == 1);
        // A rebuild that went well has nothing to hold anyone to.
        assert_eq!(
            failure_in(&report(r#"{"state":"ok","errors":[],"mac":true}"#)),
            (Vec::new(), false)
        );
    }

    #[test]
    fn tokens_are_random_and_long_enough() {
        let (first, second) = (random_hex(32).unwrap(), random_hex(32).unwrap());
        assert_eq!(first.len(), 64);
        assert_ne!(first, second);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
