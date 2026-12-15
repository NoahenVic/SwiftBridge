"""Checks the parts of templates/sim_agent.py that need no Mac: what is
listed of a screen and how, and how long a device that has not started
describing its screen is waited for.

    SESSION_TOKEN=x python tests/sim_agent_check.py templates/sim_agent.py

Prints "ok" when everything holds. `cargo test` runs it (tests/agent.rs).
"""
import base64
import importlib.util
import io
import json
import os
import sys
import tempfile
from pathlib import Path
from unittest.mock import Mock, patch

# The agent is loaded from the templates folder, which is to stay as it is.
sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(sys.argv[1])))

spec = importlib.util.spec_from_file_location("sim_agent", sys.argv[1])
agent = importlib.util.module_from_spec(spec)
with patch.dict(os.environ, SIM_INSTALL_CMD_S="0", SIM_LAUNCH_CMD_S="13", SIM_WINDOW_PREP_MS="975",
                SIM_PRODUCT_S="1", SIM_BOOT_CHECK_S="2", SIM_DEVICE_CHECK_MS="43",
                SIM_WINDOW_WAIT_S="0", SIM_APP_SCRIPT_S="16", SIM_DISPLAY_PREP_MS="127",
                SIM_TUNNEL_S="unknown"):
    spec.loader.exec_module(agent)
assert agent.STARTUP["install_cmd_s"] == 0 and agent.STARTUP["launch_cmd_s"] == 13
assert agent.STARTUP["window_prep_ms"] == 975 and "tunnel_s" not in agent.STARTUP
assert agent.STARTUP["display_prep_ms"] == 127
assert [agent.STARTUP[k] for k in ("product_s", "boot_check_s", "device_check_ms",
                                  "window_wait_s", "app_script_s")] == [1, 2, 43, 0, 16]


def check_window_origin():
    window = agent.Window()
    result = Mock(returncode=0, stdout="37 -120 81 456 972 1600 1200")
    with patch.object(agent.subprocess, "run", return_value=result):
        window.native = False
        assert window.find() == (37, 0, 81, 336, 972)
        window.native = True
        assert window.look() == (37, -120, 81, 456, 972)
    with patch.object(window, "send") as send:
        window.mouse("move", .5, .5)
        initial = send.call_args
        window.read_frame(io.BytesIO(b"-120 81 456 972 0\n"))
        window.mouse("move", .5, .5)
        assert initial == send.call_args


check_window_origin()


def check_typing():
    window = agent.Window()
    strings = ["café", "België", "naïef", "👋🏽", "Ça va? Azerty! €@# ~", "e\u0301", "👩‍💻"]
    with patch.object(agent, "SIM_UDID", "test-device"), patch.object(agent.time, "sleep"), \
            patch.object(window, "send") as send, patch.object(agent.subprocess, "run") as run:
        for text in strings:
            data = text.encode("utf-8")
            run.side_effect = [Mock(returncode=0, stdout=b""), Mock(returncode=0, stdout=data)]
            window.live("t " + base64.b64encode(data).decode())
            copied, read = run.call_args_list
            assert copied.args[0] == ["xcrun", "simctl", "pbcopy", "test-device"]
            assert copied.kwargs["input"] == data and copied.kwargs["capture_output"]
            assert read.args[0] == ["xcrun", "simctl", "pbpaste", "test-device"]
            send.assert_called_once_with("chord 9 cmd")
            run.reset_mock()
            send.reset_mock()
        # A successful command can still leave the previous text on the
        # device. Never paste until it matches, always return the Mac board.
        data = strings[1].encode()
        for synced in (True, False):
            stale = Mock(returncode=0, stdout=b"old")
            run.side_effect = [stale, stale, stale, Mock(returncode=0, stdout=data) if synced else stale, stale]
            try:
                window.type(strings[1])
                assert synced
            except RuntimeError as err:
                assert not synced and strings[1] not in str(err)
            calls = [call.args[0] for call in send.call_args_list]
            assert calls[0] == "clip " + base64.b64encode(data).decode() and calls[-1] == "unclip"
            assert ("chord 9 cmd" in calls) == synced
            send.reset_mock()
        window.type("aZ@!\r\n\t\b")
        window.live("k 123 shift")
        assert [c.args[0] for c in send.call_args_list] == [
            "text YVpAIQ==", "key 36", "key 48", "key 51", "key 123 shift"]
        send.reset_mock()
        for invalid in ("", "a" * 201, "private\x00", "private\ud800", None):
            try:
                window.type(invalid)
                raise AssertionError("invalid input accepted")
            except ValueError as err:
                assert "private" not in str(err)
        send.assert_not_called()
    driver = agent.WebDriver()
    with patch.object(driver, "post") as post:
        driver.type(strings[3])
        post.assert_called_once_with("/wda/keys", {"value": list(strings[3])})

    # Neither HTTP nor live failures may echo typed content in logs or replies.
    handler = Mock(path="/type", wfile=io.BytesIO())
    handler.act.side_effect = lambda path, body: agent.Handler.act(handler, path, body)
    handler.upgrade.return_value = handler.allowed.return_value = True
    payload = json.dumps({"text": "private"}).encode()
    handler.rfile = io.BytesIO(payload)
    handler.headers = {"Content-Length": str(len(payload))}
    messages = ["t " + base64.b64encode(b"private").decode(), "t YQ=="]
    with patch.object(agent, "DEVICE", window), patch.object(agent, "log") as log, \
            patch.object(window, "send", side_effect=[RuntimeError("private"), RuntimeError("private"), None]), \
            patch.object(agent, "read_websocket", return_value=messages):
        agent.Handler.do_POST(handler)
        assert handler.reply.call_args.args[0] == 502 and "private" not in str(handler.reply.call_args)
        agent.Handler.take_input(handler)
        assert handler.wfile.getvalue() == agent.websocket_frame(1, b"refused") + agent.websocket_frame(1, b"typed")
        assert "private" not in str(log.call_args_list) and messages[0] not in str(log.call_args_list)


check_typing()


def check_interruption():
    window = agent.Window()
    old, new = object(), object()
    with patch.object(window, "mouse") as mouse:
        window.live("d 0.1 0.2", old)
        window.live("m 0.3 0.4", old)
        window.live("d 0.5 0.6", new)
        window.lift(old)
        window.live("u 0.1 0.2", old)
        window.live("m 0.3 0.4", old)
        window.live("u 0.7 0.8", new)
        window.lift(new)
        assert [c.args for c in mouse.call_args_list] == [
            ("down", .1, .2), ("move", .3, .4), ("up", .3, .4), ("down", .5, .6), ("up", .7, .8)]
        handler = Mock(wfile=io.BytesIO())
        with patch.object(agent, "DEVICE", window), \
                patch.object(agent, "read_websocket", return_value=["ping", "d 0.2 0.5"]):
            agent.Handler.take_input(handler)
        assert handler.wfile.getvalue() == agent.websocket_frame(1, b"pong")
        mouse.assert_called_with("up", .2, .5)
        assert window.touch is None

    # A timed-out helper may already have applied the command. Do not retry.
    helper = window.input = Mock()
    helper.poll.return_value = None
    helper.stdout.fileno.return_value = 7
    with patch.object(agent.select, "select", return_value=([], [], [])):
        try:
            window.send("key 51")
            assert False, "stuck helper didn't time out"
        except RuntimeError as error:
            assert "did not answer" in str(error)
    helper.kill.assert_called_once()
    helper.stdin.write.assert_called_once_with("key 51\n")
    helper.stdout.readline.assert_not_called()
    for data in (b"\x81", b"\x81\xfe\x01", b"\x81\xff\x00", b"\x81\x81", b"\x81\x84abcdhi"):
        assert list(agent.read_websocket(io.BytesIO(data))) == []
    frames = agent.Frames()
    frames.put(b"stale")
    frames.produced -= 60
    assert frames.after(0, 0) is None
    assert frames.wanted.is_set()
    frames.put(b"new")
    assert frames.after(0, 0)[2] == b"new"
    assert not frames.wanted.is_set(), "a one-off picture must let screenshot capture sleep"
    assert frames.after(2, 0) is None and frames.wanted.is_set()
    frames.put(b"third")
    assert frames.after(2, 0)[2] == b"third"
    assert frames.wanted.is_set(), "a continuing JPEG viewer should prefetch one frame"
    frames.put(b"fourth")
    assert not frames.wanted.is_set(), "prefetch must be bounded"


check_interruption()


def check_requested_pictures():
    # MCP has already seen frame one. It deliberately skips the capture
    # that could have been in flight when it requested a fresh picture.
    frames = agent.Frames()
    frames.put(b"old")
    received = []
    reader = agent.threading.Thread(target=lambda: received.append(frames.after(2, 4)), daemon=True)
    reader.start()
    assert frames.wanted.wait(2)
    frames.put(b"in flight")
    assert frames.wanted.wait(2), "an outstanding request went to sleep until the HTTP timeout"
    frames.put(b"current")
    reader.join(2)
    assert received == [(3, "image/jpeg", b"current")]
    assert not frames.wanted.is_set(), "a one-off MCP request kept capture alive"

    # Two viewers can share the next capture, including after a long pause.
    frames.produced -= 60
    received.clear()
    readers = [agent.threading.Thread(target=lambda: received.append(frames.after(0, 4)), daemon=True)
               for _ in range(2)]
    for reader in readers:
        reader.start()
    assert frames.wanted.wait(2)
    frames.put(b"shared")
    for reader in readers:
        reader.join(2)
    assert received == [(4, "image/jpeg", b"shared")] * 2
    assert not frames.wanted.is_set()

    # Only skip a repeat if this viewer already has that exact picture.
    # MCP, a returning tab and a viewer lagging behind a change all need it.
    frames.put(b"shared")
    assert frames.after(4, 0, changes_only=True) == (5, "image/jpeg", None)
    assert not frames.wanted.is_set(), "a duplicate prefetched a stale picture before the next input"
    assert frames.after(4, 0) == (5, "image/jpeg", b"shared")
    assert frames.after(0, 0, changes_only=True)[2] == b"shared"
    frames.put(b"different")
    frames.put(b"different")
    assert frames.after(5, 0, changes_only=True)[2] == b"different"
    assert frames.wanted.is_set(), "a changing screen should still prefetch"
    assert frames.after(6, 0, changes_only=True)[2] is None
    frames.put(b"different", "image/png")
    assert frames.after(7, 0, changes_only=True) == (8, "image/png", b"different")


