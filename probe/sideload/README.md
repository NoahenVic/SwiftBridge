# sideload-probe

A feasibility probe, not part of SwiftBridge. It answers one question: can a
Windows PC, with an iPhone on a USB cable and a free Apple ID, sign the
unsigned `.ipa` that `swiftbridge build --ipa` brings back and install it,
using the [`isideload`](https://github.com/nab138/isideload) crate?

It is a crate of its own. Nothing in SwiftBridge depends on it, and building
SwiftBridge does not build it.

## What it needs

- Rust with the MSVC toolchain, the same as SwiftBridge. Nothing else to
  build it: no OpenSSL, no cmake, no nasm.
- To see an iPhone: Apple's device service, which comes with
  [iTunes](https://apple.co/ms) or with the "Apple Devices" app from the
  Microsoft Store. The probe does not install it.

## Build

```powershell
cargo build --release
```

## List the connected devices

Needs no Apple ID.

```powershell
.\target\release\sideload-probe.exe devices
```

## Sign and install an .ipa

Plug the iPhone in, unlock it, and tap Trust. Then:

```powershell
.\target\release\sideload-probe.exe install C:\path\to\App.ipa
```

It first says what it is about to do to the Apple ID and asks whether to go
on. Then it asks for the Apple ID, for its password (nothing is shown while
you type), and for the two-factor code Apple sends. The password is only ever
read from the console: there is no option, file or environment variable for
it, and it is not written anywhere.

Add `--verbose` to see isideload's own progress lines, `--udid <UDID>` when
more than one device is on a cable, and `--anisette <URL>` to use another
anisette server than `https://ani.iloader.app`.

## What it leaves behind

On the Apple ID: this iPhone as a development device, a development
certificate named `swiftbridge-sideload-probe`, and an app ID and an app group
for the app. The app is installed under its bundle identifier with the Apple
ID's team identifier added to the end.

On this PC, in the Windows Credential Manager under
`swiftbridge-sideload-probe`: the certificate's private key and the anisette
state (what makes Apple see the same "Mac" the next time). To remove them,
open Credential Manager › Windows Credentials and delete those entries.
