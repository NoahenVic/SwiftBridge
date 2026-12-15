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
    return reply.json();
  }
  const fail = error => fixture({ result: { ok: false, error: String(error), stack: error?.stack } })
    .catch(() => {}); // The harness times out if the relay itself is down.
  window.addEventListener("error", event => fail(event.error || event.message));
  window.addEventListener("unhandledrejection", event => fail(event.reason));

  // Generate independently decodable clips once. Play back on the agent's
  // clock so the browser is not also encoding during the motion measurement.
  async function clip(name, count) {
    const wide = name.endsWith("-wide");
    const canvas = document.createElement("canvas");
    canvas.width = wide ? 720 : 480;
    canvas.height = wide ? 480 : 720;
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
    for (let i = 0; i < count; i++) {
      ctx.fillStyle = name.startsWith("green") ? "lime" : name.split("-")[0];
      ctx.fillRect(0, 0, width, height);
      ctx.fillStyle = wide ? "cyan" : "yellow";
      ctx.fillRect(width * .36, height * .21, width * .28, height * .08);
      ctx.fillStyle = "white";
      ctx.fillRect(i * 11 % (width - 30), height * .8, 24, 24);
      const frame = new VideoFrame(canvas, { timestamp: i * 25000 });
      encoder.encode(frame, { keyFrame: i === 0 });
      frame.close();
      if (encoder.encodeQueueSize > 3) await wait(8);
    }
    await encoder.flush();
    encoder.close();
    assert(output.length === count, "incomplete synthetic clip");
    return output;
  }

  async function check() {
    const clips = {};
    for (const name of ["red", "green", "blue", "red-wide", "green-wide"])
      clips[name] = await clip(name, name === "red" ? 40 : 1);
    const { stall } = await fixture({ clips });
    const video = document.getElementById("video");
    const surface = document.getElementById("surface");
    surface.setPointerCapture = () => {}; // No physical mouse in the test.
    const snapshot = () => window.swiftBridgeBenchmark.snapshot();
    const sees = channel => canAct() && !video.hidden && video.getContext("2d")
      .getImageData(video.width / 2, video.height / 2, 1, 1).data[channel] > 170;
    function click(top = false) {
      const box = surface.getBoundingClientRect();
      for (const type of ["pointerdown", "pointerup"]) surface.dispatchEvent(new PointerEvent(type, {
        pointerId: 7, button: 0, clientX: box.left + box.width / 2,
        clientY: box.top + box.height * (top ? .05 : .5),
      }));
    }
    await until(() => sees(0), "initial red frame missing");
    click();
    await until(() => sees(1), "tap did not turn the demo green");
    click(true);
    await until(() => sees(1) && video.width > video.height, "landscape frame missing");
    click();
    await until(() => sees(0), "landscape tap did not turn the demo red");
    click(true);
    await until(() => sees(0) && video.height > video.width, "portrait frame missing");
    const keyboard = document.getElementById("keyboard");
    keyboard.value = "café België naïef 👋🏽";
    keyboard.dispatchEvent(new InputEvent("input", { bubbles: true }));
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
    async function edit(save, channel, count) {
      await fixture({ save });
      await until(() => sees(channel) && snapshot().reloads.length === count,
        "edit not displayed or timed: " + save, 15000);
      assert(errors.hidden, "old diagnostics after successful rebuild");
    }
    await edit("green", 1, 2);
    await fixture({ save: "error" });
    await until(() => !errors.hidden && errors.textContent.includes("missingColor"), "compiler error lost", 15000);
    assert(sees(1), "failed compilation replaced the running app");
    await edit("blue", 2, 3);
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
    assert(status.taps === 5 && report.responses.length === 5, "lost or duplicated a tap");
    assert(rotations.length === 2 && rotations.every(action => action.same_socket),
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
    assert(sleeping.taps === 5 && sleeping.pictures === status.pictures, "background activity");
    hide(false);
    await until(() => sees(0), "video did not return after switching tabs");
    assert((await fixture()).pictures === sleeping.pictures, "unnecessary JPEG on a healthy video resume");
    const before = structuredClone(snapshot().frames);
    const began = performance.now();
    await fixture({ motion: true });
    await until(async () => {
      await wait(100);
      return (await fixture()).finished;
    }, "motion stalled", 10000);
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const duration = performance.now() - began;
    const frames = snapshot().frames;
    const delta = key => frames[key] - before[key];
    assert(delta("painted") > 0 && delta("painted") <= delta("decoded") &&
      delta("decoded") <= delta("received") && delta("received") <= 240, "invalid motion counts");
    await fixture({ result: { ok: true, stall_s: stall, inputs: status.taps, unicode: status.typed,
      background_streams: sleeping.streams, pause_to_release_ms: releaseDelay,
      tap_ms: report.responses.filter(action => action.kind === "tap").map(action => action.click_to_paint_ms),
      rotation_ms: rotations.map(action => action.click_to_paint_ms),
      blocked_revisions: offline.blocked, reconnect_to_frame_ms: report.interruptions[0].after_reconnection_ms,
      restored_to_edit_ms: toEdit, launches: status.launches, edits: report.reloads,
      motion: { sent: 240, received: delta("received"), decoded: delta("decoded"), painted: delta("painted"),
        duration_ms: Math.round(duration), fps: Math.round(delta("painted") * 10000 / duration) / 10 } } });
  }
  window.addEventListener("load", () => check().catch(fail));
})();