check_requested_pictures()

# A slow socket must jump to a complete group, even during rotation. A
# second socket that kept up must see every dependent frame in order.
key = b"\x00\x00\x00\x01\x67\x42\x00\x1f\x00\x00\x00\x01\x65\x88"
delta = b"\x00\x00\x01\x41\x01"
video = agent.Video()
video.publish(delta)
assert video.after(0, 0) is None
video.publish(key)
first, settings, message = video.after(0, 0)
assert settings[1] == "avc1.42001f" and message[0] == 1 and message[9:] == key
video.publish(delta)
second, same, message = video.after(first, 0)
assert same == settings and message[0] == 0 and message[9:] == delta
assert video.after(second, 0) is None
for _ in range(300):
    video.publish(delta)
assert len(video.group) <= agent.MAX_GROUP
video.publish(key)
video.publish(delta)
recent, same, message = video.after(first, 0)
assert same == settings and recent > second + 1 and message[0] == 1
assert video.after(0, 0)[0] == recent
assert video.after(recent, 0)[2][9:] == delta

# Block a socket while the encoder gets more than a full queue ahead,
# then rotate. The same socket must resume at the newest keyframe and
# announce the new decoder even if the H.264 profile hasn't changed.
def check_slow_socket():
    video = agent.Video()
    video.publish(key)
    packets = []

    def write(packet):
        packets.append(packet)
        if len(packets) == 2:
            for _ in range(10):
                video.publish(key)
                for _ in range(29):
                    video.publish(delta)
            video.publish(key + b"recent")
        elif len(packets) == 4:
            video.restart()
            video.publish(key + b"rotated")
        elif len(packets) == 6:
            raise BrokenPipeError

    with tempfile.TemporaryDirectory() as work, patch.object(agent, "VIDEO", video), \
            patch.object(agent, "STOP_FILE", os.path.join(work, "stop")):
        handler = Mock()
        handler.upgrade.return_value = True
        handler.wfile.write.side_effect = write
        agent.Handler.stream_video(handler)
    assert [packet[0] for packet in packets] == [0x81, 0x82, 0x81, 0x82, 0x81, 0x82]
    assert json.loads(packets[2][2:])["first"] == 302
    assert packets[3].endswith(key + b"recent") and packets[5].endswith(key + b"rotated")


check_slow_socket()


def check_resize_gap():
    video = agent.Video()
    video.publish(key)
    video.publish(delta)
    newest = video.latest_us
    packets = []

    def write(packet):
        packets.append(packet)
        if len(packets) == 3:
            video.restart(resizing=True)
        if packet[0] == 0x89:
            video.publish(key + b"turned")
        if len(packets) == 6:
            raise BrokenPipeError

    original = video.after
    with patch.object(agent, "VIDEO", video), \
            patch.object(video, "after", side_effect=lambda n, _: original(n, 0)), \
            patch.object(agent.os.path, "exists", return_value=False):
        handler = Mock()
        handler.wfile.write.side_effect = write
        agent.Handler.stream_video(handler)
    assert [packet[0] for packet in packets] == [0x81, 0x82, 0x82, 0x89, 0x81, 0x82]
    assert json.loads(packets[0][2:])["through_us"] == newest
    assert packets[-1].endswith(key + b"turned")


check_resize_gap()


def check_first_picture():
    window = agent.Window()
    window.native, window.id = True, 44
    with patch.object(agent, "STARTUP", {}), patch.object(agent, "VIDEO", agent.Video()), \
            patch.object(agent, "FRAMES") as pictures, patch.object(agent, "log") as log, \
            patch.object(agent.os.path, "exists", return_value=False):
        # A normal cold start should pay for at most one extra capture.
        with patch.object(agent.VIDEO.changed, "wait_for", return_value=False) as wait:
            pictures.after.return_value = (1, "image/jpeg", b"\xff\xd8\xfftest\xff\xd9")
            window.first_picture()
            assert wait.call_args.kwargs["timeout"] == 3
            pictures.after.assert_called_once_with(0, 16)
            log.assert_called_once_with("window picture is ready")
            assert agent.STARTUP["first_jpeg_ms"] >= 0
            log.reset_mock()
            for frame in [None, (1, "image/jpeg", b"\xff\xd8\xffcut short"), (1, "image/png", b"stuff")]:
                pictures.after.return_value = frame
                window.first_picture()
                log.assert_not_called()
        # A real keyframe can still follow the initial JPEG. Starting
        # with video available should skip the extra capture entirely.
        agent.VIDEO.publish(key)
        assert agent.STARTUP["first_video_ms"] >= agent.STARTUP["first_jpeg_ms"]
        pictures.after.reset_mock()
        window.first_picture()
        pictures.after.assert_not_called()
    for native, settle, expected in [(True, False, True), (True, True, False), (False, False, False)]:
        window.native = native
        with patch.object(agent, "SESSION_ENDS_FILE", "session.ends"), patch.object(agent, "SETTLE", settle), \
                patch.object(window, "start_input"), patch.object(agent.threading, "Thread") as thread:
            window.run()
            targets = [call.kwargs["target"] for call in thread.call_args_list]
            assert (window.first_picture in targets) == expected


check_first_picture()


def check_fast_start():
    window = agent.Window()
    window.native, window.id = True, 44
    with patch.dict(os.environ, SIM_FAST="true"), patch.object(agent, "STARTUP", {}), \
            patch.object(agent, "VIDEO", agent.Video()), patch.object(agent, "FRAMES") as pictures, \
            patch.object(agent.os.path, "exists", return_value=False), patch.object(agent, "log") as log, \
            patch.object(agent.VIDEO.changed, "wait_for", return_value=False):
        pictures.after.side_effect = [None, (1, "image/jpeg", b"\xff\xd8\xffcut"),
                                      (2, "image/jpeg", b"\xff\xd8\xfftest\xff\xd9")]
        window.first_picture()
        assert [c.args for c in pictures.after.call_args_list] == [(0, 13), (0, 13), (1, 13)]
        log.assert_called_once_with("window picture is ready")
        # A first JPEG must also pass the existing black-screen check.
        agent.STARTUP.clear()
        with patch.object(agent.subprocess, "run", return_value=Mock(returncode=1)) as run:
            try:
                window.picture("frame.jpg")
                raise AssertionError("an unlit initial screenshot was accepted")
            except RuntimeError as error:
                assert "black" in str(error)
            assert run.call_args.args[0] == [agent.HELPER, "lit", "frame.jpg"]

    # Advance a simulated clock without opening a stream or starting any tools.
    for fast, native_at, encoder_at, stopped, requested in [
            (True, 4, None, None, False), (True, 20, None, None, True),
            (True, None, 0, 12, False), (True, None, 19, 19, True),
            (True, None, None, 45, True), (False, None, 0, 45, False)]:
        elapsed = 0

        def wait(seconds):
            nonlocal elapsed
            elapsed += seconds
            return native_at is not None and elapsed >= native_at

        def available(_):
            if encoder_at is not None and elapsed >= encoder_at:
                return "ffmpeg"

        ready, helper = Mock(), Mock()
        ready.wait.side_effect = wait
        ready.is_set.return_value = False
        helper.poll.return_value = None
        with patch.dict(os.environ, SIM_FAST=str(fast).lower()), patch.object(agent, "STARTUP", {}), \
                patch.object(agent, "VIDEO", agent.Video()), \
                patch.object(agent, "request_ffmpeg") as request, patch.object(agent.shutil, "which", available), \
                patch.object(agent.time, "monotonic", lambda: elapsed), patch.object(agent, "log"):
            window.watch_first_video(helper, ready)
            assert request.call_count == int(requested)
            assert helper.kill.call_count == int(stopped is not None)
            if stopped is not None:
                assert elapsed == stopped, (stopped, elapsed)

    # A delta and a zero-size window update cannot disarm the first-frame
    # timeout. The first independently decodable packet can.
    for packets in ([b"", delta], [b"", delta, key]):
        data = b"".join(f"0 0 456 972 {len(packet)}\n".encode() + packet for packet in packets)
        with patch.object(agent, "STARTUP", {}), patch.object(agent, "VIDEO", agent.Video()), \
                patch.object(agent.subprocess, "Popen") as start, patch.object(agent.threading, "Thread"), \
                patch.object(agent, "log"):
            start.return_value.__enter__.return_value.stdout = io.BytesIO(data)
            try:
                window.stream()
            except RuntimeError as error:
                assert "helper exited" in str(error)
            assert (agent.STARTUP.get("video_source") == "native") == (key in packets)


check_fast_start()

for model in ["iPad Pro 13-inch (M5)", "iPad mini (A17 Pro)", "iPhone Duo"]:
    assert agent.window_profile(model, 3) == (30, 896)
    assert agent.window_profile(model, 5) == (45, 1152)
assert agent.window_profile("iPhone 17 Pro", 3) == (60, None)

with patch.object(agent, "LOW_BANDWIDTH", True):
    for model, native, expected in [("iPhone 17 Pro", "false", False), ("iPhone", "true", True),
                                    ("iPhone Duo", "false", True), ("iPad", "true", True)]:
        with patch.dict(os.environ, SIM_NAME=model, SIM_NATIVE=native):
            small = agent.Window()
        assert small.native == expected
        assert small.edge == 720 and small.capture["rate"] == 30
        small.width, small.height = 1100, 800
        with patch.object(small, "send") as send:
            small.mouse("down", 1, 1)
            send.assert_called_once_with("down 1099.0 799.0")
    points = agent.WebDriver()
    points.width, points.height = 420, 900
    assert points.video_size() == (336, 720)
    with patch.object(agent, "DEVICE", points), patch.object(points, "tune"), \
            patch.object(agent, "wait_for_ffmpeg"), \
            patch.object(agent.subprocess, "Popen", side_effect=KeyboardInterrupt) as start:
        try:
            agent.encode_pictures()
        except KeyboardInterrupt:
            pass
        command = start.call_args.args[0]
        assert command[command.index("-maxrate") + 1] == "850k"
        assert command[command.index("-vf") + 1].startswith("scale=336:720:")
    with patch.object(small, "look", return_value=(7, 250, 216, 1100, 800)), \
            patch.object(agent.subprocess, "Popen") as start, patch.object(agent.threading, "Thread"), \
            patch.object(agent, "publish_stream"):
        small.record()
        args = start.call_args.args[0]
        assert "avfoundation" in args and "-maxrate" not in args
        assert "scale=720:522" in args[args.index("-vf") + 1]

