"""Run the real live install and window steps using local Bash stand-ins."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import textwrap

from publish_check import step


STUBS = r"""
set -eu
export RUNNER_TEMP="$PWD"
export GITHUB_ENV="$PWD/env"
export GITHUB_OUTPUT="$PWD/output"
export SIM_UDID=ABC SIM_NATIVE=true BUILD_PROJECT=Demo.xcodeproj
if [[ "$CASE" == fast-small || "$CASE" == bad-pid || "$CASE" == wrong-bundle ]]; then
  export SIM_FAST=true SIM_DISPLAY_READY=ABC
elif [[ "$CASE" == sequential ]]; then
  export SIM_INITIAL_APP="build/Build/Products/Debug-iphonesimulator/Our Demo.app"
  export SIM_INITIAL_BUNDLE="be.example.Demo"
elif [[ "$CASE" == small ]]; then
  export SIM_NATIVE=false
else
  export SIM_BOOTED=ABC
fi
mkdir -p "build/Build/Products/Debug-iphonesimulator/Our Demo.app"
: > "build/Build/Products/Debug-iphonesimulator/Our Demo.app/Info.plist"
if [[ "$CASE" == stale ]]; then
  export SIM_INITIAL_APP="build/Removed.app" SIM_INITIAL_BUNDLE="be.example.Wrong"
fi
: > helper.done
if [[ "$CASE" != missing ]]; then
  printf '#!/bin/bash\nexit 99\n' > sim_screen
  chmod +x sim_screen
fi
read_bundle() {
  : > lookup
  test "$3" = "build/Build/Products/Debug-iphonesimulator/Our Demo.app/Info.plist"
  echo be.example.Demo
}
wait_for_file() {
  local end=$(( SECONDS + 5 ))
  until [[ -e "$1" ]]; do
    if (( SECONDS >= end )); then echo "did not overlap: $1" >&2; return 73; fi
    sleep .05
  done
}
xcrun() {
  [[ "$1" == simctl ]]
  case "$2" in
    install)
      [[ -f ready ]] || return 83
      [[ "$3" == ABC && "$4" == "build/Build/Products/Debug-iphonesimulator/Our Demo.app" ]]
      : > installing
      if [[ "$CASE" == overlap ]]; then wait_for_file opening; fi
      if [[ "$CASE" == install-error ]]; then echo "install refused" >&2; return 41; fi
      : > installed ;;
    launch)
      [[ -e installed && "$5" == ABC && "$6" == be.example.Demo ]] || return 74
      [[ "$3" == "--stdout=$PWD/app.out" && "$4" == "--stderr=$PWD/app.err" ]] || return 75
      [[ -f app.out && -f app.err && "$SIMCTL_CHILD_NSUnbufferedIO$SIMCTL_CHILD_OS_ACTIVITY_DT_MODE" == YESYES ]] || return 76
      if [[ "$CASE" == launch-error ]]; then echo "launch refused" >&2; return 42; fi
      if [[ "${SIM_FAST:-}" == true && -f opening ]]; then return 89; fi
      echo launch >> attempts
      if [[ "$CASE" == bad-pid ]]; then echo "be.example.Demo: 0"; return; fi
      if [[ "$CASE" == wrong-bundle ]]; then echo "be.other.App: 123"; return; fi
      if [[ "$CASE" == fast-small ]]; then echo "notice from simctl"; fi
      : > launched
      echo "be.example.Demo: 54321" ;;
    *) return 77 ;;
  esac
}
python3() {
  if [[ "$2" == product ]]; then
    [[ "$3" == Debug && "$4" == iphonesimulator ]] || return 88
    echo "build/Build/Products/Debug-iphonesimulator/Our Demo.app"
    return
  fi
  if [[ "$1" == .github/swiftbridge/sim_runtime.py && ("$2" == check-device || "$2" == session-boot) ]]; then
    echo check >> probes
    if [[ "$CASE" == gone || ("$CASE" == gone-window && -e launched) ]]; then
      echo "simulator stopped" >&2
      return 82
    fi
    if [[ "$2" == session-boot ]]; then : > ready; fi
    return 0
  fi
  [[ "$1" == .github/swiftbridge/sim_runtime.py && "$3" == "$PWD/sim_screen" ]] || return 78
  case "$2" in
    preopen-window)
      [[ -f ready && "${SIM_BOOTED:-}" == ABC ]] || return 84
      : > opening
      if [[ "$CASE" == overlap ]]; then wait_for_file installing; fi
      if [[ "$CASE" == early-error ]]; then echo "helper unavailable"; return 2; fi
      echo SIM_WINDOW_REQUESTED=ABC >> "$GITHUB_ENV" ;;
    session-window)
      [[ -e launched && "$APP_PID" == 54321 ]] || return 79
      : > checked
      if [[ "$CASE" == overlap && "${SIM_WINDOW_REQUESTED:-}" != ABC ]]; then return 80; fi
      if [[ "$CASE" == denied || "$CASE" == gone-window ]]; then return 1; fi
      echo SCREEN_HOST=hub >> "$GITHUB_ENV" ;;
    *) return 81 ;;
  esac
}
"""


def check_native_start(workflow, bash, env):
    # Execute the real readiness gate with no tunnel or agent process.
    block = workflow.split("      - name: Start the session's agent\n", 1)[1]
    script = textwrap.dedent(block.split("        run: |\n", 1)[1].split("\n      #", 1)[0])
    start = r"""
