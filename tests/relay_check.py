"""Local Chrome -> Rust viewer -> Python agent -> synthetic H.264 demo.

Run python -B tests/relay_check.py [--stall 108]. Needs an offline Cargo
build and Chrome or Edge. It never dispatches a workflow or starts Xcode.
"""
import argparse
import base64
import json
import os
from pathlib import Path
import plistlib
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


EDITS = {
    "red": "let color = Color.red\n", "green": "let color = Color.green\n",
    "blue": "let color = Color.blue\n", "error": "let color = missingColor\n",
    "slow": "let color = Color.green // slow\n",
}


def project(folder):
    """Local source -> bare repository -> shallow runner checkout."""
    for key in list(os.environ):
        if key.startswith("GIT_") or key in ("GH_TOKEN", "GITHUB_TOKEN"):
            del os.environ[key]
    os.environ.update(GIT_ALLOW_PROTOCOL="file", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
                      GIT_TERMINAL_PROMPT="0")
    source, runner = folder / "source", folder / "runner"

    def git(cwd, *args):
        subprocess.run(["git", *args], cwd=cwd, timeout=15, check=True)

    git(folder, "init", "-q", "--bare", "-b", "main", "origin.git")
    for cwd in (source, runner):
        cwd.mkdir()
        git(cwd, "init", "-q", "-b", "main")
        git(cwd, "remote", "add", "origin", "../origin.git")
    (source / ".git/relay-fixture").touch()
    git(source, "config", "user.name", "SwiftBridge test")
    git(source, "config", "user.email", "test@example.invalid")
    (source / ".gitignore").write_text(".swiftbridge/\n")
    (source / "Demo.swift").write_text(EDITS["red"])
    git(source, "add", "-A")
    git(source, "commit", "-q", "-m", "Initial color")
    git(source, "push", "-q", "-u", "origin", "main")
    git(runner, "fetch", "-q", "--depth", "1", "origin", "main")
    git(runner, "checkout", "-q", "--detach", "FETCH_HEAD")
    (runner / "Demo.xcodeproj").mkdir()
    app = runner / "build/Build/Products/Debug-iphonesimulator/Demo.app"
    app.mkdir(parents=True)
    (app / "Info.plist").write_bytes(plistlib.dumps({"CFBundleIdentifier": "example.demo"}))
    return source / "Demo.swift", runner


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
    """Use real Git, rebuild scheduling and timings. Substitute Xcode only."""

    def __init__(self):
        super().__init__()
        self.compiling = threading.Event()
        self.launches = []
        self.compiled = self.installed = None

    def execute(self, command, timeout):
        if command[0] == "git":
            return subprocess.run(command, cwd=agent.WORKSPACE, timeout=timeout, capture_output=True,
                                  text=True, errors="replace")
        if command[0] == "xcodebuild":
            source = (Path(agent.WORKSPACE) / "Demo.swift").read_text()
            if source == EDITS["error"]:
                return subprocess.CompletedProcess(command, 65, "", "Demo.swift:1:13: error: unknown missingColor")
            if source == EDITS["slow"]:
                self.compiling.set()
                with self.lock:
                    if not self.lock.wait_for(lambda: self.asked > self.covering, timeout=15):
                        raise AssertionError("no newer request during compilation")
            self.compiled = re.fullmatch(r"let color = Color\.(red|green|blue)(?: // slow)?\n", source).group(1)
        elif command[:3] == ["xcrun", "simctl", "install"]:
            self.installed = self.compiled
        elif command[:3] == ["xcrun", "simctl", "launch"]:
            agent.DEVICE.color = self.installed
            self.launches.append(self.installed)
            agent.DEVICE.show()
        else:
            raise AssertionError(f"unexpected command: {command[0]}")
        return subprocess.CompletedProcess(command, 0, "example.demo: 123", "")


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
        if self.path == "/reload" and agent.DEVICE.offline:
            if self.allowed():
                request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                with self.server.lock:
                    self.server.blocked.add(request["id"])
                self.reply(504, b"", "text/plain")
            return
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
        if "save" in command:
            self.server.source.write_text(EDITS[command["save"]])
        if "motion" in command:
            threading.Thread(target=demo.play, daemon=True).start()
        if "pulse" in command:
            demo.show()
        self.reply(200, {"taps": demo.taps, "typed": demo.text == "café België naïef 👋🏽",
                         "streams": self.server.streams, "pictures": self.server.pictures,
                         "blocked": len(self.server.blocked), "launches": agent.REBUILD.launches,
                         "compiling": agent.REBUILD.compiling.is_set(),
                         "finished": demo.motion.is_set(), "stall": self.server.stall})
        if "result" in command:
            self.server.result.put(command["result"])


def check(folder, stall):
    source, runner = project(folder)
    agent.TOKEN = secrets.token_hex(32)
    agent.STOP_FILE = str(folder / "stop")
    agent.WORKSPACE = str(runner)
    agent.BRANCH, agent.SCHEME, agent.SIM_UDID = "main", "Demo", "local"
    agent.APP_OUT, agent.APP_ERR = str(folder / "app.out"), str(folder / "app.err")
    agent.APP.running = lambda wait=False: True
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
        server.source = source
        server.blocked = set()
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
                run_browser(address + "#benchmark", server.result, timeout=90 + stall)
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
