"""Offline checks for the simulator steps shared by builds and live sessions."""
import json
import os
import plistlib
import queue
import struct
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "templates"))
import sim_runtime as runtime
import rotation_check

IOS = "com.apple.CoreSimulator.SimRuntime.iOS-"


def device(name, udid="ABC", state="Booted", available=True):
    return {"name": name, "udid": udid, "state": state, "isAvailable": available}


class RotationTests(unittest.TestCase):
    @staticmethod
    def grid(width, height, marker, color=(255, 0, 0)):
        pixels = bytearray()
        for y in range(40):
            for x in range(40):
                inside = (20 - width // 2 <= x < 20 + width // 2 and
                          20 - height // 2 <= y < 20 + height // 2)
                if 17 <= x < 23 and 12 <= y < 14:
                    pixels.extend(marker)
                else:
                    pixels.extend(color if inside else (0, 0, 0))
        return pixels

    def test_fixed_duo_window_and_resized_ipad_need_the_real_app_orientation(self):
        portrait, landscape = (255, 255, 0), (0, 255, 255)
        read = rotation_check.demo_state
        self.assertEqual(read(self.grid(18, 30, portrait), 536, 778), ("portrait", 0))
        self.assertEqual(read(self.grid(34, 16, landscape), 536, 778), ("landscape", 0))
        self.assertIsNone(read(self.grid(34, 16, portrait), 536, 778))
        self.assertIsNone(read(self.grid(34, 30, portrait), 692, 624))
        self.assertEqual(read(self.grid(34, 30, landscape, (0, 200, 80)), 692, 624), ("landscape", 1))
        self.assertIsNone(read(self.grid(34, 16, (0, 0, 0)), 536, 778))

    def test_first_correct_delta_frame_beats_the_next_keyframe(self):
        def encoded(key, stamp):
            return 0x82, bytes([key]) + stamp.to_bytes(8, "big") + b"frame"
        stream = iter([(0x81, b'{"codec":"avc1.42001f","first":1}'), encoded(1, 21),
                       (0x89, b""), encoded(0, 42), encoded(1, 63)])
        packets = rotation_check.packets(lambda: next(stream))
        def picture(_):
            (received, stamp, key, _), _ = next(packets)
            return received, stamp, key, ("portrait" if stamp < 42 else "landscape", 0)
        result = rotation_check.wait_for(picture, 0, "landscape", 0)
        self.assertEqual(result[1:], (42, False))
        self.assertEqual(next(packets)[0][1], 63)

    def test_continuous_reader_keeps_arrival_order_and_accepts_a_new_size(self):
        # Substitute a byte-for-byte pipe for ffmpeg, keeping both reader
        # threads and the actual packet/frame association in this check.
        original = subprocess.Popen
        stream = queue.Queue()
        def packet():
            return stream.get(timeout=5)
        packet.stop = lambda: stream.put((0x88, b""))

        def start_decoder(*args, **kwargs):
            return original([sys.executable, "-Bu", "-c",
                "import sys\nwhile True:\n"
                "    block = sys.stdin.buffer.read(4800)\n"
                "    if not block: break\n"
                "    sys.stdout.buffer.write(block)\n"], **kwargs)

        def announce(width, height):
            data = {"codec": "avc1.42001f", "width": width, "height": height}
            stream.put((0x81, json.dumps(data).encode()))

        def send(key, stamp, grid):
            stream.put((0x82, bytes([key]) + stamp.to_bytes(8, "big") + grid))

        with patch.object(rotation_check.subprocess, "Popen", side_effect=start_decoder) as opened, \
                rotation_check.watch(packet) as picture:
            announce(536, 778)
            send(1, 21, self.grid(18, 30, (255, 255, 0)))
            send(0, 42, self.grid(34, 16, (0, 255, 255)))
            announce(692, 624)
            send(1, 63, self.grid(34, 30, (0, 255, 255), (0, 200, 80)))
            rows = [picture(time.monotonic() + 5)[1:] for _ in range(3)]
            self.assertEqual(rows, [(21, True, ("portrait", 0)), (42, False, ("landscape", 0)),
                                    (63, True, ("landscape", 1))])
            opened.assert_called_once()

    def test_each_turn_is_followed_by_one_tap_even_if_the_mac_is_slow(self):
        now = [0]
        pose, color = ["portrait"], [0]
        taps = []

        def request(path, at=None):
            if path.startswith("frame-time"):
                return {"encode_us": 2000, "queue_us": 200}
            self.assertEqual(path, "tap")
            taps.append(at)
            if isinstance(at, str):
                pose[0] = "landscape" if pose[0] == "portrait" else "portrait"
            else:
                color[0] = 1 - color[0]
            now[0] += .08

        def picture(_):
            now[0] += .04
            return now[0], int(now[0] * 1_000_000), False, (pose[0], color[0])

        with patch.object(rotation_check.time, "monotonic", side_effect=lambda: now[0]), \
                patch("builtins.print"):
            results = rotation_check.turns(picture, request, str, "Demo")
        self.assertEqual(taps[::2], ["left", "right", "right", "left"])
        self.assertEqual(taps[1::2], [{"x": .5, "y": .5}] * 4)
        self.assertEqual([result["mac_packet_ms"] for result in results], [120] * 4)


class RuntimeTests(unittest.TestCase):
    def test_device_specific_duo_runtime_is_found_without_changing_the_os_version(self):
        names = [IOS + "27-1", IOS + "27-2-iPhone19-4", IOS + "27-3-unavailable"]
        data = {"runtimes": [{"identifier": key, "isAvailable": True} for key in names],
                "devices": {key: [device("iPhone Duo", key)] for key in names}}
        self.assertEqual(runtime.select(runtime.available(data), "iPhone DUO"),
                         (device("iPhone Duo", names[1]), "iOS 27.2"))

    def test_single_screenshot_needs_no_screen_helper_or_port_on_older_devices(self):
        for model in ["iPad Pro 13-inch (M5)", "iPhone 17 Pro", "iPhone Duo"]:
            with patch.dict(os.environ, SIM_NAME=model, BOTH_DISPLAYS="false"), \
                    patch.object(runtime, "check_device") as check, \
                    patch.object(runtime, "command") as run:
                runtime.screenshot("unused", "ABC", Path("out"))
                check.assert_called_once_with("ABC", timeout=5)
                ports = ["--display=1"] if model == "iPhone Duo" else []
                run.assert_called_once_with(["xcrun", "simctl", "io", "ABC", "screenshot",
                                              *ports, str(Path("out/screenshot.png"))], 90)
        with patch.dict(os.environ, SIM_NAME="iPad", BOTH_DISPLAYS="true"):
            with self.assertRaisesRegex(runtime.SimulatorError, "require iPhone Duo"):
                runtime.screenshot("unused", "ABC", Path("out"))

    def test_duo_waits_for_each_lit_panel_and_keeps_the_default_outer_path(self):
        png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"
        outer = png + struct.pack(">II", 1398, 2034)
        inner = png + struct.pack(">II", 2853, 2007)
        shots = iter([outer, outer, outer, inner, inner, inner])
        events = []
        def fake(args, timeout, **kwargs):
            if args == ["xcrun", "simctl", "list", "-j"]:
                events.append("check")
                key = IOS + "27-3-iPhone19-4"
                return json.dumps({"runtimes": [{"identifier": key, "isAvailable": True}],
                                   "devices": {key: [device("iPhone Duo")]}})
            if args[:2] == ["helper", "pose"]:
                self.assertEqual(kwargs["env"]["SCREEN_HOST"], "hub")
                events.append(args[2])
            elif args[:2] == ["helper", "lit"]:
                if events[-1] == "--display=3" and events.count("--display=3") == 2:
                    raise runtime.SimulatorError("display is black")
            elif args[:5] == ["xcrun", "simctl", "io", "ABC", "screenshot"]:
                events.append(args[5])
                Path(args[-1]).write_bytes(next(shots))
            else:
                self.assertEqual(args, ["xcrun", "simctl", "launch", "ABC", "example.App"])
                events.append("launch")
                return "example.App: 9876" if events.count("launch") == 1 else ""

        with tempfile.TemporaryDirectory() as work, \
                patch.dict(os.environ, SIM_NAME="iPhone Duo", BOTH_DISPLAYS="true", APP_BUNDLE_ID="example.App"), \
                patch.object(runtime, "window") as window, patch.object(runtime, "command", side_effect=fake), \
                patch.object(runtime, "alive", return_value=True) as alive, \
                patch.object(runtime.time, "sleep"):
            folder = Path(work)
            runtime.screenshot("helper", "ABC", folder)
            window.assert_called_once_with("helper", "ABC")
            alive.assert_called_once_with(9876)
            self.assertEqual(events, ["check", "Closed", "--display=1", "launch", "--display=1",
                                      "check", "Open", "--display=3", "--display=3", "--display=3", "launch", "--display=3"])
            self.assertEqual((folder / "screenshot.png").read_bytes(), outer)
            self.assertEqual((folder / "screenshot-outer.png").read_bytes(), outer)
            self.assertEqual((folder / "screenshot-inner.png").read_bytes(), inner)

    def test_duo_does_not_save_a_lit_home_screen_after_a_crash(self):
        def fake(args, timeout, **kwargs):
            if args[:3] == ["xcrun", "simctl", "launch"]:
                return "example.app: 321"
            if args[:3] == ["xcrun", "simctl", "io"]:
                Path(args[-1]).write_bytes(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR" + struct.pack(">II", 2007, 2853))

        with tempfile.TemporaryDirectory() as work, patch.object(runtime, "command", side_effect=fake), \
                patch.object(runtime, "alive", return_value=False) as alive, patch.object(runtime.time, "sleep"):
            with self.assertRaisesRegex(runtime.SimulatorError, "app exited.*inner"):
                runtime.duo_shot("helper", "ABC", "example.app", Path(work), "inner", 3, (2007, 2853))
            alive.assert_called_once_with(321)
            self.assertFalse(list(Path(work).iterdir()))

    def test_duo_times_out_instead_of_accepting_an_unusable_picture(self):
        with tempfile.TemporaryDirectory() as work, patch.object(runtime, "command"), \
                patch.object(runtime.time, "sleep"), patch.object(runtime.time, "monotonic", side_effect=[0, 1, 46]):
            with self.assertRaisesRegex(runtime.SimulatorError, "no usable iPhone Duo inner"):
                runtime.duo_shot("helper", "ABC", "app", Path(work), "inner", 3, (2007, 2853))
            self.assertFalse((Path(work) / "screenshot-inner.png").exists())

    def test_build_and_session_keep_the_requested_model_on_the_newest_matching_runtime(self):
        ipad, phone = "iPad Pro 13-inch (M5)", "iPhone 17 Pro"
        keys = [IOS + "26-5", IOS + "27-1"]
        data = {
            "runtimes": [{"identifier": key, "isAvailable": True} for key in keys],
            "devices": {
                keys[0]: [device(ipad, "old-pad"), device(phone, "old-phone")],
                keys[1]: [device("iPhone 18 Pro"), device(ipad, "pad"), device(phone, "phone")],
            },
        }
        for workflow in ("sim.yml", "workflow.yml"):
            script = (Path(runtime.__file__).parent / workflow).read_text()
            self.assertIn("DEVICE: ${{ inputs.device }}", script)
            self.assertIn("python3 .github/swiftbridge/sim_runtime.py pick", script)
        for want, name, udid in [("ipad pro 13-inch (m5)", ipad, "pad"),
                                 ("iPhOnE 17 PRO", phone, "phone")]:
            with self.subTest(want=want), tempfile.TemporaryDirectory() as work:
                env = Path(work) / "env"
                with patch.dict(os.environ, GITHUB_ENV=str(env), RUNNER_TEMP=work, DEVICE=want), \
                        patch.object(runtime, "command", return_value=json.dumps(data)):
                    runtime.pick()
                self.assertEqual(env.read_text().splitlines(),
                                 [f"SIM_UDID={udid}", f"SIM_NAME={name}", "SIM_RUNTIME=iOS 27.1"])
        with self.assertRaisesRegex(runtime.SimulatorError, "iPhone Duo is unavailable"):
            runtime.select(runtime.available(data), "IPHONE DUO")

    def test_fast_pick_uses_only_the_pinned_runtime_and_never_switches_device(self):
        name = "iPhone 17 Pro"
        devices = [(device(name, "new"), "iOS 27.2"), (device(name, "fast"), "iOS 26.5"),
                   (device("iPhone 17"), "iOS 26.5"), (device(name, "old"), "iOS 26.4")]
        with tempfile.TemporaryDirectory() as work, patch.dict(
                os.environ, SIM_FAST="true", SIM_XCODE="Xcode-26.6-Build-version-17F113",
                RUNNER_TEMP=work, DEVICE=name), patch.object(runtime, "inventory", return_value=devices) as inventory, \
                patch.object(runtime, "export") as export:
            runtime.pick()
            export.assert_called_once_with(SIM_UDID="fast", SIM_NAME=name, SIM_RUNTIME="iOS 26.5")
            export.reset_mock()
            with patch.dict(os.environ, SIM_XCODE="Xcode-27.1-Build-version-27A9275"):
                with self.assertRaisesRegex(runtime.SimulatorError, "Xcode 26"):
                    runtime.pick()
            with patch.dict(os.environ, DEVICE="iPhone Duo"):
                with self.assertRaisesRegex(runtime.SimulatorError, "requires iPhone 17 Pro"):
                    runtime.pick()
            inventory.return_value = devices[:1] + devices[2:]
            with self.assertRaisesRegex(runtime.SimulatorError, "iOS 26.5 is unavailable"):
                runtime.pick()
            export.assert_not_called()
            with patch.dict(os.environ, SIM_FAST="false"):
                runtime.pick()
                export.assert_called_once_with(SIM_UDID="new", SIM_NAME=name, SIM_RUNTIME="iOS 27.2")

    def test_selects_an_available_device_on_an_available_runtime(self):
        old, new, missing = IOS + "27-2", IOS + "27-10", IOS + "28-0"
        tv = "com.apple.CoreSimulator.SimRuntime.tvOS-27-1"
        data = {
            "runtimes": [{"identifier": key, "isAvailable": key != missing}
                         for key in [old, missing, tv, new]],
            "devices": {
                missing: [device("iPhone 20 Pro")], tv: [device("Apple TV")],
                old: [device("iPhone 18 Pro"), device("iPhone Duo")],
                new: [device("iPhone 17 Pro"), device("iPhone 18 Pro", "XYZ"),
                      device("iPhone 19 Pro", available=False)],
            },
        }
        devices = runtime.available(data)
        self.assertEqual(len(devices), 4)
        self.assertEqual(runtime.select(devices, ""), (device("iPhone 18 Pro", "XYZ"), "iOS 27.10"))
        self.assertEqual(runtime.select(devices, "iPhone duo")[1], "iOS 27.2")
        self.assertEqual(runtime.select(devices, "unknown")[0]["udid"], "XYZ")
        with self.assertRaisesRegex(runtime.SimulatorError, "iPhone Duo"):
            runtime.select(devices[:2], "iPhone Duo")
        with self.assertRaisesRegex(runtime.SimulatorError, "no available iOS runtime"):
            runtime.available({"devices": data["devices"]})
        with self.assertRaisesRegex(runtime.SimulatorError, "no simulators"):
            runtime.available({"runtimes": data["runtimes"]})

        with tempfile.TemporaryDirectory() as work:
            env = Path(work) / "env"
            with patch.dict(os.environ, GITHUB_ENV=str(env), RUNNER_TEMP=work, DEVICE="iPhone Duo"):
                with patch.object(runtime, "command", return_value=json.dumps(data)):
                    runtime.pick()
                self.assertIn("SIM_RUNTIME=iOS 27.2", env.read_text())
                self.assertEqual(json.loads((Path(work) / "simulators.json").read_text()),
                                 ["iPhone 17 Pro", "iPhone 18 Pro", "iPhone Duo"])
                with self.assertRaises(runtime.SimulatorError):
                    runtime.export(SIM_NAME="phone\nNEW_FIELD=test")
                self.assertNotIn("NEW_FIELD", env.read_text())

    def test_boot_has_one_deadline_and_only_diagnoses_a_failure(self):
        with patch.object(runtime, "command") as run:
            runtime.boot("ABC")
            run.assert_called_once_with(["xcrun", "simctl", "bootstatus", "ABC", "-b"], 180)
        with patch.object(subprocess, "run", side_effect=subprocess.TimeoutExpired("simctl", 180)), \
                patch.object(runtime, "check_device"):
            with self.assertRaisesRegex(runtime.SimulatorError, "bootstatus timed out after 180"):
                runtime.boot("ABC")
        with patch.object(runtime, "inventory", return_value=[(device("iPhone", state="Shutdown"), "iOS 27.2")]):
            with self.assertRaisesRegex(runtime.SimulatorError, "stopped"):
                runtime.check_device("ABC")
            with self.assertRaisesRegex(runtime.SimulatorError, "disappeared"):
                runtime.check_device("other")

    def test_confirmed_runtime_loss_blocks_screenshots_even_with_a_similarly_named_device(self):
        key = IOS + "27-3"
        phone = "iPhone 18 Pro"
        for present, available, devices in [
                (True, True, [device(phone, state="Shutdown"), device(phone, "other")]),
                (True, True, [device(phone, "other")]),
                (True, True, [device(phone, available=False)]),
                (True, True, []),
                (True, False, [device(phone)]),
                (False, False, [device(phone)])]:
            data = {"runtimes": [{"identifier": key, "isAvailable": available}] if present else [],
                    "devices": {key: devices}}
            with self.subTest(data=data), patch.dict(os.environ, BOTH_DISPLAYS="false"), \
                    patch.object(runtime, "command", return_value=json.dumps(data)) as run, \
                    patch.object(runtime.time, "sleep") as pause:
                with self.assertRaisesRegex(runtime.DeviceLost, "fresh runner"):
                    runtime.screenshot("unused", "ABC", Path("out"))
                pause.assert_called_once_with(2)
                self.assertEqual([c.args for c in run.call_args_list],
                                 [(["xcrun", "simctl", "list", "-j"], 5)] * 2)

    def test_missing_once_or_inconclusive_checks_do_not_kill_a_session(self):
        key = IOS + "27-3"
        runtimes = [{"identifier": key, "isAvailable": True}]
        def listing(*devices):
            return json.dumps({"runtimes": runtimes, "devices": {key: devices}})

        for reply in [listing(device("iPad Pro")), listing(device("iPad Pro", state="Booting")),
                      listing({"udid": "ABC"}), '{"devices":{}}', '[]', '{',
                      runtime.SimulatorError("timed out")]:
            with self.subTest(reply=reply), patch.object(runtime.time, "sleep"), \
                    patch.object(runtime, "command", side_effect=[listing(), reply]) as run, \
                    patch.dict(os.environ, SIM_UDID="ABC"):
                runtime.main("check-device")
                self.assertEqual(run.call_count, 2)

    def test_verification_deducts_spawn_time_and_reaps_only_its_own_probe(self):
        key = IOS + "27-3"
        data = json.dumps({"runtimes": [{"identifier": key, "isAvailable": True}],
                           "devices": {key: [device("iPhone")]}})
        for elapsed, exited in [(4.75, False), (23.8, False), (23.8, True)]:
            with self.subTest(elapsed=elapsed, exited=exited), \
                    patch.object(subprocess, "Popen") as start, \
                    patch.object(runtime.time, "monotonic", side_effect=[100, 100 + elapsed]):
                process = start.return_value.__enter__.return_value
                process.poll.return_value = 0 if exited else None
                process.returncode = 0
                process.communicate.return_value = (data, "")
                if elapsed > 5 and not exited:
                    with self.assertRaisesRegex(runtime.SimulatorError, "timed out after 5"):
                        runtime.check_device("ABC", timeout=5)
                    process.kill.assert_called_once()
                    process.communicate.assert_called_once_with()
                else:
                    runtime.check_device("ABC", timeout=5)
                    process.kill.assert_not_called()
                    process.communicate.assert_called_once_with(timeout=None if exited else 0.25)
                start.assert_called_once()
                self.assertEqual(start.call_args.args[0], ["xcrun", "simctl", "list", "-j"])

    def test_only_large_macs_boot_alongside_compilation_and_never_twice(self):
        for cores in (None, 3, 4, 5, 16):
            parallel = (cores or 0) >= 5
            boot_started = threading.Event()
            compiled = threading.Event()

            def boot(udid, cancelled=None):
                self.assertEqual(udid, "ABC")
                self.assertEqual(cancelled is not None, parallel)
                boot_started.set()
                self.assertTrue(compiled.wait(2))
                return 3210

            def compile_app(command, booting):
                self.assertEqual(booting is not None, parallel)
                if parallel:
                    self.assertTrue(boot_started.wait(2))
                    self.assertEqual(int(command[command.index("-jobs") + 1]), min(8, cores - 2))
                else:
                    self.assertFalse(boot_started.is_set())
                    self.assertNotIn("-jobs", command)
                self.assertIn("COMPILER_INDEX_STORE_ENABLE=NO", command)
                self.assertIn("id=ABC", command)
                compiled.set()
                return 0

            with self.subTest(cores=cores), patch.dict(os.environ, SIM_UDID="ABC", SCHEME="Demo", SIM_BOOTED=""), \
                    patch.object(Path, "glob", return_value=[Path("Demo.xcodeproj")]), \
                    patch.object(runtime, "export", side_effect=os.environ.update), \
                    patch.object(runtime.os, "cpu_count", return_value=cores), \
                    patch.object(runtime, "boot", side_effect=boot) as started, \
                    patch.object(runtime, "finish_helper") as helper, \
                    patch.object(runtime, "prepare_before_boot") as display, \
                    patch.object(runtime, "run_build", side_effect=compile_app):
                runtime.compile_session()
                self.assertEqual(helper.call_count, int(not parallel))
                self.assertEqual(display.call_count, int(not parallel))
                self.assertEqual(boot_started.is_set(), parallel)
                with patch.object(runtime, "verify_device") as verify:
                    runtime.session_boot()
                    verify.assert_called_once_with("ABC")
                started.assert_called_once()
                self.assertIn("SIM_COMPILE_MS", os.environ)
                self.assertEqual(os.environ["SIM_BOOT_MS"], "3210")
                self.assertIn("SIM_DEVICE_CHECK_MS", os.environ)

    def test_session_install_requires_successful_boot_and_device_check(self):
        with patch.dict(os.environ, SIM_BOOTED="other", SIM_UDID="ABC"), \
                patch.object(runtime, "boot", side_effect=runtime.SimulatorError("boot timed out")) as boot, \
                patch.object(runtime, "verify_device", side_effect=runtime.DeviceLost("gone")) as verify, \
                patch.object(runtime, "export"):
            with self.assertRaisesRegex(runtime.SimulatorError, "timed out"):
                runtime.session_boot()
            verify.assert_not_called()
            boot.side_effect = None
            boot.return_value = 1200
            with self.assertRaisesRegex(runtime.DeviceLost, "gone"):
                runtime.session_boot()
            verify.assert_called_once_with("ABC")

    def test_initial_product_needs_one_readable_app_and_never_exports_invalid_fields(self):
        with tempfile.TemporaryDirectory() as work, patch.object(runtime, "export") as export:
            app = Path(work) / "Our Demo.app"
            app.mkdir()
            info = app / "Info.plist"
            with patch.object(Path, "glob", return_value=[app]):
                runtime.initial_product()
                for bad in (b"not a plist", b"<?xml version='1.0'?><plist>", plistlib.dumps([]),
                            plistlib.dumps({"CFBundleIdentifier": "demo\nanother=value"})):
                    info.write_bytes(bad)
                    runtime.initial_product()
                export.assert_not_called()
                for fmt in (plistlib.FMT_XML, plistlib.FMT_BINARY):
                    info.write_bytes(plistlib.dumps({"CFBundleIdentifier": "be.example.Demo"}, fmt=fmt))
                    runtime.initial_product()
                    export.assert_called_once_with(SIM_INITIAL_APP=app.as_posix(),
                                                   SIM_INITIAL_BUNDLE="be.example.Demo")
                    export.reset_mock()
            with patch.object(Path, "glob", return_value=[app, app]):
                runtime.initial_product()
                export.assert_not_called()

    def test_first_build_and_ipa_use_the_scheme_only_for_ambiguous_products(self):
        target = {"PRODUCT_TYPE": "com.apple.product-type.application", "WRAPPER_NAME": "Chosen App.app",
                  "PRODUCT_BUNDLE_IDENTIFIER": "be.example.Demo"}
        def settings(*items):
            return json.dumps([{"buildSettings": item} for item in items])

        with tempfile.TemporaryDirectory() as work, patch.dict(os.environ, SCHEME="Demo", SIM_UDID="ABC"), \
                patch.object(runtime, "command") as query:
            app = Path(work) / target["WRAPPER_NAME"]
            other = Path(work) / "Other.app"
            for bundle in (app, other):
                bundle.mkdir()
                (bundle / "Info.plist").write_bytes(plistlib.dumps({"CFBundleIdentifier": "be.example.Demo"}))
            with patch.object(Path, "glob", return_value=[app]):
                self.assertEqual(runtime.product_path("Debug", "iphonesimulator"), app)
                query.assert_not_called()
            with patch.object(Path, "glob", return_value=[other, app]):
                query.return_value = settings(target)
                for sdk, destination in [("iphoneos", "generic/platform=iOS"), ("iphonesimulator", "id=ABC")]:
                    self.assertEqual(runtime.product_path("Release", sdk, "Demo.xcodeproj"), app)
                    args = query.call_args.args[0]
                    self.assertEqual(args[args.index("-destination") + 1], destination)
                    self.assertIn("Release", args)
                for bad in (settings(target, target), settings(dict(target, WRAPPER_NAME="missing.app")),
                            settings(dict(target, PRODUCT_BUNDLE_IDENTIFIER="wrong")), "private settings"):
                    query.return_value = bad
                    with self.assertRaises(runtime.SimulatorError) as error:
                        runtime.product_path("Release", "iphoneos", "Demo.xcodeproj")
                    self.assertNotIn("private settings", str(error.exception))

    def test_helper_wait_moves_only_unused_time_and_skips_a_cache_hit(self):
        with tempfile.TemporaryDirectory() as work, patch.dict(os.environ, RUNNER_TEMP=work, SIM_HELPER="cached"), \
                patch.object(runtime.time, "sleep") as sleep, patch.object(runtime, "export") as export:
            runtime.finish_helper()
            sleep.assert_not_called()
            export.assert_not_called()
            os.environ["SIM_HELPER"] = "cold"
            runtime.finish_helper()
            self.assertEqual(sleep.call_count, 20)
            export.assert_called_once_with(SIM_HELPER_WAIT_S="20")
            done = Path(work) / "helper.done"
            sleep.side_effect = lambda _: done.touch()
            runtime.finish_helper()
            export.assert_called_with(SIM_HELPER_WAIT_S="1")
            sleep.reset_mock()
            runtime.finish_helper()
            sleep.assert_not_called()
            self.assertEqual(export.call_count, 2)

    def test_parallel_boot_failure_preserves_diagnostics_and_compiler_exit_status(self):
        with patch.dict(os.environ, SIM_UDID="ABC", SCHEME="Demo"), \
                patch.object(Path, "glob", return_value=[Path("Demo.xcodeproj")]), \
                patch.object(runtime, "export"), patch.object(runtime.os, "cpu_count", return_value=5), \
                patch.object(runtime, "boot", side_effect=runtime.SimulatorError("runtime disappeared")), \
                patch.object(runtime, "run_build") as run:
            run.return_value = 0
            with self.assertRaisesRegex(runtime.SimulatorError, "runtime disappeared"):
                runtime.compile_session()
            run.return_value = 65
            with self.assertRaises(SystemExit) as failure:
                runtime.compile_session()
            self.assertEqual(failure.exception.code, 65)

    def test_boot_error_interrupts_a_stuck_build_but_preserves_completed_errors(self):
        from concurrent.futures import Future
        booting = Future()
        booting.set_exception(runtime.SimulatorError("bootstatus timed out after 180 seconds"))
        with patch.object(subprocess, "Popen") as start:
            process = start.return_value.__enter__.return_value
            process.poll.return_value = None
            process.wait.side_effect = [subprocess.TimeoutExpired("xcodebuild", 5), -9]
            with self.assertRaisesRegex(runtime.SimulatorError, "timed out after 180"):
                runtime.run_build(["xcodebuild"], booting)
            process.terminate.assert_called_once()
            process.kill.assert_called_once()
            process.poll.return_value = 65
            process.wait.side_effect = [65]
            self.assertEqual(runtime.run_build(["xcodebuild"], booting), 65)
            process.terminate.assert_called_once()

    def test_bad_compile_stops_only_its_parallel_boot_wait(self):
        begun = threading.Event()
        def wait(*args, **kwargs):
            begun.set()
            raise subprocess.TimeoutExpired("simctl", kwargs["timeout"])

        def fail(_, booting):
            self.assertTrue(begun.wait(2))
            return 65

        with patch.dict(os.environ, SIM_UDID="ABC", SCHEME="Demo"), \
                patch.object(Path, "glob", return_value=[Path("Demo.xcodeproj")]), \
                patch.object(runtime.os, "cpu_count", return_value=5), \
                patch.object(subprocess, "Popen") as start, \
                patch.object(runtime, "run_build", side_effect=fail), \
                patch.object(runtime, "inventory") as inventory:
            process = start.return_value.__enter__.return_value
            process.communicate.side_effect = lambda **kwargs: wait(**kwargs) if kwargs else ("", "")
            with self.assertRaises(SystemExit) as failure:
                runtime.compile_session()
            self.assertEqual(failure.exception.code, 65)
            start.assert_called_once()
            self.assertEqual(start.call_args.args[0], ["xcrun", "simctl", "bootstatus", "ABC", "-b"])
            process.kill.assert_called_once()
            inventory.assert_not_called()

    def test_parallel_wait_keeps_one_absolute_deadline_and_the_original_error(self):
        args = ["xcrun", "simctl", "bootstatus", "ABC", "-b"]
        with patch.object(subprocess, "Popen") as start, \
                patch.object(runtime.time, "monotonic", side_effect=[100, 100, 279.8, 280]):
            process = start.return_value.__enter__.return_value
            process.poll.return_value = None
            process.communicate.side_effect = [subprocess.TimeoutExpired("simctl", 1),
                                               subprocess.TimeoutExpired("simctl", .2), ("", "")]
            with self.assertRaisesRegex(runtime.SimulatorError, "bootstatus timed out after 180"):
                runtime.command(args, 180, cancelled=threading.Event())
            start.assert_called_once()
            self.assertAlmostEqual(process.communicate.call_args_list[1].kwargs["timeout"], .2)
            process.kill.assert_called_once()
        with patch.object(subprocess, "Popen") as start:
            process = start.return_value.__enter__.return_value
            process.returncode = 1
            process.communicate.return_value = ("", "simctl: unavailable runtime")
            with self.assertRaisesRegex(runtime.SimulatorError, "unavailable runtime"):
                runtime.command(args, 180, cancelled=threading.Event())
            process.kill.assert_not_called()

    def test_session_cache_matches_source_toolchain_and_image_and_keeps_full_clock(self):
        script = (Path(runtime.__file__).parent / "sim.yml").read_text()
        key = next(line for line in script.splitlines() if "key: swiftbridge-screen-" in line)
        for item in ["runner.arch", "steps.runner.outputs.image", "steps.runner.outputs.xcode",
                     "hashFiles('.github/swiftbridge/sim_screen.swift')"]:
            self.assertIn(item, key)
        self.assertIn('if [ "$HELPER_HIT" = true ]', script)
        self.assertIn('swiftc -O -o "$RUNNER_TEMP/sim_screen"', script)
        self.assertLess(script.index("sim_runtime.py pick"), script.index("Restore the window helper"))
        self.assertLess(script.index("swiftc -O"), script.rindex("sim_runtime.py pick"))
        self.assertIn('180 - ${SIM_HELPER_WAIT_S:-0}', script)
        before, after = script.split("- name: Open session")
        self.assertIn("Wait for the simulator to answer quickly", before)
        self.assertNotIn("SESSION_ENDS=$(", before)
        self.assertLess(after.index("sim_runtime.py check-device"), after.index("SESSION_ENDS=$("))
        self.assertIn("$(date +%s) + MINUTES * 60", after)

    def test_early_window_requires_parallel_boot_device_hub_and_the_same_device(self):
        for cores, booted, kind in [(3, "ABC", "hub"), (4, "ABC", "hub"), (None, "ABC", "hub"),
                                    (5, "", "hub"), (6, "DEF", "hub"), (6, "ABC", "simulator")]:
            with self.subTest(cores=cores, booted=booted, kind=kind), \
                    patch.dict(os.environ, SIM_BOOTED=booted), patch.object(os, "cpu_count", return_value=cores), \
                    patch.object(runtime, "selected_host", return_value=(kind, ["open"])), \
                    patch.object(runtime, "command") as run, patch.object(runtime, "export") as export:
                runtime.preopen_window("helper", "ABC")
                run.assert_not_called()
                export.assert_not_called()

    def test_small_fast_window_does_not_compete_with_install_or_launch(self):
        with patch.dict(os.environ, {"SIM_FAST": "true", "SIM_DISPLAY_READY": "ABC"}, clear=True), \
                patch.object(os, "cpu_count", return_value=3), patch.object(runtime, "prepare_display") as display, \
                patch.object(runtime, "selected_host", return_value=("simulator", ["open"])), \
                patch.object(runtime, "command") as run, patch.object(runtime, "export") as export:
            runtime.preopen_window("helper", "ABC")
            run.assert_not_called()
            export.assert_not_called()
            with patch.object(runtime, "window") as open_after_launch:
                runtime.session_window("helper", "ABC")
                open_after_launch.assert_called_once_with("helper", "ABC")
            display.assert_not_called()

    def test_only_a_fresh_terminal_fast_boot_can_replace_the_inventory_probe(self):
        complete = "[timestamp] Status=4294967295, isTerminal=YES, Elapsed=02:53.\n\tFinished\n"
        for output in (complete, "Finished", "", complete.replace("YES", "NO"),
                       complete + "not ready", "Status=3, isTerminal=YES\nData Migration Failed"):
            with self.subTest(output=output), patch.dict(os.environ, {"SIM_UDID": "ABC", "SIM_FAST": "true"}, clear=True), \
                    patch.object(runtime, "command", return_value=output) as cmd, \
                    patch.object(runtime, "verify_device") as verify, \
                    patch.object(runtime, "export", side_effect=os.environ.update):
                runtime.session_boot()
                cmd.assert_called_once_with(["xcrun", "simctl", "bootstatus", "ABC", "-b"], 180, include_spawn=True)
                self.assertEqual(verify.call_count, int(output != complete))
                self.assertEqual(os.environ.get("SIM_BOOT_CONFIRMED") == "true", output == complete)
                self.assertIn("SIM_DEVICE_CHECK_MS", os.environ)
                os.environ["SIM_BOOTED"] = "ABC"
                verify.reset_mock()
                runtime.session_boot()
                verify.assert_called_once_with("ABC")
                self.assertEqual(cmd.call_count, 1)

    def test_small_fast_display_preparation_does_not_delay_compilation(self):
        preparing, compiling = threading.Event(), threading.Event()

        def display(udid):
            self.assertEqual(udid, "ABC")
            preparing.set()
            self.assertTrue(compiling.wait(2))

        def compile_app(command, booting):
            self.assertIsNone(booting)
            compiling.set()
            self.assertTrue(preparing.wait(2))
            return 0

        with patch.dict(os.environ, {"SIM_FAST": "true", "SIM_UDID": "ABC", "SCHEME": "Demo"}, clear=True), \
                patch.object(Path, "glob", return_value=[Path("Demo.xcodeproj")]), \
                patch.object(os, "cpu_count", return_value=3), patch.object(runtime, "export"), \
                patch.object(runtime, "display_helper", return_value="helper"), \
                patch.object(runtime, "prepare_before_boot", side_effect=display) as prepare, \
                patch.object(runtime, "run_build", side_effect=compile_app), \
                patch.object(runtime, "boot") as boot:
            runtime.compile_session()
            prepare.assert_called_once_with("ABC")
            boot.assert_not_called()

    def test_fast_simulator_window_keeps_the_core_gate_and_fits_after_launch(self):
        launch = ["open", "-a", "Simulator.app", "--args", "-CurrentDeviceUDID", "ABC"]
        with patch.dict(os.environ, {"SIM_FAST": "true", "SIM_BOOTED": "ABC"}, clear=True), \
                patch.object(runtime, "selected_host", return_value=("simulator", launch)), \
                patch.object(runtime, "prepare_display") as display, patch.object(runtime.time, "sleep"), \
                patch.object(runtime, "command") as run, patch.object(runtime, "export", side_effect=os.environ.update):
            with patch.object(os, "cpu_count", return_value=3):
                runtime.preopen_window("helper", "ABC")
            with patch.object(os, "cpu_count", return_value=5):
                runtime.preopen_window("helper", "DEF")
                run.assert_not_called()
                runtime.preopen_window("helper", "ABC")
            run.assert_called_once_with(launch, 15)
            self.assertNotIn("SCREEN_HOST", os.environ)
            run.reset_mock()
            run.side_effect = ["first", "", "1 0 0 1800 900 1600 1200", "", "1 0 0 400 780 1600 1200"]
            runtime.session_window("helper", "ABC")
            self.assertEqual(os.environ["SCREEN_HOST"], "simulator")
            self.assertEqual([call.args[0][1] for call in run.call_args_list],
                             ["window", "serve", "window", "serve", "window"])
            self.assertEqual([call.kwargs["input"] for call in run.call_args_list[1::2]],
                             ["key 19 cmd\n", "key 21 cmd\n"])
            display.assert_called_once_with("helper")
            run.side_effect = runtime.SimulatorError("window closed")
            with patch.object(runtime, "window") as reopen:
                runtime.session_window("helper", "ABC")
                reopen.assert_called_once_with("helper", "ABC")

    def test_sequential_boot_prepares_only_the_display_and_retries_failed_checks(self):
        with tempfile.TemporaryDirectory() as work, \
                patch.dict(os.environ, RUNNER_TEMP=work, SIM_NATIVE="true", SIM_RUNNER_ENVIRONMENT="github-hosted",
                           SIM_DISPLAY_READY="", SIM_WINDOW_REQUESTED=""), \
                patch.object(runtime, "export", side_effect=os.environ.update), \
                patch.object(runtime, "prepare_display") as display, patch.object(runtime, "window") as open_window:
            helper = Path(work) / "sim_screen"
            helper.touch(mode=0o755)
            runtime.prepare_before_boot("ABC")
            (Path(work) / "helper.done").touch()
            with patch.dict(os.environ, SIM_RUNNER_ENVIRONMENT="self-hosted"):
                runtime.prepare_before_boot("ABC")
            with patch.dict(os.environ, SIM_NATIVE="false"):
                runtime.prepare_before_boot("ABC")
            display.assert_not_called()
            display.side_effect = runtime.SimulatorError("permission check timed out")
            runtime.prepare_before_boot("ABC")
            display.assert_called_once_with(str(helper))
            open_window.assert_not_called()
            self.assertFalse(os.environ["SIM_DISPLAY_READY"])
            display.side_effect = None
            runtime.session_window(str(helper), "ABC")
            self.assertEqual(display.call_count, 2)
            display.reset_mock()
            open_window.reset_mock()
            runtime.prepare_before_boot("ABC")
            open_window.assert_not_called()
            self.assertEqual(os.environ["SIM_DISPLAY_READY"], "ABC")
            self.assertTrue(os.environ["SIM_DISPLAY_PREP_MS"].isdigit())
            runtime.session_window(str(helper), "ABC")
            display.assert_called_once_with(str(helper))
            open_window.assert_called_once_with(str(helper), "ABC")
            runtime.session_window(str(helper), "XYZ")
            self.assertEqual(display.call_count, 2)

    def test_slow_device_check_allows_a_late_window_without_relaxing_normal_starts(self):
        for elapsed, slow in [("", False), ("unknown", False), ("4999", False), ("5000", True), ("23821", True)]:
            with self.subTest(ms=elapsed), patch.dict(os.environ, SIM_DEVICE_CHECK_MS=elapsed), \
                    patch.object(runtime, "selected_host", return_value=("hub", ["open"])), \
                    patch.object(runtime.time, "monotonic", side_effect=[0, 0, 46]), \
                    patch.object(runtime.time, "sleep"), patch.object(runtime, "export") as export, \
                    patch.object(runtime, "command", side_effect=[
                        "", runtime.SimulatorError("still starting"), "1 0 0 400 780 1600 1200"]) as run:
                if slow:
                    runtime.window("helper", "ABC")
                    export.assert_called_once_with(SCREEN_HOST="hub")
                else:
                    with self.assertRaisesRegex(runtime.SimulatorError, "still starting"):
                        runtime.window("helper", "ABC")
                    export.assert_not_called()
                self.assertEqual(run.call_args_list[1].args[1], 15 if slow else 5)

    def test_verify_early_device_hub_after_launch_before_selecting_it(self):
        launch = ["open", "-a", "DeviceHub.app", "devices://device/open?id=ABC"]
        with patch.dict(os.environ, {"SIM_BOOTED": "ABC"}, clear=True), \
                patch.object(os, "cpu_count", return_value=5), \
                patch.object(runtime, "selected_host", return_value=("hub", launch)), \
                patch.object(runtime, "command") as run, \
                patch.object(runtime, "export", side_effect=os.environ.update):
            run.side_effect = ["", runtime.SimulatorError("no display mode"), "", "", "", ""]
            with patch.object(runtime.time, "monotonic", side_effect=[10, 10.214]):
                runtime.preopen_window("helper", "ABC")
            commands = [call.args[0] for call in run.call_args_list]
            self.assertEqual(commands[0], ["helper", "check"])
            self.assertEqual(commands[1], ["helper", "display", "1600", "1200"])
            self.assertEqual(commands[-1], launch)
            self.assertNotIn("SCREEN_HOST", os.environ)
            self.assertEqual(os.environ["SIM_WINDOW_PREP_MS"], "214")
            self.assertEqual(os.environ["SIM_WINDOW_REQUESTED"], "ABC")
            run.reset_mock()
            run.side_effect = ["1 0 0 400 780 1600 1200"]
            runtime.session_window("helper", "ABC")
            run.assert_called_once()
            self.assertEqual(run.call_args.args[0], ["helper", "window"])
            self.assertEqual(run.call_args.kwargs["env"]["SCREEN_HOST"], "hub")
            self.assertEqual(os.environ["SCREEN_HOST"], "hub")

    def test_missing_window_retries_normal_open_and_denied_permission_remains_an_error(self):
        with patch.dict(os.environ, SIM_BOOTED="ABC", SIM_WINDOW_REQUESTED="ABC"), \
                patch.object(os, "cpu_count", return_value=6), \
                patch.object(runtime, "selected_host", return_value=("hub", ["open"])), \
                patch.object(runtime, "command", side_effect=runtime.SimulatorError("permission denied")) as run, \
                patch.object(runtime, "export") as export, patch.object(runtime, "window") as open_window:
            with self.assertRaisesRegex(runtime.SimulatorError, "permission denied"):
                runtime.preopen_window("helper", "ABC")
            export.assert_not_called()
            run.reset_mock()
            with self.assertRaisesRegex(runtime.SimulatorError, "permission denied"):
                runtime.session_window("helper", "ABC")
            self.assertEqual([call.args[0] for call in run.call_args_list],
                             [["helper", "window"], ["helper", "check"]])
            open_window.assert_not_called()
            with patch.object(runtime, "prepare_display"):
                runtime.session_window("helper", "ABC")
                open_window.assert_called_once_with("helper", "ABC")
                run.reset_mock()
                runtime.session_window("helper", "XYZ")
                run.assert_not_called()
                open_window.assert_called_with("helper", "XYZ")

    def test_uses_the_selected_xcode_and_keeps_old_shortcuts_out_of_device_hub(self):
        with tempfile.TemporaryDirectory() as work:
            xcode = Path(work).resolve() / "Selected Xcode.app"
            dev = xcode / "Contents" / "Developer"
            with self.assertRaises(runtime.SimulatorError):
                runtime.host(dev, "ABC")
            legacy = dev / "Applications" / "Simulator.app"
            legacy.mkdir(parents=True)
            self.assertEqual(runtime.host(dev, "ABC"), ("simulator", [
                "open", "-a", str(legacy), "--args", "-CurrentDeviceUDID", "ABC"]))
            hub = dev.parent / "Applications" / "DeviceHub.app"
            hub.mkdir(parents=True)
            launch = ["open", "-a", str(hub), "devices://device/open?id=ABC"]
            self.assertEqual(runtime.host(xcode, "ABC"), ("hub", launch))
            with patch.dict(os.environ, DEVELOPER_DIR=str(dev)), patch.object(runtime, "export") as export:
                with patch.object(runtime, "command", side_effect=["", "1 0 0 400 780 1600 1200"]) as run:
                    runtime.window("helper", "ABC")
                    self.assertEqual([call.args[0] for call in run.call_args_list], [launch, ["helper", "window"]])
                    self.assertEqual(run.call_args_list[1].kwargs["env"]["SCREEN_HOST"], "hub")
                    export.assert_called_once_with(SCREEN_HOST="hub")
                export.reset_mock()
                with patch.object(runtime, "command"), patch.object(runtime.time, "monotonic", side_effect=[0, 46]):
                    with self.assertRaisesRegex(runtime.SimulatorError, "no matching device window"):
                        runtime.window("helper", "ABC")
                    export.assert_not_called()


if __name__ == "__main__":
    unittest.main()