with tempfile.TemporaryDirectory() as work, \
        patch.dict(os.environ, SIM_NAME="iPhone 18 Pro", SIM_NATIVE="true", RUNNER_TEMP=work):
    phone = agent.Window()
    assert phone.native and phone.edge is None and phone.capture["rate"] == 60
    with patch.object(agent.subprocess, "Popen") as start, patch.object(agent.threading, "Timer"), \
            patch.object(phone, "read_frame", side_effect=[True, EOFError]), \
            patch.object(agent, "VIDEO"), patch.object(agent.shutil, "which", side_effect=[None, "ffmpeg"]), \
            patch.object(agent.time, "sleep"), patch.object(phone, "record", side_effect=KeyboardInterrupt):
        try:
            phone.record_forever()
        except KeyboardInterrupt:
            pass
        assert start.call_args.args[0] == [agent.HELPER, "stream", "0", "60", "4096", "--timings"]
        assert not phone.native and (Path(work) / "ffmpeg.request").exists()
        phone.record.assert_called_once()

# AVFoundation's timestamps make a bitrate cap produce grey pictures.
# Check the actual command, including the fallback used on a busy iPad.
for model, rate in [("iPhone 17 Pro", "60"), ("iPad", "30"), ("iPhone Duo", "30")]:
    with patch.dict(os.environ, SIM_NAME=model), patch.object(agent.os, "cpu_count", return_value=3):
        recorder = agent.Window()
    with patch.object(agent.subprocess, "Popen") as start, patch.object(agent.threading, "Thread"):
        recorder.run()
        assert start.call_count == (0 if rate == "60" else 1)
        helper = start.return_value
        helper.poll.return_value = None
        helper.stdout.readline.return_value = "ok\n"
        recorder.send("down 120 90")
        assert start.call_count == 1 and start.call_args.args[0] == [agent.HELPER, "serve"]
        helper.stdin.write.assert_called_once_with("down 120 90\n")
    recorder.id = 7
    with patch.object(agent.subprocess, "run") as capture:
        with tempfile.TemporaryDirectory() as work:
            target = os.path.join(work, "frame.jpg")
            with open(target, "wb") as file:
                file.write(b"picture")
            assert recorder.picture(target) == b"picture"
        args = capture.call_args.args[0]
        assert ("-R" in args) == (rate == "60")
        if rate != "60":
            assert "-o" in args and args[args.index("-l") + 1] == "7"
    with patch.object(recorder, "look", return_value=(7, 250, 216, 1100, 800)), \
            patch.object(agent.subprocess, "Popen") as start, patch.object(agent.threading, "Thread"), \
            patch.object(agent, "publish_stream"):
        recorder.record()
        args = start.call_args.args[0]
        assert "avfoundation" in args and "-maxrate" not in args and "-bufsize" not in args
        assert args[args.index("-framerate") + 1] == args[args.index("-g") + 1] == rate
        crop = args[args.index("-vf") + 1]
        assert crop.startswith("crop=1100:800:250:216") and ("scale=896:650" in crop) == (rate == "30")

# The 896-pixel video budget never scales touch coordinates. A new encoder
# with the same codec must still be announced before the first rotated IDR.
pad = agent.Window()
pad.left, pad.top, pad.width, pad.height = 534, 225, 536, 778
with patch.object(agent, "VIDEO", video):
    assert pad.read_frame(io.BytesIO(f"250 216 1100 800 {len(key)}\n".encode() + key))
    rotated, changed, message = video.after(recent, 0)
    assert changed[0] > same[0] and changed[1] == same[1] and message[0] == 1
    with patch.object(pad, "send") as send:
        pad.mouse("down", 1, 0.5)
        send.assert_called_once_with("down 1349.0 615.5")
    assert not pad.read_frame(io.BytesIO(b"240 210 1100 800 0\n"))
    assert (pad.left, pad.top) == (240, 210) and video.after(rotated, 0) is None
    with patch.object(pad, "send") as send, patch.object(agent.time, "sleep") as pause:
        pad.tap(.5, .5)
        assert [c.args for c in send.call_args_list] == [("down 789.5 609.5",), ("up 789.5 609.5",)]
        assert pause.call_count == 1 and 0 < pause.call_args.args[0] <= agent.SHORTEST_PRESS
    assert pad.read_frame(io.BytesIO(f"240 210 1100 800 {len(delta)} 66 501 9200\n".encode() + delta))
    clock = video.frame_time(video.latest_us)
    assert clock["press_us"] <= clock["release_us"] <= clock["published_us"]
    assert clock["capture"] == 66 and clock["queue_us"] == 501 and clock["encode_us"] == 9200
    handler = Mock(path=f"/frame-time?us={video.latest_us}")
    agent.Handler.do_GET(handler)
    handler.reply.assert_called_once_with(200, clock)
    for query, status in [("42", 404), ("0;echo", 400)]:
        handler.path = "/frame-time?us=" + query
        agent.Handler.do_GET(handler)
        assert handler.reply.call_args.args[0] == status
    for bad in [b"0 0 100 200 11\nshort", b"0 0 100 200 999999999\n", b"0 0 0 200 0\n",
                b"0 0 100 200 0 99\n", b"0 0 100 200 0 99 10 -15\n"]:
        try:
            pad.read_frame(io.BytesIO(bad))
            raise AssertionError("an invalid frame changed the window")
        except ValueError:
            assert (pad.width, pad.height) == (1100, 800)

assert agent.kind_of("AXStaticText") == "text"
assert agent.kind_of("XCUIElementTypeStaticText") == "text"
assert agent.kind_of("AXSecureTextField") == "secure text field"
assert agent.kind_of("Button") == "button"
assert agent.kind_of("AXButton") == "button"
assert agent.kind_of("XCUIElementTypeOther") == "element"
assert agent.kind_of("AXGenericElement") == "element"

screen = (0, 0, 1.0, 1.0)
# A group is never listed, a button always, a nameless image never.
assert agent.listing("group", "Tab Bar", "", (0, 0.9, 1, 0.1), screen) is None
assert agent.listing("image", "", "", (0, 0, 0.5, 0.5), screen) is None
button = agent.listing("button", " Sign\n in ", "", (0.25, 0.5, 0.5, 0.1), screen, disabled=True)
assert button == {"kind": "button", "label": "Sign in", "value": "", "x": 0.25, "y": 0.5,
                  "width": 0.5, "height": 0.1, "disabled": True}, button
# A text's words are its name, wherever they came from.
text = agent.listing("text", "", "Hello", (0, 0, 0.5, 0.1), screen)
assert text["label"] == "Hello" and text["value"] == "", text
# Off the screen, or cut down to a sliver by its edge.
assert agent.listing("button", "Next", "", (1.2, 0.5, 0.2, 0.1), screen) is None
assert agent.listing("button", "Next", "", (0.999, 0.5, 0.2, 0.1), screen) is None
half = agent.listing("button", "Next", "", (-0.1, 0.5, 0.3, 0.1), screen)
assert half["x"] == 0 and abs(half["width"] - 0.2) < 1e-9, half

# WebDriverAgent's description of a screen.
tree = {"value": {
    "type": "Application", "label": "Skyline", "rect": {"x": 0, "y": 0, "width": 402, "height": 874},
    "isVisible": "1", "isEnabled": "1",
    "children": [
        {"type": "Other", "rect": {"x": 0, "y": 0, "width": 402, "height": 874}, "isVisible": "1",
         "children": [
             {"type": "StaticText", "label": "Welcome", "value": None, "name": "Welcome",
              "rect": {"x": 20, "y": 100, "width": 200, "height": 30}, "isVisible": "1", "isEnabled": "1"},
             {"type": "TextField", "label": "", "value": "Robin", "name": None,
              "rect": {"x": 20, "y": 200, "width": 362, "height": 44}, "isVisible": "1", "isEnabled": "1"},
             {"type": "Button", "label": "Sign in", "rect": {"x": 20, "y": 300, "width": 362, "height": 50},
              "isVisible": "1", "isEnabled": "0"},
             {"type": "Button", "label": "Hidden", "rect": {"x": 20, "y": 400, "width": 362, "height": 50},
              "isVisible": "0", "isEnabled": "1"},
         ]},
    ],
}}
agent.wda = lambda method, path, body=None, timeout=20: tree
device = agent.WebDriver()
device.session, device.width, device.height = "abc", 402, 874
found = device.elements()
assert found["more"] is False
kinds = [(e["kind"], e["label"], e["value"], e.get("disabled", False)) for e in found["elements"]]
assert kinds == [
    ("text", "Welcome", "", False),
    ("text field", "", "Robin", False),
    ("button", "Sign in", "", True),
], kinds


def node(kind, label, box, children=(), **more):
    return dict({"type": kind, "label": label, "isVisible": "1", "isEnabled": "1",
                 "rect": dict(zip(("x", "y", "width", "height"), box)),
                 "children": list(children)}, **more)


