"""Simulator inventory, boot and window selection for SwiftBridge's Mac jobs."""
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import time


class SimulatorError(RuntimeError):
    """The runner or the simulator failed, independent of the app's code."""


class DeviceLost(SimulatorError):
    """A readable inventory shows that the selected simulator is gone or stopped."""


def deadline_wait(args, timeout, cancelled, **kwargs):
    """Include process startup in the wait budget. A busy runner can
    spend seconds just starting xcrun. Always reap our own child."""
    from concurrent.futures import CancelledError

    deadline = time.monotonic() + timeout
    with subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          text=True, errors="replace", **kwargs) as process:
        while cancelled is None or not cancelled.is_set():
            remaining = deadline - time.monotonic()
            if remaining <= 0 and process.poll() is None:
                break
            try:
                # Only the boot alongside compilation needs cancellation polls.
                interval = remaining if cancelled is None else min(remaining, 1)
                if remaining <= 0:
                    interval = None  # The child exited while we were being scheduled.
                out, err = process.communicate(timeout=interval)
                return subprocess.CompletedProcess(args, process.returncode, out, err)
            except subprocess.TimeoutExpired:
                if cancelled is None:
                    break
        process.kill()
        process.communicate()
        if cancelled is not None and cancelled.is_set():
            raise CancelledError()
        raise subprocess.TimeoutExpired(args, timeout)


def command(args, timeout, *, cancelled=None, include_spawn=False, report=False, **kwargs):
    try:
        if cancelled is None and not include_spawn:
            result = subprocess.run(args, text=True, errors="replace", capture_output=True,
                                    timeout=timeout, **kwargs)
        else:
            result = deadline_wait(args, timeout, cancelled, **kwargs)
    except subprocess.TimeoutExpired as exc:
        raise SimulatorError(f"{' '.join(args[:3])} timed out after {timeout} seconds") from exc
    except OSError as exc:
        raise SimulatorError(f"could not start {args[0]}: {exc}") from exc
    if report and result.stdout:
        print(result.stdout.strip(), flush=True)
    if result.returncode:
        reason = (result.stderr or result.stdout).strip().splitlines()
        raise SimulatorError(f"{' '.join(args[:3])} failed: {reason[-1][:300] if reason else result.returncode}")
    return result.stdout.strip()


def inventory(timeout=60, *, verifying=False):
    try:
        data = json.loads(command(["xcrun", "simctl", "list", "-j"], timeout, include_spawn=verifying))
    except ValueError as exc:
        raise SimulatorError("simctl returned an unreadable device list") from exc
    if not (isinstance(data, dict) and isinstance(data.get("runtimes"), list)
            and isinstance(data.get("devices"), dict)):
        raise SimulatorError("simctl returned an incomplete device list")
    # Discovery can skip incomplete records. A check for a particular UDID
    # needs a complete list before concluding that it disappeared.
    if verifying:
        def complete(entry, key):
            return (isinstance(entry, dict) and isinstance(entry.get(key), str) and entry[key]
                    and isinstance(entry.get("isAvailable"), bool))

        if not all(complete(r, "identifier") for r in data["runtimes"]) or not all(
                isinstance(group, list) and all(complete(d, "udid") for d in group)
                for group in data["devices"].values()):
            raise SimulatorError("simctl returned incomplete simulator records")
    return available(data)


def available(data):
    """Match devices to installed iOS runtimes, newest first."""
    runtimes = {}
    for entry in data.get("runtimes", []):
        key = entry.get("identifier", "")
        # Some Xcode images have a separate iOS runtime for a particular
        # model, e.g. iOS-27-2-iPhone19-4. Keep its full key for the device
        # lookup but only the OS version for sorting and reporting.
        match = re.fullmatch(r"com\.apple\.CoreSimulator\.SimRuntime\.iOS-([0-9]+(?:-[0-9]+)*)(?:-iPhone[0-9]+-[0-9]+)?", key)
        if match and entry.get("isAvailable"):
            runtimes[key] = tuple(map(int, match[1].split("-")))
    if not runtimes:
        raise DeviceLost("no available iOS runtime. Check 'xcrun simctl list runtimes' on the Mac or retry on a fresh runner.")
    devices = []
    for key in sorted(runtimes, key=runtimes.get, reverse=True):
        for device in data.get("devices", {}).get(key, []):
            if device.get("isAvailable"):
                devices.append((device, "iOS " + ".".join(map(str, runtimes[key]))))
    if not devices:
        raise DeviceLost("no simulators are available for the installed iOS runtimes. Retry on a fresh runner.")
    return devices


