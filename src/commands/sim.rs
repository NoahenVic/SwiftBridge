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
use crate::commands::build::{self, Run, Watched};
use crate::config::{self, Config};
use crate::live::Live;
use crate::mascot::Mood;
use crate::{proc, ui};
use anyhow::{anyhow, bail, Context, Result};
use console::style;
use serde_json::Value;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Request, Response, Server};

const WORKFLOW: &str = "swiftbridge-sim.yml";
const ARTIFACT: &str = "swiftbridge-session";
const SECRET: &str = "SWIFTBRIDGE_SESSION_TOKEN";
/// The workflow step during which the session is open.
const OPEN_STEP: &str = "Keep session open";

/// Files the session needs in the project, written if missing or out of date.
const SESSION_FILES: [(&str, &str); 2] = [
    (
        ".github/workflows/swiftbridge-sim.yml",
        include_str!("../../templates/sim.yml"),
    ),
    (
        ".github/swiftbridge/sim_agent.py",
        include_str!("../../templates/sim_agent.py"),
    ),
];
const VIEWER: &str = include_str!("../../templates/viewer.html");

/// The largest reply accepted from the agent; a frame is far smaller.
const MAX_REPLY: u64 = 16 * 1024 * 1024;
/// The largest request body accepted from the viewer page.
const MAX_BODY: usize = 4096;
/// Frames in a row that may fail before the session counts as lost.
const MAX_FAILURES: u32 = 12;

