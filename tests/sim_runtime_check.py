"""Offline checks for the simulator steps shared by builds and live sessions."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "templates"))
import sim_runtime as runtime

IOS = "com.apple.CoreSimulator.SimRuntime.iOS-"


def device(name, udid="ABC", state="Booted", available=True):
    return {"name": name, "udid": udid, "state": state, "isAvailable": available}


class RuntimeTests(unittest.TestCase):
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