def select(devices, want):
    if want:
        # Inventory is newest first. Return the original record so Xcode's
        # spelling survives in SIM_NAME, the device picker and build metadata.
        requested = want.lower()
        for device, runtime in devices:
            if device["name"].lower() == requested:
                return device, runtime
        if requested == "iphone duo":
            raise SimulatorError("iPhone Duo is unavailable. Use an xcode-27 runner with the iOS 27.1 or later simulator.")
        print("Requested simulator unavailable. Choosing another iPhone.")
    phones = [pair for pair in devices if pair[0]["name"].startswith("iPhone")]
    pros = [pair for pair in phones if re.fullmatch(r"iPhone [0-9]+ Pro", pair[0]["name"])]
    if pros:
        latest = [pair for pair in pros if pair[1] == pros[0][1]]
        return max(latest, key=lambda pair: int(pair[0]["name"].split()[1]))
    if phones:
        return phones[0]
    raise SimulatorError("no iPhone simulator is available on this runner.")


def export(**fields):
    with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as file:
        for key, value in fields.items():
            if not value.isprintable():
                raise SimulatorError(f"invalid {key} on the runner")
            print(f"{key}={value}", file=file)


def fast_device(devices, want):
    """Keep the one-off profile strict even if the runner inventory changes."""
    name = "iPhone 17 Pro"
    if want and want.lower() != name.lower():
        raise SimulatorError(f"fast mode requires {name}. Omit --fast to choose another device.")
    for device, runtime in devices:
        if device["name"] == name and runtime == "iOS 26.5":
            return device, runtime
    raise SimulatorError(f"{name} with iOS 26.5 is unavailable. Omit --fast to use your configured runner.")


def pick():
    fast = os.environ.get("SIM_FAST") == "true"
    if fast and not os.environ.get("SIM_XCODE", "").startswith("Xcode-26."):
        raise SimulatorError("fast mode needs Xcode 26 on macos-26. Omit --fast to use your configured runner.")
    devices = inventory()
    choose = fast_device if fast else select
    device, runtime = choose(devices, os.environ.get("DEVICE", ""))
    names = list(dict.fromkeys(d["name"] for d, _ in devices))
    (Path(os.environ["RUNNER_TEMP"]) / "simulators.json").write_text(json.dumps(names), encoding="utf-8")
    export(SIM_UDID=device["udid"], SIM_NAME=device["name"], SIM_RUNTIME=runtime)
    print(f"Using {device['name']} ({runtime})")


def check_device(udid, *, booted=True, timeout=45):
    for device, runtime in inventory(timeout=timeout, verifying=True):
        if device["udid"] == udid:
            if booted and device.get("state") in ("Shutdown", "Shutting Down"):
                raise DeviceLost(f"{runtime} simulator stopped. Start a new session on a fresh runner.")
            if booted and device.get("state") != "Booted":
                raise SimulatorError(f"{runtime} simulator has not reported a booted state")
            return
    raise DeviceLost("the selected simulator or its runtime disappeared. Retry on a fresh runner.")


def verify_device(udid):
    """Only stop after two readings agree. A busy Mac can still run the next command."""
    for attempt in range(2):
        try:
            check_device(udid, timeout=5)
            return
        except DeviceLost:
            if attempt:
                raise
            time.sleep(2)
        except SimulatorError as error:
            print(f"Could not verify simulator state ({error}). Continuing.", file=sys.stderr)
            return


