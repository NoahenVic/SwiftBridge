"""Runs the session workflow's tunnel tries against a stand-in for Cloudflare.

    python tests/tunnel_tries_check.py templates/sim.yml

The part of `sim.yml` that asks for the tunnel is taken out of the file and
run by bash, with `cloudflared`, `sleep` and `date` replaced by programs of
this check: the stand-in tunnel is refused a number of times and then opens,
and the clock only moves when the script sleeps, so twelve minutes of tries
take a second. Skipped where there is no bash.
"""
import os
import shutil
import subprocess
import sys
import tempfile

START = "            (\n              GIVE_UP="
END = "            ) &\n"

CLOUDFLARED = r"""#!/bin/bash
# Refused $REFUSALS times, then open.
count=$(cat "$FAKE/asked" 2> /dev/null || echo 0)
count=$(( count + 1 ))
echo "$count" > "$FAKE/asked"
if [ "$count" -le "$REFUSALS" ]; then
  echo "quick tunnel provisioning failed with status 429"
  exit 1
fi
echo "INF |  https://quiet-river-12.trycloudflare.com  |"
exec "$REAL_SLEEP" 5
"""

SLEEP = r"""#!/bin/bash
# A second of waiting for the tunnel's address is real, and short; a pause
# between tries only moves the clock.
if [ "$1" = "1" ]; then
  "$REAL_SLEEP" 0.05
fi
now=$(cat "$FAKE/clock")
echo $(( now + $1 )) > "$FAKE/clock"
echo "$1" >> "$FAKE/slept"
"""

DATE = r"""#!/bin/bash
cat "$FAKE/clock"
"""


def tries(workflow):
    text = open(workflow, encoding="utf-8").read().replace("\r\n", "\n")
    start = text.index(START)
    end = text.index(END, start) + len(END)
    # As a script of its own: in the foreground.
    return text[start:end].replace(END, "            )\n")


def check_tools(workflow):
    """Run the real installer branches without the network or Homebrew."""
    with open(workflow, encoding="utf-8") as file:
        text = file.read()
    start = text.index("            tunnel_binary()")
    download = text[start:text.index("            # Cloudflare", start)]
    start = text.index('            if [ "$SIM_NATIVE" = true ] && ! command -v ffmpeg')
    encoder = text[start:text.index('          ) > "$RUNNER_TEMP/tools.log"', start)]
    # A bad digest must never reach extraction or put the binary on PATH.
    # An installed tunnel should skip the download altogether.
    stubs = r"""
set -eu
export RUNNER_TEMP="$PWD"
uname() { echo arm64; }
cloudflared() { [[ "$installed" = true ]]; }
curl() { echo download >> seen; }
shasum() { read -r hash file; [[ "$hash" =~ ^[0-9a-f]{64}$ ]] || exit 3; return 1; }
tar() { echo extracted >> seen; exit 4; }
brew() { echo "$*" >> seen; }
installed=true
"""
    # Simulate the moment capture fails and the agent requests ffmpeg.
    request = r"""
SIM_NATIVE=true
command() { [[ "$*" != "-v ffmpeg" ]]; }
sleep() { echo waiting >> seen; touch "$RUNNER_TEMP/ffmpeg.request"; }
"""
    script = stubs + download + "\ninstalled=false\n" + download + request + encoder
    with tempfile.TemporaryDirectory() as folder:
        subprocess.run([shutil.which("bash"), "-c", script], cwd=folder, check=True, timeout=15)
        with open(os.path.join(folder, "seen")) as seen:
            assert seen.read().splitlines() == [
                "download", "install cloudflared", "waiting", "install ffmpeg"]
        assert os.path.isfile(os.path.join(folder, "tools.done"))


def posix(bash, path):
    """The path as bash writes it. On Windows that is `/c/x` for `C:/x`, and
    the colon would split `PATH`."""
    if os.name != "nt":
        return path
    asked = subprocess.run([bash, "-c", 'cygpath -u "$1"', "_", path],
                           capture_output=True, text=True)
    return asked.stdout.strip() or path.replace(os.sep, "/")


def run(script, refusals):
    bash = shutil.which("bash")
    folder = tempfile.mkdtemp(prefix="tunnel-check-")
    try:
        fake = os.path.join(folder, "fake")
        temp = os.path.join(folder, "temp")
        os.mkdir(fake)
        os.mkdir(temp)
        for name, body in (("cloudflared", CLOUDFLARED), ("sleep", SLEEP), ("date", DATE)):
            with open(os.path.join(fake, name), "w", newline="\n") as out:
                out.write(body)
            os.chmod(os.path.join(fake, name), 0o755)
        with open(os.path.join(fake, "clock"), "w", newline="\n") as out:
            out.write("1000\n")
        path = os.path.join(folder, "tries.sh")
        with open(path, "w", newline="\n") as out:
            # Nothing runs unless the stand-ins are the programs it would use.
            out.write('export PATH="$FAKE:$PATH"\n'
                      '[ "$(command -v cloudflared)" = "$FAKE/cloudflared" ] || exit 97\n'
                      '[ "$(command -v sleep)" = "$FAKE/sleep" ] || exit 97\n' + script)
        real = subprocess.run(
            [bash, "-c", "command -v sleep"], capture_output=True, text=True
        ).stdout.strip()
        env = dict(os.environ, FAKE=posix(bash, fake), RUNNER_TEMP=posix(bash, temp),
                   REFUSALS=str(refusals), REAL_SLEEP=real)
        done = subprocess.run([bash, posix(bash, path)], env=env,
                              capture_output=True, text=True, timeout=60)
        assert done.returncode != 97, "bash did not find the stand-in programs"

        def read(*parts):
            try:
                return open(os.path.join(*parts)).read().split()
            except OSError:
                return None

        pauses = [int(s) for s in read(fake, "slept") or [] if s != "1"]
        return {
            "said": done.stdout,
            "address": read(temp, "tunnel.url"),
            "failed": os.path.exists(os.path.join(temp, "tunnel.failed")),
            "asked": int(read(fake, "asked")[0]),
            "pauses": pauses,
            "waited": int(read(fake, "clock")[0]) - 1000,
        }
    finally:
        shutil.rmtree(folder, ignore_errors=True)


def main():
    if not shutil.which("bash"):
        print("skipped: no bash here")
        return
    check_tools(sys.argv[1])
    script = tries(sys.argv[1])

    # Opens the first time: nothing to wait for.
    first = run(script, 0)
    assert first["address"] == ["https://quiet-river-12.trycloudflare.com"], first
    assert not first["failed"] and first["asked"] == 1 and first["pauses"] == [], first

    # Refused seven times, which the five tries of before did not outlast.
    late = run(script, 7)
    assert late["address"] == ["https://quiet-river-12.trycloudflare.com"], late
    assert not late["failed"] and late["asked"] == 8, late
    assert late["pauses"] == [15, 30, 45, 60, 60, 60, 60], late
    assert "attempt 7" in late["said"] and "trycloudflare" not in late["said"], late

    # Refused for good: the tries end by themselves inside twelve minutes,
    # and say so with the file the session waits for.
    never = run(script, 10_000)
    assert never["address"] is None and never["failed"], never
    assert 600 <= never["waited"] <= 720, never
    assert max(never["pauses"]) == 60, never

    print("the tunnel's tries: ok (%d tries in %d s when it never opens)"
          % (never["asked"], never["waited"]))


main()