set -eu
export SESSION_TOKEN=local-test SCREEN_ROUTE=window SIM_NATIVE=true
export RUNNER_TEMP="$PWD" GITHUB_ENV="$PWD/env"
echo local > tunnel.url
if [[ "$FIRST" == backup* ]]; then
  export SIM_FAST=true
  touch ffmpeg.request
fi
nohup() {
  echo 'agent listening'
  echo "$FIRST"
}
grep() {
  if [[ "$1" == -qE ]] && ! command grep "$@"; then
    echo waiting >> waited
    if [[ "$FIRST" == backup-stalled ]]; then return 1; fi
    echo 'window picture is ready' >> agent.log
    return 1
  fi
  command grep "$@"
}
sleep() { :; }
"""
    for first in ("window picture is ready", "video is live", "starting window capture",
                  "backup-starting", "backup-stalled"):
        with tempfile.TemporaryDirectory(prefix="native start ") as name:
            result = subprocess.run([bash, "--noprofile", "--norc", "-eo", "pipefail", "-c", start + script],
                                    cwd=name, env=dict(env, FIRST=first), text=True, capture_output=True, timeout=8)
            assert result.returncode == int(first == "backup-stalled"), (first, result)
            assert (Path(name) / "waited").exists() == (first.startswith(("starting", "backup"))), first
            if first == "backup-stalled":
                assert "No simulator picture" in result.stdout


def check_fast_selection(workflow, bash, env):
    """Run the actual generation step. Each stand-in waits for its peer."""
    setup = r"""
set -eu
export RUNNER_TEMP="$PWD" GITHUB_PATH="$PWD/paths" GITHUB_ENV="$PWD/env"
export GITHUB_OUTPUT="$PWD/output" SESSION_CONFIGURED=true
xcodebuild() { echo 'Xcode 26.6'; }
sw_vers() { echo 26; }
if [[ "$CASE" != existing ]]; then touch project.yml; fi
await_file() {
  for i in {1..100}; do
    [[ -f "$1" ]] && return 0
    sleep .02
  done
  return 88
}
python3() {
  [[ "$1" == .github/swiftbridge/sim_runtime.py && "$2" == pick ]] || return 80
  echo selecting >> selections
  [[ "$SIM_XCODE" == "Xcode-26.6" && "$GITHUB_ENV" == "$PWD/pick.env" ]] || return 86
  if [[ "$CASE" != existing && "$CASE" != invalid ]]; then await_file generated; fi
  if [[ "$CASE" == missing ]]; then return 82; fi
  echo "SIM_RUNTIME=iOS 26.5" >> "$GITHUB_ENV"
}
curl() { :; }
shasum() { cat >/dev/null; }
ditto() { :; }
xcodegen() {
  if [[ "$1" == --version ]]; then return 0; fi
  if [[ "$SIM_FAST" == true ]]; then await_file selections; fi
  if [[ "$CASE" == invalid ]]; then return 83; fi
  touch generated
}
"""
    script = setup + step(workflow, "Look up the runner") + '\n' + step(workflow, "Generate Xcode project")
    for case, status in (("normal", 0), ("fast", 0), ("existing", 0), ("missing", 82), ("invalid", 83)):
        with tempfile.TemporaryDirectory(prefix="sim generation ") as name:
            result = subprocess.run([bash, "--noprofile", "--norc", "-eo", "pipefail", "-c", script],
                                    cwd=name, env=dict(env, CASE=case, SIM_FAST=str(case != "normal").lower()),
                                    text=True, capture_output=True, timeout=10)
            assert result.returncode == status, (case, result)
            folder = Path(name)
            if case == "normal":
                assert not (folder / "selections").exists()
            else:
                assert (folder / "selections").read_text().splitlines() == ["selecting"]
                if status == 0:
                    fields = dict(line.split("=", 1) for line in (folder / "env").read_text().splitlines())
                    assert fields["SIM_RUNTIME"] == "iOS 26.5"
                    for phase in ("PICK", "PICK_WAIT", "PROJECT"):
                        assert int(fields[f"SIM_{phase}_S"]) >= 0
            assert (folder / "generated").exists() == (case not in ("invalid", "existing"))


def check_ipa(build, bash, env):
    # Older, hand-maintained workflows may copy only this step. They have
    # neither BUILD_PROJECT nor the Python product resolver.
    commands = r"""
