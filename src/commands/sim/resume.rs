//! Ask the original CLI to reopen its own viewer. A local ticket can only
//! request that action. Neither the viewer key nor the agent token goes on
//! disk or to the second CLI. The original process still owns the deadline,
//! source watcher and shutdown.

use super::{build, proc, random_hex, ui, Config, SimArgs, Viewer};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{atomic::Ordering, Arc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tiny_http::{Method, Request};

const HEADER: &str = "X-SwiftBridge-Resume";

pub(super) fn automatic(args: &SimArgs, interactive: bool) -> bool {
    interactive
        && !args.fresh
        && !args.resume
        && !args.no_open
        && !args.no_watch
        && !args.low_bandwidth
        && !args.benchmark
        && !args.settle
        && !args.yes
        && args.minutes.is_none()
        && args.device.is_none()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn folder(home: &Path, dir: &Path, cfg: &Config, slug: &str, branch: &str) -> Option<PathBuf> {
    let home = home.canonicalize().ok()?;
    let project = dir.canonicalize().ok()?;
    if home.starts_with(&project) {
        return None;
    }
    let identity = serde_json::to_vec(&(
        project,
        slug.to_ascii_lowercase(),
        branch,
        cfg.scheme(),
        &cfg.build.runner,
        &cfg.build.device,
    ))
    .ok()?;
    Some(
        home.join("sessions")
            .join(format!("{:x}", Sha256::digest(identity))),
    )
}

#[derive(Serialize, Deserialize)]
struct Ticket {
    port: u16,
    nonce: String,
    expires: u64,
    automatic: bool,
    // Older CLIs only read "automatic", so keep it false for a fast session.
    #[serde(default)]
    fast_automatic: bool,
}

impl Ticket {
    fn matches(&self, args: &SimArgs) -> bool {
        args.resume || (args.fast && self.fast_automatic) || (!args.fast && self.automatic)
    }
}

/// Keep each run's file separate. A previous run ending late must never
/// remove its replacement's registration.
#[derive(Clone)]
pub(super) struct Slot {
    path: PathBuf,
    // The OS releases this lock even when the owner crashes. A stale
    // ticket must never reach another program that inherited the port.
    _owner: Arc<fs::File>,
}

fn create_private(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

impl Slot {
    pub(super) fn new(dir: &Path, cfg: &Config, slug: &str, branch: &str) -> Option<Self> {
        let home = crate::memory::directory()?;
        let folder = folder(&home, dir, cfg, slug, branch)?;
        // Register before asking GitHub for a run ID. The same registration
        // covers any retries while GitHub looks for a Mac.
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_micros();
        Self::reserve(folder, id.try_into().ok()?).ok()
    }

    fn reserve(folder: PathBuf, id: u64) -> Result<Self> {
        fs::create_dir_all(&folder)?;
        let path = folder.join(id.to_string());
        // Make the run discoverable only once the lock is held.
        let draft = path.with_extension("lock");
        let owner = create_private(&draft)?;
        if let Err(error) = owner
            .try_lock()
            .map_err(std::io::Error::from)
            .and_then(|_| fs::rename(&draft, &path))
        {
            drop(owner);
            let _ = fs::remove_file(draft);
            return Err(error.into());
        }
        Ok(Self {
            path,
            _owner: Arc::new(owner),
        })
    }

    pub(super) fn publish(&self, port: u16, seconds: u64, args: &SimArgs) -> Result<String> {
        let automatic = args.device.is_none() && !args.no_watch && !args.no_open;
        let ticket = Ticket {
            port,
            nonce: random_hex(24)?,
            expires: now().saturating_add(seconds),
            automatic: automatic && !args.fast,
            fast_automatic: automatic && args.fast,
        };
        let draft = self.path.with_extension("new");
        create_private(&draft)?.write_all(&serde_json::to_vec(&ticket)?)?;
        fs::rename(draft, self.path.with_extension("json"))?;
        Ok(ticket.nonce)
    }

    pub(super) fn clear(&self) {
        clear(&self.path);
    }
}

fn clear(path: &Path) {
    let _ = fs::remove_file(path.with_extension("json"));
    let _ = fs::remove_file(path.with_extension("new"));
    let _ = fs::remove_file(path);
    let _ = fs::remove_dir(path.parent().unwrap());
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Missing,
    OtherMode,
    Starting,
    Ended,
    Unavailable,
    OpenFailed,
    Opened(u64),
}

pub(super) fn reopen(dir: &Path, cfg: &Config, args: &SimArgs) -> Result<bool> {
    let Some(home) = crate::memory::directory() else {
        return Ok(false);
    };
    if !home.join("sessions").is_dir() {
        return Ok(false);
    }
    // Read local Git metadata only. In particular, never set up a repo,
    // stage a change or contact GitHub to look for a running viewer.
    let remote = proc::exec("git", &["remote", "get-url", "origin"], Some(dir))?;
    let Some(slug) = build::parse_slug(&remote.stdout).filter(|_| remote.ok) else {
        return Ok(false);
    };
    let branch = proc::exec("git", &["symbolic-ref", "--short", "HEAD"], Some(dir))?;
    if !branch.ok {
        return Ok(false);
    }
    let Some(folder) = folder(&home, dir, cfg, &slug, &branch.stdout) else {
        return Ok(false);
    };
    match request(&folder, args) {
        Ok(Outcome::Opened(left)) => {
            ui::ok(format!(
                "Reopened the active simulator  ·  {} left",
                ui::duration(left)
            ));
            ui::info("The original terminal still owns this session.");
            Ok(true)
        }
        Ok(Outcome::Starting) => {
            ui::info("A simulator is already starting in another terminal. Check that terminal for progress.");
            Ok(true)
        }
        Ok(Outcome::Missing) => Ok(false),
        Ok(Outcome::OtherMode) => Err(ui::hinted(
            "A simulator is already running in the other mode",
            if args.fast {
                "Use 'sb sim --resume' to keep it or 'sb sim --fast --fresh' to replace it."
            } else {
                "Use 'sb sim --resume' to keep it or 'sb sim --fresh' to replace it."
            },
        )),
        Ok(Outcome::Ended) => Err(ui::hinted(
            "The previous simulator session has ended",
            "Run 'sb sim --fresh' to start a new session.",
        )),
        Ok(Outcome::Unavailable) => Err(ui::hinted(
            "The original terminal could not reach the simulator",
            "Leave it open and retry 'sb sim --resume' when the connection recovers.",
        )),
        Ok(Outcome::OpenFailed) => Err(ui::hinted(
            "The simulator is running but the browser could not open",
            "Open the viewer link from the original terminal.",
        )),
        Err(_) => Err(ui::hinted(
            "The previous simulator did not confirm it could reopen",
            "Check the original terminal and retry 'sb sim --resume'.",
        )),
    }
}

fn request(folder: &Path, args: &SimArgs) -> Result<Outcome> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Outcome::Missing),
        Err(error) => return Err(error.into()),
    };
    let Some(id) = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u64>().ok())
        .max()
    else {
        return Ok(Outcome::Missing);
    };
    let path = folder.join(id.to_string());
    let owner = fs::File::open(&path)?;
    match owner.try_lock_shared() {
        Ok(()) => {
            drop(owner);
            clear(&path);
            return Ok(Outcome::Missing);
        }
        Err(fs::TryLockError::WouldBlock) => {}
        Err(fs::TryLockError::Error(error)) => return Err(error.into()),
    }
    let file = match fs::File::open(path.with_extension("json")) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Outcome::Starting),
        Err(error) => return Err(error.into()),
    };
    let ticket: Ticket = serde_json::from_reader(file.take(1024))?;
    if ticket.expires <= now() {
        return Ok(Outcome::Missing);
    }
    if !ticket.matches(args) {
        // Opening a different profile would cancel the active Mac job.
        return Ok(if ticket.automatic || ticket.fast_automatic {
            Outcome::OtherMode
        } else {
            Outcome::Missing
        });
    }
    if ticket.port == 0
        || ticket.nonce.len() != 48
        || !ticket.nonce.bytes().all(|b| b.is_ascii_hexdigit())
    {
        bail!("invalid local registration");
    }
    let address = format!("http://127.0.0.1:{}/resume", ticket.port);
    let response = ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .redirects(0)
        .timeout(Duration::from_secs(10))
        .build()
        .post(&address)
        .set(HEADER, &ticket.nonce)
        .call();
    let reply = match response {
        Ok(reply) if reply.status() == 200 => reply,
        Err(ureq::Error::Status(410, _)) => return Ok(Outcome::Ended),
        Err(ureq::Error::Status(504, _)) => return Ok(Outcome::Unavailable),
        Err(ureq::Error::Status(500, _)) => return Ok(Outcome::OpenFailed),
        _ => bail!("unexpected local reply"),
    };
    let seconds = reply
        .header("X-SwiftBridge-Seconds")
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .context("missing session time")?;
    Ok(Outcome::Opened(seconds))
}