def wait_for_boot(udid, cancelled=None):
    # Pick already verified the runtime. Avoid listing the entire inventory
    # while the device is starting, when CoreSimulator can be very busy.
    print("Waiting up to 180 seconds for the simulator to finish booting.", flush=True)
    began = time.monotonic()
    try:
        options = {"cancelled": cancelled} if cancelled is not None else {}
        if os.environ.get("SIM_FAST") == "true":
            # A saturated runner can spend seconds just spawning xcrun.
            options["include_spawn"] = True
        output = command(["xcrun", "simctl", "bootstatus", udid, "-b"], 180, **options)
    except SimulatorError as error:
        try:
            check_device(udid, booted=False)
        except SimulatorError as reason:
            raise SimulatorError(f"{error}. {reason}") from error
        raise SimulatorError(f"{error}. Retry on a fresh runner.") from error
    return round((time.monotonic() - began) * 1000), output


def boot(udid, cancelled=None):
    elapsed, _ = wait_for_boot(udid, cancelled)
    print("Simulator is ready.", flush=True)
    return elapsed


def finished_boot(output):
    """Only trust an explicit successful terminal report from this bootstatus.
    A zero exit on its own can also mean that data migration failed."""
    lines = [line.strip() for line in output.splitlines() if line.strip()]
    return (len(lines) >= 2 and lines[-1] == "Finished"
            and re.search(r"\bStatus=4294967295,\s*isTerminal=YES\b", lines[-2]) is not None)


def build_command(project, scheme, udid, jobs=None, wait=120):
    """Keep the live session's first build and subsequent edits incremental."""
    return [
        "xcodebuild", "-project", str(project), "-scheme", scheme,
        "-configuration", "Debug", "-destination", f"id={udid}",
        "-destination-timeout", str(wait), "-derivedDataPath", "build",
        *(["-jobs", str(jobs)] if jobs else []),
        "-quiet", "CODE_SIGNING_ALLOWED=NO", "COMPILER_INDEX_STORE_ENABLE=NO", "build",
    ]


def run_build(command, booting):
    """Keep xcodebuild's output attached to the job. A failed boot must
    also end a build stuck waiting for that device to become available."""
    if booting is None:
        return subprocess.run(command).returncode
    with subprocess.Popen(command) as process:
        while not booting.done():
            try:
                return process.wait(timeout=1)
            except subprocess.TimeoutExpired:
                pass
        if booting.exception() is not None and process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
            booting.result()  # Raise the simulator error, not the signal.
        return process.wait()


def finish_helper():
    """Spend up to 20 seconds of the window step's existing wait here.
    A small Mac can finish a cold swiftc build quickly before CoreSimulator
    starts competing for the same resources. Never delay a cache hit."""
    if os.environ.get("SIM_HELPER") != "cold":
        return
    done = Path(os.environ["RUNNER_TEMP"]) / "helper.done"
    waited = 0
    while waited < 20 and not done.is_file():
        time.sleep(1)
        waited += 1
    if waited:
        export(SIM_HELPER_WAIT_S=str(waited))
        print(f"Waited {waited} s for the window helper before boot.", flush=True)


def scheme_product(apps, settings, previous=None):
    """Resolve ambiguous bundles by target and verify the actual built plist."""
    import plistlib
    from xml.parsers.expat import ExpatError

    try:
        products = [t["buildSettings"] for t in json.loads(settings)]
        products = [s for s in products if s.get("PRODUCT_TYPE") == "com.apple.product-type.application"]
    except (ValueError, TypeError, KeyError, AttributeError):
        raise SimulatorError("Could not read the app target from Xcode's build settings.") from None
    if len(products) > 1 and previous:
        products = [s for s in products if s.get("PRODUCT_BUNDLE_IDENTIFIER") == previous]
    if len(products) != 1:
        raise SimulatorError("Check that the selected scheme builds exactly one iOS app.")
    expected = products[0].get("PRODUCT_BUNDLE_IDENTIFIER")
    name = products[0].get("WRAPPER_NAME")
    matches = [app for app in apps if Path(app).name == name]
    if len(matches) != 1 or not isinstance(expected, str) or not expected or not expected.isprintable():
        raise SimulatorError("The app produced by the selected scheme is missing. Check its product name.")
    try:
        with (Path(matches[0]) / "Info.plist").open("rb") as file:
            bundle = plistlib.load(file)["CFBundleIdentifier"]
    except (OSError, ValueError, TypeError, KeyError, plistlib.InvalidFileException, ExpatError):
        raise SimulatorError("Could not read the app's bundle identifier.") from None
    if bundle != expected:
        raise SimulatorError("The built app does not match the selected scheme's bundle identifier.")
    return matches[0], bundle


