"""Run the publishing workflow's shell steps with stand-ins, offline.

    python tests/publish_check.py templates/publish.yml

No Apple ID, GitHub token, Xcode build or real signing key is used.
"""
import os
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import textwrap


def step(text, name):
    block = text.split("      - name: " + name + "\n", 1)[1]
    script = block.split("        run: |\n", 1)[1].split("\n\n", 1)[0]
    return textwrap.dedent(script)


STUBS = r"""
set -eu
export RUNNER_TEMP="$PWD"
export GITHUB_PATH="$PWD/paths"
if [[ -n "${PIN:-}" ]]; then
  printf "%s" "$PIN" > .xcodegen-version
fi
# This stands in for Apple's tools on Windows as well as macOS.
curl() {
  [[ "$*" == *"/yonaskolb/XcodeGen/releases/download/$GEN_VERSION/xcodegen.zip "* ]]
}
shasum() {
  read -r digest path
  [[ "$digest" == "$GEN_DIGEST" && "$path" == "$PWD/xcodegen.zip" ]]
}
xcodegen() {
  [[ "$PATH" == "$RUNNER_TEMP/xcodegen/bin:"* ]]
  [[ "$1" == "--version" || "$1" == "generate" ]]
  echo "$1" >> generator
}
xcrun() {
  [[ "$*" == "--sdk iphoneos --show-sdk-version" ]]
  echo "$SDK"
}
xcodebuild() {
  if [[ "$1" == "-version" ]]; then
    echo "Xcode 27"
  elif [[ " $* " == *" -showBuildSettings "* ]]; then
    [[ "$*" != *"PRODUCT_BUNDLE_IDENTIFIER="* ]]
    echo "$SETTINGS"
  elif [[ "$1" == "-exportArchive" ]]; then
    [[ -z "${ASC_KEY:-}" && "$*" == *"-allowProvisioningUpdates"* ]]
    [[ "$*" == *"-authenticationKeyID $KEY_ID"* ]]
    while [[ $# -gt 0 ]]; do
      if [[ "$1" == "-authenticationKeyPath" ]]; then
        [[ "$(cat "$2")" == fixture ]]
        echo "$2" > "$RUNNER_TEMP/used-key"
        return "$EXPORT_RESULT"
      fi
      shift
    done
    return 17
  else
    [[ -z "${ASC_KEY:-}" && "$*" == *"CODE_SIGNING_ALLOWED=NO"* ]]
    [[ "$*" == *"CURRENT_PROJECT_VERSION=12"* && "$*" == *" archive" ]]
    if [[ "$BUNDLE" != "$PROJECT_BUNDLE" ]]; then
      [[ " $* " == *" PRODUCT_BUNDLE_IDENTIFIER=$BUNDLE "* ]]
    else
      [[ "$*" != *"PRODUCT_BUNDLE_IDENTIFIER="* ]]
    fi
    touch archived
  fi
}
ditto() {
  if [[ "$1" == "-x" ]]; then
    mkdir -p "$RUNNER_TEMP/verified/App.xcarchive/Products/Applications/Demo.app"
  fi
}
plistbuddy() {
  case "$2" in
    "Print :CFBundleIdentifier") echo "$ARCHIVED_BUNDLE";;
    "Print :CFBundleShortVersionString") echo "1.0";;
    "Print :CFBundleVersion") echo 12;;
    "Print :CFBundleSupportedPlatforms:0") echo iPhoneOS;;
    "Print :DTSDKName") echo "$ARCHIVED_SDK";;
    "Print :MinimumOSVersion") echo "$MINIMUM";;
    *) return 2;;
  esac
}
plutil() { echo "$*" >> "$RUNNER_TEMP/options"; }
"""