# The same route, with a screen as WebDriverAgent described it in a real
# session (#46): a button is drawn with a picture and words of its own, a
# switch is a row with the switch itself inside it, something the app
# describes holds one thing of the same name, and the tabs are buttons in a
# tab bar, of which the open one has the value "1".
tree = {"value": node("Application", "Skyline", (0, 0, 402, 874), [
    node("Other", "Notifications", (173, 33, 18, 18), [
        node("Button", "Notifications", (174.5, 33, 15, 18))]),
    node("Other", "Vertical scroll bar, 2 pages", (369, 116, 30, 675), [
        node("Other", "Vertical scroll bar, 2 pages", (369, 116, 30, 675), value="0%")], value="0%"),
    node("Other", "Vertical scroll bar, 2 pages", (369, 116, 30, 675), value="0%"),
    node("Button", "Run a build", (10, 245, 120, 25), [
        node("Image", "Build", (40, 252, 11, 11)),
        node("StaticText", "Run a build", (10, 245, 120, 25))]),
    node("Switch", "Sounds", (37.5, 493, 329, 29), [
        node("Image", "Volume High", (38, 500, 20, 16)),
        node("StaticText", "Sounds", (38, 497, 88, 21)),
        node("Switch", None, (305, 493, 63, 29), value="0")], value="0"),
    node("Switch", "Alone", (305, 560, 63, 29), value="1"),
    node("Other", "A card", (20, 600, 300, 60), [
        node("StaticText", "Inside the card", (30, 610, 200, 20))]),
    node("TabBar", "Tab Bar", (0, 791, 402, 83), [
        node("Image", "AdditionalDimmingOverlay", (0, 767, 402, 72)),
        node("Button", "Today", (25, 795, 74, 54), [node("Image", "home", (45, 800, 34, 28))], value="1"),
        node("Button", "Notes", (237, 795, 75, 54), [node("Image", "text.pad.header", (259, 800, 30, 26))]),
    ]),
])}
found = device.elements()["elements"]
short = [(e["kind"], e["label"], e["value"], e.get("selected", False)) for e in found]
assert short == [
    ("button", "Notifications", "", False),
    ("element", "Vertical scroll bar, 2 pages", "0%", False),
    ("button", "Run a build", "", False),
    ("switch", "Sounds", "0", False),
    ("switch", "Alone", "1", False),
    ("element", "A card", "", False),
    ("text", "Inside the card", "", False),
    ("tab", "Today", "", True),
    ("tab", "Notes", "", False),
], short
by_name = {e["label"]: e for e in found}
# The row is touched where its switch is; a switch by itself in its middle.
assert (by_name["Sounds"]["touch_x"], by_name["Sounds"]["touch_y"]) == (336.5, 507.5), by_name["Sounds"]
assert "touch_x" not in by_name["Alone"], by_name["Alone"]

# With the tabs known as tabs, what a tab bar covers is seen on this route
# too: a button that reaches under the bar is touched above it, and one that
# lies under it is marked.
tree = {"value": node("Application", "Skyline", (0, 0, 402, 874), [
    node("Button", "Half shown", (20, 760, 200, 60)),
    node("Button", "Under the bar", (20, 800, 200, 40)),
    node("TabBar", "Tab Bar", (0, 791, 402, 83), [
        node("Button", "Today", (25, 795, 74, 54), value="1"),
        node("Button", "Notes", (237, 795, 75, 54)),
    ]),
])}
found = {e["label"]: e for e in device.elements()["elements"]}
assert found["Half shown"]["touch_y"] < 787 and "covered" not in found["Half shown"], found["Half shown"]
assert found["Under the bar"].get("covered") is True, found["Under the bar"]

# What the testing framework writes among the app's errors on this route is
# left out; what the app wrote stays, a line of its own in the middle of it
# too.
STAMP = "2026-12-06 14:39:32.993484+0000 Skyline[4748:20011] "
errors = "".join(line + "\n" for line in [
    'Width = 402;',
    '};',
    '"XC_kAXXCAttributeWindowDisplayId" = 0;',
    '}',
    STAMP + "[notes] there were 0 notes before this one",
    STAMP + "[Default] Received attributes request for element: App element pid: 4748. Attributes: (",
    '"XC_kAXXCAttributeElementType",',
    '"XC_kAXXCAttributeTraits"',
    ')',
    STAMP + "[Default] XCTPerformOnMainRunLoop[not MT]: about to CFRunLoopPerform",
    "written to the errors by the app itself",
    STAMP + "[Default] Checking 'New note' for privileged AX value slot attributes",
    STAMP + "[Default] Replying with attribute values: {",
    '"XC_kAXXCAttributeElementBaseType" = UIApplication;',
    '"XC_kAXXCAttributeFrame" = {',
    'Height = 874;',
    '};',
    '}',
    "Skyline/NotesView.swift:41: Fatal error: A note cannot be called crash",
])
own = agent.App.own(errors, cut=True)
assert own.splitlines() == [
    STAMP + "[notes] there were 0 notes before this one",
    "written to the errors by the app itself",
    "Skyline/NotesView.swift:41: Fatal error: A note cannot be called crash",
], own
# From the start of the file nothing is taken for the end of such a message.
assert agent.App.own("} was printed\n" + STAMP + "[notes] hello\n").splitlines() == [
    "} was printed", STAMP + "[notes] hello"]

# A picture's size is read from the picture.
png = b"\x89PNG\r\n\x1a\n" + b"\x00\x00\x00\rIHDR" + (1206).to_bytes(4, "big") + (2622).to_bytes(4, "big")
assert agent.picture_size(png) == (1206, 2622)
agent.wda = lambda method, path, body=None, timeout=20: tree

# The Simulator's window as the helper described it in a real session: the
# device's side buttons, the screen with what the app shows, the toolbar.
def seen(depth, role, subrole, label, value, box, title="", **flags):
    entry = {"depth": depth, "role": role, "subrole": subrole, "kind": "", "title": title,
             "label": label, "value": value, "help": "", "id": ""}
    if box:
        entry.update(zip(("x", "y", "width", "height"), box))
    entry.update(flags)
    return entry

chrome = [
    seen(0, "AXWindow", "AXStandardWindow", "", "", (572, 81, 456, 972), title="iPhone 17 Pro"),
    seen(1, "AXButton", "", "", "", (572, 302, 18, 36), title="Action", enabled=True),
    seen(1, "AXGroup", "iOSContentGroup", "", "", (599, 161, 402, 874), enabled=True),
]
app = [
    seen(2, "AXStaticText", "", "swiftbridge", "", (759.17, 255, 81.67, 14.33)),
    seen(2, "AXGenericElement", "", "The SwiftBridge mascot, calm", "", (637, 281.33, 326, 181)),
    seen(2, "AXTextField", "", "", "Email", (687, 651, 260, 22)),
    seen(2, "AXTextField", "AXSecureTextField", "", "Password", (687, 711, 260, 21)),
    seen(2, "AXButton", "", "Sign in", "", (639, 761, 322, 50.33)),
    seen(2, "AXGroup", "", "", "", (599, 900, 402, 100)),
    seen(3, "AXButton", "", "Below the screen", "", (639, 1040, 322, 50), selected=True),
    seen(3, "AXButton", "", "Half below", "", (639, 1015, 322, 50), selected=True),
]
after = [
    seen(1, "AXToolbar", "", "", "", (572, 81, 456, 52)),
    seen(2, "AXButton", "", "Home", "", (895, 81, 45, 52), enabled=True),
]

window = agent.Window()
window.left, window.top, window.width, window.height = 572, 81, 456, 972
# A clock that only moves when the agent waits.
clock = [1000.0]
agent.time.time = lambda: clock[0]
agent.time.sleep = lambda seconds: clock.__setitem__(0, clock[0] + seconds)
empty = {"elements": chrome + after, "cut": False}
count = [0]

def reading(answers):
    """A window that gives these answers in turn, and the last one for ever."""
    def read():
        count[0] += 1
        return answers.pop(0) if len(answers) > 1 else answers[0]
    return read

# A device that has not described its screen yet is given time to start.
window.read_window = reading([empty] * 7 + [{"elements": chrome + app + after, "cut": False}])
assert not window.described
found = window.elements()
assert count[0] == 8 and window.described, count
names = [(e["kind"], e["label"], e["value"]) for e in found["elements"]]
assert names == [
    ("text", "swiftbridge", ""),
    ("element", "The SwiftBridge mascot, calm", ""),
    ("text field", "", "Email"),
    ("secure text field", "", "Password"),
    ("button", "Sign in", ""),
    ("button", "Half below", ""),
], names
button = found["elements"][4]
# In the picture's pixels its middle is where the first session had it.
middle = ((button["x"] + button["width"] / 2) * 456, (button["y"] + button["height"] / 2) * 972)
assert abs(middle[0] - 229) < 1.5 and abs(middle[1] - 706) < 1.5, middle
# What hangs over the screen's edge is listed for the part that is on it.
half = found["elements"][5]
assert half.get("selected") is True
assert abs((half["y"] + half["height"]) * 971 - (161 + 874 - 81)) < 0.5, half

# Once it has, an empty screen is only asked about for a few seconds more.
count[0] = 0
window.read_window = reading([empty])
began = clock[0]
assert window.elements() == {"elements": [], "more": False}
assert count[0] == 5 and clock[0] - began == 6.0, (count, clock[0] - began)

# One that has not started yet says so, within the time the CLI waits.
fresh = agent.Window()
fresh.left, fresh.top, fresh.width, fresh.height = 572, 81, 456, 972
fresh.read_window = reading([empty])
began = clock[0]
try:
    fresh.elements()
    raise SystemExit("expected NotYet")
except agent.NotYet:
    pass
assert clock[0] - began == 15.0 and not fresh.described, clock[0] - began
# After a minute and a half of that an answer is given all the same. It says
# for how long nothing was described, and not that the screen is empty.
clock[0] += 80
assert fresh.elements() == {"elements": [], "more": False, "silent": 110}, clock[0] - began
assert fresh.silent and not fresh.described
# From then on it is asked for a few seconds only, as a screen between two
# others would be.
began = clock[0]
assert fresh.elements() == {"elements": [], "more": False, "silent": 116}
assert clock[0] - began == 6.0, clock[0] - began
# When it does start after all, the list is an ordinary one.
fresh.read_window = reading([{"elements": chrome + app + after, "cut": False}])
late = fresh.elements()
assert fresh.described and "silent" not in late and len(late["elements"]) == 6, late
# And an empty screen after that is an empty screen.
fresh.read_window = reading([empty])
assert fresh.elements() == {"elements": [], "more": False}

# Asked right after a touch, it first gives the Simulator time to catch up.
window.read_window = reading([{"elements": chrome + app + after, "cut": False}])
window.touched_at = clock[0] - 0.5
began = clock[0]
window.elements()
assert clock[0] - began == 1.5, clock[0] - began
began = clock[0]
window.elements()
assert clock[0] == began

# A switch names the place to touch it: the switch, not the row's middle.
row = seen(2, "AXCheckBox", "AXSwitch", "Clouds", "1", (619, 900, 362, 28), touch_x=950.0, touch_y=914.0)
far = seen(2, "AXButton", "", "Elsewhere", "", (619, 600, 100, 40), touch_x=0.0, touch_y=0.0)
window.read_window = reading([{"elements": chrome + [row, far] + after, "cut": False}])
found = window.elements()["elements"]
assert found[0]["kind"] == "switch" and found[0]["value"] == "1", found[0]
assert abs(found[0]["touch_x"] * 455 - (950 - 572)) < 0.1 and abs(found[0]["touch_y"] * 971 - (914 - 81)) < 0.1, found[0]
# A place outside the element is not believed.
assert "touch_x" not in found[1], found[1]