def product_path(configuration, sdk, project=None):
    folder = Path("build/Build/Products") / f"{configuration}-{sdk}"
    apps = [app for app in folder.glob("*.app") if app.is_dir()]
    if not apps:
        raise SimulatorError("the build produced no .app bundle")
    if len(apps) == 1:
        return apps[0]
    if not project:
        projects = sorted(Path(".").glob("*.xcodeproj"))
        if not projects:
            raise SimulatorError("no Xcode project found in the repository root")
        project = str(projects[0])
    target = "generic/platform=iOS" if sdk == "iphoneos" else "id=" + os.environ["SIM_UDID"]
    query = ["xcodebuild", "-project", project, "-scheme", os.environ["SCHEME"],
             "-configuration", configuration, "-destination", target,
             "-derivedDataPath", "build", "-showBuildSettings", "-json"]
    try:
        settings = command(query, 120)
    except SimulatorError:
        raise SimulatorError("Xcode could not list the products of the selected scheme.") from None
    return scheme_product(apps, settings)[0]


def initial_product():
    """Read an unambiguous product while Python and the build files are warm."""
    import plistlib
    from xml.parsers.expat import ExpatError

    folder = Path("build/Build/Products/Debug-iphonesimulator")
    try:
        apps = [path for path in folder.glob("*.app") if path.is_dir()]
        if len(apps) != 1:
            return
        app = apps[0]
        with (app / "Info.plist").open("rb") as file:
            info = plistlib.load(file)
        bundle = info.get("CFBundleIdentifier") if isinstance(info, dict) else None
    except (OSError, ValueError, TypeError, plistlib.InvalidFileException, ExpatError):
        # Older project formats still have the workflow's PlistBuddy path.
        return
    if isinstance(bundle, str) and bundle and bundle.isprintable() and str(app).isprintable():
        export(SIM_INITIAL_APP=app.as_posix(), SIM_INITIAL_BUNDLE=bundle)


def compile_session():
    """On small Macs even one build job competing with a cold boot can
    stall for minutes. Reserve parallel startup for larger runners.
    Never launch a second boot or reset the bootstatus deadline."""
    from concurrent.futures import ThreadPoolExecutor
    from threading import Event

    projects = sorted(Path(".").glob("*.xcodeproj"))
    if not projects:
        raise SimulatorError("no Xcode project found in the repository root")
    udid = os.environ["SIM_UDID"]
    cores = os.cpu_count() or 0
    jobs = min(8, cores - 2) if cores >= 5 else None
    command = build_command(projects[0], os.environ["SCHEME"], udid, jobs)
    with ThreadPoolExecutor(max_workers=1) as worker:
        cancelled = Event()
        booting = worker.submit(boot, udid, cancelled) if jobs else None
        # On a small Fast runner use otherwise idle preparation time. Keep
        # Xcode compilation and the CPU-heavy cold boot strictly separated.
        display = None
        if not jobs and os.environ.get("SIM_FAST") == "true" and display_helper():
            display = worker.submit(prepare_before_boot, udid)
        print(f"Compiling on {cores} cores, simulator boot "
              f"{'in parallel' if booting else 'after compilation'}.", flush=True)
        began = time.monotonic()
        try:
            status = run_build(command, booting)
        except OSError as error:
            cancelled.set()
            raise SimulatorError(f"could not start xcodebuild: {error}") from error
        elapsed = round((time.monotonic() - began) * 1000)
        print(f"App compilation took {elapsed} ms.", flush=True)
        if status:
            # Keep xcodebuild's own diagnostics and exit code.
            cancelled.set()
            raise SystemExit(status)
        export(SIM_COMPILE_MS=str(elapsed))
        initial_product()
        if booting:
            milliseconds = booting.result()
            export(SIM_BOOTED=udid, SIM_BOOT_MS=str(milliseconds))
            print(f"Parallel simulator boot took {milliseconds} ms.", flush=True)
        else:
            finish_helper()
            if display:
                display.result()
            else:
                prepare_before_boot(udid)


