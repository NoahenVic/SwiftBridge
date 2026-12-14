"""Exercise the actual workflow commands on a fresh GitHub-hosted Mac.

The session stays on the runner. No tunnel, signing key or upload is needed.
"""
import base64
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from urllib.request import Request, urlopen

from publish_check import step

TEMPLATES = Path(__file__).resolve().parents[1] / "templates"
NAME = "BridgeDemo"
BUNDLE = "org.example.BridgeDemo"
DEVICE = os.environ.get("DEMO_DEVICE", "")
TEST_TEXT = "café België naïef 👋🏽 Azerty!? €@"

# A tap in the middle must reach the app, not the Device Hub toolbar.
VIEW = """
import SwiftUI

struct ContentView: View {
    @State private var color = Color.red
    @State private var text = ""
    @State private var moving = false
    @FocusState private var editing: Bool
    var body: some View {
        color.ignoresSafeArea()
            .contentShape(Rectangle())
            .overlay(alignment: .bottom) {
                Circle().fill(.white).frame(width: 24, height: 24)
                    .offset(x: moving ? 120 : -120, y: -50)
                    .allowsHitTesting(false)
                    .onAppear {
                        withAnimation(.linear(duration: 1).repeatForever()) { moving = true }
                    }
            }
            .onTapGesture { color = .green }
            .simultaneousGesture(DragGesture().onEnded { _ in
                color = .blue
                editing = true
            })
            .overlay(alignment: .top) {
                TextField("SwiftBridge demo", text: $text)
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
                    .focused($editing)
                    .onChange(of: text) {
                        if text == "__TEST_TEXT__" { color = .red; editing = false }
                    }
                    .padding()
            }
    }
}
""".replace("__TEST_TEXT__", TEST_TEXT)