pub fn run(args: SimArgs) -> Result<()> {
    let dir = std::env::current_dir().context("cannot read the current folder")?;
    let cfg = Config::load(&dir)?;
    let device = match &args.device {
        Some(name) => name.trim().to_string(),
        None => cfg.build.device.clone(),
    };
    if !device.is_empty() {
        config::validate_device(&device)?;
    }
    let minutes = args.minutes.clamp(1, 30);

    ui::title("sim", &format!("{} · live simulator", cfg.app.name));
    println!();

    if !proc::exec("gh", &["auth", "status"], None)?.ok {
        return Err(ui::hinted(
            "You are not signed in to GitHub",
            "Run `gh auth login`, then try again.",
        ));
    }
    if install_session_files(&dir)? {
        ui::ok("Added the simulator session files to this project");
    }

    let slug = build::ensure_repository(&dir, &cfg, args.yes)?;
    let branch = build::sync_source(&dir)?;

    // A fresh secret for every session, sent to GitHub on standard input so
    // it never appears on a command line or in a log.
    let token = random_hex(32)?;
    let stored = proc::exec_with_input("gh", &["secret", "set", SECRET, "--repo", &slug], &token)?;
    if !stored.ok {
        return Err(ui::hinted(
            "Could not store the session's secret token on GitHub",
            stored.stderr,
        ));
    }

    let fields = [
        format!("scheme={}", cfg.scheme()),
        format!("device={device}"),
        format!("runner={}", cfg.build.runner),
        format!("minutes={minutes}"),
    ];
    let mut attempt = 1;
    loop {
        let run =
            build::dispatch(&slug, &branch, WORKFLOW, &fields, "simulator session", "Session")?;

        // However this ends, the Mac must be released and the token removed.
        {
            let (slug, id) = (slug.clone(), run.id.clone());
            ui::set_interrupt_hook(Some(Box::new(move || release(&slug, &id, true))));
        }
        let live = Live::start("Waiting for a macOS runner", Mood::Waiting);
        let may_retry = attempt < build::RUNNER_ATTEMPTS;
        let result = session(&dir, &slug, &run, &token, &args, live, may_retry);
        ui::set_interrupt_hook(None);

        // GitHub sometimes has no Mac to give. The token is still in place,
        // so the session can simply be asked for again.
        if matches!(&result, Err(err) if err.is::<NoRunner>()) {
            build::announce_retry(attempt);
            attempt += 1;
            continue;
        }

        // A session that was told to stop ends by itself; anything else is
        // cancelled.
        release(&slug, &run.id, !matches!(result, Ok(true)));
        return result.map(|_| ());
    }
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

/// Runs the session from the runner starting up to the viewer closing.
/// Returns whether the agent confirmed that it stopped.
fn session(
    dir: &Path,
    slug: &str,
    run: &Run,
    token: &str,
    args: &SimArgs,
    live: Live,
    may_retry: bool,
) -> Result<bool> {
    let watched = match build::watch(slug, run, &live, Some(OPEN_STEP)) {
        Ok(watched) => watched,
        Err(err) => {
            live.clear();
            return Err(err);
        }
    };
    if let Watched::Finished(_) = watched {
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
    }

    live.set_message("Connecting to the simulator");
    let connected = (|| -> Result<(Remote, Value, Server)> {
        let remote = Remote::new(&session_address(dir, slug, run)?, token);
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
    let viewer = Arc::new(Viewer {
        remote: remote.clone(),
        key: random_hex(12)?,
        host: format!("127.0.0.1:{port}"),
        ended: AtomicBool::new(false),
        failures: AtomicU32::new(0),
    });
    let address = format!("http://{}/{}/", viewer.host, viewer.key);

    let device = [info["device"].as_str(), info["runtime"].as_str()]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    live.set_mood(Mood::Success);
    live.println(ui::ok_line(format!(
        "Simulator ready  {}",
        style(device).dim()
    )));
    live.println(ui::info_line(format!("Viewer  {address}")));
    live.println(format!(
        "    {}",
        style("End it from the viewer, or press Ctrl+C here.").dim()
    ));
    if !args.no_open {
        build::open(address.as_ref());
    }

    let seconds = info["seconds_left"].as_u64().unwrap_or(600);
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while !viewer.ended.load(Ordering::Relaxed)
        && viewer.failures.load(Ordering::Relaxed) < MAX_FAILURES
        && Instant::now() < deadline
    {
        let left = deadline.saturating_duration_since(Instant::now()).as_secs();
        live.set_message(&format!(
            "Simulator is live in your browser  ·  {} left",
            ui::duration(left)
        ));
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

    let stopped = remote
        .post("/stop", b"{}")
        .map(|reply| reply.status == 200)
        .unwrap_or(false);
    live.finish(Mood::Calm, "Session ended", "The Mac has been released");
    println!();
    Ok(stopped)
}

/// Releases the runner and removes the session's secret. Errors are ignored:
/// this is best effort, and the session also ends by itself after its time.
fn release(slug: &str, run_id: &str, cancel: bool) {
    if cancel {
        let _ = proc::exec("gh", &["run", "cancel", run_id, "--repo", slug], None);
    }
    let _ = proc::exec("gh", &["secret", "delete", SECRET, "--repo", slug], None);
}

/// Writes the session's workflow and agent into the project when they are
/// missing or differ from this version. Returns whether anything changed.
fn install_session_files(dir: &Path) -> Result<bool> {
    let mut changed = false;
    for (path, contents) in SESSION_FILES {
        // Shell and Python on the runner need Unix line endings.
        let wanted = contents.replace("\r\n", "\n");
        let target = dir.join(path);
        if fs::read_to_string(&target).ok().as_deref() == Some(wanted.as_str()) {
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).with_context(|| format!("cannot create {path}"))?;
        }
        fs::write(&target, wanted).with_context(|| format!("cannot write {path}"))?;
        changed = true;
    }
    Ok(changed)
}

fn random_hex(bytes: usize) -> Result<String> {
    let mut buffer = vec![0u8; bytes];
    getrandom::getrandom(&mut buffer)
        .map_err(|err| anyhow!("cannot generate a random token: {err}"))?;
    Ok(buffer.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Reads the tunnel's address from the artifact the workflow uploads once the
/// session is open.
fn session_address(dir: &Path, slug: &str, run: &Run) -> Result<String> {
    let folder = dir.join(".swiftbridge").join("session");
    let target = folder.to_string_lossy().to_string();
    let mut last_error = String::new();

    for attempt in 0..10 {
        if attempt > 0 {
            thread::sleep(Duration::from_secs(2));
        }
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).context("cannot create the session folder")?;
        let out = proc::exec(
            "gh",
            &[
                "run", "download", &run.id, "--repo", slug, "--name", ARTIFACT, "--dir", &target,
            ],
            None,
        )?;
        if !out.ok {
            last_error = out.stderr;
            continue;
        }
        let text = fs::read_to_string(folder.join("session.json"))
            .context("the session's address is missing")?;
        let _ = fs::remove_dir_all(&folder);
        let details: Value =
            serde_json::from_str(&text).context("the session's address could not be read")?;
        let address = details["url"].as_str().unwrap_or_default().to_string();
        // The token is sent to this address, so it must be a tunnel and
        // nothing else.
        if !is_tunnel_address(&address) {
            bail!("the session reported an address that is not a Cloudflare tunnel");
        }
        return Ok(address);
    }
    bail!("could not get the session's address: {last_error}")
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
struct Reply {
    status: u16,
    kind: String,
    frame: Option<String>,
    body: Vec<u8>,
}

/// The agent on the runner, reached through the tunnel.
#[derive(Clone)]
struct Remote {
    base: String,
    bearer: String,
    agent: ureq::Agent,
}

impl Remote {
    fn new(base: &str, token: &str) -> Remote {
        Remote {
            base: base.to_string(),
            bearer: format!("Bearer {token}"),
            agent: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(10))
                .timeout(Duration::from_secs(25))
                .build(),
        }
    }

    fn get(&self, path: &str) -> Result<Reply> {
        let request = self.agent.get(&format!("{}{path}", self.base));
        Self::read(request.set("Authorization", &self.bearer).call())
    }

    fn post(&self, path: &str, body: &[u8]) -> Result<Reply> {
        let request = self.agent.post(&format!("{}{path}", self.base));
        Self::read(
            request
                .set("Authorization", &self.bearer)
                .set("Content-Type", "application/json")
                .send_bytes(body),
        )
    }

    fn read(result: std::result::Result<ureq::Response, ureq::Error>) -> Result<Reply> {
        let response = match result {
            Ok(response) => response,
            // An error status still has a body worth passing on.
            Err(ureq::Error::Status(_, response)) => response,
            Err(err) => bail!("the simulator is not reachable: {err}"),
        };
        let status = response.status();
        let kind = response.content_type().to_string();
        let frame = response.header("X-Frame").map(str::to_string);
        let mut body = Vec::new();
        response
            .into_reader()
            .take(MAX_REPLY)
            .read_to_end(&mut body)
            .context("the simulator's reply was cut short")?;
        Ok(Reply {
            status,
            kind,
            frame,
            body,
        })
    }

    /// Opens the agent's video stream, a WebSocket through the same tunnel.
    fn open_video(
        &self,
    ) -> Result<tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>>
    {
        use tungstenite::client::IntoClientRequest;

        let address = format!("{}/video", self.base.replacen("https://", "wss://", 1));
        let mut request = address
            .into_client_request()
            .context("the video address is not valid")?;
        let bearer = self
            .bearer
            .parse::<tungstenite::http::HeaderValue>()
            .context("the session token cannot be sent")?;
        request.headers_mut().insert("Authorization", bearer);
        let (socket, _) =
            tungstenite::connect(request).map_err(|err| anyhow!("no video yet: {err}"))?;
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
                    return serde_json::from_slice(&reply.body)
                        .context("the simulator's description could not be read");
                }
                Ok(reply) if reply.status == 401 => {
                    bail!("the simulator rejected this session's token")
                }
                Ok(reply) => last_error = format!("status {}", reply.status),
                Err(err) => last_error = err.to_string(),
            }
        }
        bail!("could not connect to the simulator: {last_error}")
    }
}

/// What the local viewer page talks to.
struct Viewer {
    remote: Remote,
    /// Random part of the viewer's address.
    key: String,
    /// The only `Host` header accepted.
    host: String,
    ended: AtomicBool,
    /// Frames in a row that could not be fetched.
    failures: AtomicU32,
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
    let kind = if kind.is_empty() {
        "application/octet-stream"
    } else {
        kind
    };
    let mut response = Response::from_data(body)
        .with_status_code(status)
        .with_header(header("Content-Type", kind))
        .with_header(header("Cache-Control", "no-store"));
    if let Some(extra) = extra {
        response = response.with_header(extra);
    }
    let _ = request.respond(response);
}

/// Serves one request from the viewer page: the page itself, or a call that
/// is passed on to the agent with the session's token added.
fn handle(mut request: Request, viewer: &Viewer) {
    let not_found = |request: Request| send(request, 404, "text/plain", b"not found".to_vec(), None);

    // Only the address this session handed out is served, and only under its
    // own host name, which keeps other web pages from reaching it.
    let right_host = request
        .headers()
        .iter()
        .any(|h| h.field.equiv("Host") && h.value.as_str() == viewer.host);
    let url = request.url().to_string();
    let prefix = format!("/{}/", viewer.key);
    let Some(rest) = url.strip_prefix(&prefix).filter(|_| right_host) else {
        return not_found(request);
    };
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let method = request.method().clone();

    let reply = match (&method, path) {
        (Method::Get, "") => {
            return send(request, 200, "text/html; charset=utf-8", viewer_page(), None);
        }
        (Method::Get, "video") => return relay_video(request, viewer),
        (Method::Get, "info") => viewer.remote.get("/info"),
        (Method::Get, "frame") => {
            let after: u64 = query
                .strip_prefix("after=")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            let reply = viewer.remote.get(&format!("/frame?after={after}"));
            match &reply {
                Ok(reply) if reply.status < 400 => viewer.failures.store(0, Ordering::Relaxed),
                _ => {
                    viewer.failures.fetch_add(1, Ordering::Relaxed);
                }
            }
            reply
        }
        (Method::Post, "stop") => {
            // The main loop tells the agent to stop once it sees this.
            viewer.ended.store(true, Ordering::Relaxed);
            return send(request, 200, "application/json", b"{}".to_vec(), None);
        }
        (Method::Post, "tap" | "swipe" | "type" | "home" | "tune") => {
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

    match reply {
        Ok(reply) => {
            let frame = reply.frame.map(|number| header("X-Frame", &number));
            send(request, reply.status, &reply.kind, reply.body, frame);
        }
        Err(_) => send(
            request,
            502,
            "application/json",
            br#"{"error":"the simulator is not reachable"}"#.to_vec(),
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
    let refuse = |request: Request, status: u16| {
        send(request, status, "text/plain", b"no video".to_vec(), None)
    };
    let key = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Sec-WebSocket-Key"))
        .map(|h| h.value.as_str().to_string());
    let Some(key) = key else {
        return refuse(request, 400);
    };
    // Connect to the agent first, so the page is only told "yes" when there
    // is video to give it. Until then it keeps asking for single pictures.
    let Ok(mut agent) = viewer.remote.open_video() else {
        return refuse(request, 502);
    };

    let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
    let response = Response::empty(101).with_header(header("Sec-WebSocket-Accept", &accept));
    let stream = request.upgrade("websocket", response);
    let mut page =
        tungstenite::WebSocket::from_raw_socket(stream, tungstenite::protocol::Role::Server, None);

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
    }
    let _ = page.close(None);
    let _ = agent.close(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_cloudflare_tunnels_are_trusted_with_the_token() {
        assert!(is_tunnel_address("https://quiet-river-12.trycloudflare.com"));
        assert!(!is_tunnel_address("http://quiet-river-12.trycloudflare.com"));
        assert!(!is_tunnel_address("https://trycloudflare.com"));
        assert!(!is_tunnel_address("https://evil.example/x.trycloudflare.com"));
        assert!(!is_tunnel_address("https://a.trycloudflare.com/path"));
        assert!(!is_tunnel_address("https://a.trycloudflare.com.evil.example"));
        assert!(!is_tunnel_address("https://user@a.trycloudflare.com"));
    }

    #[test]
    fn tokens_are_random_and_long_enough() {
        let (first, second) = (random_hex(32).unwrap(), random_hex(32).unwrap());
        assert_eq!(first.len(), 64);
        assert_ne!(first, second);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
