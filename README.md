# SwiftBridge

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

```powershell
swiftbridge create MyApp
cd MyApp
swiftbridge build
```

| Command | What it does |
| --- | --- |
| `swiftbridge create <name>` | Creates a SwiftUI project with a build workflow |
| `swiftbridge build` | Pushes your code, builds it on a macOS runner and downloads a simulator screenshot |
| `swiftbridge build --release` | Builds the Release configuration |
| `swiftbridge build --device "iPhone 16 Pro"` | Picks the simulator to run on |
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

## Cost

GitHub does not charge for hosted runner minutes on public repositories. On
private repositories, macOS minutes count against your plan at a higher rate
than Linux minutes, so check GitHub's current pricing.

## Building from source

```powershell
cargo build --release
```

The binary is `target\release\swiftbridge.exe`.

## License

[MIT](LICENSE)
