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
server. Your source stays on your PC and GitHub. If you choose to publish,
Xcode sends the signed build to Apple.

Putting an app [on your own iPhone](#on-your-own-iphone) is optional. Sign
in with your Apple ID and choose a personal or paid team, or use a signing
certificate and profile you already have. The helper is a separate download
and asks first. Automatic signing uses a third-party server during sign-in.

> Early days. Building for the simulator works, and so does a
> [live simulator](#live-simulator-prototype) in your browser, as a prototype.
> An AI agent can use both through the [MCP server](#for-ai-agents-mcp).
> A build can also bring back an unsigned `.ipa`, and `swiftbridge install`
> signs it and puts it [on your own iPhone](#on-your-own-iphone) over USB.
> [Publishing](#testflight-and-the-app-store) requires version 0.9.0 or a
> checkout with the publishing commands. TestFlight uploads have been tested
> with Xcode 27. App Review submission and manual release are in preview.

## Install

SwiftBridge runs on Windows 10 and 11, on x64. You don't need administrator
rights or Rust.

1. Download `SwiftBridge-Setup.exe` from the
   [latest release](https://github.com/NoahenVic/SwiftBridge/releases/latest).
   For a release without Setup, use the PowerShell command below.
2. Double-click it, leave **Add SwiftBridge to my PATH** checked and click
   **Install**. Setup works offline and adds a Start menu shortcut.
3. Close and reopen your terminal. Type `sb` or `swiftbridge` in any folder
   to open the menu. Run `sb doctor` to check Git and the GitHub CLI.

If another folder on your user PATH already has either command, Setup
puts SwiftBridge first when it adds the folder. It leaves existing programs
and your system PATH alone. If Windows still finds another copy first, run
`where.exe sb` and `where.exe swiftbridge` in a new terminal to see which
folder takes priority. The Start menu shortcut opens the installed copy.

To uninstall a copy installed by Setup, find **SwiftBridge** in Windows
Settings under **Apps** and choose **Uninstall**. Setup removes the PATH
entry it added and leaves your projects and settings alone.

### Install from PowerShell

```powershell
irm https://raw.githubusercontent.com/NoahenVic/SwiftBridge/main/install.ps1 | iex
```

The script downloads the newest published version and checks it against
the release's SHA-256 list. Like Setup, it puts `swiftbridge.exe` and
`sb.exe` in `%LOCALAPPDATA%\Programs\SwiftBridge` and adds that folder to
your PATH. Open a new terminal afterwards and run `sb doctor`.
The PowerShell installer checks that both executables start and report
the same version. It keeps both backups until those checks pass. If a
check fails, the installer restores the previous files.

To see what it does first, or to install somewhere else, save
[install.ps1](install.ps1) and run it with `-To`, `-NoPath` or `-Beta`. The
programs and their SHA-256 list are also on the
[releases page](https://github.com/NoahenVic/SwiftBridge/releases), to
download by hand. The two individual executables run the CLI directly.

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
before anything installed is touched. SwiftBridge starts each replacement
to check its version. If any check or replacement fails, SwiftBridge rolls
back the whole update. Your apps and settings stay in place.

If you have the optional [sideload helper](#on-your-own-iphone), an update
brings it to the same version in the same way. If you do not have it, an
update does not add it. Both Setup and `install.ps1` leave it out.

An update that is cut off, by a closed terminal or a power cut, leaves you
with programs that run: each one is the old version or the new one, never
half of either. What the update left beside them is cleared away the next
time you start SwiftBridge. If only one of the two programs got the new
version, `swiftbridge update` brings the other one level.

Beta versions are published as pre-releases. They are offered only when you
ask with `--beta`, or when the version you have is a beta itself.

The menu looks for a newer version at most once a day, in the background, and
shows an **Update** line when there is one. That is a single request to
GitHub that carries the program's name and version and nothing about you.
`swiftbridge doctor`, which is **Check setup** in the menu, asks the same each
time it runs and offers to install what it finds. Set
`SWIFTBRIDGE_NO_UPDATE_CHECK=1` to switch both off.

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
- **Install on iPhone** lets you choose **Automatic signing** or **Manual
  signing**. It uses the newest `.ipa` a build brought back. If
  there is none, choosing a method starts a build for the iPhone first.
- **Publish** checks your project, uploads to TestFlight and lets you choose
  an existing build for App Store review. Public release is a separate choice.
- **Manage apps** lists the apps you have worked on and any in the folders
  below the current one, so you can carry on with one from any folder. It is
  also where a new app is made: it asks where the app should go, with the
  folder your last app went into on top, and lets you walk through your
  folders or make a new one. Then it asks whether the app starts empty or as
  [the demo app](#the-demo-app).

- **Check setup** is `swiftbridge doctor`: it verifies git, your GitHub
  sign-in and the folder you are in, and asks GitHub whether a newer
  SwiftBridge is out. When one is, it offers to install it there and then.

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
| `swiftbridge sim` | Opens a live simulator, reusing a matching session in an interactive terminal |
| `swiftbridge sim --fast` | Tries a faster start on iPhone 17 Pro with iOS 26.5 for apps that build with Xcode 26 |
| `swiftbridge sim --resume` | Reopens a running viewer without requesting a new Mac |
| `swiftbridge sim --fresh` | Starts a new session even if one is already running |
| `swiftbridge sim --low-bandwidth` | Starts a new session with smaller video for a slow connection |
| `swiftbridge sim --minutes 30` | Keeps the session open longer, for working with live rebuilds |
| `swiftbridge sim --benchmark` | Measures the [color demo](docs/live-benchmarks.md) and offers a local timing report |
| `swiftbridge sim --settle` | Opens the session only once the simulator lists and pictures its screen quickly; for a program that reads the screen |
| `swiftbridge install` | Asks how to sign the newest `.ipa` and puts it [on your own iPhone](#on-your-own-iphone) over USB |
| `swiftbridge install App.ipa` | The same, for an `.ipa` you name |
| `swiftbridge install --remove` | Takes the sideload helper away again |
| `swiftbridge publish` | Opens the [TestFlight and App Store menu](#testflight-and-the-app-store) |
| `swiftbridge publish check` | Checks the local project and icon offline |
| `swiftbridge publish setup` | Reuses an iSideload or project ID, or registers a new ID and connects the app |
| `swiftbridge publish testflight` | Archives, signs and uploads a new iOS build |
| `swiftbridge publish status` | Shows recent builds and the review state for the current version |
| `swiftbridge publish appstore` | Selects a build, prepares the version and asks before submitting it for review |
| `swiftbridge publish release` | Asks Apple to release a version approved for manual release |
| `swiftbridge doctor` | Checks your tools, GitHub sign-in and project, whether a newer version is out, and Apple's device service if you have the sideload helper |
| `swiftbridge update` | Installs the newest version; see [Updating](#updating) |
| `swiftbridge mcp` | Lets an AI agent build and drive the simulator; see [For AI agents](#for-ai-agents-mcp) |

Build results land in `.swiftbridge/builds/<run number>/`: the screenshot, a
smaller copy of it, the zipped `.app`, and a small `build.json` describing the
simulator and toolchain. With `--ipa` the `.ipa` is there as well.
SwiftBridge keeps partial downloads out of the numbered folders. If a
successful download reuses a run number, the CLI prints the folder where
it kept the previous results.

Each build or live session reports the simulators available in that Mac's
Xcode. The CLI keeps the latest list from your regular runner. A one-off
`--fast` session leaves it alone. Both `sb build` and `sb sim` match
model names regardless of case and show Apple's spelling. Set a default
with `sb device` to save `device` in the app's `swiftbridge.toml`.
If the requested model is missing, the Mac usually picks an available
iPhone Pro and tells you. A request for an unavailable iPhone Duo stops.
That way a screenshot for the store always comes from the requested model.
The default Duo build captures the outer display in `screenshot.png`. For
both panels in one build, use an Xcode 27.1 or later runner with Device Hub
and the Duo runtime installed.

```powershell
sb build --device "iPhone Duo" --both-displays
```

In the same build folder, `screenshot-outer.png` is the 1398 × 2034 outer
screen and `screenshot-inner.png` is the 2007 × 2853 inner screen. The
dimensions reverse in landscape. The original `screenshot.png` and JPEG
preview still show the outer screen. SwiftBridge switches panels, brings
the app forward and checks the size and brightness of each capture. If
the simulator reports a process ID, the Mac also checks that the app
is still running. With `--both-displays`, the CLI verifies the dimensions
and [PNG chunk checksums](https://www.w3.org/TR/png-3/#5Chunk-layout)
of all three downloads before replacing previous results. Check the app
content in both captures before uploading them. The optional capture
needs macOS Accessibility access for Device Hub's pose buttons.

What the CLI remembers between runs (your apps, where new ones go, the
simulator list, publishing settings and whether you agreed to the sideload
helper's warnings) is in `%APPDATA%\SwiftBridge\memory.json`. Deleting it
clears these settings. It leaves keys in GitHub and on disk in place.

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

The Mac returns an unsigned `.ipa`. Signing happens on a copy on your PC.
Plug the iPhone in, unlock it, tap Trust and run the following command.

```powershell
swiftbridge install
```

Choose **Automatic signing** to sign in and pick a team. It works with a
free personal team or a paid membership, including a company team. Choose
**Manual signing** if you already have signing files and want to use them
without signing in. The main menu's **Install on iPhone** offers the same
two choices.

The first time the app opens, you may need to turn on Developer Mode in
Settings › Privacy & Security. If asked, trust your Apple ID under Settings
› General › VPN & Device Management.

| Command | What it does |
| --- | --- |
| `swiftbridge install` | Choose how to sign the newest `.ipa` under `.swiftbridge/builds/` |
| `swiftbridge install --method automatic` | Sign in to Apple at the terminal and choose a team |
| `swiftbridge install --method manual` | Use your own `.p12` and `.mobileprovision` on this PC |
| `swiftbridge install App.ipa` | Signs and installs that file |
| `swiftbridge install --udid <UDID>` | Names the device, when more than one is on a cable |
| `swiftbridge install --anisette <URL>` | Use automatic signing with a different helper server |
| `swiftbridge install --verbose` | Shows the signing library's own progress lines |
| `swiftbridge install --remove` | Takes the helper away again |

Both methods use the optional helper, `swiftbridge-sideload.exe`. The first
time you use **each** method, SwiftBridge explains it and waits for you to
type `yes`. If needed, it then downloads the matching helper from this
repository's release, checks it against the release's SHA-256 list and puts
it beside `swiftbridge.exe`. This is a separate download of about 13 MB and
includes a [library under the LGPL](#license). If the warnings change, you
are asked again. Without a terminal nothing is downloaded or installed.
There is no MCP tool for either method.

SwiftBridge checks that the helper matches its version and understands
both signing methods. If a replacement download fails, signing stops.
Reconnect and try `sb install` again. For a build from source, point
`SWIFTBRIDGE_SIDELOAD` at a helper built from the same checkout.

### Automatic signing

The helper shows the iPhone and app, then asks whether to sign in. Enter your
Apple ID, password and two-factor code in your own terminal. If you belong
to several teams, choose one by number. Check its name and team ID, the
iPhone and the bundle ID before confirming with `y`. Even a single team
needs confirmation. Press Enter to cancel before registering anything.

The helper uses [isideload](https://github.com/nab138/isideload) to register
the phone if needed, get a development certificate and provisioning profile,
and sign the app. It can create an app ID and an app group on the chosen
team. Only use a company team if you have permission to do this. If the
team restricts automatic signing, ask its admin for help. SwiftBridge
never retries on a different team.

Automatic signing adds the team ID to the bundle ID. For example, a build
of `com.example.Demo` on team `TEAM000001` installs as
`com.example.Demo.TEAM000001`. An IPA that already ends in that team's
suffix keeps it once. Use the same team next time to update that
copy. Switching teams or using the original ID with manual signing gives
you a separate app with its own data.

- **It is unofficial.** Apple offers no way to do this from Windows. The
  helper is built on the open-source
  [isideload](https://github.com/nab138/isideload) library.
- **It uses Apple services that are not public.** It signs in to Apple's
  undocumented developer services and presents itself to them as Xcode on a
  Mac. Apple does not support this, and can change or close those services at
  any time.
- **A third-party server takes part.** Apple wants "this is a Mac" data with
  a sign-in, and an anisette server makes it. The helper uses
  `https://ani.iloader.app` unless you name another with `--anisette`. That
  server is neither yours nor Apple's nor SwiftBridge's. It sees your IP
  address and a made-up machine identifier. It does not see your Apple ID or
  your password, which go from your PC to Apple only. These servers are run
  by volunteers and are slow at times. The helper asks one before it asks you
  for anything, tries three times, and says so when it is the server that
  failed.
- **Free teams have limits.** On a free personal team the app lasts 7 days.
  Install it again to renew it. You can have 3 such apps on a phone at a
  time and register 10 new app IDs in 7 days. See [Apple's Personal Team limits](https://developer.apple.com/help/account/basics/about-your-developer-account/).
  The helper shows the expiration date from the profile when available.

#### Your Apple ID

The helper reads your password without showing it and never saves it.
`swiftbridge.exe` never receives it. There is no option, file or environment
variable for it. Sign-in is tried once. If Apple refuses the password or
code, the helper reports Apple's answer and stops.

Windows Credential Manager keeps the certificate's private key and the
data that makes Apple see the same "Mac" next time. The helper reuses a
matching certificate when possible. At the certificate limit, only a
confirmed free personal team gets the option to revoke certificates. On
other teams, the helper stops without revoking anything.

### Manual signing

This method signs on Windows with the helper's open-source signing library.
It uses no Apple ID sign-in, anisette server or API key. It never registers
a device, creates an App ID or revokes a certificate on the team's behalf.

1. In your [Apple Developer account](https://developer.apple.com/account/),
   choose the team that owns the app. The profile you download selects
   that team for manual signing.
2. Have your own **Apple Development** certificate and its private key
   exported together as a password-protected RSA `.p12`. Use a development
   identity your team has authorized for this purpose.
3. Ask the team admin for an [iOS development profile](https://developer.apple.com/help/account/provisioning-profiles/create-a-development-provisioning-profile/)
   (`.mobileprovision`) that covers the app's bundle ID, your certificate
   and your iPhone. The helper shows the bundle ID and the phone's UDID
   before setup. Keep both files outside the project. Builds and live
   sessions sync project files to GitHub.
4. Choose **Set up signing**, paste the two file paths and enter the
   `.p12` export password in the terminal. Check the team name and ID,
   app, phone and expiration dates before confirming.

The helper can remember the file locations for this app in Windows
Credential Manager. Saving the `.p12` password too is a separate choice.
Press Enter to save nothing. Choose **Change signing settings** to switch
teams or replace an expired profile. The original bundle ID stays the same.

This is for a single iOS app like the SwiftBridge templates, with the
standard development entitlements. Extensions, Watch apps, App Clips and
custom capabilities need separate signing work in Xcode. The helper checks
the files for a match. iOS makes the final decision about their signatures
and validity. Just before transferring the signed app, the helper checks
that the same phone is still connected. The automated test signs a sample
app and checks the package with a simulated USB connection. This method
still needs a trial on a real iPhone.

### Taking it away

```powershell
swiftbridge install --remove
```

That deletes the helper, forgets both agreements and offers to clear what
the helper kept in Windows Credential Manager, including saved signing
settings. Your own files and anything registered with Apple stay in place.

`swiftbridge doctor` checks, when the helper is installed, that Apple's
device service answers. That service is how a PC reaches an iPhone on a
cable. It comes with the "Apple Devices" app from the Microsoft Store, or
with iTunes, and SwiftBridge does not install it.

### Without the helper

[Sideloadly](https://sideloadly.io) is a separate program with a window of
its own that does the same job, by the same means: open the `.ipa` in it,
sign in with your Apple ID, and it signs the app and puts it on the phone.
The 7 days and the limits of a free Apple ID are Apple's and apply there too.

### The build's side

`--ipa` works with both configurations. Use Release on a phone for a
smaller, faster app. The CLI upgrades recognized, unmodified workflows
automatically. If a custom workflow cannot package an `.ipa`, the
interactive CLI offers to replace `.github/workflows/swiftbridge.yml`.
To keep your changes, copy the `ipa` input and the "Package for iPhone"
step from [the template](templates/workflow.yml).

## How it works

1. `create` writes a SwiftUI app, an [XcodeGen](https://github.com/yonaskolb/XcodeGen)
   `project.yml` and a GitHub Actions workflow.
2. `build` commits and pushes your changes, then dispatches that workflow.
3. The runner generates the Xcode project, compiles for the simulator (no
   signing needed), boots a simulator, launches the app and takes a screenshot.
4. The CLI shows each step as it completes and downloads the results.

### Xcode 27 and upgrading from 0.8.0

New projects use GitHub's [`xcode-27` runner](https://github.blog/changelog/2026-10-15-xcode-27-runner-image-generally-available/).
Existing projects keep their runner choice. To switch, set `runner = "xcode-27"`
under `[build]` in `swiftbridge.toml`. Change only the runner line if you
already have that section. `sb doctor` warns about
[retiring macOS 15 images](https://github.com/actions/runner-images/issues/15456).

On the next `sb build`, SwiftBridge updates an unmodified workflow from
v0.2.0 through v0.8.0 and adds `.github/swiftbridge/sim_runtime.py`.
If you edited the workflow, compare it with
[the build template](templates/workflow.yml) and copy
[the runtime helper](templates/sim_runtime.py) with it. `sb sim` refreshes
the generated session files. It checks all four files before writing or
syncing. If it finds local edits, save the customized files outside the
project and move them aside before starting a new session. Compare your
edits with the new files before applying them again.

The workflows log the selected Xcode and XcodeGen versions. They verify the
SHA-256 of [XcodeGen 2.49.1](https://github.com/yonaskolb/XcodeGen/releases/tag/2.49.1)
before running it. To pin another release, put the version number and the
64-character lowercase SHA-256 of its official `xcodegen.zip` on a single
line in `.xcodegen-version` at the project root, separated by a space.

Keep signing files outside the project. Builds and live simulator sessions
check files on disk, the Git index and the commits that would reach GitHub.
They stop for `.key`, `.p12`, `.pfx`, `.p8`, `.mobileprovision` and PEM files
containing private keys. Public PEM certificates are allowed. If SwiftBridge
names a commit, review that commit before syncing. Deleting the file in a
later commit leaves the earlier copy in Git history.

## TestFlight and the App Store

Publishing supports one iOS app in a SwiftBridge `project.yml`. Extensions,
Watch apps, App Clips and custom entitlements still need Xcode. Use your own
terminal. Only `publish check` runs in scripts.

A developer installed and tested an app through TestFlight after uploading
it from Windows. A follow-up upload succeeded with Xcode 27.1 and iOS SDK
27.1, keeping iOS 17 as the app's minimum. App Review submission and public
release still need live testing. The automated tests use local stand-ins
for Apple and Xcode.

### Connect an app once

1. In `project.yml`, check `PRODUCT_BUNDLE_IDENTIFIER`, `MARKETING_VERSION`
   and `CURRENT_PROJECT_VERSION`. Leave the team suffix off the project ID.
   The publishing workflow can use a separate ID for the archive.
2. In `Sources/<name>/Assets.xcassets/AppIcon.appiconset`, put a 1024 × 1024
   RGB PNG without transparency. Set `"filename": "AppIcon.png"` on the
   matching default image in `Contents.json`. Run `sb publish check`.
   Older projects may be missing upside-down portrait on iPad. If the check
   flags this, copy the iPad setting it prints into `settings.base` in
   `project.yml`. This keeps the iPhone orientations unchanged.
3. Check that your paid team has accepted its agreements. Ask its
   administrator for a dedicated
   [App Store Connect team key](https://developer.apple.com/help/app-store-connect/get-started/app-store-connect-api/)
   with the permissions needed for your work. Xcode must be allowed to
   [cloud sign for distribution](https://developer.apple.com/help/account/certificates/cloud-managed-certificates/).
   Review submission requires App Manager, Admin or Account Holder access.
   Keep the `AuthKey_….p8` file in a private folder outside the project.
4. In your app folder, run `sb publish setup`. Enter the Team ID, Issuer ID
   and path to that file. SwiftBridge reads the Key ID from the filename
   when it can. Check that the key belongs to the team you entered.
5. Choose the publishing ID. For example, if the project ID is `com.example.Sky`
   and the team is `TEAM012345`, you can choose from these options.
   - **Reuse iSideload ID** appears when Apple confirms that
     `com.example.Sky.TEAM012345` exists. This keeps the same app identity
     as the USB install. Choose a separate ID to keep both copies on the phone.
   - **Use registered project ID** or **Register new project ID** uses
     `com.example.Sky`. Setup checks whether your team already registered it.
   - **Enter another bundle ID** checks the exact ID you type.
6. To [register a new ID](https://developer.apple.com/documentation/appstoreconnectapi/post-v1-bundleids),
   type `register` followed by the full ID when prompted. Registration
   requires permission to manage identifiers. The ID stays on the team
   even if you stop setup. If your key can only read existing app records,
   ask the team administrator to register the ID first.
7. If the ID has no app record, [create it in App Store Connect](https://developer.apple.com/help/app-store-connect/create-an-app-record/add-a-new-app/)
   under **Apps → + → New App**. Choose **iOS** and the exact ID shown in
   the terminal. Press Enter in setup to check again. Existing records skip
   this step.
8. Check the app, team and publishing ID before typing `setup`. SwiftBridge
   saves the IDs and key file location locally and writes the selected ID
   into `.github/workflows/swiftbridge-publish.yml`. Review that file before
   committing it. Setup leaves customized workflows alone.

Setup leaves `project.yml` and regular USB builds alone. Run `sb publish check`
to see the saved publishing ID offline. Run setup again to switch IDs.
After the [first upload](https://developer.apple.com/documentation/xcode/preparing-your-app-for-distribution),
Apple locks that app record to its bundle ID. Switching to another ID means
using a different app record.

### Upload and test

Run `sb publish testflight` on the default branch of your app's GitHub
repository. Review the changes before typing `sync`, or commit and push them
yourself. The CLI suggests a fresh build number and shows the commit and
destination before you confirm the upload. It checks the repository ID,
default branch and commit again before sending a key to GitHub.

**Protect your team key.** Its role applies across the team's apps. Anyone
able to change workflows on the permitted branch could use it. Use a trusted
repository, protect the default branch and consider requiring a reviewer
in [GitHub Environments](https://docs.github.com/en/actions/concepts/workflows-and-actions/deployment-environments).

On the first upload, a separate prompt asks to store the key as an encrypted
Actions secret, `SWIFTBRIDGE_ASC_<KEY_ID>`, in `swiftbridge-publish`. Creating
the environment requires repository admin access and a GitHub plan that
supports environments for this repository. SwiftBridge restricts a new
environment to the default branch and stops if existing rules allow other
refs. It passes the key to `gh secret set` over standard input. The secret
stays in **Settings → Environments** until you remove it. Remove old keys
there and revoke them in App Store Connect when you rotate them.

The [workflow](templates/publish.yml) uses two GitHub-hosted `xcode-27` Macs
regardless of your simulator runner. The first checks the iOS SDK and
archives the app without the key. GitHub keeps the archive as a
workflow artifact for one day. The second checks the bundle ID, platform,
version, build number, SDK and deployment target before signing and uploading.
The workflow checks for iOS SDK 27 or later and a deployment target of
iOS 15 or later, ahead of [Apple's April 2027 requirements](https://developer.apple.com/app-store/submitting/).
If the run needs approval, open the run link. Uploads use GitHub Actions minutes.

An existing connection with the previous generated Xcode 26 workflow can
keep its publishing ID. Run `sb publish check`, then `sb publish testflight`
when ready to upload. It asks before upgrading a matching workflow.
Resolve any custom edits yourself before uploading.

`sb publish testflight --build 12 --group "Team"` requests build 12 and adds
it to an existing internal group after processing. Both options are optional.
Groups with automatic distribution may receive builds automatically.
If processing takes over 15 minutes, check `sb publish status` before
retrying. Handle export compliance, external invitations and any
[TestFlight review](https://developer.apple.com/testflight/) in App Store Connect.

### Prepare a draft, submit for review and release manually (preview)

1. Run `sb publish appstore --build 12 --prepare-only` to create or update the
   iOS version, select build 12 and set **Manual** release. Omit `--build`
   to choose a processed, eligible build from the list. Internal-only builds
   cannot go to App Review. With [Missing Compliance](https://developer.apple.com/help/app-store-connect/manage-builds/choose-a-build-to-submit/),
   you can still save the draft. Open **Manage** beside that build in App
   Store Connect and answer the export questions before submitting. Use
   `sb publish status` to see which build needs attention.

   If the project uses `1.0.0` and Apple already
   has an editable `1.0` draft, SwiftBridge asks before changing that draft
   to `1.0.0`. It stops on ambiguous matches or a different draft. After
   saving, it reads back the version, selected build and release setting.
   **Prepare only** changes the draft in App Store Connect. It does not
   submit the app for review or release it to customers.
2. Complete screenshots, store text, privacy, pricing, availability, export
   compliance and review details in [App Store Connect](https://appstoreconnect.apple.com/apps).
   SwiftBridge reads the draft to check Apple's [two age rating questions](https://developer.apple.com/news/?id=yxkh08us)
   and looks for [iPhone Duo screenshots](https://developer.apple.com/help/app-store-connect/reference/app-information/screenshot-specifications/)
   in the primary language. It reports what it could verify and leaves the
   answers and images to you. Review the other languages as well.
3. Run `sb publish appstore`. Verify the team, app, version, build and manual
   release setting before confirming. SwiftBridge rechecks build eligibility
   and looks for unrelated items in the review draft. If a reply is lost,
   check App Store Connect and `sb publish status` before retrying. A retry
   can reuse a matching draft and stops if an app version is already under
   review. This step uses the local key and costs no Mac build minutes.
4. Check `sb publish status`. Once Apple says **Pending Developer Release**,
   use `sb publish release` to request public availability. It asks for the
   bundle ID, version and build number together and checks them again.
   Submission and approval alone leave this version unreleased.

## Live simulator (prototype)

Run `sb sim` in your app's folder. The first run builds your app, starts an
iOS simulator on a Mac and opens a viewer in your browser. Click to tap,
drag to swipe, scroll with the wheel or type on your keyboard.

**Fast start (experimental).** Run `sb sim --fast` if your app builds with
Xcode 26 and runs on iOS 26.5. This session uses an iPhone 17 Pro on the
standard [macos-26 runner](https://github.com/actions/runner-images/blob/main/images/macos/macos-26-arm64-Readme.md).
It overrides the runner and device for this session only. Your project
settings, builds and publishing stay unchanged. For a different device
or an app that needs Xcode 27, omit `--fast` and use your usual runner.

Fast start requests one Mac job, with no warm-up job or automatic retry.
If the exact simulator is missing, the session stops. Normal Actions usage
applies for the time the job runs. Startup speed varies with runner load.
You can combine `--fast` with `--low-bandwidth`, `--minutes` or `--benchmark`.
The `--minutes` timer starts when the session opens. Setup and cleanup also
use runner time. If your terminal does not recognize `--fast`, check
`Get-Command sb -All` and `sb sim --help` for an older installation.

The CLI records a local request ID while locating the GitHub run. It uses
the run URL when available and can recover a lost dispatch reply using the
exact request ID. If cancellation cannot be verified, check the Actions
link in the warning. A network outage can prevent cleanup.

**Closed the tab?** Leave the original terminal running and run
`sb sim --resume` from a second terminal in the same folder and branch.
It asks the original process to open its viewer again. It never pushes
files or starts a GitHub run. If startup is still in progress, it points
you to the original terminal. If the Mac is briefly unreachable, leave that
terminal open and retry `sb sim --resume` once the connection recovers.
The original watcher and time limit stay in effect. After **End session**,
Ctrl+C, expiry or three idle minutes, you need a new session.

In an interactive terminal, `sb sim` and `sb sim --fast` each look for a
running session in the same mode. The checkout, repository, branch, scheme,
runner and configured device must match. Automatic reopening applies to
sessions with a watcher, the default device selection and automatic browser
opening. If such a session is running in the other mode, use `sb sim --resume`
to keep it. Use `sb sim --fresh` or `sb sim --fast --fresh` to replace it.
A new run can use GitHub Actions minutes and cancels the previous session
for that repository.

Two local terminals sharing SwiftBridge's settings cannot request a Mac
for the same repository at the same instant. Wait for the first request
to finish before replacing it. This check is local to your computer.

Scripts and commands with startup options such as `--minutes`, `--device`
or `--low-bandwidth` keep requesting a new session. Use `--resume` by itself.
Benchmark and `--settle` sessions, including sessions managed by MCP,
stay separate.

SwiftBridge gives the simulator three minutes to boot. It checks the selected
device before installation, screenshots and opening a session. A busy runner
can still take several minutes to compile, install and launch the app.

During a session the Mac checks the device every 30 seconds. If two checks
confirm that the simulator stopped or its runtime disappeared, the viewer
and terminal explain what happened. Run `sb sim --fresh` to get a new Mac.
A slow response or an app crash alone leaves the session open. Apple describes
one possible cause of an unexpected shutdown in the
[Xcode 27.3 release notes](https://developer.apple.com/documentation/xcode-release-notes/xcode-27_3-release-notes).

These earlier measurements used a regular iPhone simulator on GitHub's US
runners, viewed from Europe, before the move to native iPhone capture.

| | |
| --- | --- |
| Picture | H.264 video, 45 to 57 frames a second |
| A tap | on screen 0.3 to 0.5 seconds later, most of it the trip across the ocean and back |
| A code change | rebuilt and running again in about 15 seconds on a quick runner, over a minute on a slow one |
| Start-up | two minutes on a quick runner, up to ten on a slow one, most of it booting the simulator |

On iPad and iPhone Duo, SwiftBridge captures just the device window. To
leave room for the simulator, SwiftBridge targets up to 30 frames a second
on a three-core Mac and 45 on larger Macs. The viewer counts the frames
it draws each second. A busy runner or a still picture can lower that count.
Rotation can take several seconds, even when video stays connected.

GitHub hands out Macs of two sizes, with three cores or with five, and
sometimes has none free for several minutes. If none turns up, the regular
mode makes up to three attempts. The CLI says which size you got. On the
smaller one a simulator that has just started can keep every core busy with
background work. Big animations, such as going to the home screen or
opening Control Center, can drop to a few pictures a second.

In an ordinary window session, if native video takes more than three
seconds to start, the Mac tries one picture of the simulator window.
You can interact once the viewer has a picture and the session details.
The viewer switches to video when it decodes a frame.
A rebuild runs at low priority so the Mac can keep drawing the screen.

On runners with five or more cores the first build shares the Mac with
simulator boot. Smaller runners finish compilation first. The same
three-minute boot deadline applies in both cases. If either task fails,
SwiftBridge stops waiting for the other. The runner reuses the window
helper when its source, Xcode, runner image and architecture match and
the helper passes its permission check. Boot and installation share a
workflow step. A small GitHub-hosted Mac with a ready helper can prepare
the display before boot. In regular mode it opens the window after launch.
Macs with five or more cores can request Device Hub during installation.
With `--fast`, device selection starts as soon as the runner identifies
Xcode. It overlaps cache restore, helper compilation and project generation.
On a small Fast runner a ready helper can set up the display while Xcode
builds the app. A successful terminal boot report for the chosen device
saves another inventory scan. An inconclusive report still triggers the
device check. Fast keeps Simulator.app closed on these runners until the
app launch returns its bundle identifier and process ID.

The window helper asks for a keyframe immediately. If Fast is still waiting
for one after 12 seconds it prepares the backup encoder in the same job.
A usable JPEG can open the viewer during this wait. If neither a picture
nor video arrives, the interactive Fast window route stops after about
46 seconds of waiting for capture. It does not start another Mac.

On macOS 14 and later the workflow prepares the tunnel and window helper
in the background. The normal window route can start without Homebrew.
On a small Mac, a cold helper build gets up to 20 seconds of its existing
wait before simulator boot if it is still running after the app compiles.
The viewer reports the time those background tasks took separately
from the steps the workflow waited for. See the [cold start measurements](docs/live-benchmarks.md#cold-start-on-15-december-2026).

Hover over the device name to see the Xcode version, core count, cache
use, runner wait and startup timings. Overlapping stages count toward
the total only once. The first picture is timed from starting the command,
including any repository setup. Time since runner assignment is approximate
because GitHub reports whole seconds on a separate clock. Check that the
app responds to a tap before recording an interactive startup time.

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

When you leave the viewer in a background tab for more than 1.5 seconds,
it pauses the video and stops fetching screenshots. A small status request
keeps the session open. Switching back asks for a current picture before
accepting input. The Mac, session clock and file watcher keep running.
Choose **End session** to release the Mac when you are done.

On a slow connection, start with `sb sim --low-bandwidth`. Video is limited
to 30 fps and 720 pixels on its longest side. Small text may look softer.
The simulator model and the coordinates for taps stay the same. Native
window capture targets at most 850 kbit/s on average. Actual traffic varies
with motion and the capture method. The fallback window recorder reduces
the video size without imposing a fixed bitrate.

If the browser uses individual screenshots, an unchanged image can stay
on screen while the Mac sends only its new frame number. In low-bandwidth
mode, a still screen is checked about twice per second after one quiet
second. Input and completed rebuilds interrupt that wait. Returning to
the tab always requests a full image. Hover over the frame rate to see the
H.264 or screenshot data received in the last interval. This excludes
connection overhead and other traffic such as Git pushes.

To check input and frame delivery locally, run `node tests/viewer_check.js`
and optionally `python tests/browser_check.py` from the SwiftBridge checkout.
The second check uses a temporary Chrome or Edge profile and real H.264
decoding with synthetic frames. `python -B tests/relay_check.py` also runs
the Rust relay and the Python agent locally. For measurements through
the tunnel, see [Measuring a live session](docs/live-benchmarks.md).

While a session is open, SwiftBridge watches your project. Save a file and the
change is pushed, the app is rebuilt on the same Mac and launched again in the
simulator, so you see it without starting a new session. Compiler errors show
up in the terminal and in the viewer. Pass `--no-watch` to turn this off.

On a local Windows drive the watcher uses file notifications and checks
Git about every three seconds while idle. Git still determines which files
belong in the change. On network drives, other systems or when notifications
are unavailable, SwiftBridge continues to poll Git.

The watcher follows the branch and Git push destination that opened the
session. It keeps checking for edits during a build. If the connection
drops during a push, it retries the checked commit for up to four minutes.
Save again during the outage and the next sync includes the newer edit.
If the Mac loses its connection to GitHub while fetching a successful
push, it can retry twice within the original two-minute fetch limit.
Authentication and branch errors go straight to the viewer.

The Mac compiles one revision at a time. A newer save skips any pending
retry for the previous version and prevents it from being installed.
If installation has already started, the Mac finishes launching that
version before building the latest change. After a compiler error the
running app stays available while you fix it.

If a product rename leaves multiple `.app` folders after a rebuild,
SwiftBridge asks Xcode for the selected scheme's
[bundle filename](https://developer.apple.com/library/archive/documentation/DeveloperTools/Reference/XcodeBuildSettingRef/1-Build_Setting_Reference/build_setting_ref.html)
and checks its identifier before installation. If the choice is unclear,
the running app stays in place. A single product needs no extra query.

Hover over the build status in the viewer for timings, including detection,
Git sync, compilation and relaunch. The time on the status itself covers
the Mac's work. When an edit has a recent file timestamp and video was
already playing, the tooltip also measures from that save to the first
frame after launch. A launch screen can appear before the changed view.

How it works on the runner:

- SwiftBridge opens the booted device in [Device Hub](https://developer.apple.com/documentation/xcode/managing-your-simulated-and-physical-devices-in-device-hub)
  on Xcode 27 or in Simulator.app on earlier versions. It looks inside the
  selected Xcode installation and skips absent apps. On macOS 14 or later
  it uses ScreenCaptureKit and VideoToolbox to record the device window
  through rotation. The runner uses FFmpeg for WebDriverAgent, older
  Macs and failed window streams. If FFmpeg needs installing during a
  session, the viewer can show single pictures in the meantime.
- Video travels as H.264 over a WebSocket. A new key frame lets a slow
  viewer skip older pictures. The browser decodes the video with WebCodecs
  and fits the viewer to each new frame size. Until video starts, and
  in a browser without WebCodecs, the viewer shows single pictures instead.
- Click a field to type, use an input method or paste text. SwiftBridge uses
  the characters produced by your keyboard layout. Return, Tab, Backspace
  and navigation keys remain key events. The viewer in modern browsers and
  `sim_type` keep accents and emoji together when splitting long pastes into
  200-code-point messages. A click on the next field waits behind any
  unsent parts of the paste. If input fails, check the field before
  retrying. The viewer never automatically resends unconfirmed text.
- On the window route, text containing accents or emoji goes through the
  simulator clipboard. SwiftBridge checks its contents before sending Paste.
  Device Hub may mirror the runner's clipboard, in which case SwiftBridge
  borrows an empty or plain-text clipboard and restores it if unchanged.
  iOS can ask for paste permission and apps can restrict paste. Use test
  data and verify the field, especially in forms that apply autocorrection.
- If a device window is unavailable or macOS refuses recording or input, the
  session falls back to [WebDriverAgent](https://github.com/appium/WebDriverAgent),
  which is slower to start and to respond.

How it stays private:

- The agent on the runner is reached through a Cloudflare quick tunnel, so the
  simulator's screen and your touches pass through Cloudflare's servers.
- Every request must carry a random token made for that session. It is stored
  as a repository secret, never printed, and deleted when the session ends.
- The viewer talks only to the CLI on your own machine; the token never reaches
  the browser.
- A temporary file in SwiftBridge's settings folder lets a second terminal
  request that the original process reopen its viewer. It contains neither
  the address key that controls the viewer nor the Mac's session token.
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
| `build`, `build_status` | Builds on a macOS runner and returns compiler errors or a screenshot. With `ipa` it also brings back an unsigned `.ipa`. Only the user can sign and install it, in their own terminal |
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
  took 5 to 10 minutes to start in fifteen earlier sessions. In six more
  sessions with cached tools, one was live after 4 minutes and the others
  after 6½ to 8½ minutes. Booting the simulator, installing the app and
  opening the window took one Mac two and a half minutes and another one
  seven. The extra wait in the next point brought three sessions to 4,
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
- The build workflow makes a small copy of the screenshot for the agent.
  If a custom workflow skips this step, the agent gets the full screenshot
  when it is under 1.5 MB, or the path to the file for larger images.
  Copy the "Capture screenshot" step from [the template](templates/workflow.yml)
  to add the smaller copy.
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

The binary is `target\release\swiftbridge.exe`. Rebuild to update this copy.
`swiftbridge update` leaves it alone.

To check compatibility with generated projects from v0.2.0 through v0.8.0,
run `python -B tests/launch_check.py --upgrades target\release\sb.exe`
with those Git tags available locally. This test uses temporary project
folders, a stand-in for the GitHub CLI and local Git only. It checks each
release with both LF and CRLF line endings, including customized files
and paths with spaces and accented characters.

To package the two Windows programs after the release build, run this from
PowerShell at the repository root:

```powershell
.\installer\build.ps1 -Test
```

The script downloads a pinned copy of Inno Setup on first use, checks its
SHA-256 digest and unpacks it in portable mode under `target\installer`.
The result is `target\release\SwiftBridge-Setup.exe`. The optional `-Test`
switch exercises installation, command lookup, a second install and removal
with a temporary folder and registry keys, leaving your own PATH alone.
To test an upgrade, verify the earlier Windows zip against its published
SHA-256 list and extract its two programs to `target\v0.8.0`. With a newer
build, run `.\installer\build.ps1 -Test -UpgradeFrom 0.8.0` to install those
programs in the test folder before upgrading both commands.

Setup is unsigned by default. To sign Setup and its uninstaller, use the
Windows SDK and a code signing certificate with a private key in the build
user's Personal certificate store. Pass `-SigningThumbprint` to
`installer\build.ps1` or set `SWIFTBRIDGE_SIGNING_THUMBPRINT` to the certificate's
40-digit hexadecimal thumbprint. The build uses SignTool with SHA-256 and
a timestamp, then verifies Setup's signature. If signing was requested and
verification fails, packaging stops.

For signed releases, set the repository variables `SWIFTBRIDGE_SIGNING_RUNNER`
to the label of a dedicated Windows release runner with that certificate and
`SWIFTBRIDGE_SIGNING_THUMBPRINT` to its thumbprint. Keep the signing key on
the runner. Pull request tests use GitHub-hosted machines and unsigned test
installers.

The sideload helper is a crate of its own, in [sideload](sideload), with its
own dependencies. Building SwiftBridge does not build it:

```powershell
cargo build --release --manifest-path sideload/Cargo.toml
```

A copy of SwiftBridge built from source has no published helper to download.
Point it at the one you built, and `swiftbridge install` uses that file as it
is. It still shows the warnings and asks, once:

```powershell
$env:SWIFTBRIDGE_SIDELOAD = "$PWD\sideload\target\release\swiftbridge-sideload.exe"
```

```powershell
cargo test
```

The tests for updating, and for downloading the sideload helper, talk to a
stand-in on your own machine, not to GitHub. The helper has tests of its own,
run with `cargo test` in the `sideload` folder; none of them signs in
anywhere or needs an iPhone. All of them also run on GitHub, on a Windows
runner, for every push to `main` and every pull request
([test workflow](.github/workflows/test.yml)).

The [Xcode 27 demo](.github/workflows/xcode-27.yml) is a separate manual
check on a hosted Mac. It builds a temporary SwiftUI app, decodes video from
the agent, checks taps, swipes and typing in Device Hub, rebuilds a source
change in the same session and verifies an unsigned archive. The test uses
macOS minutes. Its connection stays on the runner and needs no Apple key.
Choose the rotation check to run a moving demo on an iPad Pro and an iPhone
Duo. One decoder follows both keyframes and dependent frames through
four rotations, checking the app's orientation marker and a tap after
every turn. The test also checks the fallback JPEG. Mac-only timings
exclude the tunnel and browser. Use the [live benchmark](docs/live-benchmarks.md)
to include them.

## Releasing a version

Set the same version in both Cargo manifests and their package entries in
both lockfiles. Regenerate the helper notices, which include the lockfile
checksum, then test both crates.

```powershell
cargo run -j 2 --locked --manifest-path sideload/Cargo.toml --example notices
cargo test -j 2 --locked
cargo test -j 2 --locked --manifest-path sideload/Cargo.toml
```

Commit the version change on `main` after merging the feature branch.
Wait for the tests on that commit to pass. Pushing a matching version tag
publishes immediately. Include user-facing changes in `docs/releases/vX.Y.Z.md`
to show them above GitHub's generated notes.

The [release workflow](.github/workflows/release.yml) tests and builds that
commit on a Windows runner and publishes `SwiftBridge-Setup.exe`, the zip
and the individual programs with their SHA-256 list.
A tag with a hyphen, such as `v0.3.0-beta.1`, becomes a pre-release. If the
tag and the version in `Cargo.toml` differ, nothing is published.

The sideload helper is built in the same run and published as a file of its
own, `swiftbridge-sideload-windows-x64.exe`, with its licence notices and the
source of its LGPL library beside it. The SHA-256 list covers the helper.
The installer and zip leave it out.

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

That covers SwiftBridge, the programs you download and the source in this
repository, the sideload helper's own source included.

The optional sideload helper, as a built program, also contains the libraries
it is made from, each under its own licence. One of them,
[apple-codesign-quick](https://crates.io/crates/apple-codesign-quick), is
under the LGPL 2.1 or later; the others are under MIT, Apache 2.0 and
licences like them. [sideload/NOTICES.md](sideload/NOTICES.md) lists them all
with their texts, and says where the LGPL library's source is and how to
build the helper with a changed copy of it. The helper shows the same with
`swiftbridge-sideload licenses`. This is why the helper is a separate
download: `swiftbridge.exe` and `sb.exe` contain none of it.
