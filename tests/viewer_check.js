// Run the viewer's script against a slow decoder and an out-of-date /info.
// No real browser, network or session credentials are needed.
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const vm = require("node:vm");

const html = readFileSync(join(__dirname, "../templates/viewer.html"), "utf8");
const script = html.split("<script>")[1].split("</script>")[0];
const elements = new Map();
const sockets = new Map();
const painted = [];
let redraw, decoder, shape;
const noop = () => {};
function element(id) {
  if (!elements.has(id)) elements.set(id, {
    addEventListener: noop, classList: { add: noop },
    getContext: () => ({ drawImage: frame => painted.push(frame) }),
  });
  return elements.get(id);
}
const context = vm.createContext({
  document: {
    getElementById: element,
    documentElement: { style: { setProperty: (_, value) => { shape = Number(value); } } },
  },
  window: { VideoDecoder: true },
  location: { pathname: "/", protocol: "http:", host: "localhost" },
  addEventListener: noop, setInterval: noop, setTimeout: noop,
  requestAnimationFrame(fn) { assert.equal(redraw, undefined); redraw = fn; return 1; },
  cancelAnimationFrame() { redraw = undefined; },
  fetch: async path => path === "/info"
    ? { ok: true, json: async () => ({ width: 536, height: 778, mode: "window" }) }
    : new Promise(noop),
  WebSocket: class {
    constructor(url) { sockets.set(url, this); }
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

function frame(displayWidth, displayHeight) {
  const image = { displayWidth, displayHeight, close() { assert(!this.closed); this.closed = true; } };
  decoder.output(image);
  return image;
}

function repaint() {
  const draw = redraw;
  redraw = undefined;
  draw();
}

async function check() {
  await vm.runInContext(script, context);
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
  assert.equal(shape, 536 / 778);
  console.log("Viewer rotation, frame backlog and JPEG fallback passed.");
}

check().catch(error => { console.error(error); process.exitCode = 1; });
