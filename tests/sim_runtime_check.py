"""Offline checks for the simulator steps shared by builds and live sessions."""
import json
import os
import struct
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "templates"))
import sim_runtime as runtime

IOS = "com.apple.CoreSimulator.SimRuntime.iOS-"


def device(name, udid="ABC", state="Booted", available=True):
    return {"name": name, "udid": udid, "state": state, "isAvailable": available}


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
                    patch.object(runtime, "command") as run:
                runtime.screenshot("unused", "ABC", Path("out"))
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

        with tempfile.TemporaryDirectory() as work, \
                patch.dict(os.environ, SIM_NAME="iPhone Duo", BOTH_DISPLAYS="true", APP_BUNDLE_ID="example.App"), \
                patch.object(runtime, "window") as window, patch.object(runtime, "command", side_effect=fake), \
                patch.object(runtime.time, "sleep"):
            folder = Path(work)
            runtime.screenshot("helper", "ABC", folder)
            window.assert_called_once_with("helper", "ABC")
            self.assertEqual(events, ["Closed", "--display=1", "launch", "--display=1",
                                      "Open", "--display=3", "--display=3", "--display=3", "launch", "--display=3"])
            self.assertEqual((folder / "screenshot.png").read_bytes(), outer)
            self.assertEqual((folder / "screenshot-outer.png").read_bytes(), outer)
            self.assertEqual((folder / "screenshot-inner.png").read_bytes(), inner)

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
        with patch.object(subprocess, "run", side_effect=subprocess.TimeoutExpired("simctl", 180)):
            with self.assertRaisesRegex(runtime.SimulatorError, "bootstatus timed out after 180"):
                runtime.boot("ABC")
        with patch.object(runtime, "inventory", return_value=[(device("iPhone", state="Shutdown"), "iOS 27.2")]):
            with self.assertRaisesRegex(runtime.SimulatorError, "stopped"):
                runtime.check_device("ABC")
            with self.assertRaisesRegex(runtime.SimulatorError, "disappeared"):
                runtime.check_device("other")

    def test_only_large_macs_boot_alongside_compilation_and_never_twice(self):
        for cores in (None, 3, 4, 5, 16):
            parallel = (cores or 0) >= 5
            boot_started = threading.Event()
            compiled = threading.Event()

            def boot(udid):
                self.assertEqual(udid, "ABC")
                boot_started.set()
                self.assertTrue(compiled.wait(2))
                return 3210

            def compile_app(command):
                if parallel:
                    self.assertTrue(boot_started.wait(2))
                    self.assertEqual(int(command[command.index("-jobs") + 1]), min(8, cores - 2))
                else:
                    self.assertFalse(boot_started.is_set())
                    self.assertNotIn("-jobs", command)
                self.assertIn("COMPILER_INDEX_STORE_ENABLE=NO", command)
                self.assertIn("id=ABC", command)
                compiled.set()
                return subprocess.CompletedProcess(command, 0)

            with self.subTest(cores=cores), patch.dict(os.environ, SIM_UDID="ABC", SCHEME="Demo", SIM_BOOTED=""), \
                    patch.object(Path, "glob", return_value=[Path("Demo.xcodeproj")]), \
                    patch.object(runtime, "export", side_effect=os.environ.update), \
                    patch.object(runtime.os, "cpu_count", return_value=cores), \
                    patch.object(runtime, "boot", side_effect=boot) as started, \
                    patch.object(subprocess, "run", side_effect=compile_app):
                runtime.compile_session()
                self.assertEqual(boot_started.is_set(), parallel)
                runtime.session_boot()
                started.assert_called_once_with("ABC")
                self.assertIn("SIM_COMPILE_MS", os.environ)
                self.assertEqual(os.environ["SIM_BOOT_MS"], "3210")

    def test_parallel_boot_failure_preserves_diagnostics_and_compiler_exit_status(self):
        with patch.dict(os.environ, SIM_UDID="ABC", SCHEME="Demo"), \
                patch.object(Path, "glob", return_value=[Path("Demo.xcodeproj")]), \
                patch.object(runtime, "export"), patch.object(runtime.os, "cpu_count", return_value=5), \
                patch.object(runtime, "boot", side_effect=runtime.SimulatorError("runtime disappeared")), \
                patch.object(subprocess, "run") as run:
            run.return_value.returncode = 0
            with self.assertRaisesRegex(runtime.SimulatorError, "runtime disappeared"):
                runtime.compile_session()
            run.return_value.returncode = 65
            with self.assertRaises(SystemExit) as failure:
                runtime.compile_session()
            self.assertEqual(failure.exception.code, 65)

    def test_session_cache_matches_source_toolchain_and_image_and_keeps_full_clock(self):
        script = (Path(runtime.__file__).parent / "sim.yml").read_text()
        key = next(line for line in script.splitlines() if "key: swiftbridge-screen-" in line)
        for item in ["runner.arch", "steps.runner.outputs.image", "steps.runner.outputs.xcode",
                     "hashFiles('.github/swiftbridge/sim_screen.swift')"]:
            self.assertIn(item, key)
        self.assertIn('if [ "$HELPER_HIT" = true ]', script)
        self.assertIn('swiftc -O -o "$RUNNER_TEMP/sim_screen"', script)
        before, after = script.split("- name: Open session")
        self.assertIn("Wait for the simulator to answer quickly", before)
        self.assertNotIn("SESSION_ENDS=$(", before)
        self.assertIn("$(date +%s) + MINUTES * 60", after)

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
