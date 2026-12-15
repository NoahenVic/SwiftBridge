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
samples a 40 × 40 grid on initial still images and painted video frames,
then discards the samples. The report contains timings, counts, demo colors and poses,
device and connection information. It excludes images, text input, pointer
coordinates and session addresses. Ordinary sessions skip the pixel check.

1. **Startup.** Tap the center once as soon as the demo appears. Check
   that red turns green. A press without a release, a drag or a blue
   result cannot pass the startup test. Record `command_to_response_ms` and
   `assignment_to_response_ms`. The first includes repository setup and
   your reaction time. The second uses GitHub's clock with whole-second
   precision. Compare cold and cached runs on the same device, Xcode
   version and core count. Boot and compilation can overlap. The helper
   build and tunnel download also run in the background. Their durations
   appear as `runner.helper_s` and `runner.tunnel_s` when available.
   `tools_s` covers the separate foreground setup steps. A zero there
   can mean that the workflow started the tools in the background.
   The job's `boot_install_s` covers the combined workflow step. Compare
   it with `runner.app_script_s` to estimate time outside the script.
   The runner records product lookup, boot and verification together,
   installation, launch and any remaining wait for Device Hub in
   `product_s`, `boot_check_s`, `install_cmd_s`, `launch_cmd_s` and
   `window_wait_s`. `device_check_ms` is part of `boot_check_s`. When
   `parallel` is true, the actual boot runs during compilation.
   On small GitHub-hosted Macs, `runner.display_prep_ms` records display
   setup before boot if the native helper was ready. With at least five
   cores, a ready helper can request Device Hub during installation.
   `runner.window_prep_ms` covers the background request. The workflow
   verifies the window after launch.
   These overlapping durations should not be added together.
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
   previous color on screen until each edit appears. Avoid clicking in
   the viewer between saving and the new picture. A tap can change the
   demo color by itself, so the viewer skips ambiguous timings. Check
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

## Fast start

For a planned session with the color demo, `sb sim --fast --benchmark`
requests one macos-26 job with an iPhone 17 Pro on iOS 26.5. The app must
build with Xcode 26. The report marks this profile with `startup.fast`.
Use the same first tap and the same 90-second target as for a regular
session. Record the job duration including cleanup separately to compare
Mac usage. On 15 December 2026 the earlier Fast implementation at
`cf92ef6` displayed the first JPEG in 375.2 seconds on a three-core
Mac with Xcode 26.6. The tap was unconfirmed. Boot took 109.9 seconds,
installation 78 seconds and launch 8 seconds.

At `34a7366` the same test profile spent 306 seconds in the queue.
The viewer connected after 758.4 seconds from the command. The simulator
boot took 173.6 seconds, device verification 10.7 seconds, installation
68 seconds and launch 91 seconds. The Mac produced a JPEG. The viewer
received zero video frames and never recognized the demo, so the test
sent no tap. The native stream ended after 45 seconds. One observation
per version cannot establish how much opening the window during install
affected launch time.

Device selection now starts before the cache restores. Compare
`runner.pick_s` with `runner.project_s` and the remaining wait in
`runner.pick_wait_s`. Only the remaining wait is added to generation time.
`runner.parallel` describes boot alongside compilation on five or more
cores. On these larger runners `runner.window_prep_ms` covers the early
window request. Small Fast runners now wait for the app's process ID
before opening the window. A ready helper can prepare the display during
compilation. When `runner.boot_confirmed` is true the selected simulator
reported successful completion directly and no extra preinstall inventory
was needed. Session opening still checks the device.

`runner.video_fallback_ms` records when Fast requested backup video,
relative to agent start. `runner.video_source` identifies the encoder
that delivered a keyframe. A late native keyframe can still win while
ffmpeg is being prepared. Only the visible red-to-green response measures
startup success. These changes have been tested locally and still need
a hosted measurement.

