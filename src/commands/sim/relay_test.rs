//! Optional end-to-end relay fixture. Only built into the Rust test binary.
//! The Python driver owns the fake Mac and Chrome, and asks this server to
//! stop via the same loopback URL a real viewer would use.
use super::*;
use std::io::Write;
use std::path::PathBuf;

pub(super) static STATUS_CHECKS: AtomicUsize = AtomicUsize::new(0);

#[test]
#[ignore = "started by python tests/relay_check.py with a local agent and isolated browser"]
fn serve_loopback_viewer() -> Result<()> {
    let port: u16 = std::env::var("SWIFTBRIDGE_TEST_AGENT_PORT")?.parse()?;
    let token = std::env::var("SWIFTBRIDGE_TEST_TOKEN")?;
    let server = Server::http("127.0.0.1:0").map_err(|error| anyhow!(error))?;
    // The test runner creates two disposable checkouts and a bare remote.
    // Never start a real watcher on a user-supplied project or network URL.
    let dir = PathBuf::from(std::env::var_os("SWIFTBRIDGE_VIEWER").context("test page missing")?)
        .with_file_name("source");
    if std::env::var("GIT_ALLOW_PROTOCOL")? != "file"
        || proc::run(
            "git",
            &["remote", "get-url", "--push", "--all", "origin"],
            Some(&dir),
        )? != "../origin.git"
        || !dir.join(".git/relay-fixture").is_file()
        || std::env::var_os("SWIFTBRIDGE_HOME").map(PathBuf::from)
            != Some(dir.with_file_name("settings"))
    {
        bail!("invalid local watch fixture");
    }
    let slot = resume::Slot::new(&dir, &Config::load(&dir)?, "test/demo", "main")
        .context("could not register the test viewer")?;
    let local = server
        .server_addr()
        .to_ip()
        .context("missing viewer address")?;
    let viewer = Arc::new(Viewer {
        remote: Remote::new(&format!("http://127.0.0.1:{port}"), &token),
        startup: Default::default(),
        initial: Default::default(),
        key: random_hex(12)?,
        resume: Some(slot.publish(local.port(), 600, &SimArgs::default())?),
        host: local.to_string(),
        ended: Default::default(),
        silence: Default::default(),
    });
    let watching = Arc::new(AtomicBool::new(true));
    let worker = {
        let source = LiveSource::new(&dir, "main".into())?;
        let remote = viewer.remote.clone();
        let active = Arc::clone(&watching);
        let (tell, _updates) = mpsc::channel();
        thread::spawn(move || watch_source(&dir, &source, &remote, &active, &tell))
    };
    println!("TEST_VIEWER=http://{}/{}/", viewer.host, viewer.key);
    std::io::stdout().flush()?;
    let limit = Instant::now() + Duration::from_secs(300);
    while !viewer.ended.load(Ordering::Relaxed) && Instant::now() < limit {
        let Some(mut req) = server.recv_timeout(Duration::from_millis(100))? else {
            continue;
        };
        let viewer = Arc::clone(&viewer);
        thread::spawn(move || {
            // Only synthetic fixture control uses this path. All video,
            // input, status, benchmark and stop traffic goes through handle.
            if req.method() == &Method::Post && req.url() == format!("/{}/fixture", viewer.key) {
                let mut body = Vec::new();
                if req
                    .as_reader()
                    .take(2_000_001)
                    .read_to_end(&mut body)
                    .is_ok()
                    && body.len() <= 2_000_000
                {
                    if let Ok(reply) = viewer.remote.post("/fixture", &body) {
                        let count = STATUS_CHECKS.load(Ordering::Relaxed);
                        let checks = header("X-Status-Checks", &count.to_string());
                        return send(req, reply.status, &reply.kind, reply.body, Some(checks));
                    }
                }
                return send(req, 502, "text/plain", vec![], None);
            }
            // The driver starts an isolated browser after the second CLI
            // returns. Never launch the user's default browser from a test.
            handle_with_opener(req, &viewer, |url| {
                let prefix = format!("http://{}/{}/#resume=", viewer.host, viewer.key);
                let Some(stamp) = url
                    .strip_prefix(&prefix)
                    .and_then(|s| s.parse::<u64>().ok())
                else {
                    return false;
                };
                // Hand only the numeric fragment to the driver.
                let settings = crate::memory::directory().unwrap();
                std::fs::write(settings.join("requested"), stamp.to_string()).is_ok()
            });
        });
    }
    slot.clear();
    watching.store(false, Ordering::Relaxed);
    worker.join().expect("file watcher stopped unexpectedly");
    if !viewer.ended.load(Ordering::Relaxed) {
        bail!("loopback viewer timed out");
    }
    Ok(())
}
