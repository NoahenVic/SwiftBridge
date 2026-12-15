// Loaded only for #benchmark. Use the disposable color demo from
// tests/xcode_check.py. Keep measurements in this tab until the user saves
// a report. Never include a session URL, screen contents, keys or coordinates.
window.swiftBridgeBenchmark = (() => {
  const grid = document.createElement("canvas");
  grid.width = grid.height = 40;
  const sample = grid.getContext("2d", { willReadFrequently: true });
  sample.imageSmoothingEnabled = false;
  const start = performance.now();
  const clock = () => Math.round(performance.now() - start);
  const network = navigator.connection;
  const report = {
    network: { type: network?.effectiveType, estimated_downlink_mbps: network?.downlink },
    startup: {}, inputs: [], responses: [], reloads: [], interruptions: [], video: [],
    frames: { received: 0, decoded: 0, painted: 0, missed_before_browser: 0,
      decoded_history: 0, replaced_before_paint: 0 },
  };
  const frames = report.frames;
  let source = null, stream = 0, sequence = 0, highest = 0, lastSample = 0, lastCounts = { ...frames };
  let lastView = null, touch = null, outage = null, build = null;
  let lastPress = 0;
  let nextInput = 0;
  const responseLimit = 30000;
  function finishTouch(outcome) {
    if (!touch) return;
    touch.input.outcome = outcome;
    touch.input.elapsed_ms = clock() - touch.at;
    touch = null;
  }
  function expireTouch() {
    if (touch && clock() - touch.at > responseLimit) finishTouch("timeout");
  }
  let bytes = 0, lastBytes = 0, peakQueue = 0;
  const changes = [];
  const trace = new Map(), pending = new Set();

  // Match a painted frame to the same encoded packet on the Mac. Each
  // interval is taken entirely on one machine. Never subtract wall clocks
  // on opposite sides of the tunnel.
  async function frameDetails(action, stamp) {
    try {
      const reply = await fetch(location.pathname + "frame-time?us=" + stamp, { cache: "no-store" });
      if (reply.status !== 200) return;
      const details = await reply.json();
      if (details.published_us !== stamp) return;
      const { capture, press_us, release_us, queue_us, encode_us } = details;
      action.mac = { capture, queue_ms: queue_us / 1000, encode_ms: encode_us / 1000 };
      if (Number.isFinite(press_us) && release_us >= press_us && stamp >= release_us) {
        action.mac.input_ms = (release_us - press_us) / 1000;
        // Includes delivery from the Swift helper to the agent.
        action.mac.to_capture_estimate_ms = Math.max(0, stamp - press_us - queue_us - encode_us) / 1000;
        action.mac.to_packet_ms = (stamp - press_us) / 1000;
      }
    } catch { /* Older agents and ffmpeg do not provide capture timings. */ }
  }

  // The middle of the demo is red, green or blue. Its marker is yellow in
  // portrait and cyan in landscape. Requiring both the marker and the
  // colored area's geometry excludes a stretched old window during resize.
  function view(canvas) {
    sample.drawImage(canvas, 0, 0, 40, 40);
    const data = sample.getImageData(0, 0, 40, 40).data;
    const votes = [0, 0, 0], mask = new Uint8Array(1600);
    let yellow = 0, cyan = 0;
    for (let i = 0; i < 1600; i++) {
      const x = i % 40, y = Math.floor(i / 40);
      const r = data[i * 4], g = data[i * 4 + 1], b = data[i * 4 + 2];
      if (x >= 10 && x < 30 && y >= 4 && y < 19 && g > 155) {
        if (r > 155 && b < 100) yellow++;
        if (b > 155 && r < 100) cyan++;
      }
      const color = r > Math.max(g, b) + 46 ? 1 : g > Math.max(r, b) + 46 ? 2 :
        b > Math.max(r, g) + 46 ? 3 : 0;
      mask[i] = color;
      if (color && x >= 15 && x < 25 && y >= 15 && y < 25) votes[color - 1]++;
    }
    const majority = Math.max(...votes);
    if (majority < 60) return null;
    const channel = votes.indexOf(majority);
    const rows = new Uint8Array(40), columns = new Uint8Array(40);
    for (let i = 0; i < mask.length; i++) {
      if (mask[i] !== channel + 1) continue;
      rows[Math.floor(i / 40)]++;
      columns[i % 40]++;
    }
    const width = Math.max(...rows) * (canvas.naturalWidth || canvas.width);
    const height = Math.max(...columns) * (canvas.naturalHeight || canvas.height);
    if (width === height || (width > height ? cyan < 3 || cyan <= yellow : yellow < 3 || yellow <= cyan))
      return null;
    return { color: ["red", "green", "blue"][channel], pose: width > height ? "landscape" : "portrait" };
  }

  function checkBuild() {
    const times = build?.timings;
    if (build?.state !== "ok" || build.did !== "built" || !times?.saved_at_ms) return;
    const launch = times.launch_started_us ?? times.launched_us;
    const before = changes.filter(item => item.at < times.saved_at_ms).pop();
    const updated = changes.find(item => item.at >= times.saved_at_ms && item.stamp >= launch &&
      item.color !== before?.color);
    if (!before || !updated || report.reloads.some(item => item.build === build.finished)) return;
    // A tap on the demo changes its color too. A press between saving and
    // the candidate frame makes this trial ambiguous, even if the build
    // status only reaches the viewer after another tap.
    if (updated.lastPress >= times.saved_at_ms) return;
    const total = updated.at - times.saved_at_ms;
    const phases = {};
    for (const [key, value] of Object.entries(times)) {
      if (key.endsWith("_ms") && key !== "saved_at_ms" && Number.isFinite(value)) phases[key] = value;
    }
    report.reloads.push({ build: build.finished, ...phases, from: before.color, to: updated.color,
      save_to_color_ms: total, under_10s: total < 10000 });
  }

  function session(info, trip) {
    const { device, runtime, cores, runner, capture, startup, build: current } = info;
    report.runner = { device, runtime, cores, ...runner, target_fps: capture?.rate };
    if (Number.isFinite(trip)) report.network.info_round_trip_ms = Math.round(trip);
    build = current;
    checkBuild();
    if (!startup) return;
    const { started_at_ms, assigned_at_ms, ...durations } = startup;
    Object.assign(report.startup, durations);
    recordFirstApp(startup);
  }

  function recordFirstApp({ started_at_ms, assigned_at_ms }) {
    const first = changes[0];
    if (first && first.at >= started_at_ms) {
      report.startup.command_to_app_ms = first.at - started_at_ms;
      report.startup.first_app_format = first.format;
      if (first.at >= assigned_at_ms) report.startup.assignment_to_app_ms = first.at - assigned_at_ms;
    }
  }

  function paint(canvas, stamp, stillFormat = "jpeg") {
    // Sample whichever image is displayed, including JPEG fallback after
    // video. Only actual video contributes to decoder and frame statistics.
    const video = Number.isFinite(stamp);
    if (video) frames.painted++;
    expireTouch();
    const now = clock(), at = Date.now();
    const current = view(canvas);
    if (!current) return;
    if (outage?.connected_ms !== undefined) {
      outage.current_demo_ms = now;
      outage.after_reconnection_ms = now - outage.connected_ms;
      outage = null;
    }
    // A JPEG and the first video packet can show the same image. Remember
    // the transport of the last painted frame even when nothing moved.
    const unchanged = lastView?.pose === current.pose && lastView.color === current.color;
    lastView = { ...current, stream, video };
    if (unchanged) return;
    const format = video ? "h264" : stillFormat;
    changes.push({ ...current, at, stamp, lastPress, format });
    if (changes.length === 1 && info?.startup) recordFirstApp(info.startup);
    if (changes.length > 200) changes.splice(1, 1);
    checkBuild();
    if (touch?.input.released_ms !== undefined && touch.input.sent_ms !== undefined) {
      const rotation = touch.pose !== current.pose;
      const elapsed = now - touch.at;
      const same = video && touch.video && touch.stream === stream;
      const action = { at_ms: touch.at, input_id: touch.input.id,
        kind: rotation ? "rotation" : current.color === "blue" ? "drag" : "tap",
        from: rotation ? touch.pose : touch.color, to: rotation ? current.pose : current.color,
        click_to_paint_ms: elapsed, same_socket: same, pass: rotation ? elapsed <= 500 && same : elapsed < 200 };
      const times = trace.get(stamp);
      if (times && Number.isFinite(times.decoded)) {
        action.decode_ms = times.decoded - times.received;
        action.wait_for_paint_ms = now - times.decoded;
      }
      if (video) {
        const details = frameDetails(action, stamp);
        pending.add(details);
        details.finally(() => pending.delete(details));
      }
      report.responses.push(action);
      if (action.kind === "drag") action.pass = false;
      if (!rotation && touch.input.id === 1 && touch.color === "red" && current.color === "green"
          && touch.input.accepted !== false && report.startup.command_to_response_ms === undefined) {
        const times = info?.startup;
        if (times && at >= times.started_at_ms) {
          report.startup.command_to_response_ms = at - times.started_at_ms;
          report.startup.first_response_format = format;
          report.startup.under_90s = at - times.started_at_ms < 90000;
          if (at >= times.assigned_at_ms) report.startup.assignment_to_response_ms = at - times.assigned_at_ms;
        }
      }
      finishTouch(action.kind === "drag" ? "unexpected_color" : "visible");
    }
    finishTouch("changed_before_release");
  }

  function tick(active, inputTrip, current) {
    expireTouch();
    if (current) session(current);
    const now = clock(), elapsed = now - lastSample;
    if (elapsed < 100) return;
    const counts = {};
    for (const key of Object.keys(frames)) counts[key] = frames[key] - lastCounts[key];
    report.video.push({ at_ms: now, duration_ms: elapsed, active: active && !document.hidden,
      ...counts, fps: Math.round(counts.painted * 10000 / elapsed) / 10,
      h264_kbps: Math.round((bytes - lastBytes) * 8 / elapsed), peak_decode_queue: peakQueue,
      mac_fps: current?.video_frames_per_second, input_round_trip_ms: inputTrip });
    lastBytes = bytes;
    peakQueue = 0;
    lastCounts = { ...frames };
    lastSample = now;
  }

  function snapshot() {
    expireTouch();
    const active = report.video.filter(sample => sample.active);
    const duration = active.reduce((sum, item) => sum + item.duration_ms, 0);
    const drawn = active.reduce((sum, item) => sum + item.painted, 0);
    return { ...report, duration_ms: clock(), video_connections: stream, h264_bytes: bytes,
      active_ms: duration, active_fps: duration ? Math.round(drawn * 10000 / duration) / 10 : null,
      received_without_paint: Math.max(0, frames.received - frames.painted) };
  }

  const save = document.getElementById("benchmark");
  save.hidden = false;
  save.addEventListener("click", async () => {
    await Promise.all([...pending]);
    const file = new Blob([JSON.stringify(snapshot(), null, 2)], { type: "application/json" });
    const link = document.createElement("a");
    link.href = URL.createObjectURL(file);
    link.download = "simulator-timings.json";
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 5000);
    save.blur();
  });
  return {
    session, paint, tick, snapshot,
    announce(first, socket) {
      if (source !== socket) { stream++; source = socket; }
      sequence = Number.isSafeInteger(first) ? first : 0;
    },
    received(stamp, size = 0, queued = 0) {
      bytes += size;
      peakQueue = Math.max(peakQueue, queued);
      trace.set(stamp, { received: clock() });
      if (trace.size > 256) trace.delete(trace.keys().next().value);
      frames.received++;
      if (sequence) {
        if (highest && sequence > highest + 1) frames.missed_before_browser += sequence - highest - 1;
        highest = Math.max(sequence++, highest);
      }
    },
    decoded(stamp) {
      const entry = trace.get(stamp);
      if (entry) entry.decoded = clock();
      frames.decoded++;
    },
    history() { frames.decoded_history++; },
    replaced() { frames.replaced_before_paint++; },
    pause() {
      finishTouch("paused");
      // Frames never requested while deliberately paused aren't losses.
      sequence = highest = 0;
    },
    click() {
      finishTouch("superseded");
      lastPress = Date.now();
      const input = { id: ++nextInput, at_ms: clock(), outcome: lastView ? "pressed" : "unrecognized" };
      report.inputs.push(input);
      if (report.inputs.length > 200) report.inputs.splice(1, 1);
      touch = lastView && { ...lastView, at: input.at_ms, input };
      return input.id;
    },
    release(id, small) {
      if (!touch || touch.input.id !== id) return;
      if (!small) return finishTouch("drag");
      touch.input.released_ms = clock();
      touch.input.outcome = "queued";
    },
    sent(id, via) {
      if (!touch || touch.input.id !== id) return;
      Object.assign(touch.input, { via, sent_ms: clock(), outcome: "waiting_for_picture" });
    },
    ack(id, accepted) {
      const input = report.inputs.find(item => item.id === id);
      if (!input) return;
      Object.assign(input, { accepted, ack_ms: clock() });
      if (accepted) return;
      if (touch?.input.id === id) finishTouch("refused");
      if (id === 1 && report.startup.command_to_response_ms !== undefined) {
        input.outcome = "refused";
        for (const key of ["command_to_response_ms", "assignment_to_response_ms", "under_90s",
                            "first_response_format"]) delete report.startup[key];
      }
    },
    cancel() { finishTouch("cancelled"); },
    connection(lost) {
      if (lost) {
        finishTouch("disconnected");
        outage = { lost_ms: clock() };
        report.interruptions.push(outage);
      } else if (outage) outage.connected_ms = clock();
    },
  };
})();