def check(workflow):
    text = Path(workflow).read_text(encoding="utf-8")
    compile_job, upload_job = text.split("\n  distribute:")
    assert all("runs-on: xcode-27" in job for job in (compile_job, upload_job))
    assert "secrets" not in compile_job and "environment:" not in compile_job
    assert "actions/checkout" not in upload_job
    assert "environment: swiftbridge-publish" in upload_job
    assert "secrets[" in upload_job and "reviewSubmissions" not in text
    assert text.count("__SWIFTBRIDGE_BUNDLE_ID__") == 1
    generate = step(text, "Generate the Xcode project").split("set -euo pipefail\n", 1)[1]
    for template in ("sim.yml", "workflow.yml"):
        other = Path(workflow).with_name(template).read_text(encoding="utf-8")
        # A live session can start device selection before this block.
        body = step(other, "Generate Xcode project").split("if [ -f project.yml ]; then\n", 1)[1]
        body = body.split("\nfi", 1)[0].splitlines()
        setup = textwrap.dedent("\n".join(body)).strip()
        if template == "sim.yml":
            # Only the generate invocation differs. The download and SHA
            # check must remain identical, including for pinned generators.
            setup, cache = setup.split("xcodegen --version\n", 1)
            assert 'xcodegen generate --use-cache --cache-path "$RUNNER_TEMP/sim-xcodegen.cache"' in cache
            assert 'if [ -f .xcodegen-version ]; then\n  xcodegen generate\n' in cache
            setup += "xcodegen --version\nxcodegen generate"
        assert setup == generate.strip(), template
    app = {"PRODUCT_TYPE": "com.apple.product-type.application",
           "PRODUCT_BUNDLE_IDENTIFIER": "be.demo.App"}
    bash = shutil.which("bash")
    if os.name == "nt":
        bash = str(Path(os.environ["ProgramFiles"]) / "Git/bin/bash.exe")
    if not bash:
        raise RuntimeError("The workflow tests require bash.")

    def run(name, ok=True, **extra):
        script = step(text, name).replace("/usr/libexec/PlistBuddy", "plistbuddy")
        assert "${{" not in script
        env = dict(PATH=os.environ["PATH"], DEFAULT_BRANCH="main", GITHUB_REF="refs/heads/main",
                   GITHUB_SHA="a" * 40, EXPECTED="a" * 40, BUILD="12", TEAM="TEAM012345",
                   KEY_ID="KEY1234567", ISSUER="fixture", BUNDLE="be.demo.App",
                   SCHEME="Demo", VERSION="1.0", EXPORT_RESULT="0",
                   SDK="27.1", ARCHIVED_SDK="iphoneos27.1", MINIMUM="17.0",
                   GEN_VERSION="2.49.1", GEN_DIGEST="85a9fc411a8d0c1679093b9cd56f6cc4d6b360758eb8a0819cc730e10730f63b",
                   EXPECTED_BUNDLE="be.demo.App", PROJECT_BUNDLE="be.demo.App",
                   ARCHIVED_BUNDLE="be.demo.App", SETTINGS=json.dumps([{"buildSettings": app}]))
        for key in ["SystemRoot", "TEMP", "TMP", "WINDIR"]:
            if key in os.environ:
                env[key] = os.environ[key]
        env.update(extra)
        stubs = STUBS
        if os.name == "nt":
            stubs += 'python3() { python "$@"; }\n'
        with tempfile.TemporaryDirectory(prefix="publish test ") as work:
            folder = Path(work)
            (folder / "Demo.xcodeproj").mkdir()
            result = subprocess.run([bash, "--noprofile", "--norc", "-c", stubs + script],
                                    cwd=work, env=env, capture_output=True, text=True, timeout=30)
            assert (result.returncode == 0) == ok, (name, result.stdout, result.stderr)
            assert "fixture" not in result.stdout + result.stderr
            if name == "Generate the Xcode project":
                assert (folder / "generator").exists() == ok
                if ok:
                    assert (folder / "generator").read_text().splitlines() == ["--version", "generate"]
            if name == "Archive for iOS":
                assert (folder / "archived").exists() == ok
            if name == "Cloud sign and upload for TestFlight":
                assert not list(folder.rglob("*.p8"))
                if extra.get("ASC_KEY"):
                    assert (folder / "used-key").is_file()
                    flags = (folder / "options").read_text()
                    for option in ("method -string app-store-connect", "destination -string upload",
                                   "testFlightInternalTestingOnly -bool NO", "manageAppVersionAndBuildNumber -bool NO"):
                        assert option in flags

    branch = "Check the release branch and commit"
    run(branch)
    run(branch, False, GITHUB_REF="refs/heads/unreviewed")
    run(branch, False, EXPECTED="b" * 40)
    sideload = "be.demo.App.TEAM012345"
    run(branch, False, BUNDLE=sideload)
    run(branch, BUNDLE=sideload, EXPECTED_BUNDLE=sideload)
    run("Check the iOS SDK")
    run("Check the iOS SDK", SDK="27.3")
    generator = "Generate the Xcode project"
    run(generator)
    run(generator, PIN="2.49.0 " + "b" * 64, GEN_VERSION="2.49.0", GEN_DIGEST="b" * 64)
    run(generator, False, PIN="2.49.1 " + "c" * 64)
    run(generator, False, PIN="invalid")
    for version in ("26.6", "", "27.beta"):
        run("Check the iOS SDK", False, SDK=version)
    run("Archive for iOS")
    run("Archive for iOS", BUNDLE=sideload)
    run("Archive for iOS", False, BUNDLE=sideload, PROJECT_BUNDLE="be.other.App")
    run("Archive for iOS", False, SETTINGS=json.dumps([{"buildSettings": app}] * 2))
    run("Archive for iOS", False, SETTINGS=json.dumps([
        {"buildSettings": dict(app, CODE_SIGN_ENTITLEMENTS="Demo.entitlements")}]))
    run("Verify the archived app")
    run("Verify the archived app", ARCHIVED_SDK="iphoneos27.0", MINIMUM="15.0")
    run("Verify the archived app", ARCHIVED_SDK="iphoneos27.3")
    for sdk in ("iphoneos26.6", "iphonesimulator27.1", "iphoneos27beta", ""):
        run("Verify the archived app", False, ARCHIVED_SDK=sdk)
    for minimum in ("14.5", "invalid", ""):
        run("Verify the archived app", False, MINIMUM=minimum)
    run("Verify the archived app", BUNDLE=sideload, ARCHIVED_BUNDLE=sideload)
    run("Verify the archived app", False, BUNDLE=sideload)
    for field in ("BUNDLE", "VERSION", "BUILD"):
        run("Verify the archived app", False, **{field: "different"})
    export = "Cloud sign and upload for TestFlight"
    run(export, False, ASC_KEY="")
    run(export, ASC_KEY="fixture")
    run(export, False, ASC_KEY="fixture", EXPORT_RESULT="5")
    print("Publishing workflow checks passed.")


if __name__ == "__main__":
    check(sys.argv[1])
