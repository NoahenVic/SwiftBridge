"""Exercise the actual CLI with two terminals, fake gh and file-only Git.
Run after cargo build --bin sb with python tests/launch_check.py.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time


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
    if call in ("secret delete", "run cancel"):
        return
    if call == "workflow run":
        stream_options = [arg for arg in args if arg.startswith("low_bandwidth=")]
        assert stream_options == (["low_bandwidth=true"] if label == "21" else [])
        if label == "reject":
            (base / "dispatching").touch()
            wait_for(base / "reject-now")
            sys.exit("dispatch rejected by stand-in")
        title = next(a.split("=", 1)[1] for a in args if a.startswith("request_id="))
        (base / label).write_text(title)
    elif call == "run list":
        print(json.dumps([dict(displayTitle=(base / label).read_text(),
                               number=1, databaseId=int(label),
                               url=f"https://github.com/test/demo/actions/runs/{label}")]))
    elif args[0] == "api" and args[1].endswith("/jobs"):
        if label == "31":
            step = dict(name="Keep session open", status="in_progress", number=19)
            print(json.dumps(dict(jobs=[dict(id=123, status="in_progress", steps=[step])])))
            return
        (base / f"watching-{label}").touch()
        wait_for(base / f"finish-{label}")
        print(json.dumps(dict(jobs=[dict(id=123, status="completed", conclusion="cancelled")])))
    elif args[0] == "api" and args[1].endswith("/annotations"):
        print(json.dumps([dict(message="not acquired by Runner")] if label == "11" else []))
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
    else:
        sys.exit(f"unexpected gh command {call}")


def check(base, sb):
    bin_dir = base / "bin"
    bin_dir.mkdir()
    # Windows Command::new needs a native executable. The shim just forwards
    # to the same Python test on each platform.
    shim = bin_dir / ("gh.exe" if os.name == "nt" else "gh")
    subprocess.run(["rustc", "-o", str(shim), "-"], check=True, text=True, input="""
        fn main() {
            let code = std::process::Command::new(std::env::var_os("MOCK_PYTHON").unwrap())
                .arg(std::env::var_os("MOCK_SCRIPT").unwrap()).arg("--mock")
                .args(std::env::args_os().skip(1)).status().unwrap().code();
            std::process::exit(code.unwrap_or(1));
        }
    """)
    app = base / "app"
    app.mkdir()
    (app / "swiftbridge.toml").write_text("[app]\nname = 'Demo'\n")
    env = dict(os.environ, MOCK_PYTHON=sys.executable, MOCK_SCRIPT=str(Path(__file__).resolve()),
               MOCK_HOME=str(base), SWIFTBRIDGE_HOME=str(base / "settings"),
               GIT_ALLOW_PROTOCOL="file", GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_GLOBAL=os.devnull, NO_COLOR="1")
    env.pop("GH_TOKEN", None)
    env.pop("GITHUB_TOKEN", None)
    env["PATH"] = os.pathsep.join([str(bin_dir), str(Path(shutil.which("git")).parent)])
    assert Path(shutil.which("gh", path=env["PATH"])).samefile(shim)

    def git(*args):
        subprocess.run(["git", *args], cwd=app, env=env, check=True)

    git("init", "-q", "-b", "main")
    git("config", "user.name", "Test")
    git("config", "user.email", "test@example.invalid")
    git("init", "-q", "--bare", ".git/destination.git")
    git("remote", "add", "origin", "https://github.com/test/demo.git")
    git("remote", "set-url", "--push", "origin", ".git/destination.git")

    def start(label, *args):
        return subprocess.Popen([sb, "sim", *args], cwd=app, env=dict(env, MOCK_RUN=label),
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                                encoding="utf-8", errors="replace")

    def finish(process, expected, success=False):
        output = process.communicate(timeout=40)[0]
        assert (process.returncode == 0) == success and expected in output, output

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


if __name__ == "__main__":
    if sys.argv[1:2] == ["--mock"]:
        github(sys.argv[2:])
    else:
        default = Path(__file__).resolve().parents[1] / "target/debug/sb"
        cli = Path(sys.argv[1]) if len(sys.argv) > 1 else default
        if os.name == "nt":
            cli = cli.with_suffix(".exe")
        with tempfile.TemporaryDirectory() as work:
            check(Path(work), cli.resolve(strict=True))