# A tab bar, as the helper finds it by position: the open tab says so as a 1.
bar = [
    seen(2, "AXGroup", "", "Tab Bar", "", (599, 952, 402, 83)),
    seen(3, "AXRadioButton", "AXTabButton", "Today", "1", (624, 956, 95, 54)),
    seen(3, "AXRadioButton", "AXTabButton", "Commands", "0", (709, 956, 95, 54)),
    seen(2, "AXGroup", "", "", "", (599, 223, 402, 166)),
    seen(3, "AXHeading", "", "Commands", "", (615, 280, 181, 40)),
    seen(3, "AXTextField", "AXSearchField", "", "build, sim, doctor", (615, 330, 370, 44)),
]
window.read_window = reading([{"elements": chrome + bar + after, "cut": True}])
found = window.elements()
assert found["more"] is True
tabs = [(e["kind"], e["label"], e["value"], e.get("selected", False)) for e in found["elements"]]
assert tabs == [
    ("tab", "Today", "", True),
    ("tab", "Commands", "", False),
    ("heading", "Commands", "", False),
    ("search field", "", "build, sim, doctor", False),
], tabs

# A list goes on behind the tab bar. A row whose middle is on the bar is
# touched in the part of it that shows above the bar, when that is enough;
# one that shows too little, or lies below the bar's top, is said to be
# covered. Rows higher up, and the tabs, are left as they are. The numbers
# are a session's: a touch on the middle of "update" opened a tab.
rows = [
    seen(3, "AXButton", "", "build", "", (632, 800, 334, 61)),
    seen(3, "AXButton", "", "update", "", (632, 922.5, 334, 61)),
    seen(3, "AXButton", "", "doctor", "", (632, 940, 334, 61)),
    seen(3, "AXButton", "", "logs", "", (632, 1001, 334, 61)),
]
window.read_window = reading([{"elements": chrome + bar + rows + after, "cut": False}])
found = {e["label"]: e for e in window.elements()["elements"] if e["kind"] in ("button", "tab")}
assert "touch_y" not in found["build"] and "covered" not in found["build"], found["build"]
update = found["update"]
assert "covered" not in update, update
# In the picture's pixels: above 871, where the bar began, with room to spare.
assert 846 < update["touch_y"] * 971 < 862, update["touch_y"] * 971
assert abs(update["touch_x"] * 455 - 227) < 1.5, update
assert found["doctor"].get("covered") is True and "touch_y" not in found["doctor"], found["doctor"]
assert found["logs"].get("covered") is True, found["logs"]
assert "covered" not in found["Today"] and "touch_y" not in found["Today"], found["Today"]
# On a slow Mac the list is cut short for time, and the tabs, which come
# last, are what is left out. The bar of the last whole list is gone by then:
# in a session a row was tapped through to the bar this way.
window.read_window = reading([{"elements": chrome + rows + after, "cut": True}])
found = {e["label"]: e for e in window.elements()["elements"]}
assert 846 < found["update"]["touch_y"] * 971 < 862 and found["doctor"].get("covered") is True, found
# A whole list without tabs is a screen without a bar, and is believed.
window.read_window = reading([{"elements": chrome + rows + after, "cut": False}])
found = {e["label"]: e for e in window.elements()["elements"]}
assert "touch_y" not in found["update"] and "covered" not in found["doctor"], found
window.read_window = reading([{"elements": chrome + rows + after, "cut": True}])
found = {e["label"]: e for e in window.elements()["elements"]}
assert "touch_y" not in found["update"] and "covered" not in found["doctor"], found
# One tab is no bar, and neither are tabs at the top of the screen.
lone = [{"kind": "tab", "label": "A", "x": 0, "y": 0.9, "width": 0.2, "height": 0.05},
        {"kind": "button", "label": "B", "x": 0, "y": 0.9, "width": 0.2, "height": 0.05}]
agent.under_the_tab_bar(lone, screen)
assert "covered" not in lone[1], lone
high = [{"kind": "tab", "label": "A", "x": 0, "y": 0.1, "width": 0.2, "height": 0.05},
        {"kind": "tab", "label": "B", "x": 0.2, "y": 0.1, "width": 0.2, "height": 0.05},
        {"kind": "button", "label": "C", "x": 0, "y": 0.5, "width": 0.2, "height": 0.05}]
agent.under_the_tab_bar(high, screen)
assert "covered" not in high[2] and "touch_y" not in high[2], high

# A field says what it asks for apart from what it holds. Empty, it holds
# nothing; filled, it still goes by what it asks for. A button that cannot be
# used says so with a 0.
fields = [
    seen(2, "AXTextField", "", "", "Email", (687, 651, 260, 22), placeholder="Email"),
    seen(2, "AXTextField", "", "", "robin@example.com", (687, 711, 260, 22), placeholder="Email"),
    seen(2, "AXTextField", "", "Name", "Robin", (687, 771, 260, 22), placeholder="First name"),
    seen(2, "AXButton", "", "Add", "", (639, 831, 322, 50), enabled=False),
    seen(2, "AXButton", "", "Cancel", "", (639, 891, 322, 50), enabled=True),
]
window.read_window = reading([{"elements": chrome + fields + after, "cut": False}])
found = window.elements()["elements"]
told = [(e["kind"], e["label"], e["value"], e.get("disabled", False)) for e in found]
assert told == [
    ("text field", "Email", "", False),
    ("text field", "Email", "robin@example.com", False),
    ("text field", "Name", "Robin", False),
    ("button", "Add", "", True),
    ("button", "Cancel", "", False),
], told

# The app's process, from what starting it prints and from the device's jobs.
assert agent.App.process("com.example.Skyline: 4321\n") == 4321
assert agent.App.process("") is None and agent.App.process("no number here") is None
jobs = """PID\tStatus\tLabel
-\t0\tcom.apple.springboard.services
911\t0\tUIKitApplication:com.example.Other[0a1b][rb-legacy]
4400\t0\tUIKitApplication:com.example.Skyline[7f3c][rb-legacy]
-\t9\tUIKitApplication:com.example.Gone[22aa][rb-legacy]
"""
assert agent.App.listed_as(jobs, "com.example.Skyline") == 4400
assert agent.App.listed_as(jobs, "com.example.Gone") is None
assert agent.App.listed_as(jobs, "com.example.Sky") is None

# Whether the app runs. The process that was started is asked first, which
# costs nothing; when it is gone the device is asked, and an app that runs
# as another process, after a tap on its icon, is found and no longer said
# to have its output kept.
living, asked = {4321}, []
agent.alive = lambda pid: pid in living
app = agent.App()
app.bundle, app.pid, app.watched = "com.example.Skyline", 4321, True
app.ask_the_device = lambda: asked.append(1)
assert app.running() is True and not asked
living.clear()
listing = [None]
def ask():
    asked.append(1)
    app.listed, app.listed_at, app.listing = listing[0] is not None, clock[0], False
    if listing[0]:
        app.pid, app.watched = listing[0], False
app.ask_the_device = ask
assert app.running(wait=True) is False and len(asked) == 1
# Asked again within a few seconds, the device is left alone.
assert app.running(wait=True) is False and len(asked) == 1
clock[0] += 6
listing[0] = 4400
living.add(4400)
assert app.running(wait=True) is True and len(asked) == 2
assert app.pid == 4400 and app.watched is False
# An app whose process was never known goes by what the device lists.
unknown = agent.App()
unknown.bundle, unknown.pid = "com.example.Skyline", None
unknown.ask_the_device = lambda: setattr(unknown, "listed", False)
assert unknown.running(wait=True) is False
unknown.listed = None
unknown.ask_the_device = lambda: None
unknown.listed_at = 0.0
unknown.listing = False
clock[0] += 6
assert unknown.running(wait=True) is None

# Why it stopped, from a crash report as macOS writes one: a line that says
# whose it is, then the report.
header = {"app_name": "Skyline", "timestamp": "2026-12-06 14:20:11.00 +0000", "bundleID": "com.example.Skyline",
          "bug_type": "309"}
report = {
    "pid": 4321,
    "exception": {"codes": "0x0000000000000001, 0x00000001a2b3c4d5", "type": "EXC_BREAKPOINT", "signal": "SIGTRAP"},
    "termination": {"indicator": "Trace/BPT trap: 5", "namespace": "SIGNAL", "code": 5},
    "asi": {"libswiftCore.dylib": ["Skyline/NotesView.swift:41: Fatal error: A note cannot be called crash"]},
    "faultingThread": 0,
    "threads": [
        {"triggered": True, "frames": [
            {"imageOffset": 2103456, "symbol": "_assertionFailure(_:_:file:line:flags:)", "imageIndex": 1},
            {"imageOffset": 18212, "symbol": "$s7Skyline9NotesViewV3addyyF", "imageIndex": 0,
             "sourceFile": "NotesView.swift", "sourceLine": 41},
            {"imageOffset": 77, "imageIndex": 9},
        ]},
        {"frames": [{"imageOffset": 1, "symbol": "mach_msg2_trap", "imageIndex": 2}]},
    ],
    "usedImages": [{"name": "Skyline"}, {"name": "libswiftCore.dylib"}, {"name": "libsystem_kernel.dylib"}],
}
agent.App.readable = staticmethod(lambda frames: frames)
short = agent.App.in_short(header, report)
assert short["kind"] == "EXC_BREAKPOINT SIGTRAP", short
assert short["said"] == ["Skyline/NotesView.swift:41: Fatal error: A note cannot be called crash"], short
assert short["frames"] == [
    "libswiftCore.dylib  _assertionFailure(_:_:file:line:flags:)",
    "Skyline  $s7Skyline9NotesViewV3addyyF (NotesView.swift:41)",
    "?  0x4d",
], short
assert short["at"].startswith("2026-12-06 14:20:11")
# The simulator's report leaves out what a fatal error said. That is in what
# the app wrote as errors: once as it was written, once as a log message.
errors = """2026-12-06 13:20:30.331751+0000 Skyline[17538:58072] [notes] there were 0 notes before this one
Skyline/NotesView.swift:110: Fatal error: A note cannot be called crash
2026-12-06 13:20:30.342763+0000 Skyline[17538:58072] Skyline/NotesView.swift:110: Fatal error: A note cannot be called crash
"""
assert agent.App.last_words(errors) == "Skyline/NotesView.swift:110: Fatal error: A note cannot be called crash"
assert agent.App.last_words("nothing of the kind\n") is None
# A crash that says nothing of itself is known by its signal.
assert agent.App.in_short(header, {"termination": {"indicator": "Killed: 9"}})["said"] == ["Killed: 9"]

