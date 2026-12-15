// Run the viewer's script against a slow decoder and an out-of-date /info.
// No real browser, network or session credentials are needed.
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const vm = require("node:vm");

const html = readFileSync(join(__dirname, "../templates/viewer.html"), "utf8");
// The cloud's inline-flex style overrides a browser's default hidden rule.
assert.match(html, /\.cloud\[hidden\]\s*\{\s*display:\s*none;/);
assert.match(html, /<button[^>]*id="benchmark"[^>]* hidden>/);
const script = html.split("<script>")[1].split("</script>")[0];
const elements = new Map();
const sockets = new Map();
const handlers = {};
const sent = [];
const posts = [];
const painted = [];
let redraw, decoder, shape;
let now = 100;
const noop = () => {};
function element(id) {
  if (!elements.has(id)) elements.set(id, {
    addEventListener: (type, fn) => { handlers[id + "." + type] = fn; },
    classList: { add: noop, remove: noop }, focus: noop, style: {}, value: "",
    setPointerCapture: noop, getBoundingClientRect: () => ({ top: 0, left: 0, width: 400, height: 800 }),
    getContext: () => ({ drawImage: frame => painted.push(frame) }),
  });
  return elements.get(id);
}
const context = vm.createContext({
  document: {
    hidden: false,
    addEventListener: (type, fn) => { handlers[type] = fn; },
    getElementById: element,
    documentElement: { style: { setProperty: (_, value) => { shape = Number(value); } } },
  },
  window: { VideoDecoder: true },
  location: { pathname: "/", protocol: "http:", host: "localhost" },
  addEventListener: (type, fn) => { handlers[type] = fn; },
  setInterval: noop, setTimeout: noop, clearTimeout: noop,
  btoa, TextEncoder, AbortController, URL, performance: { now: () => now },
  requestAnimationFrame(fn) { assert.equal(redraw, undefined); redraw = fn; return 1; },
  cancelAnimationFrame() { redraw = undefined; },
  fetch: async (path, request) => {
    if (path === "/info") return { ok: true, json: async () => ({
      width: 536, height: 778, mode: "window", input_ping: true,
    }) };
    if (request.method === "POST") {
      posts.push([path, JSON.parse(request.body)]);
      return { ok: true };
    }
    return new Promise(noop);
  },
  WebSocket: class {
    static OPEN = 1;
    constructor(url) { sockets.set(url, this); }
    send(message) { sent.push(message); }
    close() { this.readyState = 3; }
  },
  EncodedVideoChunk: class {
    constructor(chunk) { this.type = chunk.type; }
  },
  VideoDecoder: class {
    constructor({ output }) { decoder = this; this.output = output; this.decodeQueueSize = 0; }
    configure() { this.state = "configured"; }
    decode(chunk) { this.decodeQueueSize++; this.last = chunk.type; }
    reset() { this.state = "unconfigured"; this.decodeQueueSize = 0; }
    close() { this.state = "closed"; }
  },
});

function frame(displayWidth, displayHeight, timestamp) {
  const image = { displayWidth, displayHeight, timestamp, close() { assert(!this.closed); this.closed = true; } };
  decoder.output(image);
  return image;
}

function repaint() {
  const draw = redraw;
  redraw = undefined;
  draw();
}

async function checkTyping() {
  const socket = sockets.get("ws://localhost/input");
  socket.readyState = 1;
  socket.onopen();
  const key = (key, modifiers) => handlers.keydown({ key, preventDefault: noop, ...modifiers });
  const paste = text => handlers.paste({ clipboardData: { getData: () => text }, preventDefault: noop });
  const decoded = message => Buffer.from(message.slice(2), "base64").toString("utf8");
  const ack = (data = "typed") => socket.onmessage({ data });
  const pointer = (type, clientY = 400) => handlers["surface.pointer" + type]({
    clientX: 200, clientY, pointerId: 7, button: 0, preventDefault: noop,
  });
  const click = () => { pointer("down"); pointer("up"); };
  for (const invalid of ["\u0000", "\u009f", "\ud800", "\udfff", "e" + "\u0301".repeat(200)]) {
    paste("private ".repeat(30) + invalid);
    assert.equal(sent.length, 0, "part of a rejected paste reached the Mac");
    assert.equal(element("input-error").hidden, false);
  }
  for (const cluster of ["e\u0301", "🇧🇪", "👩‍💻"]) {
    paste("a".repeat(199) + cluster + "\r\n");
    assert.equal(decoded(sent[0]), "a".repeat(199));
    ack();
    assert.equal(decoded(sent[1]), cluster + "\n");
    ack();
    sent.length = 0;
  }
  key("c"); key("a"); key("f"); key("é");
  key(" ", {}); key("Z"); key("!"); key("@", { ctrlKey: true, altKey: true });
  key("👋🏽"); key("Dead"); key("a", { ctrlKey: true });
  key("Enter", { isComposing: true });
  element("keyboard").value = " België naïef";
  handlers["keyboard.input"]({ isComposing: true });
  handlers["keyboard.input"]({ isComposing: false });
  key("Backspace"); key("ArrowLeft"); key("Enter");
  assert.equal(sent.length, 1);
  assert.equal(decoded(sent[0]), "café Z!@👋🏽 België naïef");
  assert.equal(element("keyboard").value, "");
  ack();
  assert.deepEqual(sent.splice(1), ["k 51", "k 123", "k 36"]);
  sent.length = 0;

  // Neither split this emoji at 200 code points nor silently lose the
  // largest possible UTF-8 message to the local relay's old 1024-byte cap.
  paste("a".repeat(199) + "👋🏽" + "🚀".repeat(198));
  assert.equal(decoded(sent[0]), "a".repeat(199));
  ack();
  assert.equal(decoded(sent[1]), "👋🏽" + "🚀".repeat(198));
  assert.equal(sent[1].length, 1070);
  ack();
  sent.length = 0;
  // Changing fields must never split a paste between the two controls.
  paste("a".repeat(200) + "België");
  click();
  assert.equal(sent.length, 1, "a tap overtook the rest of the paste");
  assert.equal(posts.length, 0);
  ack();
  assert.equal(decoded(sent[1]), "België");
  ack();
  assert.deepEqual(sent.slice(2), ["d 0.50000 0.50000", "u 0.50000 0.50000"]);
  assert.equal(posts.length, 0);
  sent.length = 0;
  paste("a".repeat(201));
  handlers["home.click"]({ currentTarget: { blur: noop } });
  ack();
  assert.equal(sent.length, 2);
  ack();
  assert.equal(sent[2], "h");
  sent.length = 0;
  paste("a".repeat(201));
  pointer("down");
  pointer("up", 600);
  ack();
  assert.equal(posts.length, 0);
  ack();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(posts.splice(0), [["/swipe", { x1: .5, y1: .5, x2: .5, y2: .75, seconds: .08 }]]);
  sent.length = 0;
  paste("a".repeat(201));
  click();
  ack();
  context.document.hidden = true;
  ack();
  context.document.hidden = false;
  assert.equal(sent.length, 2, "a queued tap reached the simulator in the background");
  assert.equal(posts.length, 0);
  sent.length = 0;
  paste("é".repeat(201));
  click();
  ack("refused");
  assert.equal(sent.length, 1);
  assert.equal(posts.length, 0, "a rejected paste advanced the input focus");
  paste("a".repeat(201));
  pointer("down");
  ack("refused");
  pointer("up");
  assert.equal(sent.length, 2);
  assert.equal(posts.length, 0, "a late release changed fields after a paste failed");
  sent.length = 0;
  paste("é".repeat(401));
  ack("refused");
  assert.equal(sent.length, 1);
  assert.equal(element("input-error").hidden, false);
  paste("test");
  socket.onclose();
  assert.equal(element("input-error").hidden, false);
  assert.equal(posts.length, 0, "a lost acknowledgement must not cause a second paste");

  // HTTP fallback keeps parts in order too.
  paste("café ".repeat(41));
  click();
  key("z"); context.flushTyped();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(posts.map(([path]) => path), ["/type", "/type", "/tap", "/type"]);
  assert.equal(posts.slice(0, 2).map(([, body]) => body.text).join(""), "café ".repeat(41));
  assert.equal(posts.at(-1)[1].text, "z");
  posts.length = 0;
  const normal = context.fetch;
  context.fetch = (path, req) => path === "/tap" ? Promise.resolve({ ok: false }) : normal(path, req);
  click();
  paste("next field");
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(posts.length, 0, "a rejected tap sent text to the previous field");
  assert.equal(element("input-error").hidden, false);
  let release;
  context.fetch = () => new Promise(resolve => { release = resolve; });
  paste("a".repeat(220));
  click();
  now += 30001;
  context.checkInput();
  assert.equal(element("input-error").hidden, false, "HTTP input was stuck waiting for a lost reply");
  context.fetch = normal;
  release({ ok: true });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(posts.length, 0, "a late response sent queued text to an uncertain field");
  sent.length = 0;
}

async function checkRecovery(stall) {
  context.watchVideo();
  context.openInput();
  const socket = name => sockets.get("ws://localhost/" + name);
  const pointer = type => handlers["surface.pointer" + type]({
    clientX: 200, clientY: 400, pointerId: 99, button: 0, preventDefault: noop,
  });
  const start = () => {
    socket("input").readyState = 1;
    socket("input").onopen();
    socket("video").onmessage({ data: JSON.stringify({ codec: "avc1.42001f", through_us: now * 1000 }) });
    const obsolete = frame(536, 778, now * 1000 - 20);
    assert(obsolete.closed && !redraw, "cached dependencies should never be painted on reconnect");
    frame(536, 778, now * 1000);
    repaint();
  };
  start();
  const oldInput = socket("input"), oldVideo = socket("video"), oldDecoder = decoder;
  const original = context.fetch;
  let release, requests = 0;
  context.fetch = () => new Promise(resolve => { release = resolve; requests++; });
  const pending = context.loadInfo();
  await context.loadInfo();
  assert.equal(requests, 1, "overlapping /info calls while a runner is slow");
  pointer("down");
  pointer("move");
  assert.deepEqual(sent.splice(0), ["d 0.50000 0.50000"]);
  release({ ok: false, status: 504 });
  await pending;
  assert.equal(element("speed").textContent, "waiting for the Mac");
  assert(!context.canAct() && element("video").hidden && !element("veil").hidden);
  assert.equal(oldVideo.readyState, 3);
  assert.equal(oldInput.readyState, 3);
  assert.equal(oldDecoder.state, "closed");
  now += stall;
  pointer("down"); pointer("up");
  handlers.paste({ clipboardData: { getData: () => "not delivered" }, preventDefault: noop });
  context.fetch = original;
  await context.loadInfo();
  assert(!context.canAct(), "metadata alone must not enable stale input");
  assert.notEqual(oldInput, socket("input"));
  assert.notEqual(oldVideo, socket("video"));
  oldVideo.onclose(); oldInput.onclose();
  repaint();  // A move was queued before the disconnect.
  start();
  pointer("up");  // A release from the old socket must also be ignored.
  assert.deepEqual(sent, []);
  assert.deepEqual(posts, []);
  assert(context.canAct() && element("veil").hidden);
  pointer("down"); pointer("up");
  assert.deepEqual(sent.splice(0), ["d 0.50000 0.50000", "u 0.50000 0.50000"]);
  now += 4500;
  context.checkInput();
  assert.deepEqual(sent.splice(0), ["ping"]);
  now += 105;
  socket("input").onmessage({ data: "pong" });
  assert.equal(vm.runInContext("inputTrip", context), 105);
}

async function checkLateVideo() {
  const normal = context.fetch;
  const socket = name => sockets.get("ws://localhost/" + name);
  const old = socket("video");
  async function status(latest) {
    context.fetch = async () => ({ ok: true, json: async () => ({
      width: 536, height: 778, mode: "window", input_ping: true, video_us: latest,
    }) });
    await context.loadInfo();
  }
  // The first update after a still image can reach /info before video.
  now += 15000;
  await status(now * 1000);
  assert(context.canAct(), "one late frame after an idle screen reset a healthy connection");
  frame(536, 778, now * 1000);
  repaint();
  now += 2000;
  const latest = now * 1000;
  await status(latest);
  for (let i = 9; i > 0; i--) {
    now += 250;
    frame(536, 778, latest - i * 1000);
    repaint();
  }
  await status(latest + 1);
  assert.equal(old.readyState, 3, "continuous stale video was mistaken for a healthy feed");
  assert(!context.canAct() && element("video").hidden);
  context.watchVideo();
  context.openInput();
  const next = socket("video");
  assert.notEqual(next, old);
  socket("input").readyState = 1;
  socket("input").onopen();
  next.onmessage({ data: JSON.stringify({ codec: "avc1.42001f", through_us: latest + 1 }) });
  assert(frame(536, 778, latest).closed && !redraw);
  frame(536, 778, latest + 1);
  repaint();
  assert(context.canAct());
  // A slow connection must not continually pay for a fresh decoder.
  await status(latest + 100);
  now += 2300;
  frame(536, 778, latest + 50);
  repaint();
  await status(latest + 101);
  assert(context.canAct(), "backlog caused a reconnect loop");
  now += 5100;
  await status(latest + 101);
  assert.equal(next.readyState, 3, "a completely frozen stream must still recover");
  context.watchVideo();
  context.openInput();
  socket("input").readyState = 1;
  socket("input").onopen();
  socket("video").onmessage({ data: JSON.stringify({ codec: "avc1.42001f" }) });
  frame(536, 778, latest + 101);
  repaint();
  context.fetch = normal;
}

async function checkBackgroundTab() {
  const socket = name => sockets.get("ws://localhost/" + name);
  const oldInput = socket("input"), oldVideo = socket("video");
  const show = hidden => {
    context.document.hidden = hidden;
    handlers.visibilitychange();
  };
  show(true);
  show(false);
  context.pauseMedia();
  assert(context.canAct(), "a short tab switch interrupted the viewer");
  handlers.paste({ clipboardData: { getData: () => "café" }, preventDefault: noop });
  assert.equal(sent.splice(0).length, 1);
  show(true);
  context.pauseMedia();
  assert.equal(oldInput.readyState, 1, "interrupted a paste before its acknowledgement");
  oldInput.onmessage({ data: "typed" });
  const pending = frame(536, 778, now * 1000);
  context.pauseMedia();
  assert(!context.canAct() && pending.closed && !redraw);
  assert.equal(oldInput.readyState, 3);
  assert.equal(oldVideo.readyState, 3);
  await context.loadInfo();
  context.watchVideo();
  context.openInput();
  assert.equal(oldVideo, socket("video"));
  assert.equal(oldInput, socket("input"));
  show(false);
  assert.notEqual(oldVideo, socket("video"));
  assert.notEqual(oldInput, socket("input"));
  assert(!context.canAct(), "reused a stale picture on return");
  const video = socket("video");
  video.onmessage({ data: JSON.stringify({ codec: "avc1.42001f", through_us: now * 1000 }) });
  const stale = frame(536, 778, now * 1000 - 1);
  assert(stale.closed && !redraw);
  frame(536, 778, now * 1000);
  repaint();
  assert(context.canAct() && !sent.length, "return replayed input");
  const quiet = socket("input");
  quiet.readyState = 1;
  quiet.onopen();
  handlers.paste({ clipboardData: { getData: () => "é".repeat(250) }, preventDefault: noop });
  show(true);
  now += 30001;
  context.checkInput();
  context.pauseMedia();
  assert.equal(element("input-error").hidden, false);
  assert.equal(quiet.readyState, 3, "a lost acknowledgement kept a hidden viewer streaming");
  assert.equal(video.readyState, 3);
  quiet.onmessage({ data: "typed" });
  assert.equal(sent.splice(0).length, 1, "late acknowledgement replayed queued input");
  show(false);
  const fresh = socket("video");
  fresh.onmessage({ data: JSON.stringify({ codec: "avc1.42001f" }) });
  frame(536, 778, now * 1000);
  repaint();
  decoder.decode = () => { throw Error("bad keyframe"); };
  fresh.onmessage({ data: Uint8Array.of(1, 0, 0, 0, 0, 0, 0, 1, 0, 7).buffer });
  assert.equal(fresh.readyState, 3, "a synchronous decoder failure stranded the viewer");

  // Some browser policies reject the constructor itself instead of
  // reporting an error later. JPEG and HTTP input must still work.
  context.WebSocket = class { constructor() { throw Error("blocked"); } };
  context.watchVideo();
  context.openInput();
  vm.runInContext('picture = screen.src = "blob:allowed"', context);
  element("screen").onload();
  assert(context.canAct());
  handlers.paste({ clipboardData: { getData: () => "België" }, preventDefault: noop });
  assert.deepEqual(posts.pop(), ["/type", { text: "België" }]);
  await new Promise(resolve => setImmediate(resolve));

  // A slow connection can rest on a still image, but an input response
  // must wake it immediately. Never postpone an in-flight change.
  const timers = new Map();
  context.setTimeout = (fn, delay) => { timers.set(fn, delay); return fn; };
  context.clearTimeout = fn => timers.delete(fn);
  vm.runInContext("info.runner = { low_bandwidth: true }", context);
  now += 1100;
  const idle = context.waitAfterRepeat(now - 40);
  assert.deepEqual([...timers.values()], [460]);
  handlers["home.click"]({ currentTarget: { blur: noop } });
  now += 25;
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(posts.pop(), ["/home", {}]);
  assert.equal(timers.size, 0, "HTTP input had to wait for the next idle poll");
  await idle;
  assert.equal(context.waitAfterRepeat(now - 40), undefined);
  now += 60;
  context.waitAfterRepeat(now - 40);
  assert.deepEqual([...timers.values()], [60]);
  context.pictureActivity();
  now += 1100;
  vm.runInContext('info.build = { state: "building" }', context);
  context.waitAfterRepeat(now - 40);
  assert.deepEqual([...timers.values()], [60], "polling slowed down during a rebuild");
  context.pictureActivity();
  context.setTimeout = context.clearTimeout = noop;
}

async function checkBenchmark() {
  const source = readFileSync(join(__dirname, "../templates/viewer_benchmark.js"), "utf8");
  let time = 0;
  const data = new Uint8ClampedArray(40 * 40 * 4);
  const window = {};
  const mock = vm.createContext({ window, info: {}, navigator: {}, location: { pathname: "/private/" },
    Date: { now: () => 1000000 + time },
    document: { getElementById: element, createElement: () => ({ getContext: () => ({
      drawImage: noop, getImageData: () => ({ data }),
    }) }) },
    fetch: async path => ({ status: 200, json: async () => ({
      published_us: Number(path.split("=")[1]), press_us: 10000, release_us: 60000,
      queue_us: 1500, encode_us: 3000, capture: 9,
    }) }),
    performance: { now: () => time },
  });
  vm.runInContext(source, mock);
  let bench = window.swiftBridgeBenchmark;
  function tap(small = true) {
    const id = bench.click();
    bench.release(id, small);
    bench.sent(id, "socket");
    return id;
  }
  const live = {};
  function draw(stamp, boxWidth, boxHeight, wide, green = false, aspect = [536, 778]) {
    data.fill(0);
    for (let x = 20 - boxWidth / 2; x < 20 + boxWidth / 2; x++) {
      for (let y = 20 - boxHeight / 2; y < 20 + boxHeight / 2; y++) {
        const marker = y === 13 && x >= 17 && x <= 23;
        const color = marker ? (wide ? [0, 255, 255] : [255, 255, 0]) :
          (green === "blue" ? [0, 0, 255] : green ? [0, 255, 0] : [255, 0, 0]);
        data.set([...color, 255], 4 * (y * 40 + x));
      }
    }
    bench.received(stamp, 12500, 2);
    time += 4;
    bench.decoded(stamp);
    time += 7;
    bench.paint({ width: aspect[0], height: aspect[1] }, stamp);
  }
  bench.announce(1, live);
  draw(1, 18, 30, false);
  tap();
  time += 70;
  draw(80000, 34, 30, false, false, [692, 624]);
  assert.equal(bench.snapshot().responses.length, 0, "window resize alone is not rotation");
  time += 300;
  draw(350000, 34, 16, true);
  tap();
  time += 90;
  draw(450000, 34, 16, true, true);
  tap();
  bench.announce(8, live);
  time += 499;
  draw(930000, 18, 30, false, true);
  await new Promise(resolve => setImmediate(resolve));
  const report = bench.snapshot();
  assert.equal(report.responses.length, 3);
  const [turned, tapped, slow] = report.responses;
  assert.equal(turned.kind, "rotation");
  assert.equal(turned.click_to_paint_ms, 392);
  assert(turned.same_socket && turned.pass && !slow.pass);
  assert.equal(turned.mac.input_ms, 50);
  assert.equal(turned.mac.encode_ms, 3);
  assert.equal(turned.decode_ms, 4);
  assert.equal(turned.wait_for_paint_ms, 7);
  assert.equal(tapped.kind, "tap");
  assert.equal(tapped.click_to_paint_ms, 101);
  assert.equal(report.frames.missed_before_browser, 3);
  assert.equal(report.video_connections, 1);
  assert.equal(report.h264_bytes, 62500);
  bench.tick(true);
  const interval = bench.snapshot().video[0];
  assert.equal(interval.h264_kbps, Math.round(62500 * 8 / time));
  assert.equal(interval.peak_decode_queue, 2);
  bench.pause();
  bench.announce(20, {});
  bench.received(950000, 1000, 1);
  bench.history();
  bench.replaced();
  time += 1000;
  bench.tick(true);
  const next = bench.snapshot().video[1];
  assert.equal(next.missed_before_browser, 0, "intentional pause counted as packet loss");
  assert.equal(next.h264_kbps, 8);
  assert.equal(next.decoded_history, 1);
  assert.equal(next.replaced_before_paint, 1);
  assert.equal(next.peak_decode_queue, 1);
  const saved = () => mock.Date.now();
  const result = (finished, saved_at_ms, launch_started_us) => ({ build: {
    state: "ok", did: "built", finished, timings: { saved_at_ms, launch_started_us },
  } });
  // The app stayed green after a build. A later tap turning it red is an
  // input result only, even when the status arrived before the tap.
  bench.session(result(1, saved(), 960000));
  time += 150;
  tap();
  draw(970000, 18, 30, false);
  assert.equal(bench.snapshot().responses.at(-1).to, "red");
  assert.equal(bench.snapshot().reloads.length, 0, "tap was misreported as an edit");
  // An actual visible edit can be followed by a tap before its status
  // arrives. Match the first green picture regardless of the later press.
  time += 100;
  const second = result(2, saved(), 980000);
  time += 125;
  draw(990000, 18, 30, false, true);
  tap();
  draw(1000000, 18, 30, false);
  bench.session(second);
  const [change] = bench.snapshot().reloads;
  assert.equal(change.build, 2);
  assert.equal(change.to, "green");
  assert.equal(change.save_to_color_ms, 136);
  assert(!JSON.stringify(report).includes("private"));

  // The tap starts on an initial JPEG but the colour change arrives
  // with the first video packet. Keep the original command's deadline.
  vm.runInContext(source, mock);
  bench = window.swiftBridgeBenchmark;
  mock.info = { startup: { started_at_ms: saved() - 89989 } };
  bench.paint({ naturalWidth: 536, naturalHeight: 778 });
  assert.equal(bench.snapshot().startup.command_to_app_ms, 89989);
  bench.session(mock.info);
  tap();
  bench.announce(1, {});
  draw(1050000, 18, 30, false, true);
  const mixed = bench.snapshot();
  assert.equal(mixed.startup.first_app_format, "jpeg");
  assert.equal(mixed.startup.first_response_format, "h264");
  assert.equal(mixed.startup.command_to_response_ms, 90000);
  assert.equal(mixed.startup.under_90s, false);
  assert.equal(mixed.frames.painted, 1);
  assert.equal(mixed.responses.length, 1);
  assert(!mixed.responses[0].same_socket);
  vm.runInContext(source, mock);
  bench = window.swiftBridgeBenchmark;
  bench.paint({ naturalWidth: 536, naturalHeight: 778 }, undefined, "png");
  assert.equal(bench.snapshot().startup.first_app_format, "png");
  assert.equal(bench.snapshot().frames.painted, 0);

  function reset() {
    vm.runInContext(source, mock);
    bench = window.swiftBridgeBenchmark;
    mock.info = { startup: { started_at_ms: saved() - 1500 } };
    bench.session(mock.info);
    draw(1, 18, 30, false);
  }
  reset();
  tap();
  draw(2, 18, 30, false, "blue");
  assert.equal(bench.snapshot().responses[0].kind, "drag");
  assert.equal(bench.snapshot().startup.under_90s, undefined);
  reset();
  tap(false);
  draw(2, 18, 30, false, true);
  assert.equal(bench.snapshot().inputs[0].outcome, "drag");
  assert.equal(bench.snapshot().responses.length, 0);
  reset();
  bench.click();
  draw(2, 18, 30, false, true);
  assert.equal(bench.snapshot().startup.under_90s, undefined, "response before release");
  reset();
  const firstTap = tap();
  bench.ack(firstTap, true);
  time += 15001;
  draw(undefined, 18, 30, false, true);
  assert.equal(bench.snapshot().startup.first_response_format, "jpeg");
  assert.equal(bench.snapshot().startup.under_90s, true);
  assert.equal(bench.snapshot().inputs[0].accepted, true);
  assert.equal(bench.snapshot().frames.painted, 1);
  // The format or connection can change without changing the demo's colour.
  bench.announce(1, {});
  draw(2, 18, 30, false, true);
  tap();
  draw(3, 34, 16, true, true);
  assert(bench.snapshot().responses[1].same_socket);
  bench.announce(1, {});
  tap();
  draw(4, 18, 30, false, true);
  assert(!bench.snapshot().responses[2].same_socket);
  reset();
  bench.ack(tap(), false);
  draw(2, 18, 30, false, true);
  assert.equal(bench.snapshot().inputs[0].outcome, "refused");
  assert.equal(bench.snapshot().startup.under_90s, undefined);
  reset();
  tap();
  time += 30001;
  assert.equal(bench.snapshot().inputs[0].outcome, "timeout");
  assert.equal(bench.snapshot().responses.length, 0);
}

async function check() {
  await checkBenchmark();
  const normal = context.fetch;
  const trips = [];
  context.window.swiftBridgeBenchmark = { session: (_, trip) => trips.push(trip) };
  context.fetch = async (path, request) => {
    const reply = await normal(path, request);
    if (path === "/info") {
      const initial = request.headers?.["X-SwiftBridge-Initial"];
      reply.headers = { get: key => key === "X-SwiftBridge-Initial" && initial };
    }
    return reply;
  };
  await vm.runInContext(script, context);
  await new Promise(resolve => setImmediate(resolve));
  assert(!context.canAct(), "opening status alone must not enable input");
  await context.loadInfo();
  assert.deepEqual(trips, [null, 0], "only initial status is local and excluded from tunnel timings");
  delete context.window.swiftBridgeBenchmark;
  context.fetch = normal;
  context.firstPicture();
  const setup = context.startupDetails({ cores: 5, startup: {
    started_at_ms: 1000, assigned_at_ms: 13000, queue_s: 9, install_s: 4, connect_ms: 1123 },
    runner: { compile_ms: 23300, boot_ms: 50500, parallel: true, xcode: "Xcode-27",
      helper: "cached", tunnel_s: 2, install_cmd_s: 3, launch_cmd_s: 0, window_prep_ms: 725 } }, 71000);
  for (const line of ["5-core Mac", "Window helper cached", "Runner wait 9 s", "Install and launch 4 s",
    "Tunnel tool setup 2 s (background)", "Compilation 23300 ms", "Boot 50500 ms (overlaps compilation)",
    "App installation 3 s", "App launch 0 s", "Device Hub request 725 ms (background)", "Viewer connection 1123 ms",
    "Command to first picture 70000 ms", "From runner assignment ≈ 58 s"]) assert(setup.includes(line), line);
  assert.equal(context.startupDetails({}, null), "");
  const fast = context.startupDetails({ startup: { fast: true }, runner: { window_prep_ms: 330,
    boot_confirmed: true, device_check_ms: 0, video_fallback_ms: 12001, video_source: "ffmpeg" } }, null);
  assert(fast.includes("Fast start · macos-26") && fast.includes("Simulator.app request 330 ms"));
  assert(fast.includes("Device confirmed by bootstatus") && !fast.includes("Device check 0 ms"));
  assert(fast.includes("Video fallback requested at 12001 ms") && fast.includes("Video source ffmpeg"));
  assert(!fast.includes("Device Hub") && !setup.includes("Fast start"));
  const timing = context.startupDetails({ startup: { boot_install_s: 336 }, runner: {
    product_s: 1, device_check_ms: 2000, install_cmd_s: 166, launch_cmd_s: 5, window_prep_ms: 12000,
    window_wait_s: 0, app_script_s: 269, agent_window_ms: 58, display_prep_ms: 275,
    first_jpeg_ms: 3500, first_video_ms: 9200 } }, null);
  for (const phase of ["Boot, install and launch 336 s", "Product lookup 1 s", "Device check 2000 ms",
    "Window wait after launch 0 s", "Outside startup script ≈ 67 s", "Agent to window 58 ms", "Agent to first JPEG 3500 ms",
    "Agent to first video 9200 ms", "Display setup before boot 275 ms"]) assert(timing.includes(phase), phase);
  assert(!setup.includes("Outside startup script"), "older agents have no shell measurement");
  const active = { startup: { started_at_ms: 1000, assigned_at_ms: 13000, queue_s: 9 } };
  context.location.hash = "#resume=201000";
  context.performance.timeOrigin = 201555;
  assert.equal(context.startupDetails(active, 202000), "Reopen request to first picture 1000 ms");
  context.performance.getEntriesByType = () => [{ type: "reload" }];
  assert.equal(context.startupDetails(active, 202000), "Page load to first picture 445 ms");
  delete context.performance.getEntriesByType;
  context.location.hash = "";
  const cold = context.startupDetails({ runner: { helper_s: 37, helper_wait_s: 3 } }, null);
  assert(cold.includes("Window helper build 37 s (background)\nWait for helper before boot 3 s"));
  await checkTyping();
  context.showBuild({ asked: 1, state: "failed", errors: ["demo.swift:3: error"] });
  assert.equal(element("errors").textContent, "demo.swift:3: error");
  context.showBuild({ asked: 2, state: "building", stage: "Compiling" });
  assert(element("errors").hidden && !element("errors").textContent);
  const saved = Date.now() - 1500;
  const result = { asked: 2, state: "ok", seconds: 1.1, did: "built",
    timings: { detection_ms: 99, delivery_wait_ms: 210, compile_ms: 500, saved_at_ms: saved, launched_us: 45 } };
  context.recordPaint(40);
  context.showBuild(result);
  assert(!element("build").title.includes("first frame"));
  context.recordPaint(50);
  context.showBuild(result);
  assert.match(element("build").title, /File detection 99 ms\nWait to send rebuild 210 ms\nCompilation 500 ms\nSave to first frame after launch \d+ ms/);
  assert.equal(element("build").textContent, "rebuilt in 1.1 s");
  const socket = sockets.get("ws://localhost/video");
  const configure = () => socket.onmessage({ data: JSON.stringify({ codec: "avc1.42001f" }) });
  const send = key => socket.onmessage({ data: Uint8Array.of(key, 0, 0, 0, 0, 0, 0, 1, 0, 7).buffer });
  configure();
  send(0);
  assert.equal(decoder.decodeQueueSize, 0);
  send(1);
  for (let i = 0; i < 10; i++) send(0);
  assert.equal(decoder.last, "delta");
  send(1);
  assert.equal(decoder.decodeQueueSize, 1);
  const early = frame(536, 778);
  const latest = frame(536, 778);
  assert(early.closed && !latest.closed);
  repaint();
  assert(latest.closed && painted.length === 1 && painted[0] === latest);

  // The old decoder may have a pending paint when a rotation arrives.
  const old = decoder;
  const stale = frame(536, 778);
  configure();
  assert.equal(old.state, "closed");
  assert(stale.closed && !redraw);
  send(1);
  const landscape = frame(692, 624);
  repaint();
  assert.equal(shape, 692 / 624);
  await context.loadInfo();
  assert.equal(shape, 692 / 624);
  assert.equal(painted[1], landscape);

  // A disconnect must release the pending frame and expose JPEGs again.
  const pending = frame(692, 624);
  socket.onclose();
  assert(pending.closed && !redraw && element("video").hidden);
  Object.assign(element("screen"), { naturalWidth: 536, naturalHeight: 778 }).onload();
  assert.equal(shape, 692 / 624, "a late JPEG cannot replace video on disconnect");
  vm.runInContext('picture = screen.src = "blob:recent"', context);
  element("screen").onload();
  assert.equal(shape, 536 / 778);
  await checkRecovery(1500);
  await checkRecovery(108000);
  await checkLateVideo();
  await checkBackgroundTab();
  const stopped = [];
  let failure = { error: "temporary gateway response" };
  context.fetch = async path => {
    if (path === "/stop") {
      stopped.push(path);
      return { ok: true };
    }
    return { ok: false, status: 410, json: async () => failure };
  };
  await context.loadInfo();
  assert(!vm.runInContext("ended", context));
  failure = { code: "simulator_unavailable", error: "untrusted agent text" };
  await context.loadInfo();
  await context.loadInfo();
  assert(vm.runInContext("ended", context));
  assert.deepEqual(stopped, ["/stop"]);
  assert.equal(element("veil-title").textContent, "Simulator unavailable");
  assert.match(element("veil-text").textContent, /fresh runner/);
  assert(!element("veil").hidden);
  console.log("Viewer demo timings, typing, rotation, backlog, JPEG fallback, 1.5 s and 108 s recovery passed.");
}

check().catch(error => { console.error(error); process.exitCode = 1; });
