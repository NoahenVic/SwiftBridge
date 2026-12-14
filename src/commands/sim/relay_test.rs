//! Optional end-to-end relay fixture. Only built into the Rust test binary.
//! The Python driver owns the fake Mac and Chrome, and asks this server to
//! stop via the same loopback URL a real viewer would use.
use super::*;
use std::io::Write;

#[test]
#[ignore = "started by python tests/relay_check.py with a local agent and isolated browser"]
fn serve_loopback_viewer() -> Result<()> {
    let port: u16 = std::env::var("SWIFTBRIDGE_TEST_AGENT_PORT")?.parse()?;
    let token = std::env::var("SWIFTBRIDGE_TEST_TOKEN")?;
    let server = Server::http("127.0.0.1:0").map_err(|error| anyhow!(error))?;
    let viewer = Arc::new(Viewer {
        remote: Remote::new(&format!("http://127.0.0.1:{port}"), &token),
        startup: Default::default(),
        key: random_hex(12)?,
        resume: None,
        host: server.server_addr().to_string(),
        ended: Default::default(),
        silence: Default::default(),
    });
    println!("TEST_VIEWER=http://{}/{}/", viewer.host, viewer.key);
    std::io::stdout().flush()?;
    let limit = Instant::now() + Duration::from_secs(240);
    while !viewer.ended.load(Ordering::Relaxed) {
        if Instant::now() >= limit {
            bail!("loopback viewer timed out");
        }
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
                        return send(req, reply.status, &reply.kind, reply.body, None);
                    }
                }
                return send(req, 502, "text/plain", vec![], None);
            }
            handle(req, &viewer);
        });
    }
    Ok(())
}