real_time = os.path.getmtime
with tempfile.TemporaryDirectory() as folder:
    def write(name, head, body):
        with open(os.path.join(folder, name), "w", encoding="utf-8") as file:
            file.write(json.dumps(head) + "\n" + json.dumps(body, indent=2))
    write("Other-1.ips", dict(header, bundleID="com.example.Other"), report)
    write("Skyline-1.ips", header, report)
    with open(os.path.join(folder, "Skyline-2.ips"), "w") as file:
        file.write("not a report")
    with open(os.path.join(folder, "notes.txt"), "w") as file:
        file.write("{}")
    app.since = 0.0
    found = app.crash(folder)
    assert found and found["said"][0].endswith("A note cannot be called crash"), found
    # A report from before the app was last started is not about this start.
    app.since = real_time(os.path.join(folder, "Skyline-1.ips")) + 60
    assert app.crash(folder) is None
    # The end of what the app wrote, and nothing for a file that is not there.
    out = os.path.join(folder, "app.out")
    with open(out, "w", encoding="utf-8", newline="") as file:
        file.write("first\n" + "x" * (agent.APP_TAIL * 5) + "\nlast line\n")
    assert agent.App.tail(out).endswith("\nlast line\n") and len(agent.App.tail(out)) == agent.APP_TAIL
    assert agent.App.tail(os.path.join(folder, "none")) == ""
assert app.crash(os.path.join(tempfile.gettempdir(), "no-such-folder-here")) is None

# A window without a device is an error, not an empty screen.
window.read_window = lambda: {"elements": after, "cut": False}
try:
    window.elements()
    raise SystemExit("expected an error")
except RuntimeError as error:
    assert "no device" in str(error)

# A rebuild whose build tool does not find the simulator. These are
# xcodebuild's words (Xcode 26.6) on a runner where the simulator was booted
# and its service was held still: after a minute of waiting it said that
# there was no such device. Session #53 had the first of these lines.
NO_DEVICE = (
    "2026-12-06 20:13:46.559 xcodebuild[8721:30334] Writing error result bundle to /var/T/ResultBundle.xcresult\n"
    "xcodebuild: error: Unable to find a device matching the provided destination specifier:\n"
    "\t\t{ id:04487FFD-F77F-4376-ADA2-C8C444A909F0 }\n"
    "\n"
    "\tThe requested device could not be found because no available devices matched the request.\n"
    "\n"
    "\tAvailable destinations for the \"Skyline\" scheme:\n"
    "\t\t{ platform:iOS Simulator, id:dvtdevice-DVTiOSDeviceSimulatorPlaceholder-iphonesimulator:placeholder,"
    " name:Any iOS Simulator Device }\n"
)
NO_CODE = (
    "/work/Sources/Skyline/NotesView.swift:41:9: error: cannot find 'x' in scope\n"
    "** BUILD FAILED **\n"
)
assert agent.device_not_found(NO_DEVICE) == [
    "xcodebuild: error: Unable to find a device matching the provided destination specifier",
    "The requested device could not be found because no available devices matched the request.",
]
assert agent.device_not_found(
    "xcodebuild: error: Unable to find a destination matching the provided destination specifier:\n"
) == ["xcodebuild: error: Unable to find a destination matching the provided destination specifier"]
assert agent.device_not_found(NO_CODE) == []
# Another complaint of xcodebuild's own is the project's, not the Mac's.
assert agent.device_not_found(
    'xcodebuild: error: The project named "Skyline" does not contain a scheme named "Skylin".\n') == []


class Ran:
    """What a command came to."""

    def __init__(self, code, out="", err=""):
        self.returncode, self.stdout, self.stderr = code, out, err


def compiling(*answers):
    """Compiles with xcodebuild answering as `answers` say, one for each
    time it is run. Gives the outcome (what was returned, or the failure),
    the commands that were run, the stages they were run under, the pauses
    that were made and what was written to the log."""
    rebuild = agent.Rebuild()
    left, ran, stages, pauses, logged = list(answers), [], [], [], []
    real = agent.subprocess.run, agent.log

    def run(command, **how):
        ran.append(command)
        stages.append(rebuild.stage)
        return left.pop(0)

    agent.subprocess.run, agent.log = run, logged.append
    try:
        with patch.object(rebuild.lock, "wait_for", side_effect=lambda check, timeout: pauses.append(timeout)):
            outcome = rebuild.compile("Skyline.xcodeproj")
    except agent.BuildFailed as failure:
        outcome = failure
    finally:
        agent.subprocess.run, agent.log = real
    assert not left, left
    return outcome, ran, stages, pauses, logged


# A build that goes through is run once, and told to wait for the device
# for longer than xcodebuild does by itself.
outcome, ran, stages, pauses, logged = compiling(Ran(0, "done"))
assert outcome == "done" and len(ran) == 1 and stages == ["Compiling"] and not pauses and not logged
command = ran[0]
assert command[:4] == ["nice", "-n", "15", "xcodebuild"], command
assert command[command.index("-destination-timeout") + 1] == str(agent.DEVICE_WAIT) and agent.DEVICE_WAIT > 60
assert command[command.index("-destination") + 1] == "id=" + agent.SIM_UDID and command[-1] == "build"

# The device not found, and found at the second try: the rebuild goes on,
# and the log has what xcodebuild wrote the first time.
outcome, ran, stages, pauses, logged = compiling(Ran(70, "", NO_DEVICE), Ran(0, "done"))
assert outcome == "done", outcome
assert stages == ["Compiling", "Compiling, a second time"] and ran[0] == ran[1], stages
assert pauses == [agent.DEVICE_PAUSE], pauses
assert "did not find the simulator" in logged[0] and any("DVTiOSDeviceSimulatorPlaceholder" in line for line in logged)

# Not found two times: a failure, and the Mac's.
outcome, ran, stages, pauses, logged = compiling(Ran(70, "", NO_DEVICE), Ran(70, "", NO_DEVICE))
assert isinstance(outcome, agent.BuildFailed) and outcome.mac is True and len(ran) == 2
assert outcome.lines == [
    "xcodebuild: error: Unable to find a device matching the provided destination specifier",
    "The requested device could not be found because no available devices matched the request.",
    "xcodebuild was run two times and did not find the simulator either time.",
], outcome.lines

# Code that does not compile is not tried again, and is the code's failure:
# the first time, and also when the device was not found before it.
outcome, ran, stages, pauses, logged = compiling(Ran(65, NO_CODE))
assert isinstance(outcome, agent.BuildFailed) and outcome.mac is False and len(ran) == 1 and not pauses
assert outcome.lines == ["/work/Sources/Skyline/NotesView.swift:41:9: error: cannot find 'x' in scope"], outcome.lines
outcome, ran, stages, pauses, logged = compiling(Ran(70, "", NO_DEVICE), Ran(65, NO_CODE))
assert isinstance(outcome, agent.BuildFailed) and outcome.mac is False and len(ran) == 2
assert outcome.lines[0].endswith("cannot find 'x' in scope"), outcome.lines

# What the session is told of a rebuild says whose failure it was, and no
# longer says so once a later rebuild has gone through.
rebuild = agent.Rebuild()
real_log, agent.log = agent.log, lambda message: None
assert rebuild.report()["mac"] is False


def fails(why):
    def build():
        raise why
    return build


for build, state, mac in (
    (fails(agent.BuildFailed(["no device"], NO_DEVICE, mac=True)), "failed", True),
    (fails(agent.BuildFailed(["x not in scope"], NO_CODE)), "failed", False),
    (fails(agent.BuildFailed(["no device"], NO_DEVICE, mac=True)), "failed", True),
    (lambda: None, "ok", False),
    (fails(OSError("no such tool")), "failed", False),
):
    rebuild.build = build
    rebuild.asked += 1
    rebuild.work()
    told = rebuild.report()
    assert (told["state"], told["mac"], told["finished"]) == (state, mac, rebuild.asked), told
    assert bool(told["errors"]) == (state == "failed"), told
agent.log = real_log


def check_superseded_work():
    # A new edit can arrive while a small runner is still fetching or
    # resolving the destination. Never retry a compile for the older edit.
    for action in ("git", "missing-device", "diagnostics"):
        rebuild = agent.Rebuild()
        rebuild.state = "building"
        rebuild.asked = rebuild.covering = 1
        rebuild.commit = Mock(return_value="old")
        rebuild.check_simulator = Mock()
        commands = []

        def run(command, **kwargs):
            command = command[3:]
            commands.append(command[:2])
            if command[:2] == ["git", "fetch"] and action == "git":
                assert rebuild.ask() == 2
            if command[0] == "xcodebuild":
                rebuild.ask()
                return Ran(70, "", NO_DEVICE if action == "missing-device" else "build failed")
            return Ran(0, "")

        with patch.object(agent, "BRANCH", "main"), patch.object(agent, "SCHEME", "Demo"), \
                patch.object(agent, "SIM_UDID", "test"), patch.object(agent, "log"), \
                patch.object(agent.glob, "glob", return_value=["Demo.xcodeproj"]), \
                patch.object(agent.time, "sleep") as pause, patch.object(agent.subprocess, "run", side_effect=run):
            rebuild.build()
        assert rebuild.asked == 2, (action, commands)
        if action == "git":
            assert commands == [["git", "fetch"]], commands
        else:
            assert sum(cmd[0] == "xcodebuild" for cmd in commands) == 1, commands
        pause.assert_not_called()
        rebuild.check_simulator.assert_not_called()


check_superseded_work()


