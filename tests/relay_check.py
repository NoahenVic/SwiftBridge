"""Local Chrome -> Rust viewer -> Python agent -> synthetic H.264 demo.

Run python -B tests/relay_check.py [--stall 108] [--fixed] [--motion 30] [--resume 3].
Needs an offline Cargo build and Chrome or Edge. It never dispatches a
workflow or starts Xcode.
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
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer
from unittest.mock import patch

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
    # Give the resume lookup a project identity. Only local Git transport
    # is allowed, and all pushes continue going to the disposable bare repo.
    git(source, "remote", "set-url", "--push", "origin", "../origin.git")
    git(source, "remote", "set-url", "origin", "https://github.com/test/demo.git")
    git(source, "config", "user.name", "SwiftBridge test")
    git(source, "config", "user.email", "test@example.invalid")
    (source / ".gitignore").write_text(".swiftbridge/\n")
    (source / "swiftbridge.toml").write_text("[app]\nname = 'Demo'\n")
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

    def __init__(self, fixed, motion):
        super().__init__()
        self.fixed = fixed
        self.width, self.height = (720 if fixed else 480), 720
        self.landscape = False
        self.turns = []
        self.delta_turns = 0
        self.after_turn = False
        self.frames = 40 * motion
        self.left, self.top = 117, 41
        self.capture = {"rate": 40}
        self.color = "red"
        self.input = []
        self.taps = 0
        self.ordered = 0
        self.clips = {}
        self.offline = False
        self.motion = threading.Event()

    def send(self, line):
        if line.startswith("text "):
            self.paste(base64.b64decode(line.split()[1]))
        elif line.startswith("key "):
            self.input.append(line)
        elif line.startswith("up "):
            _, x, y = line.split()
            self.point = float(x), float(y)

    def paste(self, value):
        self.input.append(value.decode("utf-8"))

    def typed(self):
        # Compare in the helper. Neither the fixture reply nor the test
        # report needs to include what was typed.
        return ("".join(self.input[:-6]) == "café België naïef 👋🏽 Azerty!? €@"
                and self.input[-6:] == ["a" * 199, "👋🏽" + "🚀" * 198,
                                       "key 123 shift", "key 51", "key 48", "key 36"])

    def show(self, interaction=False):
        clip = self.color + ("-wide" if self.landscape else "")
        # A Duo rotation can be a delta on the original video stream.
        if self.fixed and interaction and self.taps <= len(self.clips["turns"]):
            frame = self.clips["turns"][self.taps - 1]
        else:
            frame = self.clips[clip][0]
        agent.VIDEO.publish(frame)

    def mouse(self, verb, x, y):
        super().mouse(verb, x, y)
        if verb == "up":
            self.taps += 1
            if self.input[-2:] == ["b" * 200, "👋🏽"]:
                self.ordered += 1
                del self.input[-2:]
            if y < 0.1:
                self.turns.append("left" if x < .5 else "right")
                self.landscape = not self.landscape
                self.after_turn = True
                if not self.fixed:
                    self.width, self.height = self.height, self.width
                    agent.VIDEO.restart(resizing=True)
            else:
                # Check the final screen coordinates sent to the helper.
                # A center-only tap can hide a stale scale or crop.
                xx, yy = (.67, .7) if self.after_turn else (.5, .5)
                self.after_turn = False
                assert abs(self.point[0] - (117 + xx * (self.width - 1))) < 3, self.point
                assert abs(self.point[1] - (41 + yy * (self.height - 1))) < 3, self.point
                self.color = "green" if self.color == "red" else "red"
            self.show(interaction=True)
            if y < 0.1 and agent.VIDEO.group[-1][0] == 0:
                self.delta_turns += 1

    def play(self):
        clip = self.clips["red"]
        start = time.monotonic()
        for i in range(self.frames):
            time.sleep(max(0, start + i / 40 - time.monotonic()))
            agent.VIDEO.publish(clip[i % len(clip)])
        self.motion.set()


class Rebuild(agent.Rebuild):
    """Use local Git with one simulated connection reset. Substitute Xcode."""

    def __init__(self):
        super().__init__()
        self.compiling = threading.Event()
        self.fail_fetch = False
        self.launches = []
        self.compiled = self.installed = None

    def execute(self, command, timeout):
        if command[0] == "git":
            if command[1] == "fetch" and self.fail_fetch:
                self.fail_fetch = False
                return subprocess.CompletedProcess(command, 128, "", "fatal: Recv failure: Connection reset by peer")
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


class VideoPipe:
    """Queue actual WebSocket packets on one simulated slow connection."""

    def __init__(self, sink):
        self.sink = sink
        self.hold = False
        self.pending = []

    def write(self, packet):
        if self.hold:
            self.pending.append(packet)
            return len(packet)
        for older in self.pending:
            time.sleep(.2)
            self.sink.write(older)
        self.pending.clear()
        return self.sink.write(packet)

    def flush(self):
        self.sink.flush()


def take_pictures(server):
    """Run the same on-demand capture loop as the window helper."""
    while server.stills:
        if agent.FRAMES.wanted.wait(.5) and (stills := server.stills):
            agent.FRAMES.wanted.clear()
            data = stills[agent.DEVICE.color]
            time.sleep(.06)
            server.jpeg["captured"] += 1
            agent.FRAMES.put(data)


class Handler(agent.Handler):
    def stream_video(self):
        sink = self.wfile
        self.wfile = VideoPipe(sink)
        with self.server.lock:
            self.server.streams += 1
            self.server.pipe = self.wfile
        try:
            super().stream_video()
        finally:
            self.wfile = sink
            with self.server.lock:
                self.server.streams -= 1

    def handle(self):
        try:
            super().handle()
        except (ConnectionResetError, BrokenPipeError):
            # Expected on Windows when the mock tunnel drops a connection.
            pass

    def do_GET(self):
        stills = self.server.stills
        self.screenshot = self.path.startswith("/frame?") and bool(stills)
        if self.path.startswith("/frame?"):
            self.server.pictures += 1
        if self.path == "/info" and self.server.resume:
            with self.server.lock:
                self.server.probes += 1
            time.sleep(self.server.delay_ms / 1000)
        if agent.DEVICE.offline:
            if self.allowed():
                self.reply(504, b"", "text/plain")
            return
        super().do_GET()

    def reply(self, status, body=b"", kind="application/json", extra=None):
        if self.command == "GET" and self.screenshot and status in (200, 204):
            self.server.jpeg["requests"] += 1
            self.server.jpeg["bytes"] += len(body)
            self.server.jpeg["sent"] += int(status == 200)
        super().reply(status, body, kind, extra)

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
        if "stills" in command:
            self.server.stills = {key: base64.b64decode(data, validate=True)
                                  for key, data in command["stills"].items()}
            if self.server.stills:
                threading.Thread(target=take_pictures, args=(self.server,), daemon=True).start()
        if "limited" in command:
            agent.STARTUP["low_bandwidth"] = command["limited"]
        if "clips" in command:
            demo.clips = {key: [base64.b64decode(frame, validate=True) for frame in frames]
                          for key, frames in command["clips"].items()}
            demo.show()
        if "offline" in command:
            demo.offline = command["offline"]
        if "save" in command:
            if command.get("fail_fetch"):
                agent.REBUILD.fail_fetch = True
            self.server.source.write_text(EDITS[command["save"]])
        if "motion" in command:
            threading.Thread(target=demo.play, daemon=True).start()
        if "backlog" in command:
            # The client is still getting pictures every 200 ms, but is
            # eight seconds behind a current blue frame. Status stays live.
            pipe = self.server.pipe
            pipe.hold = True
            for frame in demo.clips["red"]:
                agent.VIDEO.publish(frame)
                time.sleep(.025)
            self.server.buffered = len(pipe.pending)
            pipe.hold = False
            demo.color = "blue"
            demo.show()
        if "pulse" in command:
            demo.show()
        self.reply(200, {"taps": demo.taps, "typed": demo.typed(), "ordered": demo.ordered,
                         "streams": self.server.streams, "pictures": self.server.pictures, "jpeg": self.server.jpeg,
                         "fixed": demo.fixed, "turns": demo.turns, "delta_turns": demo.delta_turns,
                         "frames": demo.frames, "resume": self.server.resume,
                         "buffered": self.server.buffered,
                         "blocked": len(self.server.blocked), "launches": agent.REBUILD.launches,
                         "compiling": agent.REBUILD.compiling.is_set(),
                         "finished": demo.motion.is_set(), "stall": self.server.stall})
        if "result" in command:
            self.server.result.put(command["result"])


def resume_cli(cli, server, settings, address):
    """Ask the original watcher to reopen from a separate CLI with no test token."""
    env = dict(os.environ, SWIFTBRIDGE_HOME=str(settings), GH_CONFIG_DIR=str(settings / "gh"))
    env.pop("SWIFTBRIDGE_TEST_TOKEN", None)
    env.pop("SWIFTBRIDGE_VIEWER", None)
    began = time.monotonic()
    result = subprocess.run([cli, "sim", "--resume"], cwd=server.source.parent, env=env,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=15)
    cli_ms = round((time.monotonic() - began) * 1000)
    assert all(value.encode() not in result.stdout for value in (agent.TOKEN, address, address.split("/")[-2]))
    return result, cli_ms


def reopen(cli, server, settings, address):
    before = agent.DEVICE.taps
    server.probes = 0
    server.resume = {"color": agent.DEVICE.color, "started": time.time_ns() // 1_000_000}
    result, cli_ms = resume_cli(cli, server, settings, address)
    assert result.returncode == 0 and b"Reopened the active simulator" in result.stdout, "resume failed"
    requested = int((settings / "requested").read_text())
    assert requested >= server.resume["started"]
    report = run_browser(address + f"#resume={requested}", server.result, timeout=15, emit=False)
    assert agent.DEVICE.taps == before + 1, "resume missed or duplicated a tap"
    return {"cli_ms": cli_ms, "app_ms": report["app_ms"], "response_ms": report["response_ms"],
            "info_delay_ms": server.delay_ms, "info_requests": server.probes}


def check(folder, stall, fixed, motion, resumes, delay_ms):
    source, runner = project(folder)
    settings = folder / "settings"
    settings.mkdir()
    binary = ROOT / "target/debug" / ("sb.exe" if os.name == "nt" else "sb")
    if resumes and not binary.is_file():
        raise RuntimeError("Run cargo build --locked --offline --bin sb before --resume")
    agent.TOKEN = secrets.token_hex(32)
    agent.STOP_FILE = str(folder / "stop")
    agent.WORKSPACE = str(runner)
    agent.BRANCH, agent.SCHEME, agent.SIM_UDID = "main", "Demo", "local"
    agent.APP_OUT, agent.APP_ERR = str(folder / "app.out"), str(folder / "app.err")
    agent.APP.running = lambda wait=False: True
    agent.SESSION_ENDS_FILE = str(folder / "end")
    Path(agent.SESSION_ENDS_FILE).write_text(str(time.time() + 600))
    agent.DEVICE = Demo(fixed, motion)
    agent.REBUILD = Rebuild()
    os.environ["SIM_NAME"] = "Local demo"
    page = (ROOT / "templates/viewer.html").read_text(encoding="utf-8")
    driver = (ROOT / "tests/relay_driver.js").read_text(encoding="utf-8")
    viewer = folder / "test.html"
    viewer.write_text(page.replace("<script>", f"<script>{driver}</script><script>", 1), encoding="utf-8")
    device = {"udid": "local", "state": "Booted"}
    with patch.object(agent.sim_runtime, "inventory", return_value=[(device, "iOS 27.3")]), \
            ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.result = queue.Queue()
        server.lock = threading.Lock()
        server.streams = server.pictures = 0
        server.stills = {}
        server.jpeg = {"bytes": 0, "requests": 0, "sent": 0, "captured": 0}
        server.source = source
        server.blocked = set()
        server.stall = stall
        server.resume = None
        server.buffered = 0
        server.delay_ms = delay_ms
        threading.Thread(target=server.serve_forever, daemon=True).start()
        env = dict(os.environ, SWIFTBRIDGE_HOME=str(settings),
                   SWIFTBRIDGE_VIEWER=str(viewer), SWIFTBRIDGE_TEST_TOKEN=agent.TOKEN,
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
            local = urllib.request.build_opener(urllib.request.ProxyHandler({}))
            try:
                report = run_browser(address + "#benchmark", server.result, timeout=85 + stall + motion,
                                     emit=False)
                if resumes:
                    agent.DEVICE.offline = True
                    try:
                        failed, _ = resume_cli(binary, server, settings, address)
                        assert failed.returncode != 0 and not (settings / "requested").exists()
                        assert b"sb sim --resume" in failed.stdout and b"--fresh" not in failed.stdout, \
                            "temporary outage suggested replacing the session"
                    finally:
                        agent.DEVICE.offline = False
                    report["resume"] = [reopen(binary, server, settings, address) for _ in range(resumes)]
                # The agent and local proxy stay reachable after the device stops.
                device["state"] = "Shutdown"
                assert not agent.verify_live_device()
                assert Path(agent.STOP_FILE + ".error").exists()
                for path, body in (("info", None), ("tap", b'{"x":0.5,"y":0.5}'), ("reload", b"{}")):
                    try:
                        local.open(urllib.request.Request(address + path, data=body), timeout=5)
                        raise AssertionError(f"{path} accepted after a simulator shutdown")
                    except urllib.error.HTTPError as error:
                        assert error.code == 410, (path, error.code)
                        assert json.load(error)["code"] == "simulator_unavailable"
                report["device_loss"] = "confirmed"
                print(json.dumps(report, indent=2))
            finally:
                with local.open(urllib.request.Request(address + "stop", data=b"{}"), timeout=5) as reply:
                    assert reply.status == 200
                server.shutdown()
                cli.communicate(timeout=10)
                assert cli.returncode == 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stall", type=float, default=1.5)
    parser.add_argument("--fixed", action="store_true", help="turn inside a fixed-size window")
    parser.add_argument("--motion", type=int, default=6, help="seconds of moving video, from 2 to 30")
    parser.add_argument("--resume", nargs="?", type=int, default=0, const=1, choices=range(1, 6),
                        help="reopen the same session with target/debug/sb and a fresh browser")
    parser.add_argument("--info-delay-ms", type=int, default=0,
                        help="simulate extra latency for each Mac status request during --resume")
    options = parser.parse_args()
    if not 0.1 <= options.stall <= 120:
        parser.error("--stall must be between 0.1 and 120 seconds")
    if not 2 <= options.motion <= 30:
        parser.error("--motion must be between 2 and 30 seconds")
    if not 0 <= options.info_delay_ms <= 2000 or (options.info_delay_ms and not options.resume):
        parser.error("--info-delay-ms requires --resume and a delay between 0 and 2000 ms")
    with tempfile.TemporaryDirectory() as work:
        check(Path(work), options.stall, options.fixed, options.motion, options.resume, options.info_delay_ms)
