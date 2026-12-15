"""Optional local Chrome or Edge check of the actual viewer and WebCodecs.

    python tests/browser_check.py

Uses an isolated profile, a loopback-only server and synthetic app frames.
No Mac, GitHub session, browser automation package or media files required.
"""
import json
import os
from pathlib import Path
import queue
import secrets
import shutil
import subprocess
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


ROOT = Path(__file__).resolve().parents[1]


def browser():
    for candidate in (os.getenv("CHROME"), "google-chrome", "chromium", "chrome", "msedge",
                      r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                      r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                      "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"):
        if candidate and shutil.which(candidate):
            return shutil.which(candidate)
    raise SystemExit("Set CHROME to the Chrome or Edge executable.")


def check():
    prefix = "/" + secrets.token_hex(16) + "/"
    result = queue.Queue()
    viewer = (ROOT / "templates/viewer.html").read_text(encoding="utf-8").replace(
        "<script>", '<script src="driver.js"></script><script>', 1)

    class Page(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            if self.path == prefix:
                body, kind = viewer.encode(), "text/html; charset=utf-8"
            elif self.path == prefix + "driver.js":
                body, kind = (ROOT / "tests/browser_driver.js").read_bytes(), "text/javascript"
            elif self.path == prefix + "benchmark.js":
                body, kind = (ROOT / "templates/viewer_benchmark.js").read_bytes(), "text/javascript"
            else:
                return self.send_error(404)
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Content-Type", kind)
            self.end_headers()
            self.wfile.write(body)

        def do_POST(self):
            if self.path != prefix + "result":
                return self.send_error(404)
            size = int(self.headers["Content-Length"])
            if not 0 < size < 32768:
                return self.send_error(400)
            data = json.loads(self.rfile.read(size))
            self.send_response(204)
            self.end_headers()
            result.put(data)

    with ThreadingHTTPServer(("127.0.0.1", 0), Page) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        address = f"http://127.0.0.1:{server.server_port}{prefix}#benchmark"
        try:
            run_browser(address, result)
        finally:
            server.shutdown()


def run_browser(address, result, timeout=45, *, emit=True):
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as profile:
        command = [browser(), "--headless=new", "--no-first-run", "--no-default-browser-check",
                   "--disable-extensions", "--disable-background-networking", "--disable-sync",
                   "--disable-component-update", "--disable-default-apps", "--disable-breakpad",
                   "--window-size=900,850", "--user-data-dir=" + profile, address]
        with subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                              creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0)) as process:
            try:
                report = result.get(timeout=timeout)
            except queue.Empty:
                raise AssertionError(f"Local viewer check timed out, browser status {process.poll()}")
            finally:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
        if emit:
            print(json.dumps(report, indent=2))
        assert report.get("ok"), report
        return report


if __name__ == "__main__":
    check()
