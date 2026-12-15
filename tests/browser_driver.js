// Executed before the real viewer by browser_check.py. Only the transport
// and the demo app are simulated. The video codec, canvas and events are real.
(() => {
  const nativeFetch = window.fetch.bind(window);
  const sockets = new Map(), input = [], posts = [];
  let outage = false, picture = null, pictureNumber = 0;
  let releaseInfo;
  const firstPicture = new Promise(resolve => { releaseInfo = resolve; });
  const info = { mode: "window", width: 320, height: 480, input_ping: true,
    device: "Local demo", cores: 3, seconds_left: 600, video: false,
    startup: { started_at_ms: Date.now() - 1500, assigned_at_ms: Date.now() - 1000 } };
  window.fetch = async (path, request) => {
    if (path.endsWith("info")) {
      await firstPicture;
      return Response.json(info, { status: outage ? 504 : 200 });
    }
    if (request?.method === "POST") { posts.push(path); return Response.json({}); }
    if (path.includes("/frame?") && picture) {
      const current = picture;
      picture = null;
      return new Response(current, { headers: { "Content-Type": "image/jpeg", "X-Frame": String(++pictureNumber) } });
    }
    await delay(100);
    return new Response(null, { status: 204 });
  };
  window.WebSocket = class {
    static OPEN = 1;
    constructor(url) {
      this.readyState = 0;
      this.name = url.split("/").pop();
      sockets.set(this.name, this);
      setTimeout(() => { if (!this.closed) { this.readyState = 1; this.onopen?.(); } }, 0);
    }
    send(message) {
      if (message === "ping") return setTimeout(() => this.onmessage?.({ data: "pong" }), 5);
      input.push(message);
    }
    close() {
      if (this.closed) return;
      this.closed = true;
      this.readyState = 3;
      setTimeout(() => this.onclose?.(), 0);
    }
  };
  // Synthetic PointerEvents do not have a captured physical mouse.
  document.getElementById("surface").setPointerCapture = () => {};
  const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
  const assert = (ok, message) => { if (!ok) throw new Error(message); };
  async function until(condition, message) {
    for (let i = 0; i < 250; i++) {
      if (condition()) return;
      await delay(12);
    }
    throw new Error(message);
  }
  let sent = false;
  function finish(data) {
    if (sent) return;
    sent = true;
    nativeFetch("result", { method: "POST", body: JSON.stringify(data) });
  }
  const fail = err => finish({ ok: false, error: String(err), stack: err?.stack });
  window.addEventListener("error", event => fail(event.error || event.message));
  window.addEventListener("unhandledrejection", event => fail(event.reason));
  async function check() {
    const config = { codec: "avc1.42001f", width: 320, height: 480, bitrate: 500000,
      framerate: 40, latencyMode: "realtime", avc: { format: "annexb" } };
    assert((await VideoEncoder.isConfigSupported(config)).supported, "H.264 encoding unavailable");
    const source = document.createElement("canvas");
    source.width = config.width; source.height = config.height;
    const ctx = source.getContext("2d");
    const video = document.getElementById("video");
    let timestamp = 0, number = 0, bytes = 0;
    const encoder = new VideoEncoder({ error: fail, output(chunk) {
      const buffer = new ArrayBuffer(9 + chunk.byteLength);
      bytes += chunk.byteLength;
      const view = new DataView(buffer);
      view.setUint8(0, chunk.type === "key" ? 1 : 0);
      view.setBigUint64(1, BigInt(chunk.timestamp));
      chunk.copyTo(new Uint8Array(buffer, 9));
      number++;
      sockets.get("video").onmessage({ data: buffer });
    } });
    encoder.configure(config);
    function draw(color) {
      ctx.fillStyle = color;
      ctx.fillRect(0, 0, source.width, source.height);
      ctx.fillStyle = "#ff0";
      ctx.fillRect(120, 112, 80, 36);
      ctx.fillStyle = "white";
      ctx.fillRect(number * 7 % 290, 420, 22, 22);
    }
    function encode(color, keyFrame = true) {
      draw(color);
      timestamp += 25000;
      const frame = new VideoFrame(source, { timestamp });
      encoder.encode(frame, { keyFrame });
      frame.close();
    }
    function announce(through) {
      sockets.get("video").onmessage({ data: JSON.stringify({
        codec: config.codec, through_us: through, first: number + 1,
      }) });
    }
    const sees = channel => !video.hidden && video.getContext("2d")
      .getImageData(video.width / 2, video.height / 2, 1, 1).data[channel] > 170;
    function click() {
      const surface = document.getElementById("surface");
      const box = surface.getBoundingClientRect();
      for (const type of ["pointerdown", "pointerup"]) surface.dispatchEvent(new PointerEvent(type, {
        pointerId: 7, button: 0, clientX: box.left + box.width / 2, clientY: box.top + box.height / 2,
      }));
    }
    // A slow encoder leaves the initial picture interactive. Make sure a
    // real JPEG can both receive a tap and show the result before H.264.
    async function still(color) {
      draw(color);
      picture = await new Promise(resolve => source.toBlob(resolve, "image/jpeg", .95));
    }
    await still("red");
    const screen = document.getElementById("screen");
    await until(() => screen.complete && screen.naturalWidth > 0, "missing early JPEG");
    assert(!window.canAct(), "accepted a tap before learning the session status");
    releaseInfo();
    await until(() => sockets.get("input")?.readyState === 1, "input never opened");
    await until(() => window.canAct() && window.swiftBridgeBenchmark.snapshot().startup.first_app_format === "jpeg",
                "first JPEG was not shown or measured");
    click();
    await still("lime");
    await until(() => window.swiftBridgeBenchmark.snapshot().startup.first_response_format === "jpeg",
                "first tap on JPEG was not measured");
    const initial = window.swiftBridgeBenchmark.snapshot();
    assert(input.length === 2 && initial.frames.painted === 0 && !initial.h264_bytes,
           "an early JPEG affected video accounting or lost input");
    info.video = true;
    announce(0);
    encode("red");
    await until(() => sees(0), "the red frame was not painted");
    click();
    encode("lime", false);
    await until(() => sees(1), "tap response was not painted");
    assert(input.length === 4, "wrong initial tap count");
    const old = sockets.get("video");
    outage = true;
    await window.loadInfo();
    assert(video.hidden && !window.canAct(), "stale picture remained interactive");
    click();
    await delay(350);
    outage = false;
    await window.loadInfo();
    await until(() => sockets.get("input")?.readyState === 1, "input never recovered");
    assert(sockets.get("video") !== old, "did not reconnect");
    announce(timestamp + 50000);
    encode("red");
    await encoder.flush();
    await delay(90);
    assert(video.hidden, "painted history before catching up");
    encode("blue");
    await until(() => sees(2), "current frame was not restored");
    click();
    encode("red", false);
    await until(() => sees(0), "second tap response was not painted");
    assert(input.length === 6 && !posts.length, "duplicated or lost input");
    await encoder.flush();
    const report = structuredClone(window.swiftBridgeBenchmark.snapshot());
    assert(report.responses.length === 3, "expected three visible app responses");
    assert(report.responses.map(r => r.to).join() === "green,green,red", "bad tap colors");
    assert(report.startup.command_to_response_ms === initial.startup.command_to_response_ms,
           "switching to video reset the startup clock");
    assert(report.interruptions[0].after_reconnection_ms >= 0, "missing recovery timing");
    assert(report.startup.command_to_response_ms >= 1500, "first tap was not measured");
    assert(report.frames.painted === 4 && report.received_without_paint === 1, "wrong frame counts");
    assert(report.h264_bytes === bytes && report.frames.decoded_history === 1, "wrong payload or history counts");
    // Let the status response arrive after the edited frame was painted.
    await delay(20);
    const saved = Date.now();
    info.build = { asked: 1, finished: 1, did: "built", state: "ok", seconds: .1,
      timings: { saved_at_ms: saved, launch_started_us: timestamp + 1, compile_ms: 20 } };
    await delay(40);
    encode("blue");
    await until(() => sees(2), "reloaded color was not painted");
    await window.loadInfo();
    const change = window.swiftBridgeBenchmark.snapshot().reloads[0];
    assert(change?.save_to_color_ms >= 35 && change.to === "blue", "missed the visible edit");
    const beforeMotion = structuredClone(window.swiftBridgeBenchmark.snapshot().frames);
    // Keep changing the demo's moving white dot. A deliberate early frame
    // above is excluded from this continuous-motion sample.
    encoder.configure(config);
    const begin = performance.now();
    let submitted = 0;
    for (let i = 0; i < 240; i++) {
      await delay(Math.max(0, begin + 25 * i - performance.now()));
      if (encoder.encodeQueueSize > 2 || performance.now() - begin > 25 * i + 50) continue;
      encode("blue", submitted++ % 40 === 0);
    }
    await encoder.flush();
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    encoder.close();
    const duration = performance.now() - begin;
    const total = window.swiftBridgeBenchmark.snapshot();
    const drawn = total.frames.painted - beforeMotion.painted;
    assert(drawn > 0 && total.frames.received - beforeMotion.received === submitted, "video stalled");
    finish({ ok: true, codec: config.codec, taps: input.length / 2, frames: report.frames,
      local_response_ms: report.responses.map(response => response.click_to_paint_ms),
      motion: { submitted, drawn, seconds: duration / 1000, fps: Math.round(drawn * 10000 / duration) / 10 } });
  }
  window.addEventListener("load", () => check().catch(fail));
})();
