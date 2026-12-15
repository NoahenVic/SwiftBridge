"""Exercise the actual CLI with two terminals, fake gh and file-only Git.
Run after cargo build --bin sb with python tests/launch_check.py.
Use --upgrades to test generated projects from the local v0.2.0–v0.8.0 tags.
"""
import itertools
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import zlib


def screenshot(width, height):
    """A small, valid one-bit PNG with the requested pixel dimensions."""
    def chunk(name, data=b""):
        return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))
    pixels = (b"\0" + b"\xff" * ((width + 7) // 8)) * height
    header = struct.pack(">IIBBBBB", width, height, 1, 0, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND")


def wait_for(path, process=None):
    until = time.monotonic() + 30
    while not path.exists():
        if process and process.poll() is not None:
            raise RuntimeError(f"CLI ended before {path.name}\n{process.communicate()[0]}")
        if time.monotonic() > until:
            raise TimeoutError(path.name)
        time.sleep(0.05)


def github(args):
    # This process is the test's entire GitHub CLI. Never log the secret.
    base = Path(os.environ["MOCK_HOME"])
    label = os.environ["MOCK_RUN"]
    call = " ".join(args[:2])
    with (base / "calls").open("a", encoding="utf-8") as calls:
        print(label, call, file=calls)
    if call == "auth status":
        return
    if call == "secret set":
        token = sys.stdin.read()
        assert len(token) == 64 and token not in " ".join(args)
        return
    if call == "run cancel":
        assert args[2] == label, "cancelled another run"
        if label == "36":
            sys.exit("cannot reach GitHub")
        (base / f"cancel-{label}").touch()
        return
    if call == "secret delete":
        return
    if call == "workflow run":
        stream_options = [arg for arg in args if arg.startswith("low_bandwidth=")]
        assert stream_options == (["low_bandwidth=true"] if label in ("21", "32") else [])
        assert [a for a in args if a.startswith("fast=")] == (["fast=true"] if label == "32" else [])
        if label == "32":
            assert {"runner=macos-26", "device=iPhone 17 Pro", "minutes=2"} <= set(args)
        if label == "33":
            assert {"runner=xcode-27", "device=iPhone Duo"} <= set(args)
        assert ("both_displays=true" in args) == (label in ("40", "41", "42", "44"))
        if label == "reject":
            (base / "dispatching").touch()
            wait_for(base / "reject-now")
            sys.exit("HTTP 422: dispatch rejected by stand-in")
        title = next(a.split("=", 1)[1] for a in args if a.startswith("request_id="))
        head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=base / "app", text=True).strip()
        assert title.endswith("-" + head), title
        (base / label).write_text(title)
        if label in ("34", "36"):
            print(f"https://github.com/test/demo/actions/runs/{label}")
        if label == "35":
            sys.exit("connection reset after POST to workflow_dispatch")
    elif args[0] == "api" and args[-1] == ".created_at":
        print("2026-12-15T00:00:00Z")
    elif args[0] == "api" and "/workflows/swiftbridge-sim.yml/runs?" in args[1]:
        if label == "reject":
            print(json.dumps(dict(workflow_runs=[])))
            return
        title = (base / label).read_text()
        print(json.dumps(dict(workflow_runs=[
            dict(id=555, display_title=f"session [{title}a]", event="workflow_dispatch"),
            dict(id=int(label), display_title=f"session [{title}]", event="workflow_dispatch")])))
    elif call == "run list":
        print(json.dumps([dict(displayTitle=(base / label).read_text(),
                               number=2 if label == "43" else 1, databaseId=int(label),
                               url=f"https://github.com/test/demo/actions/runs/{label}")]))
    elif args[0] == "api" and args[1].endswith("/jobs"):
        if label.startswith("4"):
            print(json.dumps(dict(jobs=[dict(id=123, status="completed", conclusion="success")])))
            return
        if label == "31":
            step = dict(name="Keep session open", status="in_progress", number=19)
            print(json.dumps(dict(jobs=[dict(id=123, status="in_progress", steps=[step])])))
            return
        (base / f"watching-{label}").touch()
        wait_for(base / f"finish-{label}")
        print(json.dumps(dict(jobs=[dict(id=123, status="completed", conclusion="cancelled")])))
    elif args[0] == "api" and args[1].endswith("/annotations"):
        print(json.dumps([dict(message="not acquired by Runner")] if label in ("11", "32") else []))
    elif call == "run view":
        print("error: simulated cancellation")
    elif call == "run download" and label == "31":
        folder = Path(args[args.index("--dir") + 1])
        assert folder.is_dir()
        with (base / "downloads").open("a", encoding="utf-8") as log:
            print(folder, file=log)
        if not (base / "one-failure").exists():
            (base / "one-failure").touch()
            (folder / "partial").touch()
            sys.exit("artifact not ready")
        # Fail before any remote connection, after reading the artifact.
        assert not (folder / "partial").exists()
        (folder / "session.json").write_text(json.dumps(dict(url="invalid")))
    elif call == "run download" and label.startswith("4"):
        folder = Path(args[args.index("--dir") + 1])
        assert "swiftbridge-output" in args
        if label == "43":
            (folder / "screenshot.png").write_bytes(screenshot(1170, 2532))
            return
        outer, inner = screenshot(1398, 2034), screenshot(2853, 2007)
        (folder / "screenshot.png").write_bytes(outer)
        (folder / "screenshot-outer.png").write_bytes(outer)
        if label == "40":
            inner = outer
        elif label == "41":
            inner = inner[:-20]
        elif label == "44":
            # Keep both the dimensions and final IEND intact.
            damaged = bytearray(inner)
            damaged[len(inner) // 2] ^= 1
            inner = bytes(damaged)
        (folder / "screenshot-inner.png").write_bytes(inner)
    else:
        sys.exit(f"unexpected gh command {call}")


def check_upgrades(base, sb, env):
    """Run through file installation and stop at an intentionally local origin."""
    root = Path(__file__).resolve().parents[1]
    names = {
        "workflow.yml": "workflows/swiftbridge.yml",
        "sim.yml": "workflows/swiftbridge-sim.yml",
        "sim_agent.py": "swiftbridge/sim_agent.py",
        "sim_screen.swift": "swiftbridge/sim_screen.swift",
        "sim_runtime.py": "swiftbridge/sim_runtime.py",
    }
    current = {name: (root / "templates" / name).read_bytes() for name in names}
    env = dict(env, GIT_NO_LAZY_FETCH="1", MOCK_RUN="upgrade")
    config = b"[app]\nname = 'Demo'\n[build]\nrunner = 'macos-latest'\n"
    failures = []
    checked = 0
    for minor in range(2, 9):
        tag = f"v0.{minor}.0"
        # These releases predate the shared Python runtime.
        original = {name: subprocess.check_output(
            ["git", "show", f"refs/tags/{tag}:templates/{name}"], cwd=root, env=env)
            for name in names if name != "sim_runtime.py"}
        windows = {name: data.replace(b"\n", b"\r\n") for name, data in original.items()}
        variants = (("LF", original), ("CRLF België", windows))
        cases = ("build", "sim", "duo", "custom-build", "custom-sim")
        for (location, old), action in itertools.product(variants, cases):
            app = base / f"{location}-{tag}-{action}"
            app.mkdir()
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=app, env=env, check=True)
            subprocess.run(["git", "remote", "add", "origin", "../local.git"], cwd=app, env=env, check=True)
            (app / "swiftbridge.toml").write_bytes(config)
            paths = {name: app / ".github" / relative for name, relative in names.items()}
            before = old.copy()
            if action == "custom-build":
                before["workflow.yml"] += b"\n# my changes\n"
            if action == "custom-sim":
                before["sim_agent.py"] += b"\n# my changes\n"
            for name, data in before.items():
                paths[name].parent.mkdir(parents=True, exist_ok=True)
                paths[name].write_bytes(data)
            args = ["sim" if action.endswith("sim") else "build", "--no-open"]
            if action == "duo":
                args += ["--device", "iphone duo", "--both-displays"]
            else:
                args += ["--device", "ipad pro 13-inch (m5)"]
            result = subprocess.run([sb, *args], cwd=app, env=env, capture_output=True, timeout=15)
            expected = before.copy()
            if action in ("build", "duo"):
                expected.update({name: current[name] for name in ("workflow.yml", "sim_runtime.py")})
                if action == "duo":
                    expected["sim_screen.swift"] = current["sim_screen.swift"]
            elif action == "sim":
                expected.update({name: data for name, data in current.items() if name != "workflow.yml"})
            reason = b"Found local changes" if action == "custom-sim" else b"not a GitHub repository"
            changed = [name for name, path in paths.items()
                       if (path.read_bytes() if path.exists() else None) != expected.get(name)]
            if changed or not result.returncode or reason not in result.stdout + result.stderr:
                failures.append((tag, location, action, changed))
            assert (app / "swiftbridge.toml").read_bytes() == config
            checked += 1
    assert (base / "calls").read_text().splitlines() == ["upgrade auth status"] * checked
    assert not failures, failures
    print(f"{checked} offline upgrades and customized projects passed across seven releases.")


def check(base, sb, upgrades=False):
    bin_dir = base / "bin"
    bin_dir.mkdir()
    # Windows Command::new needs a native executable. The shim just forwards
    # to the same Python test on each platform.
    shim = bin_dir / ("gh.exe" if os.name == "nt" else "gh")
    subprocess.run(["rustc", "-o", str(shim), "-"], check=True, text=True, input="""
        fn main() {
            if std::env::current_exe().unwrap().file_stem().unwrap() == "git" {
                let mut git = std::process::Command::new(std::env::var_os("MOCK_GIT").unwrap());
                if std::env::args_os().any(|arg| arg == "push") {
                    git.args(["-c", "url..git/destination.git.insteadOf=https://github.com/test/demo.git"]);
                }
                let code = git.args(std::env::args_os().skip(1)).status().unwrap().code();
                std::process::exit(code.unwrap_or(1));
            }
            let code = std::process::Command::new(std::env::var_os("MOCK_PYTHON").unwrap())
                .arg(std::env::var_os("MOCK_SCRIPT").unwrap()).arg("--mock")
                .args(std::env::args_os().skip(1)).status().unwrap().code();
            std::process::exit(code.unwrap_or(1));
        }
    """)
    app = base / "app"
    app.mkdir()
    (app / "swiftbridge.toml").write_text("[app]\nname = 'Demo'\n")
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("GIT_", "GH_", "GITHUB_"))}
    env.update(MOCK_PYTHON=sys.executable, MOCK_SCRIPT=str(Path(__file__).resolve()), MOCK_GIT=shutil.which("git"),
               MOCK_HOME=str(base), SWIFTBRIDGE_HOME=str(base / "settings"),
               GIT_ALLOW_PROTOCOL="file", GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_GLOBAL=os.devnull, NO_COLOR="1")
    env["PATH"] = os.pathsep.join([str(bin_dir), str(Path(shutil.which("git")).parent)])
    assert Path(shutil.which("gh", path=env["PATH"])).samefile(shim)
    if upgrades:
        return check_upgrades(base, sb, env)

    # Keep both URLs identical during validation. Redirect only the actual
    # transport to the bare test repo and forbid all network protocols.
    shutil.copy2(shim, bin_dir / ("git.exe" if os.name == "nt" else "git"))

    def git(*args):
        subprocess.run(["git", *args], cwd=app, env=env, check=True)

    git("init", "-q", "-b", "main")
    git("config", "user.name", "Test")
    git("config", "user.email", "test@example.invalid")
    git("init", "-q", "--bare", ".git/destination.git")
    git("remote", "add", "origin", "https://github.com/test/demo.git")

    def start(label, *args):
        return subprocess.Popen([sb, "sim", *args], cwd=app, env=dict(env, MOCK_RUN=label),
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                                encoding="utf-8", errors="replace")

    def finish(process, expected, success=False):
        output = process.communicate(timeout=40)[0]
        assert (process.returncode == 0) == success and expected in output, output

    git("remote", "set-url", "--push", "origin", "https://github.com/other/demo.git")
    finish(start("mismatch", "--no-open"), "same GitHub repository")
    assert not (app / ".git/index").exists(), "mismatched push target staged files"
    git("config", "--unset", "remote.origin.pushurl")
    first = start("reject", "--no-open")
    wait_for(base / "dispatching", first)
    finish(start("reopen", "--resume"), "already starting", True)
    finish(start("overlap", "--fresh"), "Another terminal")
    (base / "reject-now").touch()
    finish(first, "dispatch rejected")
    finish(start("gone", "--resume"), "No active simulator")
    for older, newer in [("10", "20"), ("11", "21")]:
        old = start(older, "--no-open")
        wait_for(base / f"watching-{older}", old)
        flags = ["--low-bandwidth"] if newer == "21" else []
        new = start(newer, "--fresh", "--no-open", *flags)
        wait_for(base / f"watching-{newer}", new)
        (base / f"finish-{older}").touch()
        finish(old, "replaced this request" if older == "11" else "simulated cancellation")
        (base / f"finish-{newer}").touch()
        finish(new, "simulated cancellation")
    # An old CLI used this shared location. A failed download or a second
    # session must not clear its contents, even on a retry.
    previous = app / ".swiftbridge" / "session" / "notes"
    previous.parent.mkdir(parents=True, exist_ok=True)
    previous.write_text("keep")
    finish(start("31", "--no-open"), "not a Cloudflare tunnel")
    assert previous.exists() and previous.read_text() == "keep", "overwrote a previous session"
    downloads = [Path(p) for p in (base / "downloads").read_text(encoding="utf-8").splitlines()]
    assert len(set(downloads)) == 2 and not any(p.exists() or app in p.parents for p in downloads), downloads
    calls = (base / "calls").read_text().splitlines()
    assert [line.split()[0] for line in calls if line.endswith("secret delete")] == ["reject", "20", "21", "31"], calls
    assert sum(line.endswith("workflow run") for line in calls) == 6, calls
    assert not any(line.startswith(("reopen ", "gone ")) for line in calls), calls
    print("Dispatch rejection, simultaneous starts, replacements, late retries and isolated downloads passed.")

    # A test profile must not replace the target used by subsequent sessions.
    config = app / "swiftbridge.toml"
    original = config.read_bytes()
    custom = original + b"[build]\nrunner = 'xcode-27'\ndevice = 'iPhone Duo'\n"
    config.write_bytes(custom)
    finish(start("conflict", "--fast", "--device", "iPhone Duo"), "--device")
    for label, flags in [("32", ["--fast", "--low-bandwidth", "--benchmark", "--minutes", "2"]),
                         ("33", [])]:
        (base / f"finish-{label}").touch()
        finish(start(label, "--no-open", *flags), "simulated cancellation")
        assert config.read_bytes() == custom
    after = (base / "calls").read_text().splitlines()[len(calls):]
    assert not any(line.startswith("conflict ") for line in after), after
    assert [line for line in after if line.endswith("workflow run")] == ["32 workflow run", "33 workflow run"], after
    assert [line for line in after if line.endswith("secret delete")] == ["32 secret delete", "33 secret delete"], after
    config.write_bytes(original)
    print("Fast start used one job and preserved the default runner and device.")

    for label, notice in [("34", "simulated cancellation"), ("35", "connection reset after POST"),
                          ("36", "Could not confirm cancellation")]:
        (base / f"finish-{label}").touch()
        finish(start(label, "--no-open"), notice)
        own = [line for line in (base / "calls").read_text().splitlines() if line.startswith(label + " ")]
        assert own.count(label + " workflow run") == 1 and label + " run list" not in own, own
        assert own.count(label + " run cancel") == own.count(label + " secret delete") == 1, own
        assert (base / f"cancel-{label}").exists() == (label != "36"), own
    print("Direct run URLs, a lost dispatch reply and unconfirmed cancellation passed.")

    workflow = Path(__file__).resolve().parents[1] / "templates/workflow.yml"
    shutil.copyfile(workflow, app / ".github/workflows/swiftbridge.yml")
    builds = app / ".swiftbridge/builds"
    prior = builds / "1"
    prior.mkdir(parents=True)
    (prior / "notes").write_text("keep")

    def build(label, expected, success=False):
        extra = ["--both-displays", "--device", "iphone duo"] if label != "43" else []
        job = subprocess.Popen([sb, "build", "--no-open", *extra], cwd=app, env=dict(env, MOCK_RUN=label),
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                               encoding="utf-8", errors="replace")
        finish(job, expected, success)

    build("40", "screenshot-inner.png is 1398")
    build("41", "Invalid or incomplete PNG in screenshot-inner.png")
    build("44", "Invalid or incomplete PNG in screenshot-inner.png")
    assert list(builds.iterdir()) == [prior] and (prior / "notes").read_text() == "keep"
    build("42", "screenshot-inner.png", True)
    assert (prior / "screenshot.png").read_bytes() == (prior / "screenshot-outer.png").read_bytes()
    assert (prior / "screenshot-inner.png").read_bytes() == screenshot(2853, 2007)
    [backup] = builds.glob("1-previous*")
    assert (backup / "notes").read_text() == "keep"
    build("43", "screenshot.png", True)
    assert sorted(p.name for p in (builds / "2").iterdir()) == ["screenshot.png"]
    print("Duo dimensions, truncated and corrupt PNGs, previous results and single-panel compatibility passed.")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--mock"]:
        github(sys.argv[2:])
    else:
        default = Path(__file__).resolve().parents[1] / "target/debug/sb"
        args = [arg for arg in sys.argv[1:] if arg != "--upgrades"]
        cli = Path(args[0]) if args else default
        if os.name == "nt":
            cli = cli.with_suffix(".exe")
        with tempfile.TemporaryDirectory() as work:
            check(Path(work), cli.resolve(strict=True), "--upgrades" in sys.argv[1:])