def check_fetch_retries():
    reset = Ran(128, err="fatal: unable to access origin: Recv failure: Connection reset by peer")
    unavailable = Ran(128, err="fatal: unable to access origin: The requested URL returned error: 503")
    for replies, waits, expected in [
        ([reset, Ran(0)], [1], "ok"),
        ([unavailable, reset, Ran(0)], [1, 2], "ok"),
        ([reset] * 3, [1, 2], "mac"),
        ([Ran(128, err="fatal: Authentication failed")], [], "permanent"),
        ([Ran(128, err="fatal: The requested URL returned error: 403")], [], "permanent"),
        ([Ran(128, err="fatal: couldn't find remote ref refs/heads/main")], [], "permanent"),
    ]:
        rebuild = agent.Rebuild()
        delays = []
        with patch.object(rebuild, "execute", side_effect=replies) as execute, \
                patch.object(rebuild.lock, "wait_for", side_effect=lambda check, timeout: delays.append(timeout)), \
                patch.object(agent, "BRANCH", "main"):
            try:
                rebuild.fetch()
                assert expected == "ok"
            except agent.BuildFailed as failure:
                assert expected == ("mac" if failure.mac else "permanent")
        assert delays == waits and execute.call_count == len(replies)
        assert all(call.args[0][:2] == ["git", "fetch"] and call.args[0][-1] == "refs/heads/main"
                   and 0 < call.args[1] <= 120 for call in execute.call_args_list)

    # A slow failure cannot earn a fresh two-minute allowance.
    rebuild = agent.Rebuild()
    with patch.object(agent.time, "monotonic", side_effect=[0, 119.5]), \
            patch.object(rebuild, "step", side_effect=agent.BuildFailed(["reset"], reset.stderr)) as step, \
            patch.object(rebuild.lock, "wait_for") as pause:
        try:
            rebuild.fetch()
            raise AssertionError("an exhausted fetch timeout was ignored")
        except agent.BuildFailed as failure:
            assert failure.mac
        step.assert_called_once()
        pause.assert_not_called()

    rebuild = agent.Rebuild()
    rebuild.state = "building"
    rebuild.asked = rebuild.covering = 1

    def newer(check, timeout):
        assert rebuild.ask() == 2
        return check()

    with patch.object(rebuild, "execute", return_value=reset) as execute, \
            patch.object(rebuild.lock, "wait_for", side_effect=newer), \
            patch.object(agent, "BRANCH", "main"), patch.object(agent, "SCHEME", "Demo"), \
            patch.object(agent, "SIM_UDID", "test"):
        rebuild.build()
        execute.assert_called_once()
        assert rebuild.superseded()


check_fetch_retries()


def check_new_save_wakes_destination_retry():
    rebuild = agent.Rebuild()
    rebuild.state = "building"
    rebuild.asked = rebuild.covering = 1
    rebuild.recent["a" * 24] = 1
    waiting = agent.threading.Event()
    wait_for = rebuild.lock.wait_for
    errors = []

    def wait(check, timeout):
        waiting.set()
        return wait_for(check, timeout)

    def compile_app():
        try:
            rebuild.compile("Demo.xcodeproj")
        except Exception as error:
            errors.append(error)

    with patch.object(rebuild.lock, "wait_for", side_effect=wait), patch.object(agent, "log"), \
            patch.object(agent, "DEVICE_PAUSE", 10), \
            patch.object(agent.subprocess, "run", return_value=Ran(70, "", NO_DEVICE)) as command:
        worker = agent.threading.Thread(target=compile_app, daemon=True)
        worker.start()
        assert waiting.wait(2)
        assert rebuild.ask({"id": "a" * 24}) == 1 and not rebuild.superseded()
        assert rebuild.ask({"id": "b" * 24}) == 2
        worker.join(timeout=2)
        assert not worker.is_alive() and not errors, errors
        command.assert_called_once()


check_new_save_wakes_destination_retry()


def check_live_saves(folder):
    root = Path(folder)
    (root / "project.yml").touch()
    (root / "Demo.xcodeproj").mkdir()
    app = root / "build/Build/Products/Debug-iphonesimulator/Demo.app"
    app.mkdir(parents=True)
    (app / "Info.plist").write_bytes(agent.plistlib.dumps({"CFBundleIdentifier": "example.demo"}))
    rebuild = agent.Rebuild()
    rebuild.commit = Mock(side_effect=["first", "latest", "bad", "recovered", "installing",
                                       "newer", "retry", "retry"])
    commands = []
    settings = None

    def run(command, **options):
        assert command[:3] == ["nice", "-n", "15"]
        commands.append(command[3:])
        if command[3] == "xcodebuild":
            if "-showBuildSettings" in command:
                assert "-json" in command and command[command.index("-scheme") + 1] == "Demo"
                assert "Debug" in command and "id=test" in command
                assert settings is not None, "the only app needs no extra Xcode query"
                return settings
            assert command[command.index("-jobs") + 1] == "2"
            assert "COMPILER_INDEX_STORE_ENABLE=NO" in command
            if rebuild.covering == 1:
                # Typing continued during the first compile. A lost
                # response to an old request must not supersede the latest.
                assert rebuild.ask({"id": "b" * 24}) == 2
                assert rebuild.ask({"id": "c" * 24, "sync_ms": 56, "saved_at_ms": 1000,
                                    "detection_ms": 180, "sha": "ignored"}) == 3
                assert rebuild.ask({"id": "a" * 24}) == 1
                assert rebuild.report()["finished"] == 0
            if rebuild.covering == 4:
                return Ran(65, NO_CODE)
        if command[3:6] == ["xcrun", "simctl", "install"] and rebuild.covering == 6:
            assert rebuild.ask() == 7
        if command[3:6] == ["xcrun", "simctl", "launch"] and rebuild.covering == 8:
            return Ran(1, "", "launch failed")
        return Ran(0, "example.demo: 123")

    with patch.object(agent, "WORKSPACE", folder), patch.object(agent, "BRANCH", "main"), \
            patch.object(agent, "SCHEME", "Demo"), patch.object(agent, "SIM_UDID", "test"), \
            patch.object(agent.os, "cpu_count", return_value=3), patch.object(agent, "log"), \
            patch.object(agent.threading, "Thread") as thread, patch.object(agent, "APP") as running, \
            patch.object(agent.sim_runtime, "check_device") as probe, \
            patch.object(agent.subprocess, "run", side_effect=run):
        running.launching.return_value = ["xcrun", "simctl", "launch", "test", "example.demo"]
        assert rebuild.ask({"id": "a" * 24}) == 1
        rebuild.work()
        thread.assert_called_once()
        report = rebuild.report()
        assert report["state"] == "ok" and report["finished"] == 3 and rebuild.built == "latest", report
        assert len([c for c in commands if c[0] == "xcodebuild"]) == 2
        assert len([c for c in commands if c[:3] == ["xcrun", "simctl", "install"]]) == 1
        probe.assert_called_once_with("test", timeout=5)
        running.launched.assert_called_once()
        timings = report["timings"]
        assert timings["sync_ms"] == 56 and timings["detection_ms"] == 180 and "sha" not in timings
        assert all(timings[k] >= 0 for k in ("queue_ms", "fetch_ms", "project_ms", "compile_ms",
                                              "install_ms", "launch_ms", "launched_us"))
        assert "--use-cache" in next(c for c in commands if c[0] == "xcodegen")
        assert rebuild.ask({"id": "c" * 24}) == 3 and rebuild.report() == report
        (root / ".xcodegen-version").touch()
        commands.clear()
        assert rebuild.ask({}) == 4
        rebuild.work()
        report = rebuild.report()
        assert report["state"] == "failed" and report["errors"] and not report["did"]
        assert rebuild.built == "latest" and running.launched.call_count == 1
        assert ["xcodegen", "generate", "--quiet"] in commands
        assert rebuild.ask() == 5
        assert not rebuild.report()["errors"]
        rebuild.work()
        assert rebuild.report()["state"] == "ok" and rebuild.built == "recovered"
        assert running.launched.call_count == 2
        commands.clear()
        assert rebuild.ask() == 6
        rebuild.work()
        # A newer request during install must not leave the old app stopped.
        assert [c[2] for c in commands if c[0] == "xcrun"] == ["install", "launch", "install", "launch"]
        assert rebuild.report()["finished"] == 7 and rebuild.built == "newer"
        assert running.launched.call_count == 4
        with patch.object(rebuild, "check_simulator") as check:
            assert rebuild.ask() == 8
            rebuild.work()
            check.assert_called_once()
            assert rebuild.report()["state"] == "failed" and not rebuild.built
        commands.clear()
        assert rebuild.ask() == 9
        rebuild.work()
        assert [c[2] for c in commands if c[0] == "xcrun"] == ["install", "launch"]
        assert rebuild.report()["state"] == "ok" and rebuild.built == "retry"
        assert running.launched.call_count == 5

        # A product rename can leave the old bundle first alphabetically.
        # Both products can have the same identifier. Only the scheme says
        # which one the user just built.
        renamed = app.with_name("Zomer Demo.app")
        renamed.mkdir()
        (renamed / "Info.plist").write_bytes((app / "Info.plist").read_bytes())
        def products(*targets):
            return Ran(0, json.dumps([{"buildSettings": item} for item in targets]))

        rebuild.commit = Mock(side_effect=["rename", "uncertain", "missing", "conflict", "multiple", "invalid"])
        running.bundle = "example.demo"
        target = {"PRODUCT_TYPE": "com.apple.product-type.application", "WRAPPER_NAME": renamed.name,
                  "PRODUCT_BUNDLE_IDENTIFIER": "example.demo"}
        settings = products(target, {"PRODUCT_TYPE": "com.apple.product-type.framework",
                                     "WRAPPER_NAME": "Lib.framework"})
        commands.clear()
        rebuild.ask()
        rebuild.work()
        installs = [c[-1] for c in commands if c[:3] == ["xcrun", "simctl", "install"]]
        assert installs == [str(renamed)], installs
        assert rebuild.built == "rename"
        for settings in (Ran(1, "private build setting"),
                         products(dict(target, WRAPPER_NAME="Gone.app")),
                         products(dict(target, PRODUCT_BUNDLE_IDENTIFIER="other")),
                         products(target, dict(target, WRAPPER_NAME=app.name)),
                         Ran(0, "private build setting")):
            commands.clear()
            rebuild.ask()
            rebuild.work()
            assert rebuild.report()["state"] == "failed" and rebuild.built == "rename"
            assert "private build setting" not in str(rebuild.report())
            assert not any(c[0] == "xcrun" for c in commands), commands
        for value in (42, "", "refs/heads/main", ["a" * 24]):
            try:
                rebuild.ask({"id": value})
                assert False, "bad request ID was accepted"
            except ValueError:
                pass

        commands.clear()
        settings = products(target)
        rebuild.commit = Mock(return_value="gone")
        probe.side_effect = agent.sim_runtime.DeviceLost("simulator stopped")
        with patch.object(agent.time, "sleep"), patch.object(agent, "session_ends", return_value=0):
            rebuild.ask()
            rebuild.work()
        report = rebuild.report()
        assert report["state"] == "failed" and report["mac"] and "fresh runner" in str(report)
        assert not any(c[0] == "xcrun" for c in commands) and rebuild.built == "rename"


