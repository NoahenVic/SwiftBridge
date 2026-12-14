# Measuring a live session

Use the [color demo](../tests/LiveDemo.swift) for repeatable measurements.
Its center changes color on tap. A moving dot keeps the stream active. A
yellow bar indicates portrait and a cyan bar indicates landscape. The viewer
checks the bar and the colored area's shape together so resizing a window
alone cannot count as a rotation.

## Local checks

From a SwiftBridge checkout, run `node tests/viewer_check.js` for simulated
1.5 and 108 second interruptions. Run `python tests/browser_check.py` for
an isolated headless Chrome or Edge session using the real viewer, H.264
encoder, decoder and canvas. Set `CHROME` to an executable if necessary.
The local check supplies its own frames and substitutes the transport.
These results measure browser behavior and exclude the Mac and network.

## Hosted measurements

Use an empty folder outside the SwiftBridge checkout. Create a disposable
project with `sb create BridgeDemo`, then replace its generated
`Sources/BridgeDemo/ContentView.swift` with the contents of
[`tests/LiveDemo.swift`](../tests/LiveDemo.swift). Run these commands
one at a time inside the new project. Each session pushes the demo to
GitHub and uses macOS runner minutes. Close one before opening the next.

```powershell
sb sim --benchmark --device "iPad Pro 13-inch (M5)"
sb sim --benchmark --device "iPhone Duo"
```

Keep the viewer in the foreground with video enabled. Use **Save timings**
before ending the session to download a local JSON report. Benchmark mode
samples a 40 × 40 grid on painted video frames. Samples are discarded
immediately. The report contains timings, counts, demo colors and poses,
device and connection information. It excludes images, text input, pointer
coordinates and session addresses. Ordinary sessions skip the pixel check.

1. **Startup.** Tap the center once as soon as the demo appears. Check
   that red turns green. Record `command_to_response_ms` and
   `assignment_to_response_ms`. The first includes repository setup and
   your reaction time. The second uses GitHub's clock with whole-second
   precision. Compare cold and cached runs on the same device, Xcode
   version and core count. Boot and compilation can overlap.
2. **Motion.** Leave the moving dot visible for at least 30 seconds. Use
   the active one-second samples in `video` to report sustained fps, dips,
   missing frames before receipt and received frames left undrawn. A
   short difference can include frames still decoding when you save.
   Record the runner size, network conditions and idle input round trip.
3. **Rotation.** Click Rotate Left twice, then Rotate Right twice. Tap
   the center immediately after each turn. Repeat the sequence. Check
   each rotation in `responses` for a changed orientation and
   `same_socket`. Record the following color response as a separate tap.
   The viewer measures from pointer down to drawing the changed app frame
   in the browser's animation callback. Its local click mark is a separate
   element outside the sampled canvas.
4. **Saving.** Change the initial `Color.red` to a different visible
   color such as `Color.blue`. Repeat, alternating colors. Keep the
   previous color on screen until each edit appears. Check
   `reloads[].save_to_color_ms` and the individual stages. Make three
   quick saves and verify the last wins. Try an invalid color name, then
   a valid one. The old app should remain interactive during compilation.
   With `--no-watch`, saving must leave the session alone.
5. **Recovery.** Compare center taps before and after a brief interruption
   and a longer one of about two minutes. Keep the same session open.
   Save edits during the interruption and wait for the newest color.
   Check `interruptions` and the corresponding `responses` and `reloads`.
   A missing tap or measurement is a failed or incomplete trial.

The proposed goals are startup below 90 s, small edits below 10 s,
rotation at most 500 ms, taps below 200 ms and sustained video at 30 fps
or higher. Report each device separately, including failed attempts.
The manual [Xcode check](../.github/workflows/xcode-27.yml) helps isolate
the Mac's part of these delays. Its times exclude the tunnel and browser.

## Reading the frame timings

The report matches a browser frame to its H.264 timestamp on the Mac.
The window helper measures time waiting for the encoder and time inside
VideoToolbox. `to_capture_estimate_ms` subtracts those durations from
input-to-packet time and includes the short handoff from the helper to the
agent. It estimates when the first matching frame reached the capture
callback. `input_ms` includes how long the button was held. Browser
`decode_ms` and `wait_for_paint_ms` use the browser's own clock. Each
component is part of the end-to-end delay. Avoid adding overlapping times.

When ffmpeg provides fallback video or the matching frame has aged out of
the last 512 samples, the Mac breakdown can be missing. Click-to-paint
still works on H.264. A JPEG-only browser cannot measure the demo. Count a
gap before a new keyframe in `missed_before_browser` separately from
`received_without_paint`. The latter includes dependency frames decoded
to recover the current picture.
