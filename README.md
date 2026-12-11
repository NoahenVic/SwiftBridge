<p align="center">
  <img src="assets/icon.png" width="128" alt="SwiftBridge icon">
</p>

<h1 align="center">SwiftBridge</h1>

<p align="center">
  <a href="https://github.com/NoahenVic/SwiftBridge/releases/latest"><img src="https://img.shields.io/github/v/release/NoahenVic/SwiftBridge?label=version" alt="Newest version"></a>
  <a href="https://github.com/NoahenVic/SwiftBridge/actions/workflows/test.yml"><img src="https://github.com/NoahenVic/SwiftBridge/actions/workflows/test.yml/badge.svg" alt="Tests"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/NoahenVic/SwiftBridge" alt="MIT license"></a>
</p>

Build native iOS apps from Windows. SwiftBridge sends your Swift code to a macOS
runner on GitHub Actions, builds it there, launches it in a real iOS Simulator
and brings a screenshot back to your terminal. No Mac required.

<p align="center">
  <img src="assets/demo-simulator.gif" width="820" alt="A terminal runs sb sim; an iPhone simulator opens in the browser, is tapped, and shows a code change seconds after it is saved">
</p>

<p align="center"><sub>
  A real session. The terminal is the program's own output and the simulator
  is its own video; the windows around them are drawn. Waiting is sped up
  where the picture says so.
</sub></p>

It runs on your own GitHub account and repository. There is no SwiftBridge
server, and your code and credentials never go anywhere else.

