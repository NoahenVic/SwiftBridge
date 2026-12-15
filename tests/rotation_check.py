"""Continuous, low-cost decoder for the manual Device Hub rotation check."""
from contextlib import contextmanager, suppress
import json
import queue
import subprocess
import threading
import time


GRID_BYTES = 40 * 40 * 3


def demo_state(pixels, width, height):
    """Recognize the app by its center, aspect and SwiftUI orientation bar."""
    votes = [0, 0, 0]
    rows = [[0] * 40 for _ in votes]
    columns = [[0] * 40 for _ in votes]
    yellow = cyan = 0
    for offset in range(0, GRID_BYTES, 3):
        y, x = divmod(offset // 3, 40)
        r, g, b = pixels[offset:offset+3]
        if 10 <= x < 30 and 4 <= y < 19 and g > 155:
            yellow += r > 155 and b < 100
            cyan += b > 155 and r < 100
        if r > max(g, b) + 46:
            color = 0
        elif g > max(r, b) + 46:
            color = 1
        elif b > max(r, g) + 46:
            color = 2
        else:
            continue
        if 15 <= x < 25 and 15 <= y < 25:
            votes[color] += 1
        rows[color][y] += 1
        columns[color][x] += 1
    if max(votes) < 60:
        return None
    channel = votes.index(max(votes))
    w, h = max(rows[channel]) * width, max(columns[channel]) * height
    if w > h and cyan >= 3 and cyan > yellow:
        return "landscape", channel
    if h > w and yellow >= 3 and yellow > cyan:
        return "portrait", channel
    return None


def packets(packet):
    """Keep reading the same socket across changes of geometry and codec."""
    announcement = None
    need_key = True
    while True:
        kind, data = packet()
        when = time.monotonic()
        if kind == 0x89:
            continue
        if kind == 0x81:
            announcement = json.loads(data)
            assert announcement["codec"].startswith("avc1.")
            need_key = True
            continue
        assert kind == 0x82 and len(data) > 9 and announcement
        assert not need_key or data[0] == 1, "A new encoder must start with a keyframe"
        need_key = False
        stamp = int.from_bytes(data[1:9], "big")
        yield (when, stamp, bool(data[0]), announcement), data[9:]


@contextmanager
def watch(packet):
    """Keep a single ffmpeg running. The sender disables B-frames, so one
    input access unit corresponds to one output picture in the same order.
    Record arrival before decoding. Neither taps nor /info block the reader."""
    decoder = subprocess.Popen([
        "ffmpeg", "-v", "error", "-f", "h264", "-threads", "1", "-flags", "low_delay",
        "-probesize", "32", "-analyzeduration", "0", "-i", "pipe:0",
        "-filter_threads", "1", "-vf", "scale=40:40:flags=neighbor",
        "-fps_mode", "passthrough", "-threads", "1", "-f", "rawvideo",
        "-pix_fmt", "rgb24", "-flush_packets", "1", "pipe:1",
    ], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    stamps = queue.Queue(maxsize=256)
    pictures = queue.Queue(maxsize=300)
    stopped = threading.Event()
    errors = queue.SimpleQueue()

    def feed():
        try:
            for meta, frame in packets(packet):
                if stopped.is_set():
                    return
                stamps.put_nowait(meta)
                decoder.stdin.write(frame)
                decoder.stdin.flush()
        except Exception as error:
            errors.put(error)

    def read():
        try:
            while not stopped.is_set():
                pixels = decoder.stdout.read(GRID_BYTES)
                if len(pixels) != GRID_BYTES:
                    raise RuntimeError("The live H.264 decoder stopped.")
                received, stamp, key, settings = stamps.get_nowait()
                if stamp < settings.get("through_us", 0):
                    continue
                state = demo_state(pixels, settings["width"], settings["height"])
                if pictures.full():
                    with suppress(queue.Empty):
                        pictures.get_nowait()
                pictures.put_nowait((received, stamp, key, state))
        except Exception as error:
            errors.put(error)

    def next_picture(deadline):
        while time.monotonic() < deadline:
            if not errors.empty():
                raise errors.get_nowait()
            try:
                return pictures.get(timeout=.25)
            except queue.Empty:
                pass
        raise AssertionError("Timed out waiting for the demo on the same video socket.")

    threads = [threading.Thread(target=target, daemon=True) for target in (feed, read)]
    for thread in threads:
        thread.start()
    try:
        yield next_picture
    finally:
        stopped.set()
        with suppress(OSError):
            packet.stop()
        decoder.kill()
        decoder.wait(timeout=5)
        for thread in threads:
            thread.join(timeout=3)
        with suppress(BrokenPipeError):
            decoder.stdin.close()
        decoder.stdout.close()


def wait_for(next_picture, start, pose, color, timeout=45):
    deadline = start + timeout
    while True:
        received, stamp, key, state = next_picture(deadline)
        if received >= start and state == (pose, color):
            return received, stamp, key


def turns(next_picture, request, button, device):
    """Turn both ways, tapping the app immediately after each visible turn."""
    wait_for(next_picture, time.monotonic(), "portrait", 0, 90)
    start = time.monotonic()
    count = 0
    while time.monotonic() - start < 5:
        received = next_picture(start + 15)[0]
        count += received >= start + 1
    print(f"{device} live decoded motion: {count / (time.monotonic() - start - 1):.1f} fps")
    color = 0
    measurements = []
    for direction, pose in [("left", "landscape"), ("right", "portrait"),
                            ("right", "landscape"), ("left", "portrait")]:
        target = button(direction)
        start = time.monotonic()
        request("tap", target)
        accepted = time.monotonic()
        received, stamp, key = wait_for(next_picture, start, pose, color)
        tapped = time.monotonic()
        request("tap", {"x": .5, "y": .5})
        color = 1 - color
        changed, _, _ = wait_for(next_picture, tapped, pose, color)
        row = {
            "device": device, "direction": direction, "pose": pose, "keyframe": key,
            "accepted_ms": round((accepted - start) * 1000, 1),
            "mac_packet_ms": round((received - start) * 1000, 1),
            "post_rotation_tap_ms": round((changed - tapped) * 1000, 1),
        }
        try:
            timing = request(f"frame-time?us={stamp}")
        except OSError:
            print("No capture timings for this frame (ffmpeg fallback or expired sample).")
        else:
            queue_us, encode_us = timing["queue_us"], timing["encode_us"]
            row.update(queue_ms=queue_us / 1000, encode_ms=encode_us / 1000,
                       to_capture_estimate_ms=max(0, row["mac_packet_ms"] - (queue_us + encode_us) / 1000))
        measurements.append(row)
        print("Device Hub timings", json.dumps(row))
    return measurements