def session_boot():
    udid = os.environ["SIM_UDID"]
    confirmed = False
    if os.environ.get("SIM_BOOTED") == udid:
        print("The simulator finished booting alongside the build.")
    else:
        if os.environ.get("SIM_FAST") == "true":
            # There is no intervening compile on this path. The exact UDID's
            # final bootstatus is fresher than a second full inventory.
            milliseconds, output = wait_for_boot(udid)
            confirmed = finished_boot(output)
        else:
            milliseconds = boot(udid)
        export(SIM_BOOT_MS=str(milliseconds))
        print(f"Simulator boot took {milliseconds} ms.", flush=True)
    if confirmed:
        export(SIM_DEVICE_CHECK_MS="0", SIM_BOOT_CONFIRMED="true")
        print("Boot completion confirmed by bootstatus for the selected device.", flush=True)
        return
    # Keep the pre-install check in this process. Starting a new step
    # immediately after a cold boot can take a minute on a small Mac.
    began = time.monotonic()
    verify_device(udid)
    elapsed = round((time.monotonic() - began) * 1000)
    export(SIM_DEVICE_CHECK_MS=str(elapsed))
    print(f"Simulator state check took {elapsed} ms.", flush=True)


def host(developer, udid):
    """Use only the applications belonging to the selected Xcode."""
    developer = Path(developer).resolve()
    if developer.suffix == ".app":
        developer = developer / "Contents" / "Developer"
    for folder in (developer.parent, developer):
        hub = folder / "Applications" / "DeviceHub.app"
        if hub.is_dir():
            return "hub", ["open", "-a", str(hub), f"devices://device/open?id={udid}"]
    legacy = developer / "Applications" / "Simulator.app"
    if legacy.is_dir():
        return "simulator", ["open", "-a", str(legacy), "--args", "-CurrentDeviceUDID", udid]
    raise SimulatorError("this Xcode has neither Device Hub nor Simulator.app")


def selected_host(udid):
    developer = os.environ.get("DEVELOPER_DIR") or command(["xcode-select", "-p"], 10)
    return host(developer, udid)


def prepare_display(helper):
    command([helper, "check"], 15, report=True)
    # A small display, the Dock or a crash dialog can cover part of the
    # device. Keep these changes best effort on the disposable Mac.
    for args in ([helper, "display", "1600", "1200"],
                 ["defaults", "write", "com.apple.dock", "autohide", "-bool", "true"],
                 ["defaults", "write", "com.apple.CrashReporter", "DialogType", "none"],
                 ["killall", "Dock"]):
        try:
            command(args, 15 if args[0] == helper else 5)
        except SimulatorError as error:
            print(f"Leaving the runner's display settings unchanged ({error}).")


def display_helper():
    if os.environ.get("SIM_NATIVE") != "true" or os.environ.get("SIM_RUNNER_ENVIRONMENT") != "github-hosted":
        return
    folder = Path(os.environ["RUNNER_TEMP"])
    helper = folder / "sim_screen"
    if (folder / "helper.done").is_file() and os.access(helper, os.X_OK):
        return str(helper)


def prepare_before_boot(udid):
    """Prepare a small hosted Mac's display without opening the simulator."""
    helper = display_helper()
    if not helper:
        return
    began = time.monotonic()
    try:
        prepare_display(helper)
    except SimulatorError as error:
        print(f"Will retry display setup after launch ({error}).")
        return
    elapsed = round((time.monotonic() - began) * 1000)
    export(SIM_DISPLAY_READY=udid, SIM_DISPLAY_PREP_MS=str(elapsed))
    print(f"Prepared the display before boot in {elapsed} ms.", flush=True)