/// Called only after the viewer has checked the exact loopback Host.
pub(super) fn accepts(request: &Request, nonce: Option<&str>) -> bool {
    request.method() == &Method::Post
        && request.url() == "/resume"
        && !request.headers().iter().any(|h| h.field.equiv("Origin"))
        && nonce.is_some_and(|nonce| {
            request
                .headers()
                .iter()
                .any(|h| h.field.equiv(HEADER) && h.value.as_str() == nonce)
        })
}

pub(super) fn answer(request: Request, viewer: &Viewer, open: impl FnOnce(&str) -> bool) {
    if viewer.ended.load(Ordering::Relaxed) || viewer.remote.device_lost.get().is_some() {
        return super::send(request, 410, "text/plain", vec![], None);
    }
    // Measure from receipt of this local request, including the live
    // status check. A fragment belongs to this new tab only and is never
    // sent to the tunnel or returned to the other terminal.
    let requested = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let current = viewer
        .remote
        .get("/info")
        .ok()
        .filter(|reply| reply.status == 200)
        .and_then(|reply| serde_json::from_slice::<serde_json::Value>(&reply.body).ok())
        .and_then(|info| Some((info["seconds_left"].as_u64()?, info)));
    viewer.heard(current.is_some());
    if viewer.remote.device_lost.get().is_some() {
        return super::send(request, 410, "text/plain", vec![], None);
    }
    let Some((seconds, info)) = current else {
        return super::send(request, 504, "text/plain", vec![], None);
    };
    if seconds == 0 || viewer.ended.load(Ordering::Relaxed) {
        return super::send(request, 410, "text/plain", vec![], None);
    }
    viewer.prepare_open(info, std::time::Instant::now());
    if !open(&format!(
        "http://{}/{}/#resume={requested}",
        viewer.host, viewer.key
    )) {
        return super::send(request, 500, "text/plain", vec![], None);
    }
    let left = super::header("X-SwiftBridge-Seconds", &seconds.to_string());
    super::send(request, 200, "text/plain", vec![], Some(left));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command};
    use crate::commands::sim::{handle, Remote};
    use clap::Parser;
    use std::thread;
    use tiny_http::{Response, Server};

    fn scratch() -> PathBuf {
        std::env::temp_dir().join(format!("sb-resume-{}", random_hex(12).unwrap()))
    }

    #[test]
    fn automatic_reopening_requires_an_interactive_start_without_overrides() {
        assert!(automatic(&SimArgs::default(), true));
        assert!(!automatic(&SimArgs::default(), false));
        assert!(Cli::try_parse_from(["sb", "sim", "--resume"]).is_ok());
        assert!(Cli::try_parse_from(["sb", "sim", "--fast", "--resume"]).is_err());
        assert!(Cli::try_parse_from(["sb", "sim", "--fast", "--device", "iPhone Duo"]).is_err());
        for flags in [
            &["--fresh"][..],
            &["--no-open"],
            &["--no-watch"],
            &["--low-bandwidth"],
            &["--settle"],
            &["--benchmark"],
            &["--minutes", "10"],
            &["--device", "iPhone Duo"],
            &["--yes"],
        ] {
            let args = ["sb", "sim"].into_iter().chain(flags.iter().copied());
            let Some(Command::Sim(sim)) = Cli::try_parse_from(args).unwrap().command else {
                panic!("expected simulator");
            };
            assert!(!automatic(&sim, true), "{flags:?}");
            let conflicting = ["sb", "sim", "--resume"]
                .into_iter()
                .chain(flags.iter().copied());
            assert!(Cli::try_parse_from(conflicting).is_err(), "{flags:?}");
        }
    }

    #[test]
    fn fast_and_standard_sessions_only_reopen_each_other_by_explicit_request() {
        let normal = SimArgs::default();
        let fast = SimArgs {
            fast: true,
            ..Default::default()
        };
        assert!(automatic(&fast, true));
        assert!(!automatic(&fast, false));
        let dir = scratch();
        let slot = Slot::reserve(dir.clone(), 1).unwrap();
        slot.publish(1, 600, &fast).unwrap();
        let record = fs::read(slot.path.with_extension("json")).unwrap();
        let ticket: Ticket = serde_json::from_slice(&record).unwrap();
        assert!(!ticket.automatic);
        assert!(ticket.matches(&fast));
        assert!(ticket.matches(&explicit()));
        assert_eq!(request(&dir, &normal).unwrap(), Outcome::OtherMode);
        slot.clear();
        let next = Slot::reserve(dir.clone(), 2).unwrap();
        next.publish(1, 600, &normal).unwrap();
        assert_eq!(request(&dir, &fast).unwrap(), Outcome::OtherMode);
        next.clear();
        let legacy: Ticket =
            serde_json::from_str(r#"{"port":1,"nonce":"old","expires":100,"automatic":true}"#)
                .unwrap();
        assert!(legacy.matches(&normal));
        assert!(!legacy.matches(&fast));
        assert!(legacy.matches(&explicit()));
    }

    fn explicit() -> SimArgs {
        SimArgs {
            resume: true,
            ..Default::default()
        }
    }

    #[test]
    fn another_checkout_branch_or_device_cannot_reopen_this_viewer() {
        let home = scratch();
        let project = home.join("demo");
        let other = home.join("another");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&other).unwrap();
        let mut cfg: Config = toml::from_str("[app]\nname = 'Demo'").unwrap();
        let active = folder(&home, &project, &cfg, "Author/Demo", "main").unwrap();
        assert_eq!(
            folder(&home, &project, &cfg, "author/demo", "main").unwrap(),
            active
        );
        for (dir, slug, branch) in [
            (&other, "Author/Demo", "main"),
            (&project, "Another/Demo", "main"),
            (&project, "Author/Demo", "test"),
        ] {
            assert_ne!(folder(&home, dir, &cfg, slug, branch).unwrap(), active);
        }
        cfg.build.device = "iPad".into();
        assert_ne!(
            folder(&home, &project, &cfg, "Author/Demo", "main").unwrap(),
            active
        );
        assert!(folder(&project, &project, &cfg, "Author/Demo", "main").is_none());
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_late_shutdown_does_not_remove_the_next_run_and_a_crash_leaves_no_live_ticket() {
        let dir = scratch();
        let old = Slot::reserve(dir.clone(), 9).unwrap();
        let normal = SimArgs::default();
        old.publish(1, 0, &normal).unwrap();
        assert_eq!(request(&dir, &explicit()).unwrap(), Outcome::Missing);
        let new = Slot::reserve(dir.clone(), 10).unwrap();
        assert_eq!(request(&dir, &normal).unwrap(), Outcome::Starting);
        old.clear();
        drop(old);
        assert_eq!(request(&dir, &explicit()).unwrap(), Outcome::Starting);
        new.publish(
            1,
            600,
            &SimArgs {
                no_watch: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(request(&dir, &normal).unwrap(), Outcome::Missing);
        drop(new); // Simulate process death before cleanup.
        assert_eq!(request(&dir, &explicit()).unwrap(), Outcome::Missing);
        assert!(!dir.exists());
    }

    #[test]
    fn reopening_checks_the_live_mac_and_never_returns_its_credentials() {
        let dir = scratch();
        let agent = Server::http("127.0.0.1:0").unwrap();
        let server = Server::http("127.0.0.1:0").unwrap();
        let local = server.server_addr().to_ip().unwrap();
        let slot = Slot::reserve(dir.clone(), 1).unwrap();
        let normal = SimArgs::default();
        let nonce = slot.publish(local.port(), 600, &normal).unwrap();
        let viewer = Viewer {
            host: local.to_string(),
            remote: Remote::new(&format!("http://{}", agent.server_addr()), "agent-token"),
            key: "private-viewer-key".into(),
            resume: Some(nonce.clone()),
            startup: Default::default(),
            initial: Default::default(),
            silence: Default::default(),
            ended: Default::default(),
        };
        let record = fs::read_to_string(slot.path.with_extension("json")).unwrap();
        for private in ["agent-token", "private-viewer-key", "http:"] {
            assert!(!record.contains(private));
        }
        let wait = Duration::from_secs(5);
        thread::scope(|scope| {
            scope.spawn(|| {
                for (status, left) in [(200, 43), (200, 0), (504, 43), (200, 41)] {
                    let request = agent.recv_timeout(wait).unwrap().unwrap();
                    assert_eq!(request.url(), "/info");
                    assert!(request
                        .headers()
                        .iter()
                        .any(|h| h.field.equiv("Authorization")
                            && h.value.as_str() == "Bearer agent-token"));
                    request
                        .respond(
                            Response::from_string(format!(r#"{{"seconds_left":{left}}}"#))
                                .with_status_code(status),
                        )
                        .unwrap();
                }
            });
            scope.spawn(|| {
                for _ in 0..3 {
                    let incoming = server.recv_timeout(wait).unwrap().unwrap();
                    handle(incoming, &viewer);
                }
                for (expected, success) in
                    [(true, true), (false, false), (false, false), (true, false)]
                {
                    let incoming = server.recv_timeout(wait).unwrap().unwrap();
                    assert!(accepts(&incoming, viewer.resume.as_deref()));
                    let mut opened = false;
                    answer(incoming, &viewer, |address| {
                        let prefix = format!("http://{local}/private-viewer-key/#resume=");
                        assert!(address
                            .strip_prefix(&prefix)
                            .unwrap()
                            .parse::<u64>()
                            .is_ok());
                        opened = true;
                        success
                    });
                    assert_eq!(opened, expected);
                }
            });
            let http = ureq::AgentBuilder::new()
                .try_proxy_from_env(false)
                .timeout(wait)
                .build();
            let url = format!("http://{local}/resume");
            for bad in [
                http.post(&url).set(HEADER, "wrong"),
                http.get(&url).set(HEADER, &nonce),
                http.post(&url)
                    .set(HEADER, &nonce)
                    .set("Origin", "https://example.com"),
            ] {
                assert!(matches!(bad.call(), Err(ureq::Error::Status(404, _))));
            }
            assert_eq!(request(&dir, &normal).unwrap(), Outcome::Opened(43));
            assert_eq!(request(&dir, &explicit()).unwrap(), Outcome::Ended);
            assert_eq!(request(&dir, &normal).unwrap(), Outcome::Unavailable);
            assert!(viewer.silence.lock().unwrap().since.is_some());
            assert_eq!(request(&dir, &explicit()).unwrap(), Outcome::OpenFailed);
            assert_eq!(viewer.silent_for(), Duration::ZERO);
        });
        slot.clear();
        drop(slot);
        assert_eq!(request(&dir, &explicit()).unwrap(), Outcome::Missing);
    }
}