The `inputs` array tracks press, release, send and acknowledgement times
relative to the viewer. `via` distinguishes the socket from HTTP.
`accepted` indicates that the input handler accepted the gesture. The
separate visible color transition remains essential. Older agents may
omit acknowledgement information. The viewer records a timeout after
30 seconds and samples visible still frames even after video fallback.
No coordinates, text, session addresses or keys are saved.

## Proposed Xcode 27.3 compatibility check

Wait for Xcode 27.3 to appear in the [runner manifest](https://github.com/actions/runner-images/blob/main/images/macos/xcode-27-arm64-Readme.md).
Apple lists a [possible simulator shutdown after a runtime remount](https://developer.apple.com/documentation/xcode-release-notes/xcode-27_3-release-notes).
SwiftBridge can detect the loss of the device. Identifying the cause needs
evidence from the Mac.

Use the manual Xcode demo as a starting point for a separate diagnostic
run. The standard demo skips the three-minute wait and uses Device Hub.

1. Record the runner image, `xcodebuild -version`, `xcrun simctl runtime list`
   and the selected device ID. Test iPhone 18 Pro, iPad Pro and iPhone Duo
   separately. Verify the selected Xcode version on each Mac.
2. After boot completes, wait at least three minutes. Check the same ID
   again, install, launch and capture a screenshot. Check both Duo panels.
3. Rotate, tap, type and rebuild during a longer session. Exercise
   WebDriverAgent separately on a running simulator. Confirm that an app
   crash leaves the session available for another build.
4. On an unexpected shutdown, record the time and repeat the inventory.
   Inspect `simdiskimaged` and `cryptexd` logs around that time. Keep private
   data out of shared reports. Repeat on a fresh runner with Xcode 27.2
   if available before recommending a temporary version pin.

For archive compatibility, verify an unsigned archive with
`DTSDKName=iphoneos27.3` separately. No signing or upload is part of the
simulator check.

## Cold starts on 14 December 2026

Two fresh three-core runners used Xcode 27.1 (27A9275), iPhone 18 Pro
and iOS 27.2. Both used the same color demo. The first run tried one
Xcode job in parallel with boot. The simulator took about 130 seconds
to boot and the build was still running after five minutes. We cancelled
that trial and kept sequential startup for small Macs.

The second run used `sb sim --benchmark --no-watch --no-open --minutes 2`
with a local Chrome test driving the viewer. The first tap turned the
demo from red to green. These are individual observations on a busy Mac.

| Measurement | Seconds |
| --- | ---: |
| Command to first visible tap response | 825.8 |
| Runner assignment to response, approximate | 511.3 |
| GitHub runner queue | 306 |
| Foreground tool setup | 1 |
| Device selection and project generation | 6 |
| App compilation | 29.4 |
| Simulator boot command | 134.4 |
| Full GitHub boot step | 183 |
| Installation and launch | 168 |
| Window setup | 75 |
| Video and agent startup | 12 |
| Session opening and address sharing | 22 |
| CLI connection to viewer | 2.3 |
| Tap to visible color change | 2.2 |

The tunnel tool took 2 seconds and the cold window helper build took
420 seconds, both in the background. The runner cached the helper after
the second run. Neither trial used a cached helper. GitHub step durations
include overhead outside the commands. The 90-second target remains open.

The browser report covered 6.2 seconds on one video connection. It
received 108 frames, decoded 106 and painted 19. The active one-second
samples spanned 5.0 seconds and averaged 3.6 fps. Of the 108 arrivals,
89 had no separate paint by the time the report was saved. This count
includes any dependencies at startup and work still in progress. The
report saw no sequence gap before receipt. Chrome estimated 1.5 Mbit/s
downlink and recorded 667 ms for the last status round trip.

The 2,184 ms tap included 1,097 ms between the Mac's input timestamps.
The matching packet was published 1,687 ms after the press, including
107 ms of encoding. Browser decode took 308 ms and the wait for paint
took 2 ms. The short sample missed the tap and motion goals. It cannot
establish sustained performance or isolate the effects of the network.

After these trials the helper build moved ahead of device selection.
Small runners can spend up to 20 seconds of their existing helper wait
before boot. Measure this scheduling change and a cache hit separately
on a Mac before attributing any improvement to either.

## Cold start on 15 December 2026

The same demo on a fresh three-core Mac with Xcode 27.1, iPhone 18 Pro
and iOS 27.2 took **479.9 seconds** from command to first visible tap
response at `0dbb289`. The queue took four seconds. The helper compiled
in the background for 43 seconds, including 16 seconds spent waiting for
it after the 20.4-second app build. Simulator boot took 94.8 seconds.

The old `install_s` step lasted 241 seconds. The install command took
166 seconds and the launch command took five. The runner logged the
start and end of the command listing 58 seconds apart, before printing
the app's process ID. The log does not identify the cause of the delay.
The window step took another 40 seconds and the agent step took 30.

A second trial used the same device, OS, Xcode and core count, with a
cached helper. It combined boot, installation and launch in one shell
and tried to open Device Hub during installation. **No tap was recorded.**
The test was cancelled while WebDriverAgent was compiling. The last
test step stopped 779 seconds after the command. GitHub recorded 930
seconds for the job including runner cleanup.

| Phase | First trial | Second trial |
| --- | ---: | ---: |
| App compilation | 20.4 s | 31.1 s |
| Simulator boot command | 94.8 s | 103.5 s |
| App install command | 166 s | 189 s |
| App launch command | 5 s | 56 s |
| Boot through launch, GitHub steps | 339 s | 382 s |
| Window step | 40 s | 86 s |
| Command to visible tap response | 479.9 s | Incomplete |

The second trial spent 381 seconds inside the combined shell. Boot and
verification accounted for 132 seconds, including 23.8 seconds in a
device check that timed out. The permission check for the early window
attempt also timed out. After launch the helper found no matching window
within 45 seconds. The session never reached video or JPEG capture.
Neither trial met 90 seconds, even for simulator boot alone. These two
runs cannot isolate the effect of scheduling or caching.

After this trial, SwiftBridge began preparing the display before boot
on small hosted Macs with a ready helper. It opens Device Hub after
launch on these Macs. The verification budget includes process startup. Starting
and reaping a process can still take longer than the budget. If the check
takes at least five seconds, Device Hub gets up to 90 seconds to appear
before the workflow tries WebDriverAgent. These changes have only been
tested locally. A new hosted measurement is needed to assess them.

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
still works on H.264. The benchmark can also time the first tap on an
initial still image. `startup.first_app_format` and
`startup.first_response_format` identify what the viewer displayed.
JPEGs and PNGs have no video packet timing and are excluded from video
frame counts and fps. Count a gap before a new keyframe in
`missed_before_browser` separately from
`received_without_paint`. The latter includes dependency frames decoded
to recover the current picture.

The report counts H.264 payload bytes in `h264_bytes`. Each video sample
includes `h264_kbps` and the largest decode queue observed on arrival in
`peak_decode_queue`. These figures exclude audio, HTTP, WebSocket headers,
screenshots and transport overhead. `decoded_history` counts old dependent
frames decoded to reach the current picture. `replaced_before_paint` counts
decoded frames that a newer frame replaced before the browser repainted.
An intentional pause while the tab is hidden resets gap counting.

To compare data use, repeat the same demo with `--low-bandwidth` and keep
the model, motion, runner size and measurement interval consistent.
`runner.low_bandwidth` records the requested profile. The native encoder's
bitrate setting is an average target and short bursts can exceed it.

## Checking the viewer locally

With the Cargo dependencies already downloaded and Chrome or Edge installed,
run `python -B tests/relay_check.py`. Set `CHROME` to the browser executable
if it is outside the usual locations. Add `--stall 108` for a 108-second
interruption. The check uses two loopback servers and a temporary browser
profile. The Rust fixture is compiled only into the test binary. It sets
up two temporary checkouts and a bare Git repository. The test only allows
Git's local file transport.

To measure reopening a live session, build the debug CLI with
`cargo build --offline --locked --bin sb -j 2`. Then add `--resume 3` to
the relay check. After the first browser closes, a separate `sb sim --resume`
process asks the original viewer to open its own address. The test substitutes
a fresh headless browser profile for the system browser. Each measurement
starts before launching the second CLI. `cli_ms` ends when it exits, `app_ms`
when the page accepts input and shows the current color, and `response_ms`
when a single tap visibly changes that color. These checks use the same
running app and watcher every time. Before the successful trials the
test also tries reopening during a simulated outage. The command must
fail without opening the browser or suggesting a replacement session.
Add `--info-delay-ms 400` to delay each status reply during reopening
and inspect `info_requests`.

The device label in a reopened tab times the interval from the original
CLI receiving the reopen request to the first picture. It includes the
live status check and browser launch. It excludes the second CLI's local
project lookup. Refreshing the page instead measures from navigation.

On 15 December 2026 a Windows debug build and headless Chrome reopened the
same local demo with a 1,200 ms delay on each agent status request. Before
reusing the CLI's opening check, all three trials made two requests. The
median command-to-response time was 2.95 s (2.95–2.98 s). After the change
all six trials made one request. The median was 2.63 s (2.60–3.53 s), with
the slowest trial spending 2.04 s in the CLI itself. These are warm session
results with an artificial delay. They exclude GitHub and simulator startup.

The window viewer can use the CLI's opening status once if it is less than
two seconds old. It still waits for a current picture before accepting
input. This local reply does not contribute to `info_round_trip_ms`.
Periodic checks, reconnects and WebDriverAgent sessions query the Mac.

Chrome encodes short H.264 clips before the measurement. The Python agent
plays the clips, receives browser input through the CLI, and switches clips
when the test app changes color or turns. The test checks input counts,
Unicode text, four rotations in both directions on one socket and six
seconds of continuous motion. After each turn it checks the coordinates
sent to the input helper for an off-center control. Use `--motion 30` for
30 seconds of motion at 40 fps. Compare frames sent, received, decoded
and painted, plus the minimum fps and number of full samples below 30 fps.
`motion.idle_git_checks` counts local Git status checks during the same
period, when the demo is moving but nobody is editing source. In two
30-second runs on a local Windows drive on 15 December 2026, polling made
47 checks. With [Windows change notifications](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-findfirstchangenotificationw)
the watcher made 10. Both runs painted all 1,200 frames. The check count
measures process launches. CPU usage and network traffic can vary separately.

After the motion test the fixture buffers 40 real H.264 packets and drains
them at five per second while the Mac status endpoint stays responsive.
`backlog.current_ms` measures how long the viewer takes to reach the new
blue picture from the start of that drain. The check requires a single
new video connection, no offline alert and one successful tap afterward.
The viewer uses the existing status checks to detect frames that keep
arriving behind schedule. It waits for a second observation before
reconnecting and limits repeated attempts on a slow, moving stream.

The default window changes between 480 × 720 and 720 × 480. Repeat with
`--fixed` to turn the colored area inside a 720 × 720 window, using one
encoder across the turns. `delta_turns` counts rotations that arrived as
dependent frames before another key frame was needed. These models test
window behavior. The two actual devices still need a hosted run each.

The final check blocks both WebSockets and captures a JPEG on demand.
`jpeg.requests` counts frame requests on a still screen, `sent` counts
image bodies and `bytes` counts image payloads. Each simulated capture
takes 60 ms. The test compares two seconds of inactivity in the regular
and low-bandwidth modes. It pastes text ending in an emoji across two
messages and clicks the next field immediately. The helper must receive
the complete text before the tap on both HTTP and live input. The browser
must show the color change and request a full image on returning to the tab.

On 15 December, the local test counted 20 requests and 20 captures in
regular mode and four of each in low-bandwidth mode. Neither interval
transferred another image. The paste and tap took 127 ms and 148 ms
respectively to show the new color. Before idle pacing, the same
low-bandwidth check made 20 requests in two seconds. Request counts
exclude the status checks and are not a measure of total Wi-Fi traffic.

The test edits `Demo.swift` during the interruption. The real file watcher
commits, pushes and requests a rebuild. The Python agent fetches the latest
source. After a normal edit and a compiler error, the test simulates a
connection reset on the Mac's first fetch of the corrected code. Recovery
requires the new color to appear without another save. `fetch_wait_ms`
measures the retry delay separately from `fetch_ms`. The last edit arrives
during a slow compile. `reconnect_to_frame_ms` measures
from the first successful status reply to a recognizable demo frame.
`restored_to_edit_ms` measures from restoring the test connection to
observing the new color. The previous app can be visible in between.
`delivery_wait_ms` measures local waiting after Git sync until sending
the rebuild request accepted by the agent. This includes earlier failed
attempts. A successful viewer status check can shorten the retry delay.

These are local measurements. The fixture simulates the native helper,
Xcode, installation, launch and the screen response. Hosted results also
include the tunnel, simulator and the Mac's display capture. Record those
separately.

## Local results on 15 December 2026

These two Windows tests used headless Chrome, the Rust debug relay,
local Git and a synthetic display. Both used the same 40 fps source.
The tests exercised the whole path from browser input to the Python
agent and back to the canvas. They did not run iOS or Xcode. Reproduce
them after building the debug CLI as described above.

```powershell
python -B tests/relay_check.py --motion 30 --resume 3
python -B tests/relay_check.py --motion 30 --fixed --stall 108 --resume 2
```

| Measurement | Resizing window | Fixed window |
| --- | ---: | ---: |
| Simulated outage | 1.5 s | 108 s |
| First tap before rotation | 161 ms | 159 ms |
| Four turns, left, right, right, left | 44, 43, 47, 42 ms | 38, 40, 40, 43 ms |
| Tap after each turn | 42, 39, 37, 41 ms | 42, 41, 42, 39 ms |
| Tap before outage, tap after recovery | 42, 37 ms | 44, 39 ms |
| Status restored to first demo picture | 17 ms | 23 ms |
| Connection restored to newest edit | 361 ms | 368 ms |
| Save during outage to newest edit | 1,843 ms | 107,344 ms |
| Ordinary save to visible change | 1,248 ms | 1,236 ms |
| Corrected code after a lost fetch | 2,669 ms | 2,574 ms |
| Last save during a slow compile | 1,568 ms | 1,541 ms |
| Motion, frames painted / sent | 1,200 / 1,200 | 1,200 / 1,200 |
| Mean fps, lowest full sample | 40.0, 39.9 | 39.9, 40.0 |
| Buffered video to current color | 1,776 ms | 1,733 ms |
| Tap after video caught up | 41 ms | 42 ms |
| Still JPEGs sent / requested | 1 / 12 | 1 / 12 |

Each run received, decoded and painted all 1,200 motion frames. No
complete one-second sample fell below 30 fps across 29 samples per run.
The overall mean includes the last partial interval. All eight turns
kept the video connection open. All eight off-center taps immediately
after a turn reached the intended control.

In the 108-second outage, two revisions reached the blocked connection.
Only the newest launched. Its 107,344 ms from save to display included
105,522 ms waiting for delivery. In the next ordinary save, detection
took 256 ms, Git sync 696 ms and the runner checkout 243 ms. The stub
compiler took 1 ms and the simulated install and launch each rounded to
0 ms. Actual simulator builds still need measurement on both Mac sizes.

Reopening the running session and seeing the first tap change color
took 1.38–1.48 seconds across five trials without an added status delay.
The separate CLI made one live status request per trial. These warm
measurements exclude the queue, compilation and boot.