def sample(data, codec):
    """Keep the geometry of the whole Device Hub window on a small grid."""
    pixels = subprocess.check_output([
        "ffmpeg", "-v", "error", "-f", codec, "-threads", "1", "-i", "pipe:0",
        "-filter_threads", "1", "-vf", "scale=40:40:flags=neighbor",
        "-fps_mode", "passthrough", "-threads", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1",
    ], input=data, timeout=60)
    size = 40 * 40 * 3
    assert pixels and len(pixels) % size == 0
    pixels = pixels[-size:]
    rgb = [0, 0, 0]
    rows = [0] * 40
    columns = [0] * 40
    for offset in range(0, len(pixels), 3):
        pixel = pixels[offset:offset+3]
        y, x = divmod(offset // 3, 40)
        for k in range(3):
            if pixel[k] > max(pixel[(k+1) % 3], pixel[(k+2) % 3]) + 46:
                # The folded Duo has large margins even in the middle half.
                if 15 <= x < 25 and 15 <= y < 25:
                    rgb[k] += 1
                if k == 0:
                    rows[y] += 1
                    columns[x] += 1
    return rgb, max(rows), max(columns)


def counts(data, codec):
    return sample(data, codec)[0]


def demo():
    source = Path("Sources") / NAME
    assets = source / "Assets.xcassets"
    assets.mkdir(parents=True)
    for template, output in [("project.yml", Path("project.yml")), ("App.swift", source / "App.swift")]:
        text = (TEMPLATES / "swiftui" / template).read_text()
        output.write_text(text.replace("__APP_NAME__", NAME).replace("__BUNDLE_ID__", BUNDLE))
    (source / "ContentView.swift").write_text(VIEW)
    shutil.copy(TEMPLATES / "swiftui/Assets.json", assets / "Contents.json")
    for item in ["AccentColor.colorset", "AppIcon.appiconset"]:
        (assets / item).mkdir()
        shutil.copy(TEMPLATES / "demo" / (item.split(".")[0] + ".json"), assets / item / "Contents.json")
    shutil.copy(TEMPLATES / "demo/AppIcon.png", assets / "AppIcon.appiconset")
    helpers = Path(".github/swiftbridge")
    helpers.mkdir(parents=True)
    for name in ("sim_screen.swift", "sim_runtime.py", "sim_agent.py"):
        shutil.copy(TEMPLATES / name, helpers)


def run(template, name, timeout=300):
    print(f"::group::{template} / {name}")
    script = step((TEMPLATES / template).read_text(), name)
    assert "${{" not in script
    env = Path(os.environ["GITHUB_ENV"])
    env.write_text("")
    subprocess.run(["bash", "-eo", "pipefail", "-c", script], timeout=timeout, check=True)
    for line in env.read_text().splitlines():
        key, value = line.split("=", 1)
        os.environ[key] = value
    paths = Path(os.environ["GITHUB_PATH"])
    if paths.exists():
        os.environ["PATH"] = paths.read_text().strip() + os.pathsep + os.environ["PATH"]
        paths.unlink()
    print("::endgroup::")


@contextmanager
def video_packets(token):
    """Stay on the same connection a viewer uses, including across rotation."""
    key = base64.b64encode(os.urandom(16)).decode()
    with socket.create_connection(("127.0.0.1", 8787), timeout=45) as sock, sock.makefile("rb") as stream:
        sock.sendall((f"GET /video HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\n"
                      f"Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n"
                      f"Sec-WebSocket-Key: {key}\r\n\r\n").encode())
        assert b" 101 " in stream.readline()
        while stream.readline() not in (b"\r\n", b""):
            pass

        def packet():
            header = stream.read(2)
            assert len(header) == 2, "The video socket closed."
            kind, length = header
            if length in (126, 127):
                length = int.from_bytes(stream.read(2 if length == 126 else 8), "big")
            assert length < 8 * 1024 * 1024
            return kind, stream.read(length)

        yield packet


def video_frame(token):
    """Read the viewer's codec announcement and a decodable H.264 keyframe."""
    with video_packets(token) as packet:
        kind, data = packet()
        assert kind == 0x81 and json.loads(data)["codec"].startswith("avc1.")
        kind, data = packet()
        assert kind == 0x82 and data[0] == 1
        # A cached keyframe can still show the previous screen. Decode the
        # following frames as a viewer would, then sample the newest one.
        h264 = bytearray(data[9:])
        until = time.monotonic() + 0.3
        for _ in range(160):
            kind, following = packet()
            if kind == 0x89:  # A still screen has no more pictures.
                break
            assert kind == 0x82 and following[1:9] > data[1:9]
            data = following
            h264.extend(data[9:])
            if time.monotonic() >= until:
                break
    return int.from_bytes(data[1:9], "big"), counts(bytes(h264), "h264")


def rotate_button():
    """Read the toolbar once, before video capture and timing begin."""
    helper = os.environ["SCREEN_HELPER"]
    # Find the toolbar button on the host. It is outside the simulated iOS UI.
    elements = json.loads(subprocess.check_output([helper, "elements"], timeout=60))["elements"]
    rotate = next((e for e in elements if "x" in e and e["role"] == "AXButton"
                   and "rotate" in " ".join(e[k] for k in ("title", "label", "help", "id")).lower()), None)
    if rotate:
        # The root and the button come from the same accessibility snapshot.
        root = elements[0]
        at = {"x": (rotate["x"] + rotate["width"] / 2 - root["x"]) / root["width"],
              "y": (rotate["y"] + rotate["height"] / 2 - root["y"]) / root["height"]}
        print("Device Hub rotate button", rotate["label"], rotate["help"], at)
        assert 0 < at["x"] < 1 and 0 < at["y"] < 1
        return at
    raise AssertionError("Device Hub did not expose a rotate button.")


def rotation(token, request, button):
    """Time the first landscape keyframe on the same socket as portrait."""
    before = request("info")
    assert before["device"] == DEVICE, before["device"]
    print(f"Testing {DEVICE} on {before['cores']} cores, {before['capture']}")
    with video_packets(token) as packet:
        assert packet()[0] == 0x81
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline:
            kind, data = packet()
            if kind != 0x82 or not data[0]:
                continue
            rgb, w, h = sample(data[9:], "h264")
            print("Portrait keyframe", rgb, w, h)
            if rgb[0] >= 60 and w * before["width"] < h * before["height"]:
                break
        else:
            raise AssertionError("The live stream did not show the red app in portrait.")
        # Skip the initial cached frames and sample delivery while the demo moves.
        started = time.monotonic()
        frames = 0
        while time.monotonic() - started < 5:
            kind, _ = packet()
            if time.monotonic() - started >= 1 and kind == 0x82:
                frames += 1
        print(f"Animated demo before rotation: {frames / (time.monotonic() - started - 1):.1f} fps")
        started = time.monotonic()
        request("tap", button)
        print(f"Input accepted after {time.monotonic() - started:.3f}s")
        announced = False
        while time.monotonic() - started < 45:
            kind, data = packet()
            if kind == 0x81:
                assert json.loads(data)["codec"].startswith("avc1.")
                announced = True
                kind, data = packet()
                assert kind == 0x82 and data[0] == 1, "A rotation needs a fresh keyframe."
            if kind != 0x82 or not data[0]:
                continue
            elapsed = time.monotonic() - started
            after = request("info")
            # Device Hub can rotate the Duo inside a fixed-size viewport.
            # Verify the app itself is wide, even when the host never resizes.
            rgb, w, h = sample(data[9:], "h264")
            print("Rotation sample", rgb, w, h, after["width"], after["height"])
            if rgb[0] < 60 or w * after["width"] <= h * after["height"]:
                continue
            if (before["width"], before["height"]) != (after["width"], after["height"]):
                assert announced, "The resized stream didn't announce its decoder."
            print(f"Rotation to first landscape H.264 keyframe: {elapsed:.3f}s "
                  f"({before['width']}x{before['height']} to {after['width']}x{after['height']})")
            return
        raise AssertionError("The app did not turn to landscape on the video socket.")


def check_session():
    if os.environ["SCREEN_ROUTE"] != "window":
        # Show only simulator host windows from this disposable runner.
        subprocess.run(["swift", "-e", """
            import AppKit
            let list = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID) as? [[String:Any]] ?? []
            for entry in list {
                guard let owner = entry["kCGWindowOwnerName"] as? String,
                      owner.contains("Device") || owner.contains("Simulator"),
                      let pid = entry["kCGWindowOwnerPID"] as? Int32 else { continue }
                let app = NSRunningApplication(processIdentifier: pid)
                print(owner, app?.bundleIdentifier ?? "?", entry["kCGWindowName"] ?? "")
            }
        """], timeout=60)
    assert os.environ["SCREEN_ROUTE"] == "window" and os.environ["SCREEN_HOST"] == "hub"
    # The remote for the agent's real fetch/build/install loop is a second
    # disposable folder on this Mac. Nothing is pushed to GitHub.
    def git(*args):
        subprocess.run(["git", "-c", "user.name=SwiftBridge Demo",
                        "-c", "user.email=demo@example.invalid",
                        *args], check=True, timeout=30)

    git("init", "-q", "-b", "demo")
    git("add", "Sources", "project.yml", ".github/swiftbridge")
    git("commit", "-qm", "Start the demo in red")
    git("clone", "-q", "--local", ".", "editor")
    git("remote", "add", "origin", str(Path("editor").resolve()))
    source = Path("editor/Sources") / NAME / "ContentView.swift"

    token = secrets.token_hex(32)
    env = dict(os.environ, SESSION_TOKEN=token, GITHUB_REF_NAME="demo",
               STOP_FILE=str(Path("stop").resolve()))

    def request(endpoint, body=None):
        data = json.dumps(body).encode() if body is not None else None
        req = Request("http://127.0.0.1:8787/" + endpoint, data,
                      {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
        with urlopen(req, timeout=45) as response:
            if endpoint.startswith("frame?"):
                return int(response.headers.get("X-Frame", 0)), response.read()
            return json.load(response)

    last_frame = -1

    def save(color):
        edited = VIEW.replace("color = Color.red", "color = Color." + color)
        began = time.monotonic()
        source.write_text(edited)
        git("-C", "editor", "commit", "-qam", "Start the demo in " + color)
        body = {"id": secrets.token_hex(12), "saved_at_ms": source.stat().st_mtime_ns // 1_000_000,
                "sync_ms": round((time.monotonic() - began) * 1000)}
        number = request("reload", body)["build"]
        assert request("reload", body)["build"] == number, "Reload was not idempotent"
        return number, began

    def rebuilt(change, success=True):
        number, began = change
        deadline = began + 420
        while time.monotonic() < deadline:
            result = request("info")["build"]
            if result["finished"] >= number:
                print("Local Mac reload", number, result["state"], result["timings"])
                assert result["finished"] == number
                if success:
                    assert result["state"] == "ok" and result["did"] == "built", result
                    assert all(stage in result["timings"] for stage in
                               ["fetch_ms", "project_ms", "compile_ms", "install_ms", "launch_ms"])
                else:
                    assert result["state"] == "failed" and not result["mac"] and result["errors"], result
                assert (Path("Sources") / NAME / "ContentView.swift").read_text() == source.read_text()
                return
            time.sleep(.5)
        raise AssertionError("The live rebuild did not finish in seven minutes.")

    def expect(name, channel, gesture=None):
        nonlocal last_frame
        deadline = time.monotonic() + 120
        repeat = 0
        while time.monotonic() < deadline:
            if gesture and time.monotonic() >= repeat:
                request(*gesture)
                repeat = time.monotonic() + 15
            time.sleep(3)
            stamp, rgb = video_frame(token)
            if stamp <= last_frame:
                continue
            last_frame = stamp
            print(name, rgb)
            if rgb[channel] >= 60:
                print(f"Confirmed {name} in the Device Hub window.")
                return
        # Only the disposable demo runs here. Include the visible controls
        # so a dialog can be distinguished from an encoding failure.
        snapshot = subprocess.check_output([os.environ["SCREEN_HELPER"], "elements"], timeout=60)
        print("Visible controls", [(e["role"], e["label"] or e["title"])
                                  for e in json.loads(snapshot)["elements"]
                                  if e["label"] or e["title"]][:30])
        raise AssertionError(f"Device Hub did not show the expected color after {name}.")

    button = rotate_button() if DEVICE else None
    agent = subprocess.Popen([sys.executable, "-Bu", ".github/swiftbridge/sim_agent.py"],
                             env=env, start_new_session=True)
    try:
        for _ in range(60):
            assert agent.poll() is None, "The session agent exited."
            time.sleep(2)
            try:
                if request("info")["video"]:
                    break
            except OSError:
                continue
        else:
            raise AssertionError("The live H.264 stream did not start.")
        if DEVICE:
            rotation(token, request, button)
            expect("tap after rotation", 1, ("tap", {"x": .5, "y": .5}))
        else:
            expect("launch", 0)
            print("Decoded a live H.264 frame from the video WebSocket.")
        # Ask for fresh fallback pictures like the viewer, after the device
        # is ready. Don't compete with H.264 capture during the measurement.
        cursor = 0
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline:
            number, picture = request(f"frame?after={cursor}")
            if not picture:
                continue
            assert number > cursor
            cursor = number
            rgb = counts(picture, "mjpeg")
            print("Fallback JPEG", cursor, rgb)
            if rgb[1 if DEVICE else 0] >= 60:
                print("Confirmed the fallback JPEG in the Device Hub window.")
                break
            time.sleep(2)
        else:
            raise AssertionError("The fallback JPEG did not show the demo.")
        if DEVICE:
            return
        expect("tap", 1, ("tap", {"x": .5, "y": .5}))
        expect("swipe", 2, ("swipe", {"x1": .5, "y1": .6, "x2": .5, "y2": .4}))
        # Send once: a retry could duplicate a paste or hide a missing character.
        request("type", {"text": TEST_TEXT})
        expect("exact Unicode keyboard input", 0)
        rebuilt(save("green"))
        expect("first live rebuild", 1)
        save("red")
        save("yellow")
        rebuilt(save("blue"))
        expect("latest of three rapid edits", 2)
        rebuilt(save("missingColor"), success=False)
        expect("running app after compiler error", 2)
        rebuilt(save("green"))
        expect("recovery in the same session", 1)
    finally:
        if agent.poll() is None:
            os.killpg(agent.pid, signal.SIGTERM)
        agent.wait(timeout=15)


def check(work):
    os.environ.update(RUNNER_TEMP=str(work), GITHUB_WORKSPACE=str(work),
                      GITHUB_ENV=str(work / "env"), GITHUB_OUTPUT=str(work / "output"), GITHUB_PATH=str(work / "paths"),
                      SCHEME=NAME, PROJECT_BUNDLE=BUNDLE, BUNDLE=BUNDLE, BUILD="12",
                      TEAM="TEAM000001", CONFIGURATION="Debug", DEVICE=DEVICE, VERSION="1.0.0")
    demo()
    run("publish.yml", "Check the iOS SDK")
    run("sim.yml", "Generate Xcode project")
    run("workflow.yml", "Pick a simulator")
    if DEVICE:
        assert os.environ["SIM_NAME"] == DEVICE, "The requested model is missing."
    subprocess.run(["swiftc", "-O", "-o", "sim_screen", ".github/swiftbridge/sim_screen.swift"],
                   check=True, timeout=180)
    Path("helper.done").touch()
    run("sim.yml", "Compile", 600)
    run("workflow.yml", "Boot simulator")
    run("sim.yml", "Install and launch", 300)
    os.environ["APP_PATH"] = str(next(Path("build/Build/Products/Debug-iphonesimulator").glob("*.app")))
    os.environ["BOTH_DISPLAYS"] = "true" if DEVICE == "iPhone Duo" else "false"
    run("workflow.yml", "Capture screenshot", 300)
    print(json.loads(Path("out/build.json").read_text()))
    screenshot = Path("out/screenshot.png").read_bytes()
    assert screenshot.startswith(b"\x89PNG")
    if DEVICE == "iPhone Duo":
        assert screenshot == Path("out/screenshot-outer.png").read_bytes()
        for panel, size in [("outer", [1398, 2034]), ("inner", [2007, 2853])]:
            png = Path(f"out/screenshot-{panel}.png").read_bytes()
            dims = sorted(int.from_bytes(png[i:i+4], "big") for i in [16, 20])
            assert dims == size, (panel, dims)
            rgb = counts(png, "png_pipe")
            print(f"Duo {panel} display", dims, rgb)
            assert rgb[0] >= 60, f"The Duo's {panel} display did not show the demo."
        # Exercise rotation on the original folded device.
        subprocess.run(["./sim_screen", "pose", "Closed"], check=True, timeout=20)
    else:
        assert not list(Path("out").glob("screenshot-*.png"))
    run("sim.yml", "Open the Simulator window", 360)
    check_session()
    subprocess.run(["xcrun", "simctl", "shutdown", os.environ["SIM_UDID"]], timeout=180, check=True)
    if DEVICE:
        return
    run("publish.yml", "Archive for iOS", 600)
    Path("incoming").mkdir()
    shutil.move("archive.zip", "incoming/archive.zip")
    run("publish.yml", "Verify the archived app")


if __name__ == "__main__":
    if os.environ.get("GITHUB_ACTIONS") != "true" or sys.platform != "darwin":
        sys.exit("Run this check on a fresh GitHub-hosted Mac.")
    with tempfile.TemporaryDirectory() as folder:
        os.chdir(folder)
        try:
            check(Path(folder).resolve())
        finally:
            os.chdir(TEMPLATES)