with tempfile.TemporaryDirectory() as work:
    check_live_saves(work)


# Before a session opens for someone who reads the screen's list, the device
# is asked for the list and for pictures until both come quickly. In session
# #56, on a Mac with three cores, the first list took 72 seconds and the
# pictures after it 26, 12 and 15, with about one second each two minutes on.
def settling(answers):
    """Settles a window whose lists and pictures take what `answers` say, in
    the order they are asked for: ("list", seconds), ("empty", seconds) for
    a list from a device that has not described its screen yet, or
    ("picture", seconds), with None for one that does not come. When they
    run out, the last one or, after a picture, the last two are given again
    and again. Gives what was logged, how long it took and how many answers
    were used."""
    window = agent.Window()
    clock, used, logged, wrong = [5000.0], [0], [], []
    again = 2 if answers[-1][0] == "picture" else 1

    def answer(kinds, lost):
        at = used[0] if used[0] < len(answers) else len(answers) - again + (used[0] - len(answers)) % again
        used[0] += 1
        asked, took = answers[at]
        if asked not in kinds:
            # Written down as well, since settling takes a failure for a
            # Mac that did not answer.
            wrong.append((kinds, answers[at], used[0]))
            raise AssertionError(wrong[-1])
        if took is None:
            clock[0] += lost
            raise RuntimeError("it did not come")
        clock[0] += took
        if asked == "list":
            window.described = True

    def elements(patience=None):
        # Settling looks once, and does not wait as an answer to somebody does.
        if patience != 0:
            wrong.append(("patience", patience))
        answer(("list", "empty"), 25)

    window.elements = elements
    window.picture = lambda target: answer(("picture",), 15)
    real = agent.time.time, agent.time.sleep, agent.log
    agent.time.time = lambda: clock[0]
    agent.time.sleep = lambda seconds: clock.__setitem__(0, clock[0] + seconds)
    agent.log = logged.append
    try:
        window.settle()
    finally:
        agent.time.time, agent.time.sleep, agent.log = real
    assert not wrong, wrong
    return logged, clock[0] - 5000.0, used[0]


# A Mac that answers quickly from the start: three rounds, and no waiting.
assert agent.SETTLE_ROUNDS == 3
logged, took, used = settling([
    ("list", 1.2), ("picture", 0.8), ("list", 1.0), ("picture", 0.9), ("list", 1.1), ("picture", 0.7)])
assert logged == ["settled after 6 s and 3 tries: the list took 1.1 s and a picture 0.7 s"], logged
assert used == 6 and abs(took - 5.7) < 1e-6, (used, took)

# A busy one: the helper does not come to an end, then the device has
# nothing to say yet, and no picture is taken in that time. Then both come
# slowly, then quickly twice, then a slow list again, which means starting
# to count anew.
logged, took, used = settling([
    ("list", None), ("empty", 2.0),
    ("list", 9.0), ("picture", 12.0),
    ("list", 1.5), ("picture", 6.0),
    ("list", 1.2), ("picture", 0.9),
    ("list", 1.0), ("picture", 0.8),
    ("list", 5.0), ("picture", 1.0),
    ("list", 1.1), ("picture", 0.8),
    ("list", 1.0), ("picture", 0.7),
    ("list", 0.9), ("picture", 0.7),
])
assert logged == ["settled after 91 s and 10 tries: the list took 0.9 s and a picture 0.7 s"], logged
assert used == 18

# One that stays busy is not waited for without end, and the log says so.
logged, took, used = settling([("list", 10.0), ("picture", 10.0)])
assert len(logged) == 1 and logged[0].startswith("not settled after "), logged
assert logged[0].endswith("the list took 10.0 s and a picture 10.0 s; the session opens all the same"), logged
assert agent.SETTLE_LIMIT <= took < agent.SETTLE_LIMIT + 25, took
logged, took, used = settling([("list", 1.0), ("picture", None)])
assert logged[0].endswith("the list took 1.0 s and a picture too long; the session opens all the same"), logged

# A device that never describes its screen, or a screen that names nothing:
# looked at lightly, never pictured, and given up on after the same time.
logged, took, used = settling([("empty", 1.0)])
assert len(logged) == 1 and logged[0].startswith("not settled after "), logged
assert logged[0].endswith("the device has not described its screen; the session opens all the same"), logged
assert agent.SETTLE_LIMIT <= took < agent.SETTLE_LIMIT + 6, took
assert used == round(took / (1.0 + agent.SETTLE_PAUSE)), (used, took)

# The route without a window is not waited for, and says a line that the
# workflow's wait ends on all the same.
logged = []
real_log, agent.log = agent.log, logged.append
agent.WebDriver().settle()
agent.log = real_log
assert len(logged) == 1 and "settled" in logged[0], logged

# The session's end is read from the file the workflow writes when it opens
# the session: nothing before that, and nothing from a file half written.
with tempfile.TemporaryDirectory() as folder:
    agent.SESSION_ENDS_FILE = os.path.join(folder, "session.ends")
    assert agent.session_ends() == 0.0
    with open(agent.SESSION_ENDS_FILE, "w") as file:
        file.write("")
    assert agent.session_ends() == 0.0
    os.remove(agent.SESSION_ENDS_FILE)

    # Nobody can come before the session is open, however long that takes:
    # the session is ended for want of visitors only that long after it opened.
    clock, ended = [9000.0], []

    def passing(seconds):
        clock[0] += seconds
        if clock[0] >= 9400.0 and not os.path.exists(agent.SESSION_ENDS_FILE):
            with open(agent.SESSION_ENDS_FILE, "w") as file:
                file.write("1796574413\n")

    real = agent.time.time, agent.time.sleep, agent.log, agent.end_session
    agent.time.time, agent.time.sleep = (lambda: clock[0]), passing
    agent.log, agent.end_session = (lambda message: None), (lambda: ended.append(clock[0]))
    agent.last_seen = 9000.0
    try:
        agent.watch_idle()
    finally:
        agent.time.time, agent.time.sleep, agent.log, agent.end_session = real
    assert agent.session_ends() == 1796574413.0
    assert len(ended) == 1 and 9400.0 + agent.IDLE_SECONDS < ended[0] <= 9400.0 + agent.IDLE_SECONDS + 6, ended
    agent.SESSION_ENDS_FILE = ""
# A device that vanished between compiling and installing is a failure of
# the Mac. The UI must not tell the user to fix their Swift code.
with patch.object(agent.subprocess, "run", return_value=Ran(1, "failed")), \
        patch.object(agent.sim_runtime, "inventory", return_value=[]):
    try:
        agent.Rebuild().step("Installing", ["xcrun", "simctl", "install"], 150)
        raise AssertionError("an install on a missing device succeeded")
    except agent.BuildFailed as failure:
        assert failure.mac and "disappeared" in str(failure)

with patch.object(agent.subprocess, "run", side_effect=agent.subprocess.TimeoutExpired("simctl", 90)):
    try:
        agent.Rebuild().step("Launching", ["xcrun", "simctl", "launch"], 90)
        raise AssertionError("a timed out launch succeeded")
    except agent.BuildFailed as failure:
        assert failure.mac and "90 seconds" in str(failure)


def check_device_watch(folder):
    stop = str(Path(folder) / "stop")
    lost = agent.threading.Event()
    gone = agent.sim_runtime.DeviceLost("device disappeared")
    busy = agent.sim_runtime.SimulatorError("timed out")
    handler = Mock(path="/health", headers={"Authorization": "Bearer test"})
    handler.allowed.side_effect = lambda: agent.Handler.allowed(handler)
    with patch.object(agent, "DEVICE_LOST", lost), patch.object(agent, "STOP_FILE", stop), \
            patch.object(agent, "last_seen", 7), patch.object(agent, "TOKEN", "test"), \
            patch.object(agent, "SIM_UDID", "test-phone"), patch.object(agent, "APP") as app, \
            patch.object(agent, "log"), patch.object(agent.time, "time", return_value=10), \
            patch.object(agent, "session_ends", side_effect=[0, 100, 100, 100, 100, 100]), \
            patch.object(agent.time, "sleep") as pause, patch.object(lost, "wait", return_value=False) as wait, \
            patch.object(agent.sim_runtime, "check_device", side_effect=[busy, gone, None, gone, gone]) as probe:
        agent.Handler.do_GET(handler)
        handler.reply.assert_called_once_with(200, {"ok": True})
        assert agent.last_seen == 7 and not probe.called
        agent.watch_device()
        app.running.assert_not_called()
        assert agent.last_seen == 7 and lost.is_set()
        assert [c.args for c in wait.call_args_list] == [(30,)] * 3
        assert [c.args for c in pause.call_args_list] == [(1,), (2,), (2,), (45,)]
        assert Path(stop).is_file() and "fresh runner" in Path(stop + ".error").read_text()
        for path in ("/info", "/frame", "/health", "/tap", "/reload"):
            handler.path = path
            handler.reply.reset_mock()
            if path in ("/tap", "/reload"):
                agent.Handler.do_POST(handler)
            else:
                agent.Handler.do_GET(handler)
            handler.reply.assert_called_once_with(410, {"code": "simulator_unavailable", "error": agent.DEVICE_ERROR},
                                                  extra={"Connection": "close"})
        handler.path = "/stop"
        assert agent.Handler.allowed(handler)
        handler.path = "/info"
        handler.headers = {}
        assert not agent.Handler.allowed(handler)
        handler.reply.assert_called_with(401, {"error": "unauthorized"})
        with patch.object(agent, "session_ends", return_value=100):
            agent.watch_device()
        assert probe.call_count == 5


with tempfile.TemporaryDirectory() as work:
    check_device_watch(work)
print("ok")