def preopen_window(helper, udid):
    """Request the window during installation. Check it after the app launches."""
    fast = os.environ.get("SIM_FAST") == "true"
    if os.environ.get("SIM_BOOTED") != udid or (os.cpu_count() or 0) < 5:
        return
    began = time.monotonic()
    kind, launch = selected_host(udid)
    if kind != "hub" and not fast:
        return
    prepare_display(helper)
    command(launch, 15)
    elapsed = round((time.monotonic() - began) * 1000)
    export(SIM_WINDOW_REQUESTED=udid, SIM_WINDOW_PREP_MS=str(elapsed))
    print(f"Requested the {kind} window during installation ({elapsed} ms).")


def fit_simulator(helper, env):
    """Only Simulator.app uses these zoom shortcuts. Device Hub fits itself."""
    command([helper, "serve"], 5, input="key 19 cmd\n", env=env)
    time.sleep(2)
    bounds = command([helper, "window"], 5, env=env)
    _, x, y, w, h, across, down = map(int, bounds.split())
    if x < 0 or y < 0 or x + w > across or y + h > down:
        command([helper, "serve"], 5, input="key 21 cmd\n", env=env)
        time.sleep(2)
        bounds = command([helper, "window"], 5, env=env)
    return bounds


def session_window(helper, udid):
    if os.environ.get("SIM_WINDOW_REQUESTED") == udid:
        kind, _ = selected_host(udid)
        env = dict(os.environ, SCREEN_HOST=kind)
        try:
            bounds = command([helper, "window"], 5, env=env)
            if kind == "simulator":
                bounds = fit_simulator(helper, env)
        except SimulatorError:
            print("The window is not ready yet. Opening it after launch.")
        else:
            export(SCREEN_HOST=kind)
            print(f"Using {'Device Hub' if kind == 'hub' else 'Simulator.app'} ({bounds})")
            return
    if os.environ.get("SIM_DISPLAY_READY") != udid:
        prepare_display(helper)
    window(helper, udid)


def window(helper, udid):
    kind, launch = selected_host(udid)
    env = dict(os.environ, SCREEN_HOST=kind)
    # Device Hub only opens the device's compact window after boot completes.
    command(launch, 15)
    # When even a short inventory check ran out of time, spawning the
    # window probe can take longer than five seconds. Give Device Hub the
    # same budget as Simulator.app before falling back to a second build.
    check_ms = os.environ.get("SIM_DEVICE_CHECK_MS", "")
    busy = kind == "hub" and bool(re.fullmatch(r"[0-9]{1,9}", check_ms)) and int(check_ms) >= 5000
    deadline = time.monotonic() + (45 if kind == "hub" and not busy else 90)
    last_error = None
    while time.monotonic() < deadline:
        try:
            bounds = command([helper, "window"], 15 if busy else 5, env=env)
        except SimulatorError as error:
            last_error = error
            time.sleep(1)
            continue
        if kind == "simulator":
            bounds = fit_simulator(helper, env)
        print(f"Using {'Device Hub' if kind == 'hub' else 'Simulator.app'} ({bounds})")
        export(SCREEN_HOST=kind)
        return
    detail = f" ({last_error})" if last_error else ""
    raise SimulatorError(f"no matching device window appeared before the timeout{detail}")


def alive(pid):
    """The simulator runs each app as a process on the host Mac."""
    if os.name != "posix":
        return False
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except OSError:
        return True
    return True