set -eu
export RUNNER_TEMP="$PWD" GITHUB_WORKSPACE="$PWD" SCHEME=Demo CONFIGURATION=Release
mkdir "Our Demo.xcodeproj" out
products="build/Build/Products/Release-iphoneos"
if [[ "$CASE" == multiple ]]; then
  export BUILD_PROJECT="./Our Demo.xcodeproj"
  mkdir -p "$products/Another.app" Another.xcodeproj
fi
xcodebuild() {
  [[ "$1" == -project && "$2" == "./Our Demo.xcodeproj" ]] || return 24
  mkdir -p "$products/Our Demo.app"
}
python3() {
  [[ "$CASE" == multiple && "$2" == product && "$3" == Release &&
     "$4" == iphoneos && "$5" == "./Our Demo.xcodeproj" ]] || return 25
  echo "$products/Our Demo.app"
}
zip() {
  [[ "$2" == "$GITHUB_WORKSPACE/out/Our Demo.ipa" && -d "Payload/Our Demo.app" ]] || return 26
  : > "$2"
}
""" + step(build, "Package for iPhone")
    for case in ("legacy", "multiple"):
        with tempfile.TemporaryDirectory(prefix="ipa test ") as name:
            result = subprocess.run([bash, "--noprofile", "--norc", "-c", commands],
                                    cwd=name, env=dict(env, CASE=case), text=True, capture_output=True, timeout=15)
            assert not result.returncode and (Path(name) / "out/Our Demo.ipa").is_file(), (case, result)


def main():
    workflow = Path(sys.argv[1]).read_text(encoding="utf-8")
    install = step(workflow, "Boot, install and launch").replace("/usr/libexec/PlistBuddy", "read_bundle")
    window = step(workflow, "Open the Simulator window")
    script = STUBS + install + '\nset -a\nsource "$GITHUB_ENV"\nset +a\n' + window
    bash = shutil.which("bash")
    env = {k: os.environ[k] for k in ("PATH", "SystemRoot", "TEMP", "TMP", "WINDIR") if k in os.environ}
    check_fast_selection(workflow, bash, env)
    # A branch that moved between push and dispatch must stop before any tools run.
    build = Path(sys.argv[1]).with_name("workflow.yml").read_text(encoding="utf-8")
    check_ipa(build, bash, env)
    for template, phase in [(workflow, "Look up the runner"), (build, "Generate Xcode project")]:
        for request, ok in [("manual", True), ("sb-deadbeef", True), ("sb-abc-" + "a" * 40, True),
                            ("sb-abc-" + "b" * 40, False)]:
            check = step(template, phase).partition("\nfi\n")[0] + "\nfi\n"
            result = subprocess.run([bash, "--noprofile", "--norc", "-euc", check],
                                    env=dict(env, REQUEST=request, GITHUB_SHA="a" * 40),
                                    text=True, capture_output=True, timeout=5)
            assert (result.returncode == 0) == ok, (phase, request, result)
            assert ok or "branch changed" in result.stdout
    for case in ("small", "fast-small", "sequential", "stale", "overlap", "early-error", "denied", "missing", "install-error", "launch-error",
                 "bad-pid", "wrong-bundle", "gone", "gone-window", "gone-build", "gone-session"):
        commands = script
        if case == "gone-session":
            commands = STUBS + '\nCASE=gone\nMINUTES=5\n' + step(workflow, "Open session")
        if case == "gone-build":
            commands = STUBS + '\nCASE=gone\nCONFIGURATION=Debug\n' + step(
                build, "Install and launch").replace("/usr/libexec/PlistBuddy", "read_bundle")
        with tempfile.TemporaryDirectory(prefix="sim startup ") as name:
            folder = Path(name)
            result = subprocess.run([bash, "--noprofile", "--norc", "-eo", "pipefail", "-c", commands],
                                    cwd=name, env=dict(env, CASE=case), text=True, capture_output=True, timeout=15)
            if case.startswith("gone"):
                assert result.returncode == 82 and "simulator stopped" in result.stderr, (case, result)
                assert (folder / "installing").exists() == (case == "gone-window")
                assert not (folder / "output").exists() and not (folder / "ffmpeg.request").exists()
                continue
            probes = (folder / "probes").read_text().splitlines()
            if case in ("bad-pid", "wrong-bundle"):
                assert result.returncode and "did not confirm a process" in result.stdout, result
                assert (folder / "attempts").read_text().splitlines() == ["launch"]
                assert not (folder / "checked").exists() and len(probes) == 2
                continue
            if case in ("install-error", "launch-error"):
                assert len(probes) == 2, (case, result)
                assert result.returncode == (41 if case == "install-error" else 42), (case, result)
                assert f"{case.split('-')[0]} refused" in result.stderr
                assert not (folder / "checked").exists() and not (folder / "launched").exists()
                continue
            assert result.returncode == 0, (case, result.stdout, result.stderr)
            assert (folder / "lookup").exists() == (case != "sequential"), case
            assert (folder / "opening").exists() == (case not in ("small", "fast-small", "sequential", "missing")), case
            assert (folder / "checked").exists() == (case != "missing"), case
            fields = dict(line.split("=", 1) for line in (folder / "env").read_text().splitlines())
            assert fields["APP_PID"] == "54321" and fields["APP_BUNDLE_ID"] == "be.example.Demo"
            assert int(fields["SIM_INSTALL_CMD_S"]) >= 0 and int(fields["SIM_LAUNCH_CMD_S"]) >= 0
            for name in ("PRODUCT", "BOOT_CHECK", "WINDOW_WAIT", "APP_SCRIPT"):
                assert 0 <= int(fields[f"SIM_{name}_S"]) <= int(fields["SIM_APP_SCRIPT_S"])
            fallback = case in ("denied", "missing")
            assert len(probes) == (2 if fallback else 1)
            route = "webdriver" if fallback else "window"
            assert fields["SCREEN_ROUTE"] == route and (folder / "output").read_text().strip() == f"route={route}"
            assert (folder / "ffmpeg.request").exists() == fallback
            if case == "early-error":
                assert "helper unavailable" in result.stdout and "SIM_WINDOW_REQUESTED" not in fields
    for lost in (False, True):
        with tempfile.TemporaryDirectory(prefix="sim stopped ") as name:
            stop = Path(name) / "stop"
            stop.touch()
            if lost:
                stop.with_suffix(".error").touch()
            commands = 'STOP_FILE="$PWD/stop"\nSESSION_ENDS=9999999999\n' + step(workflow, "Keep session open")
            result = subprocess.run([bash, "--noprofile", "--norc", "-ec", commands], cwd=name,
                                    env=env, text=True, capture_output=True, timeout=5)
            assert result.returncode == int(lost), result
            assert ("error: Simulator on the Mac:" in result.stdout) == lost
    check_native_start(workflow, bash, env)
    print("ok: 5 project preparation, 2 IPA, 16 startup, 5 first picture and 2 shutdown scenarios")


if __name__ == "__main__":
    main()