> Early days. Building for the simulator works, and so does a
> [live simulator](#live-simulator-prototype) in your browser, as a prototype.
> An AI agent can use both through the [MCP server](#for-ai-agents-mcp).
> A build can also bring back an unsigned `.ipa`
> [for your own iPhone](#on-your-own-iphone), which a sideloading tool signs
> and installs. Signing it here, installing it from the CLI and TestFlight are
> not built yet.

## Install

SwiftBridge runs on Windows 10 and 11, on x64. In PowerShell:

```powershell
irm https://raw.githubusercontent.com/NoahenVic/SwiftBridge/main/install.ps1 | iex
```

That downloads the newest published version, checks it against the release's
SHA-256 list, puts `swiftbridge.exe` and `sb.exe` in
`%LOCALAPPDATA%\Programs\SwiftBridge` and adds that folder to your PATH. It
needs no administrator rights and no Rust. Open a new terminal afterwards, so
that it knows the new PATH, and run `swiftbridge doctor`.

To see what it does first, or to install somewhere else, save
[install.ps1](install.ps1) and run it with `-To`, `-NoPath` or `-Beta`. The
programs and their SHA-256 list are also on the
[releases page](https://github.com/NoahenVic/SwiftBridge/releases), to
download by hand.

### Updating

```powershell
swiftbridge update
```

| Command | What it does |
| --- | --- |
| `swiftbridge update` | Installs the newest version over the one you have |
| `swiftbridge update --check` | Only says whether a newer version is out |
| `swiftbridge update --beta` | Takes beta versions into account as well |
| `swiftbridge --version` | Shows the version you have |

An update is downloaded over HTTPS from this repository's releases and from
nowhere else. Each program is checked against the release's SHA-256 list
before anything installed is touched. The new program is then started once to
see that it runs; if it does not, or if replacing fails halfway, the version
you had is put back. Only the two programs are replaced: your apps, your
settings and what the CLI remembers are not part of the installation and stay
as they are.

An update that is cut off, by a closed terminal or a power cut, leaves you
with programs that run: each one is the old version or the new one, never
half of either. What the update left beside them is cleared away the next
time you start SwiftBridge. If only one of the two programs got the new
version, `swiftbridge update` brings the other one level.

Beta versions are published as pre-releases. They are offered only when you
ask with `--beta`, or when the version you have is a beta itself.

The menu looks for a newer version at most once a day, in the background, and
shows an **Update** line when there is one. That is a single request to
GitHub that carries the program's name and version and nothing about you. Set
`SWIFTBRIDGE_NO_UPDATE_CHECK=1` to switch it off.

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

<p align="center">
  <img src="assets/demo-build.gif" width="820" alt="The menu opens, Build and Debug are chosen, the build's steps complete on a Mac, and the simulator's screenshot comes back">
</p>

<p align="center"><sub>
  A real build from the menu, with the wait for the Mac sped up. It ends with
  the screenshot the build brought back.
</sub></p>

The menu is short, and each line opens what belongs to it:

- **Build** has the Debug and the Release build, one
  [for your iPhone](#on-your-own-iphone), and the last screenshot.
- **Simulator** opens the live simulator, or chooses the device the app runs
  on, from the list the Mac reported at your last build or session.
- **Manage apps** lists the apps you have worked on and any in the folders
  below the current one, so you can carry on with one from any folder. It is
  also where a new app is made: it asks where the app should go, with the
  folder your last app went into on top, and lets you walk through your
  folders or make a new one. Then it asks whether the app starts empty or as
  [the demo app](#the-demo-app).

Esc goes back one step, and out of the program from the main menu.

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
| `swiftbridge create MyApp --dir D:\Projects` | Creates it in another folder than the current one |
| `swiftbridge create MyApp --template demo` | Starts from [the demo app](#the-demo-app) instead of one empty screen |
| `swiftbridge build` | Pushes your code, builds it on a macOS runner and downloads a simulator screenshot |
| `swiftbridge build --release` | Builds the Release configuration |
| `swiftbridge build --device "iPhone 17 Pro"` | Runs on that simulator, this once |
| `swiftbridge build --ipa` | Also builds for a real iPhone and brings back an unsigned `.ipa`; see [On your own iPhone](#on-your-own-iphone) |
| `swiftbridge device` | Chooses the simulator this app runs on, from a list, and remembers it |
| `swiftbridge device "iPhone 17"` | Sets it by name; `--auto` goes back to the Mac's newest iPhone Pro |
| `swiftbridge sim` | Opens a live simulator you can see and touch in your browser (prototype) |
| `swiftbridge sim --minutes 30` | Keeps the session open longer, for working with live rebuilds |
| `swiftbridge sim --settle` | Opens the session only once the simulator lists and pictures its screen quickly; for a program that reads the screen |
| `swiftbridge doctor` | Checks your tools, GitHub sign-in and project |
| `swiftbridge update` | Installs the newest version; see [Updating](#updating) |
| `swiftbridge mcp` | Lets an AI agent build and drive the simulator; see [For AI agents](#for-ai-agents-mcp) |

Build results land in `.swiftbridge/builds/<run number>/`: the screenshot, a
smaller copy of it, the zipped `.app`, and a small `build.json` describing the
simulator and toolchain. With `--ipa` the `.ipa` is there as well.

Which simulators exist depends on the Xcode on the Mac, so the list comes from
there: every build and session reports it, and the CLI keeps the latest. The
choice is saved as `device` in the app's `swiftbridge.toml`. If the Mac does
not have the one you asked for, it runs its newest iPhone Pro and the CLI says
so. What the CLI remembers between runs (your apps, where new ones go, the
simulator list) is one file, `%APPDATA%\SwiftBridge\memory.json`; deleting
it only empties those lists.

## The demo app

A new app starts as one screen with its name on it. To see what an app made
this way can look like, start from the demo instead:

```powershell
swiftbridge create Skyline --template demo
```

<p align="center">
  <img src="assets/demo-app.png" width="820" alt="Four screens of the demo app in the iOS Simulator: signing in below the mascot in a terminal window, a build whose steps have all succeeded, the list of commands, and the mascot in its amber waiting mood">
</p>

It is an app about SwiftBridge itself, with a sign-in screen that accepts
anything and four tabs:

- **Today** runs a pretend build step by step, and can break one on purpose.
- **Commands** lists what the CLI does, to search and to pin.
- **Mascot** is the contrails from the icon, with their four moods to try.
- **You** has a few switches and the way out.

It uses the Liquid Glass of iOS 26 where there is one, and ordinary materials
on iOS 17 and 18. Nothing typed into it leaves the phone. All of it is yours
to change or take apart: the Swift files are in `Sources/<name>/`, like those
of any other app.

## On your own iPhone

What a build runs in the simulator does not run on a phone: it is compiled for
the Mac's processor. Ask for the phone's version as well:

```powershell
swiftbridge build --release --ipa
```

The Mac then compiles the app a second time, for a real iPhone, and the build
brings back `<name>.ipa` next to the screenshot. In the menu this is **Build**,
then **For your iPhone**.

The `.ipa` is not signed, and an iPhone installs nothing that is not. Signing
needs an Apple ID, and yours is not sent to GitHub for it: a sideloading tool
does it on your own computer, with the phone on a cable.
[Sideloadly](https://sideloadly.io) is one that runs on Windows. Open the
`.ipa` in it, sign in with your Apple ID, and it signs the app and puts it on
the phone. The first time, the phone wants Developer Mode switched on and
your Apple ID trusted before it opens the app, both in Settings.

With a free Apple ID an app installed this way works for 7 days and is then
installed again, and Apple allows only a few such apps at a time. A paid
Apple Developer account makes that a year.

`--ipa` goes with either configuration. Release is the one to keep on a phone;
Debug is larger and slower. A project made with a version before this one has
a build workflow that cannot package an `.ipa`. `swiftbridge build --ipa`
says so and offers to replace `.github/workflows/swiftbridge.yml` with the
current one; if you changed that file, copy the `ipa` input and the "Package
for iPhone" step from [the template](templates/workflow.yml) instead.

## How it works

1. `create` writes a SwiftUI app, an [XcodeGen](https://github.com/yonaskolb/XcodeGen)
   `project.yml` and a GitHub Actions workflow.
2. `build` commits and pushes your changes, then dispatches that workflow.
3. The runner generates the Xcode project, compiles for the simulator (no
   signing needed), boots a simulator, launches the app and takes a screenshot.
4. The CLI shows each step as it completes and downloads the results.

## Live simulator (prototype)

`swiftbridge sim` builds your app, runs it in an iOS Simulator on the runner and
opens a viewer in your browser. What you see is the Simulator's own window, so
you use it the way you would on a Mac: click to tap, drag to swipe, scroll with
the wheel, type on your keyboard, and use the Home, screenshot and rotate
buttons in its title bar.

What to expect, measured from Europe against GitHub's runners in the US:

| | |
| --- | --- |
| Picture | H.264 video, 45 to 57 frames a second |
| A tap | on screen 0.3 to 0.5 seconds later, most of it the trip across the ocean and back |
| A code change | rebuilt and running again in about 15 seconds on a quick runner, over a minute on a slow one |
| Start-up | two minutes on a quick runner, up to ten on a slow one, most of it booting the simulator |

GitHub hands out Macs of two sizes, with three cores or with five, and
sometimes has none free for several minutes. If none turns up, the session is
asked for again, up to three times. The CLI says which size you got. On the
larger one the simulator is smooth throughout. On the smaller one a simulator
that has just started keeps every core busy with its own background work for a
long while: your app stays fluid, but iOS's big animations, such as going to
the home screen or opening Control Center, drop to a few pictures a second.

A session is built to hold up on the smaller Mac. It opens only once the video
can start, so the first thing you see moves. A rebuild runs at low priority,
taking what drawing and recording the screen leave over.

A program that reads the screen needs more than a video that moves: it asks
the simulator what is on its screen, and a simulator that has just booted on
the smaller Mac answers that slowly or not at all for a minute or two. With
`--settle` the session opens only once a list of the screen and a picture of
it both come quickly, three times in a row, or after four minutes. The
session's time limit starts after that wait. The MCP server passes it for
every session it opens; watching the video yourself, you do not need it.

On a Mac that busy, the build tool does not always find the simulator it is to
build for, though your app is running on it: the simulator's service was slow
to answer, and xcodebuild then says that there is no such device. It is given
two minutes to find it instead of the one it takes by itself, and the build is
tried a second time. If that fails the same way, the CLI and the viewer say
that the Mac could not rebuild the app, not that your change did not build,
and the change is built with the next thing you save.

A Mac that busy sometimes loses its connection for a moment, and is out of
reach for a minute or two. The session is still there, so nothing gives up on
it: the viewer shows "waiting for the Mac" and picks the video up again, a
change you saved meanwhile is sent once the Mac answers, and the CLI waits
four minutes before it calls the session lost.

A click shows a mark on the picture at once, before the simulator's own answer
has made the trip.

While a session is open, SwiftBridge watches your project. Save a file and the
change is pushed, the app is rebuilt on the same Mac and launched again in the
simulator, so you see it without starting a new session. Compiler errors show
up in the terminal and in the viewer. Pass `--no-watch` to turn this off.

How it works on the runner:

- The Simulator's window is recorded with ffmpeg and sent as H.264 over a
  WebSocket; the browser decodes it with WebCodecs. Until the video starts, and
  in a browser without WebCodecs, the viewer shows single pictures instead.
- Your clicks and keys travel the other way over a second WebSocket, and a
  small helper replays them as mouse and keyboard events on the Mac. Typing
  uses the keys of a US keyboard; characters that have no key there are
  skipped.
- Both use only public macOS tools and APIs, so an Xcode update should not
  break them. If macOS does not allow recording or input on a runner, the
  session falls back to [WebDriverAgent](https://github.com/appium/WebDriverAgent),
  which is slower to start and to respond.

How it stays private:

- The agent on the runner is reached through a Cloudflare quick tunnel, so the
  simulator's screen and your touches pass through Cloudflare's servers.
- Every request must carry a random token made for that session. It is stored
  as a repository secret, never printed, and deleted when the session ends.
- The viewer talks only to the CLI on your own machine; the token never reaches
  the browser.
- A rebuild always takes the code from your repository. Nothing to build or
  run is accepted through the tunnel.

Sessions end when you close them, after three minutes with nobody connected, or
after the time limit (`--minutes`, 10 by default and 30 at most). Interactive
sessions on GitHub-hosted runners should stay short and be about testing your
own app; check GitHub's terms for Actions before relying on this.

## For AI agents (MCP)

`swiftbridge mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server. Add it to an AI coding agent and the agent can do what you do with the
other commands: build the app, open a live simulator, look at its screen, tap
and type in it, and rebuild the app after each change it makes. That gives an
agent on Windows a way to see whether the iOS code it wrote works.

In Claude Code:

```powershell
claude mcp add swiftbridge -- swiftbridge mcp
```

In any other client that starts MCP servers as a command, the entry is:

```json
{
  "mcpServers": {
    "swiftbridge": { "command": "swiftbridge", "args": ["mcp"] }
  }
}
```

Start the client in the app's folder, or let the agent name the folder with
each call.

| Tool | What it does |
| --- | --- |
| `doctor` | Checks the tools, the GitHub sign-in and the project |
| `create_app` | Creates a new SwiftUI app project, empty or as the demo app |
| `build`, `build_status` | Builds on a macOS runner; answers with the compiler's errors, or with a screenshot of the running app. With `ipa` it also brings back an unsigned `.ipa` for the user's own iPhone |
| `sim_start`, `sim_status` | Opens a live simulator session and says where it stands |
| `sim_screenshot` | A picture of the simulator as it is now |
| `sim_elements` | What is on the screen by name: each button, field and piece of text, with what it holds and where it is |
| `sim_wait` | Waits until an element with a given label is on the screen, or until it is gone |
| `sim_tap`, `sim_swipe`, `sim_type`, `sim_press` | Touches and keys, each answered with a picture taken just after. A tap goes to a position, or to an element by its label. `sim_type` with `replace` empties the field first |
| `sim_logs` | What the app printed and logged, whether it still runs, and where in the code it crashed |
| `sim_reload` | Rebuilds the app inside the open session after a change; answers with the compiler's errors, or with a picture of the new app |
| `sim_open_viewer` | Opens the live simulator in your browser, so you can watch the agent work |
| `sim_end` | Ends the session and releases the Mac |

What a session looks like from the agent's side. These are calls and answers
from a session on a 3-core Mac, shortened; the app is the demo with a
`fatalError` planted in it for a note called "crash":

```text
> sim_start                      The session is starting (8s so far) ...
> sim_status                     The simulator is live: iPhone 17 Pro · iOS 26.5 · 3-core Mac.
> sim_tap   label "Continue as a guest"
                                 Tapped button "Continue as a guest" at (229, 810).
> sim_wait  label "Notes"        "Notes" is on the screen, after 7s:
                                 tab "Notes" at (302, 903), 74 by 54
> sim_tap   label "Notes"        Tapped tab "Notes" at (302, 903).
> sim_tap   label "New note"     Tapped text field "New note" at (206, 298).
> sim_type  text "crash\n"       Typed 6 characters.
                                 The app is not running: it stopped or crashed ...
> sim_logs                       What it printed (the last line):
                                   Notes: adding a note called Crash
                                 What it wrote as errors:
                                   Skyline/NotesView.swift:110: Fatal error: A note cannot be called crash
```

The agent then corrects `NotesView.swift` and calls `sim_reload`, which
answers with a picture of the rebuilt app, or with the compiler's errors.

How it behaves:

- A session takes minutes to start and a build takes minutes to run, and some
  clients give up on a call after one minute. So a slow tool answers after
  about 50 seconds with what has happened so far, and the agent asks again
  with `sim_status` or `build_status`. The answer names the step that is
  going on. On the 3-core Mac that GitHub hands out by default, a session
  took 5 to 10 minutes to start in fifteen sessions. The programs a session
  needs are now kept from one session of a repository to the next, which
  takes their installation out of a start. Of the six sessions measured
  since, one was live after 4 minutes and the others after 6½ to 8½: what is
  left is the simulator's boot, the app's install and the Simulator's window,
  and those took one Mac two and a half minutes and another one seven. The
  wait in the next point comes on top: the three sessions with it opened 4,
  7½ and 11½ minutes after their Mac had started.
- A session is handed to the agent only once the simulator answers quickly.
  On a 3-core Mac a simulator that has just booted keeps every core busy,
  and the first time it is asked what is on its screen stops everything
  else: in eleven sessions before this, four had no picture when they went
  live, and the first calls took up to 27 seconds or failed, while the
  session's minutes ran. So the Mac asks itself before the session opens
  (`swiftbridge sim --settle`, which the server passes): a light look every
  few seconds until the simulator describes its screen, then a list and a
  picture until both come quickly three times in a row, or until four
  minutes have passed. The session's minutes start after that. In three
  sessions with it the wait took 20 seconds, one minute and three minutes,
  the first lists and pictures then came in ½ to 3½ seconds, and the session
  said it would close in 7m 43s to 7m 48s of its 8 minutes, where one before
  said 6m 59s.
- That wait does not make a small Mac quick for the rest of the session. The
  simulator's own background work comes back in bursts. In one of the three
  sessions the first tap took 20 seconds to answer, and pictures 8 to 11
  seconds for the minute or two after; no call failed. In another the app
  took most of a minute to show its next screen, a minute after the session
  opened, and two taps by label failed because of it. `sim_wait` is the
  answer to a screen that is slow to arrive; nothing shortens the burst.
- In a session the app is rebuilt when the agent calls `sim_reload`, not
  whenever a file is saved, so a rebuild never starts halfway through an edit.
  In a session on a 5-core Mac, a change that did not compile came back with
  its errors after 14 seconds, and the corrected one was running after 14
  seconds too. On 3-core Macs a rebuild took from 18 seconds to just under
  three minutes, the longest ones in the first minutes of a session. The
  picture that comes with it is taken once the new app shows its screen.
- A rebuild can fail for a reason that is not in the code: once, on a busy
  3-core Mac, the build tool did not find the simulator the app was running
  on. That is now tried a second time, and when it fails again the answer
  says that the Mac could not rebuild the app and that the change is not the
  reason, so the agent does not go looking for a mistake in what it wrote.
  Calling `sim_reload` again builds the change. In a session where that
  failure was forced, the two tries took 4½ minutes and the rebuild after
  them one minute.
- The agent works from pictures, from names, or from both. `sim_elements`
  lists what the app tells iOS accessibility: each button, field, tab and
  piece of text, with its label, what it holds and where it is, in the pixels
  of the newest screenshot. `sim_tap` takes one of those labels instead of a
  position. Something the app only draws, without describing it, is in the
  picture and not in the list. The simulator starts describing its screen the
  first time it is asked, once in a session. On a 3-core Mac that start took
  from seven seconds to two and a half minutes, and it is what the wait
  before a session opens is for. Should it not be over by then, an agent
  that asks is told to ask again. After it a list takes one to four seconds,
  and longer while the Mac is busy with something else.
- The list says what a picture does not. A button that cannot be used is
  marked `disabled`, and of two elements with one label `sim_tap` takes the
  one that can be used. An empty field is listed by its placeholder, and a
  filled one with what it holds.
  A row that has scrolled behind the tab bar is marked `behind the tab bar`
  and is not tapped either, because a tap there opens a tab; one that shows
  partly is tapped on the part that shows.
- A screen that is not there yet is waited for with `sim_wait`, which looks
  for a label for up to 50 seconds, and not with a guess at how long the app
  needs. A tap by label waits by itself for about 10 seconds when nothing
  has that label yet, so the tap after a tap needs no wait in between.
- `sim_logs` gives what the app wrote with `print`, and its `NSLog` and
  `Logger` messages, as it writes them. A message the system repeats at
  every key is given once, with how often. A picture of a simulator whose app
  has stopped says so, and so does `sim_status`. For a crash `sim_logs`
  gives the fatal error's
  own line at once, and the place in the code from macOS's crash report when
  that has been written: within a minute on an idle Mac, and after five
  minutes for the first crash of one session that was measured.
- A small Mac drops out for up to a minute at a time. What only looks (a
  picture, a list, the logs) is asked again by itself for 12 seconds. A tap,
  a swipe or text is sent once and never again by itself, and the answer
  says which of two things is the case: it "was not sent and nothing has
  changed", or it "may or may not have happened", with the advice to look
  before sending it again.
- After a build the agent gets a small copy of the screenshot, which the build
  workflow makes. A project created with an earlier version has no such step:
  there the agent gets the full screenshot when it is under 1.5 MB, and
  otherwise the file's place on disk. Copying the "Capture screenshot" step
  from [the template](templates/workflow.yml) adds it.
- Everything the agent builds is committed and pushed to the project's
  repository first, exactly as `build` and `sim` do for you. On a private
  repository the runs use your GitHub Actions minutes.
- A project that is not on GitHub yet is not put there silently: the tool
  tells the agent to ask you first.
- The session's token stays inside SwiftBridge, as it does with the viewer.
  The agent is given neither the token nor an address to reach the simulator
  by.
- When the client closes, an open session is ended, its run cancelled and its
  token removed. A session also ends by itself after its time (15 minutes
  unless the agent asks for another length, 30 at most).

This is new. It has been run through a whole session with a test client that
speaks the protocol, and not yet with every AI client there is; if yours
trips over something, please open an issue.

## Cost

GitHub does not charge for hosted runner minutes on public repositories. On
private repositories, macOS minutes count against your plan at a higher rate
than Linux minutes, so check GitHub's current pricing.

## Building from source

```powershell
cargo build --release
```

The binary is `target\release\swiftbridge.exe`. A copy built this way is
updated by building it again; `swiftbridge update` leaves it alone.

```powershell
cargo test
```

The tests for updating talk to a stand-in on your own machine, not to GitHub.
All of them also run on GitHub, on a Windows runner, for every push to `main`
and every pull request ([test workflow](.github/workflows/test.yml)).

## Releasing a version

Set the version in `Cargo.toml`, commit, and push a tag with the same number:

```powershell
git tag v0.3.0
git push origin v0.3.0
```

The [release workflow](.github/workflows/release.yml) tests and builds that
commit on a Windows runner and publishes the programs with their SHA-256 list.
A tag with a hyphen, such as `v0.3.0-beta.1`, becomes a pre-release. If the
tag and the version in `Cargo.toml` differ, nothing is published.

From then on `swiftbridge update` offers that version to everyone who has an
older one, so wait for the tests on `main` to pass before pushing a tag.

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
