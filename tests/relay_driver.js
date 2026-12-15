// Real browser, HTTP, WebSockets and codecs. Only the Mac's display, input
// helper and build are synthetic. This script runs in the optional test page.
(() => {
  const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  async function until(check, message, limit = 6500) {
    const end = performance.now() + limit;
    while (performance.now() < end) {
      if (await check()) return;
      await wait(20);
    }
    throw Error(message);
  }
  async function fixture(command = {}) {
    const reply = await fetch("fixture", { method: "POST", body: JSON.stringify(command) });
    assert(reply.ok, "fixture did not answer");
    const data = await reply.json();
    data.checks = Number(reply.headers.get("X-Status-Checks"));
    return data;
  }
  const fail = error => fixture({ result: { ok: false,
    error: String(error).replaceAll(location.origin + location.pathname, "viewer/") } })
    .catch(() => {}); // The harness times out if the relay itself is down.
  window.addEventListener("error", event => fail(event.error || event.message));
  window.addEventListener("unhandledrejection", event => fail(event.reason));

  // Generate independently decodable clips once. Play back on the agent's
  // clock so the browser is not also encoding during the motion measurement.
  async function clip(names, fixed) {
    const wide = names[0].endsWith("-wide");
    const canvas = document.createElement("canvas");
    canvas.width = fixed || wide ? 720 : 480;
    canvas.height = fixed || !wide ? 720 : 480;
    const { width, height } = canvas;
    const ctx = canvas.getContext("2d");
    const output = [];
    const encoder = new VideoEncoder({ error: fail, output(chunk) {
      const bytes = new Uint8Array(chunk.byteLength);
      chunk.copyTo(bytes);
      output.push(btoa(String.fromCharCode(...bytes)));
    } });
    encoder.configure({ codec: "avc1.42001f", width, height, bitrate: 1000000, framerate: 40,
      latencyMode: "realtime", avc: { format: "annexb" } });
    for (const [i, name] of names.entries()) {
      const landscape = name.endsWith("-wide");
      const w = landscape ? 720 : 480, h = landscape ? 480 : 720;
      const x = (width - w) / 2, y = (height - h) / 2;
      ctx.fillStyle = "#232323";
      ctx.fillRect(0, 0, width, height);
      ctx.fillStyle = name.startsWith("green") ? "lime" : name.split("-")[0];
      ctx.fillRect(x, y, w, h);
      ctx.fillStyle = landscape ? "cyan" : "yellow";
      ctx.fillRect(x + w * .36, y + h * .21, w * .28, h * .08);
      ctx.fillStyle = "white";
      ctx.fillRect(x + i * 11 % (w - 30), y + h * .8, 24, 24);
      ctx.fillRect(width * .67 - 12, height * .70 - 12, 24, 24);
      const frame = new VideoFrame(canvas, { timestamp: i * 25000 });
      encoder.encode(frame, { keyFrame: i === 0 });
      frame.close();
      if (encoder.encodeQueueSize > 3) await wait(8);
    }
    await encoder.flush();
    encoder.close();
    assert(output.length === names.length, "incomplete synthetic clip");
    return output;
  }

  async function check() {
    const { fixed, frames: sent, resume } = await fixture();
    const video = document.getElementById("video");
    const surface = document.getElementById("surface");
    surface.setPointerCapture = () => {}; // No physical mouse in the test.
    const snapshot = () => window.swiftBridgeBenchmark.snapshot();
    const sees = channel => canAct() && !video.hidden && video.getContext("2d")
      .getImageData(video.width / 2, video.height / 2, 1, 1).data[channel] > 170;
    function click(x = .5, y = .5) {
      const box = surface.getBoundingClientRect();
      for (const type of ["pointerdown", "pointerup"]) surface.dispatchEvent(new PointerEvent(type, {
        pointerId: 7, button: 0, clientX: box.left + box.width * x,
        clientY: box.top + box.height * y,
      }));
    }
    if (resume) {
      // The app was already running when the other CLI opened this page.
      // Count the first usable frame and require a visible response.
      const channel = resume.color === "red" ? 0 : 1;
      await until(() => sees(channel), "resume missed the current app color");
      const app_ms = Date.now() - resume.started;
      const title = document.getElementById("device").title;
      const shown = /Reopen request to first picture (\d+) ms/.exec(title);
      assert(shown && Number(shown[1]) <= app_ms, "reopen included the original launch time");
      click();
      await until(() => sees(1 - channel), "first tap after resume did not change the app");
      const response_ms = Date.now() - resume.started;
      return fixture({ result: { ok: true, app_ms, response_ms } });
    }

    const clips = {};
    for (const name of ["red", "green", "blue", "red-wide", "green-wide"])
      clips[name] = await clip(Array(name === "red" ? 40 : 1).fill(name), fixed);
    if (fixed) clips.turns = await clip(["green", "green-wide", "red-wide", "red", "green",
      "green-wide", "red-wide", "red", "green", "red"], true);
    const { stall } = await fixture({ clips });
    await until(() => sees(0), "initial red frame missing");
    click();
    await until(() => sees(1), "tap did not turn the demo green");
    const directions = ["left", "right", "right", "left"];
    for (const [i, direction] of directions.entries()) {
      const pose = i % 2 ? "portrait" : "landscape";
      click(direction === "left" ? .3 : .7, .05);
      await until(() => {
        const response = snapshot().responses.at(-1);
        return response?.kind === "rotation" && response.to === pose && sees(1 - i % 2);
      }, direction + " rotation did not show " + pose);
      assert(fixed ? video.width === video.height : (video.width > video.height) === (pose === "landscape"),
        "unexpected video geometry");
      click(.67, .70);
      await until(() => sees(i % 2), "tap after rotation missed its control");
    }
    click();
    await until(() => sees(0), "tap did not restore red");
    await until(() => live?.readyState === WebSocket.OPEN, "live keyboard did not connect");
    const field = document.getElementById("keyboard");
    function key(key, modifiers = {}) {
      return field.dispatchEvent(new KeyboardEvent("keydown", {
        key, bubbles: true, cancelable: true, ...modifiers,
      }));
    }
    // An invalid suffix must prevent both the prefix and a following submit.
    field.value = "private ".repeat(30) + "\u009f";
    field.dispatchEvent(new InputEvent("input", { bubbles: true }));
    key("Enter");
    assert(!document.getElementById("input-error").hidden, "invalid paste was not reported");
    assert(key("a", { ctrlKey: true }), "a browser shortcut was intercepted");
    for (const letter of "caf") key(letter);
    key("Dead");
    field.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    field.value = "e";
    field.dispatchEvent(new InputEvent("input", { bubbles: true, isComposing: true }));
    key("Enter", { isComposing: true });
    field.value = "é België naïef 👋🏽";
    field.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true }));
    field.dispatchEvent(new InputEvent("input", { bubbles: true }));
    for (const letter of " Azerty!? €") key(letter);
    key("@", { ctrlKey: true, altKey: true });
    await until(() => !typed && !pendingInput, "input method did not finish");
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", "a".repeat(199) + "👋🏽" + "🚀".repeat(198));
    field.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData }));
    key("ArrowLeft", { shiftKey: true });
    for (const name of ["Backspace", "Tab", "Enter"]) key(name);
    await until(async () => (await fixture()).typed, "text did not reach the simulated helper");

    await fixture({ offline: true });
    await loadInfo();
    await until(() => !canAct() && video.hidden, "outage did not block stale input");
    click();
    const lostAt = performance.now();
    // Write actual files. The Rust watcher pushes over local Git and POSTs
    // the rebuild while the test tunnel returns 504. Never POST it here.
    async function waitForFixture(check, message) {
      await until(async () => {
        await wait(120);
        return check(await fixture());
      }, message, 15000);
    }
    if (stall >= 10) {
      await fixture({ save: "green" });
      await waitForFixture(status => status.blocked === 1, "watcher did not send the first edit");
    }
    for (const save of ["red", "green", "blue"]) await fixture({ save });
    await wait(Math.max(0, stall * 1000 - (performance.now() - lostAt)));
    const offline = await fixture();
    if (stall >= 10) {
      assert(offline.streams === 0, "disconnected browser kept its idle stream alive");
      assert(offline.blocked === 2, "latest save did not replace the first queued request");
    }
    const backAt = performance.now();
    await fixture({ offline: false });
    await loadInfo();
    await until(() => sees(2), "did not reconnect to the blue edit", 12000);
    const toEdit = Math.round(performance.now() - backAt);
    await until(() => snapshot().reloads.length === 1, "edit not timed", 9000);
    click();
    await until(() => sees(0), "post-recovery tap did not reach the app");
    assert((await fixture()).launches.join() === "blue", "a superseded edit was installed after reconnect");

    // Repeat ordinary edits and a compile failure, then save while another
    // compile is deliberately held open. The old picture stays usable.
    const errors = document.getElementById("errors");
    async function edit(save, channel, count, fail_fetch = false) {
      await fixture({ save, fail_fetch });
      await until(() => sees(channel) && snapshot().reloads.length === count,
        "edit not displayed or timed: " + save, 15000);
      assert(errors.hidden, "old diagnostics after successful rebuild");
    }
    await edit("green", 1, 2);
    await fixture({ save: "error" });
    await until(() => !errors.hidden && errors.textContent.includes("missingColor"), "compiler error lost", 15000);
    assert(sees(1), "failed compilation replaced the running app");
    // The local push succeeded but the runner's first fetch lost its
    // connection. A retry should recover without another save.
    await edit("blue", 2, 3, true);
    assert(snapshot().reloads.at(-1).fetch_wait_ms > 0, "missing fetch retry timing");
    await fixture({ save: "slow" });
    await waitForFixture(status => status.compiling, "could not start a slow compile");
    assert(sees(2), "slow compile blocked the viewer");
    await edit("red", 0, 4);
    const status = await fixture();
    assert(status.launches.join() === "blue,green,blue,red", "stale installation: " + status.launches);
    const report = structuredClone(snapshot());
    for (const edit of report.reloads)
      for (const phase of ["sync_ms", "detection_ms", "delivery_wait_ms", "fetch_ms", "compile_ms", "install_ms", "launch_ms"])
        assert(Number.isFinite(edit[phase]), "missing edit timing: " + phase);
    const rotations = report.responses.filter(action => action.kind === "rotation");
    assert(report.inputs[0].via === "socket" && report.inputs[0].accepted === true &&
           report.inputs[0].outcome === "visible", "the first socket tap has no helper acknowledgement");
    assert(status.taps === 11 && report.responses.length === 11, "lost or duplicated a tap");
    assert(status.turns.join() === directions.join(), "wrong rotation sequence");
    assert(rotations.length === 4 && rotations.every(action => action.same_socket),
      "rotation replaced the video connection");
    assert(report.interruptions.length === 1, "wrong interruption count");

    // Simulate a hidden tab. Check both ends, because closing a WebSocket
    // in the browser need not stop an upstream video relay immediately.
    function hide(hidden) {
      Object.defineProperty(document, "hidden", { configurable: true, value: hidden });
      document.dispatchEvent(new Event("visibilitychange"));
    }
    hide(true);
    await until(() => !canAct() && video.hidden, "hidden viewer is still active");
    const pausedAt = performance.now();
    click();
    await until(async () => {
      await wait(150);
      return (await fixture({ pulse: true })).streams === 0;
    }, "hidden viewer continued streaming from the agent");
    const sleeping = await fixture();
    const releaseDelay = Math.round(performance.now() - pausedAt);
    assert(sleeping.taps === 11 && sleeping.pictures === status.pictures, "background activity");
    hide(false);
    await until(() => sees(0), "video did not return after switching tabs");
    assert((await fixture()).pictures === sleeping.pictures, "unnecessary JPEG on a healthy video resume");
    const initial = snapshot();
    const before = structuredClone(initial.frames);
    const began = performance.now();
    const idle = await fixture({ motion: true });
    let checks;
    await until(async () => {
      await wait(100);
      const progress = await fixture();
      checks = progress.checks - idle.checks;
      return progress.finished;
    }, "motion stalled", sent * 25 + 5000);
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const duration = performance.now() - began;
    const after = structuredClone(snapshot());
    const frames = after.frames;
    const samples = after.video.filter(item => item.active &&
      item.at_ms - item.duration_ms >= initial.duration_ms);
    const delta = key => frames[key] - before[key];
    assert(delta("painted") > 0 && delta("painted") <= delta("decoded") &&
      delta("decoded") <= delta("received") && delta("received") <= sent, "invalid motion counts");
    // Keep motion counters separate from a stream that is alive but late.
    const { buffered } = await fixture({ backlog: true });
    assert(buffered >= 34, "the slow test connection did not queue enough packets");
    const behind = performance.now(), oldFrames = snapshot().frames.painted;
    await loadInfo();
    await until(() => snapshot().frames.painted >= oldFrames + 2 && sees(0),
      "the delayed stream stopped instead of delivering old pictures");
    await until(() => sees(2), "old video kept arriving but the viewer never caught up", 6200);
    const catchUp = Math.round(performance.now() - behind);
    assert(snapshot().video_connections === after.video_connections + 1, "wrong backlog reconnect count");
    assert(snapshot().interruptions.length === 1, "healthy status was marked offline");
    click();
    await until(() => sees(0), "tap after catching up missed");
    assert((await fixture()).taps === 12, "duplicated tap after catching up");
    const lastTap = snapshot().responses.at(-1).click_to_paint_ms;
    function pasteThenTap() {
      const clipboardData = new DataTransfer();
      clipboardData.setData("text/plain", "b".repeat(200) + "👋🏽");
      field.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData }));
      click();
    }
    assert(live?.readyState === WebSocket.OPEN, "live input did not reconnect");
    pasteThenTap();
    await until(() => sees(1), "tap after live paste missed");
    assert((await fixture()).ordered === 1, "live tap overtook the paste");
    // Drop both sockets and use the real single-picture and HTTP control
    // paths. Compare payloads on a still screen, after a tap and on return.
    const tile = document.createElement("canvas");
    tile.width = fixed ? 720 : 480;
    tile.height = 720;
    const ctx = tile.getContext("2d", { willReadFrequently: true });
    const stills = {};
    for (const [name, fill] of [["red", "red"], ["green", "lime"]]) {
      ctx.fillStyle = fill;
      ctx.fillRect(0, 0, tile.width, tile.height);
      stills[name] = tile.toDataURL("image/jpeg").split(",")[1];
    }
    await fixture({ stills });
    window.WebSocket = class { constructor() { throw Error("blocked"); } };
    videoStop();
    const visible = channel => {
      const img = document.getElementById("screen");
      if (!canAct() || !video.hidden || !img.complete || !img.naturalWidth) return false;
      ctx.drawImage(img, 0, 0);
      return ctx.getImageData(10, 10, 1, 1).data[channel] > 170;
    };
    await until(() => visible(1), "no JPEG after video stopped");
    await until(async () => (await fixture()).jpeg.requests >= 12, "JPEG checks stalled");
    const { jpeg } = await fixture();
    assert(jpeg.sent === 1, "identical JPEGs crossed the tunnel " + JSON.stringify(jpeg));
    const speed = document.getElementById("speed");
    await until(() => speed.textContent === "still" && speed.title.includes("Single pictures 0 kbit/s"),
      "unchanged pictures were reported as stalled or downloading");
    async function idleThenTap(channel) {
      const before = (await fixture()).jpeg;
      const start = performance.now();
      await wait(2000);
      const after = (await fixture()).jpeg;
      const press = performance.now();
      assert(before.sent === after.sent, "duplicate JPEG during idle check");
      pasteThenTap();
      await until(() => visible(channel), "changed JPEG was suppressed");
      return { idle_ms: Math.round(press - start), requests: after.requests - before.requests,
        captured: after.captured - before.captured, input_to_paint_ms: Math.round(performance.now() - press) };
    }
    const regular = await idleThenTap(0);
    await fixture({ limited: true });
    await loadInfo();
    await until(() => info?.runner?.low_bandwidth, "no bandwidth setting for the JPEG check");
    await wait(1400);
    const limited = await idleThenTap(1);
    const budget = Math.ceil(limited.idle_ms / 500) + 1;
    assert(limited.requests > 0 && limited.requests <= budget && limited.captured <= budget,
      "unexpected activity during a low-bandwidth pause " + JSON.stringify(limited));
    const fallback = await fixture();
    assert(fallback.taps === 15 && fallback.ordered === 3, "HTTP tap missed, replayed or overtook the paste");
    hide(true);
    await until(() => !canAct(), "JPEG viewer did not pause");
    hide(false);
    await until(() => visible(1), "returning viewer did not receive a fresh JPEG");
    await fixture({ stills: {}, limited: false });
    await fixture({ result: { ok: true, stall_s: stall, inputs: status.taps, unicode: status.typed,
      jpeg: { ...jpeg, regular, limited }, ordered_pastes: fallback.ordered,
      backlog: { buffered, current_ms: catchUp, taps: 1, tap_ms: lastTap },
      window: fixed ? "fixed" : "resizing", turns: status.turns, delta_turns: status.delta_turns,
      background_streams: sleeping.streams, pause_to_release_ms: releaseDelay,
      tap_ms: report.responses.filter(action => action.kind === "tap").map(action => action.click_to_paint_ms),
      rotation_ms: rotations.map(action => action.click_to_paint_ms),
      blocked_revisions: offline.blocked, reconnect_to_frame_ms: report.interruptions[0].after_reconnection_ms,
      restored_to_edit_ms: toEdit, launches: status.launches, edits: report.reloads,
      motion: { sent, idle_git_checks: checks, received: delta("received"),
        decoded: delta("decoded"), painted: delta("painted"),
        missed: delta("missed_before_browser"), replaced: delta("replaced_before_paint"),
        h264_kbps: Math.round((after.h264_bytes - initial.h264_bytes) * 8 / duration),
        samples: samples.length, below_30_fps: samples.filter(item => item.fps < 30).length,
        min_fps: samples.length ? Math.min(...samples.map(item => item.fps)) : null,
        duration_ms: Math.round(duration), fps: Math.round(delta("painted") * 10000 / duration) / 10 } } });
  }
  window.addEventListener("load", () => check().catch(fail));
})();
