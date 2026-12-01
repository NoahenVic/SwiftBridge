<p align="center">
  <img src="assets/icon.png" width="128" alt="SwiftBridge icon">
</p>

<h1 align="center">SwiftBridge</h1>

Build native iOS apps from Windows. SwiftBridge sends your Swift code to a macOS
runner on GitHub Actions, builds it there, launches it in a real iOS Simulator
and brings a screenshot back to your terminal. No Mac required.

It runs on your own GitHub account and repository. There is no SwiftBridge
server, and your code and credentials never go anywhere else.

> Early days: this is the first milestone. Code signing, TestFlight and the
> live simulator stream are not built yet.

## Requirements

- [git](https://git-scm.com/download/win)
- [GitHub CLI](https://cli.github.com), signed in with `gh auth login`

Run `swiftbridge doctor` to check both.

## Usage

Run it on its own for an interactive menu that walks you through creating and
building an app:

```powershell
swiftbridge
```

The contrails from the icon are the mascot. They fly in when the menu opens and
keep moving while it waits. During a build they sit beside the current step:
amber while the build waits in GitHub's queue, blue once a Mac has picked it
up. At the end they sparkle green if it worked, or sag and turn red if it did
not.

Set `SWIFTBRIDGE_NO_ANIMATION=1` to turn all of that off. It is also off when
the output is piped or the window is narrower than 72 columns.

`sb` is installed alongside it as a short name for the same program, so
`sb build` and `swiftbridge build` do the same thing.

Or use the commands directly, which is what scripts should do:

```powershell
swiftbridge create MyApp
cd MyApp
swiftbridge build
```

| Command | What it does |
| --- | --- |
| `swiftbridge` | Opens the interactive menu |
| `swiftbridge create [name]` | Creates a SwiftUI project with a build workflow; asks for the name when left out |
| `swiftbridge build` | Pushes your code, builds it on a macOS runner and downloads a simulator screenshot |
| `swiftbridge build --release` | Builds the Release configuration |
| `swiftbridge build --device "iPhone 16 Pro"` | Picks the simulator to run on |
| `swiftbridge sim` | Opens a live simulator you can see and touch in your browser (prototype) |
| `swiftbridge doctor` | Checks your tools, GitHub sign-in and project |

Build results land in `.swiftbridge/builds/<run number>/`: the screenshot, the
zipped `.app`, and a small `build.json` describing the simulator and toolchain.

## How it works

1. `create` writes a SwiftUI app, an [XcodeGen](https://github.com/yonaskolb/XcodeGen)
   `project.yml` and a GitHub Actions workflow.
2. `build` commits and pushes your changes, then dispatches that workflow.
3. The runner generates the Xcode project, compiles for the simulator (no
   signing needed), boots a simulator, launches the app and takes a screenshot.
4. The CLI shows each step as it completes and downloads the results.

## Live simulator (prototype)

`swiftbridge sim` builds your app, runs it in an iOS Simulator on the runner and
opens a viewer in your browser. Click to tap, drag to swipe, type to use the
keyboard. It is a proof of concept: expect 20 to 27 frames a second, about a
second between a tap and seeing its result, and several minutes of start-up.
If GitHub has no Mac free, the session is asked for again, up to three times.

The picture is H.264 video. The runner encodes it with ffmpeg, it travels over a
WebSocket, and the browser decodes it with WebCodecs. Until the video starts,
and whenever it is unavailable, the viewer shows single pictures instead.
Everything on the runner uses public tools, so an Xcode update should not
break it.

How it stays private:

- The runner starts [WebDriverAgent](https://github.com/appium/WebDriverAgent)
  for the screen and touches, and a small agent in front of it.
- The agent is reached through a Cloudflare quick tunnel, so the simulator's
  screen and your touches pass through Cloudflare's servers.
- Every request must carry a random token made for that session. It is stored
  as a repository secret, never printed, and deleted when the session ends.
- The viewer talks only to the CLI on your own machine; the token never reaches
  the browser.

The first session in a repository compiles WebDriverAgent, which takes a few
minutes. The result is cached, so later sessions skip that until Xcode on the
runner changes. Start-up is still several minutes, most of it booting the
simulator.

Sessions end when you close them, after three minutes with nobody connected, or
after the time limit (`--minutes`, 10 by default and 30 at most). Interactive
sessions on GitHub-hosted runners should stay short and be about testing your
own app; check GitHub's terms for Actions before relying on this.

## Cost

GitHub does not charge for hosted runner minutes on public repositories. On
private repositories, macOS minutes count against your plan at a higher rate
than Linux minutes, so check GitHub's current pricing.

## Building from source

```powershell
cargo build --release
```

The binary is `target\release\swiftbridge.exe`.

## Working on the mascot

The mascot's moods and animations have their own playground, so they can be
tried out before they go into the CLI:

```powershell
cargo mascot
```

Switch moods with `1` to `4`, toggle the working animation with `w`, and change
the speed with `-` and `+`; the keys are listed on screen. It draws with the
same code as the CLI ([src/mascot.rs](src/mascot.rs)).

To restyle the simulator viewer, point `SWIFTBRIDGE_VIEWER` at
`templates/viewer.html` before running `swiftbridge sim`. The session then
serves that file from disk, so reloading the page shows each change.

To study the video's frame rate, read `info` from the viewer's address during
a session: it reports how many pictures a second WebDriverAgent delivers and
how many video frames leave the encoder. Posting `rate`, `scale` or `quality`
to `tune` changes how the screen is captured without restarting the session.

To see the build animation without spending GitHub Actions minutes, play a
pretend build:

```powershell
cargo preview
```

```powershell
cargo preview fail
```

## License

[MIT](LICENSE)