def duo_shot(helper, udid, bundle, folder, name, port, size):
    """Wait for a live panel, then bring the selected app forward on it."""
    pose = "Closed" if name == "outer" else "Open"
    command([helper, "pose", pose], 20, env=dict(os.environ, SCREEN_HOST="hub"))
    target = folder / f"screenshot-{name}.png"
    pending = folder / f".pending-{name}.png"
    deadline = time.monotonic() + 45
    launched = False
    pid = None
    reason = "no picture"
    while time.monotonic() < deadline:
        try:
            pending.unlink(missing_ok=True)
            command(["xcrun", "simctl", "io", udid, "screenshot", f"--display={port}", str(pending)], 12)
            with pending.open("rb") as file:
                header = file.read(24)
            if len(header) != 24 or not header.startswith(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"):
                raise SimulatorError("invalid PNG")
            width, height = struct.unpack(">II", header[16:24])
            if (min(width, height), max(width, height)) != size:
                raise SimulatorError(f"expected {size[0]} × {size[1]} or landscape, got {width} × {height}")
            # simctl succeeds even on a powered-off display. Check pixels
            # before and after foregrounding the app, including in landscape.
            command([helper, "lit", str(pending)], 8)
        except (OSError, SimulatorError) as error:
            reason = str(error)
            time.sleep(1)
            continue
        if not launched:
            output = command(["xcrun", "simctl", "launch", udid, bundle], 20)
            # Only trust the selected bundle's launch reply. Older output
            # formats can lack a PID and retain the existing pixel check.
            found = re.fullmatch(re.escape(bundle) + r":\s*([1-9]\d{0,8})", output or "")
            pid = int(found[1]) if found else None
            launched = True
            time.sleep(2)
            continue
        if pid is not None and not alive(pid):
            pending.unlink(missing_ok=True)
            raise SimulatorError(f"the app exited before the iPhone Duo {name} capture. Check the app log.")
        pending.replace(target)
        print(f"Captured {name} display ({width} × {height})", flush=True)
        return target
    raise SimulatorError(f"no usable iPhone Duo {name} screenshot ({reason})")


def screenshot(helper, udid, folder):
    duo = os.environ.get("SIM_NAME") == "iPhone Duo"
    both = os.environ.get("BOTH_DISPLAYS") == "true"
    if both and not duo:
        raise SimulatorError("two displays require iPhone Duo")
    verify_device(udid)
    if not both:
        # Older runtimes reject port arguments, Duo requires one.
        port = ["--display=1"] if duo else []
        command(["xcrun", "simctl", "io", udid, "screenshot", *port, str(folder / "screenshot.png")], 90)
        return
    bundle = os.environ["APP_BUNDLE_ID"]
    window(helper, udid)
    outer = duo_shot(helper, udid, bundle, folder, "outer", 1, (1398, 2034))
    shutil.copyfile(outer, folder / "screenshot.png")
    verify_device(udid)
    duo_shot(helper, udid, bundle, folder, "inner", 3, (2007, 2853))


def main(action):
    if action == "pick":
        pick()
    elif action == "product":
        path = product_path(*sys.argv[2:])
        if not path.as_posix().isprintable():
            raise SimulatorError("invalid app product path")
        print(path.as_posix())
    elif action == "boot":
        boot(os.environ["SIM_UDID"])
    elif action == "check-device":
        verify_device(os.environ["SIM_UDID"])
    elif action == "compile-session":
        compile_session()
    elif action == "session-boot":
        session_boot()
    elif action == "preopen-window":
        preopen_window(sys.argv[2], os.environ["SIM_UDID"])
    elif action == "session-window":
        session_window(sys.argv[2], os.environ["SIM_UDID"])
    elif action == "status-bar":
        try:
            command(["xcrun", "simctl", "status_bar", os.environ["SIM_UDID"], "override",
                     "--time", "9:41", "--batteryState", "charged", "--batteryLevel", "100"], 20)
        except SimulatorError as error:
            print(f"Leaving the status bar unchanged ({error}).")
    elif action == "window":
        window(sys.argv[2], os.environ["SIM_UDID"])
    elif action == "screenshot":
        screenshot(sys.argv[2], os.environ["SIM_UDID"], Path("out"))
    else:
        raise SimulatorError(f"unknown command {action}")


if __name__ == "__main__":
    try:
        main(sys.argv[1])
    except SimulatorError as error:
        if sys.argv[1] in ("window", "session-window"):
            print(f"Cannot use the device window ({error}). Trying WebDriverAgent.", file=sys.stderr)
        elif sys.argv[1] == "preopen-window":
            print(f"Cannot open the window early ({error}). Will retry after launch.", file=sys.stderr)
        else:
            print(f"error: Simulator on the Mac: {error}", file=sys.stderr)
        sys.exit(1)
