"""Local Chrome -> Rust viewer -> Python agent -> synthetic H.264 demo.

Run python -B tests/relay_check.py [--stall 108]. Needs an offline Cargo
build and Chrome or Edge. It never dispatches a workflow or starts Xcode.
"""
import argparse
import base64
import json
import os
from pathlib import Path
import queue
import re
import secrets
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from http.server import ThreadingHTTPServer

from browser_check import ROOT, run_browser

sys.path.insert(0, str(ROOT / "templates"))
import sim_agent as agent


class Demo(agent.Window):
    """Replace the Swift helper, retaining live message parsing, input
    ownership and minimum press time in the real Window implementation."""

    def __init__(self):
        super().__init__()
        self.width, self.height = 480, 720
        self.capture = {"rate": 40}
        self.color = "red"
        self.text = ""
        self.taps = 0
        self.clips = {}
        self.offline = False
        self.motion = threading.Event()

    def send(self, line):
        if line.startswith("text "):
            self.paste(base64.b64decode(line.split()[1]))

    def paste(self, value):
        self.text += value.decode("utf-8")

    def show(self):
        clip = self.color + ("-wide" if self.width > self.height else "")
        agent.VIDEO.publish(self.clips[clip][0])

    def mouse(self, verb, x, y):
        super().mouse(verb, x, y)
        if verb == "up":
            self.taps += 1
            if y < 0.1:
                self.width, self.height = self.height, self.width
                agent.VIDEO.restart(resizing=True)
            else:
                assert 0.45 < x < 0.55 and 0.45 < y < 0.55
                self.color = "green" if self.color == "red" else "red"
            self.show()

    def play(self):
        clip = self.clips["red"]
        start = time.monotonic()
        for i in range(240):
            time.sleep(max(0, start + i / 40 - time.monotonic()))
            agent.VIDEO.publish(clip[i % len(clip)])
        self.motion.set()


class Rebuild(agent.Rebuild):
    # Only the native build is simulated. The request travels through the
    # viewer, the real build queue, /info and the benchmark in the browser.
    def build(self):
        self.timings["launch_started_us"] = agent.VIDEO.clock_us()
        agent.DEVICE.color = "blue"
        agent.DEVICE.show()
        self.timings["launched_us"] = agent.VIDEO.clock_us()
        self.did = "built"


class Handler(agent.Handler):
    def stream_video(self):
        with self.server.lock:
            self.server.streams += 1
        try:
            super().stream_video()
        finally:
            with self.server.lock:
                self.server.streams -= 1

    def handle(self):
        try:
            super().handle()
        except (ConnectionResetError, BrokenPipeError):
            # Expected on Windows when the mock tunnel drops a connection.
            pass

    def do_GET(self):
        if self.path.startswith("/frame?"):
            self.server.pictures += 1
        if agent.DEVICE.offline:
            if self.allowed():
                self.reply(504, b"", "text/plain")
            return
        super().do_GET()

    def do_POST(self):
        if self.path != "/fixture":
            return super().do_POST()
        if not self.allowed():
            return
        command = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        demo = agent.DEVICE
        if "clips" in command:
            demo.clips = {key: [base64.b64decode(frame, validate=True) for frame in frames]
                          for key, frames in command["clips"].items()}
            demo.show()
        if "offline" in command:
            demo.offline = command["offline"]
        if "motion" in command:
            threading.Thread(target=demo.play, daemon=True).start()
        if "pulse" in command:
            demo.show()
        self.reply(200, {"taps": demo.taps, "typed": demo.text == "café België naïef 👋🏽",
                         "streams": self.server.streams, "pictures": self.server.pictures,
                         "finished": demo.motion.is_set(), "stall": self.server.stall})
        if "result" in command:
            self.server.result.put(command["result"])


def check(folder, stall):
    agent.TOKEN = secrets.token_hex(32)
    agent.STOP_FILE = str(folder / "stop")
    agent.WORKSPACE = str(folder)
    agent.SESSION_ENDS_FILE = str(folder / "end")
    Path(agent.SESSION_ENDS_FILE).write_text(str(time.time() + 600))
    agent.DEVICE = Demo()
    agent.REBUILD = Rebuild()
    os.environ["SIM_NAME"] = "Local demo"
    page = (ROOT / "templates/viewer.html").read_text(encoding="utf-8")
    driver = (ROOT / "tests/relay_driver.js").read_text(encoding="utf-8")
    viewer = folder / "test.html"
    viewer.write_text(page.replace("<script>", f"<script>{driver}</script><script>", 1), encoding="utf-8")
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.result = queue.Queue()
        server.lock = threading.Lock()
        server.streams = server.pictures = 0
        server.stall = stall
        threading.Thread(target=server.serve_forever, daemon=True).start()
        env = dict(os.environ, SWIFTBRIDGE_VIEWER=str(viewer), SWIFTBRIDGE_TEST_TOKEN=agent.TOKEN,
                   SWIFTBRIDGE_TEST_AGENT_PORT=str(server.server_port))
        command = ["cargo", "test", "--offline", "--locked", "-j", "2", "--quiet", "--lib",
                   "relay_test::serve_loopback_viewer", "--", "--ignored", "--nocapture"]
        with subprocess.Popen(command, cwd=ROOT, env=env, stdout=subprocess.PIPE, text=True) as cli:
            for line in cli.stdout:
                match = re.search(r"TEST_VIEWER=(http://127\.0\.0\.1:\d+/[a-f0-9]{24}/)", line)
                if match:
                    break
            else:
                raise RuntimeError("Rust viewer did not start")
            address = match.group(1)
            try:
                run_browser(address + "#benchmark", server.result, timeout=60 + stall)
            finally:
                local = urllib.request.build_opener(urllib.request.ProxyHandler({}))
                with local.open(urllib.request.Request(address + "stop", data=b"{}"), timeout=5) as reply:
                    assert reply.status == 200
                server.shutdown()
                cli.communicate(timeout=10)
                assert cli.returncode == 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stall", type=float, default=1.5)
    options = parser.parse_args()
    if not 0.1 <= options.stall <= 120:
        parser.error("--stall must be between 0.1 and 120 seconds")
    with tempfile.TemporaryDirectory() as work:
        check(Path(work), options.stall)
