"""Run the real live install and window steps using local Bash stand-ins."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from publish_check import step


STUBS = r"""
set -eu
export RUNNER_TEMP="$PWD"
export GITHUB_ENV="$PWD/env"
export GITHUB_OUTPUT="$PWD/output"
export SIM_UDID=ABC SIM_NATIVE=true
if [[ "$CASE" != small ]]; then export SIM_BOOTED=ABC; fi
mkdir -p "build/Build/Products/Debug-iphonesimulator/Our Demo.app"
: > helper.done
if [[ "$CASE" != missing ]]; then
  printf '#!/bin/bash\nexit 99\n' > sim_screen
  chmod +x sim_screen
fi
read_bundle() {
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
      : > launched
      echo "be.example.Demo: 54321" ;;
    *) return 77 ;;
  esac
}
python3() {
  if [[ "$1" == .github/swiftbridge/sim_runtime.py && "$2" == check-device ]]; then
    echo check >> probes
    if [[ "$CASE" == gone || ("$CASE" == gone-window && -e launched) ]]; then
      echo "simulator stopped" >&2
      return 82
    fi
    return 0
  fi
  [[ "$1" == .github/swiftbridge/sim_runtime.py && "$3" == "$PWD/sim_screen" ]] || return 78
  case "$2" in
    preopen-window)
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


def main():
    workflow = Path(sys.argv[1]).read_text(encoding="utf-8")
    install = step(workflow, "Install and launch").replace("/usr/libexec/PlistBuddy", "read_bundle")
    window = step(workflow, "Open the Simulator window")
    script = STUBS + install + '\nset -a\nsource "$GITHUB_ENV"\nset +a\n' + window
    bash = shutil.which("bash")
    env = {k: os.environ[k] for k in ("PATH", "SystemRoot", "TEMP", "TMP", "WINDIR") if k in os.environ}
    for case in ("small", "overlap", "early-error", "denied", "missing", "install-error", "launch-error",
                 "gone", "gone-window", "gone-build", "gone-session"):
        commands = script
        if case == "gone-session":
            commands = STUBS + '\nCASE=gone\nMINUTES=5\n' + step(workflow, "Open session")
        if case == "gone-build":
            build = Path(sys.argv[1]).with_name("workflow.yml").read_text(encoding="utf-8")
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
            if case in ("install-error", "launch-error"):
                assert len(probes) == 2, (case, result)
                assert result.returncode == (41 if case == "install-error" else 42), (case, result)
                assert f"{case.split('-')[0]} refused" in result.stderr
                assert not (folder / "checked").exists() and not (folder / "launched").exists()
                continue
            assert result.returncode == 0, (case, result.stdout, result.stderr)
            assert (folder / "opening").exists() == (case not in ("small", "missing")), case
            assert (folder / "checked").exists() == (case != "missing"), case
            fields = dict(line.split("=", 1) for line in (folder / "env").read_text().splitlines())
            assert fields["APP_PID"] == "54321" and fields["APP_BUNDLE_ID"] == "be.example.Demo"
            assert int(fields["SIM_INSTALL_CMD_S"]) >= 0 and int(fields["SIM_LAUNCH_CMD_S"]) >= 0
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
    print("ok: 11 startup and 2 shutdown scenarios")


if __name__ == "__main__":
    main()
