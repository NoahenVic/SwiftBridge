"""Exercise the actual workflow commands on a fresh GitHub-hosted Mac.

No remote session, signing credentials, app repository or upload is needed.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

from publish_check import step

TEMPLATES = Path(__file__).resolve().parents[1] / "templates"
NAME = "BridgeDemo"
BUNDLE = "org.example.BridgeDemo"

# A tap in the middle must reach the app, not the Device Hub toolbar.
VIEW = """
import SwiftUI

struct ContentView: View {
    private func record(_ event: String) {
        FileHandle.standardOutput.write(Data(("BridgeDemo " + event + "\\n").utf8))
    }

    var body: some View {
        Color.blue.ignoresSafeArea()
            .overlay(Text("SwiftBridge demo"))
            .contentShape(Rectangle())
            .onAppear { record("ready") }
            .onTapGesture { record("tap") }
            .simultaneousGesture(DragGesture().onEnded { _ in record("swipe") })
    }
}
"""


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
    sys.path.insert(0, str(helpers.resolve()))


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


def check_input():
    import sim_agent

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
    device = sim_agent.Window()
    device.start()
    # Read the same launch log as the live viewer. A separate simctl query
    # for the data container can block for a minute on a freshly booted Mac.
    def received(event):
        return "BridgeDemo " + event in Path(sim_agent.APP_OUT).read_text(errors="replace").splitlines()

    for _ in range(30):
        if received("ready"):
            break
        time.sleep(2)
    assert received("ready"), "The app did not announce that the view had appeared."
    assert device.picture("window.jpg").startswith(b"\xff\xd8")
    print(f"Captured the window at {device.width} x {device.height}.")
    try:
        for name, gesture in [("tap", lambda: device.tap(.5, .5)),
                              ("swipe", lambda: device.swipe(.5, .6, .5, .4, 300))]:
            for _ in range(8):
                device.look()
                gesture()
                time.sleep(4)
                if received(name):
                    break
            assert received(name), f"The app did not receive the {name}."
            print(f"The demo received a {name} through Device Hub.")
    finally:
        if device.input:
            device.input.communicate(timeout=10)


def check(work):
    os.environ.update(RUNNER_TEMP=str(work), GITHUB_WORKSPACE=str(work),
                      GITHUB_ENV=str(work / "env"), GITHUB_OUTPUT=str(work / "output"), GITHUB_PATH=str(work / "paths"),
                      SCHEME=NAME, PROJECT_BUNDLE=BUNDLE, BUNDLE=BUNDLE, BUILD="12",
                      TEAM="TEAM000001", CONFIGURATION="Debug", DEVICE="", VERSION="1.0.0")
    demo()
    run("publish.yml", "Check the iOS SDK")
    run("publish.yml", "Generate the Xcode project")
    run("workflow.yml", "Pick a simulator")
    subprocess.run(["swiftc", "-O", "-o", "sim_screen", ".github/swiftbridge/sim_screen.swift"],
                   check=True, timeout=180)
    Path("helper.done").touch()
    run("workflow.yml", "Compile", 600)
    run("workflow.yml", "Boot simulator")
    run("sim.yml", "Install and launch", 240)
    os.environ["APP_PATH"] = str(next(Path("build/Build/Products/Debug-iphonesimulator").glob("*.app")))
    run("workflow.yml", "Capture screenshot", 180)
    print(json.loads(Path("out/build.json").read_text()))
    assert Path("out/screenshot.png").read_bytes().startswith(b"\x89PNG")
    run("sim.yml", "Open the Simulator window", 360)
    check_input()
    subprocess.run(["xcrun", "simctl", "shutdown", os.environ["SIM_UDID"]], timeout=180, check=True)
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
