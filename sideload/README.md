# swiftbridge-sideload

The optional part of SwiftBridge that puts an app on your own iPhone: it
signs the unsigned `.ipa` that `swiftbridge build --ipa` brings back with
your Apple ID, and installs it on the iPhone on the USB cable. It is built on
the [`isideload`](https://github.com/nab138/isideload) crate.

It is a crate of its own. Nothing in SwiftBridge depends on it, building
SwiftBridge does not build it, and it is not in SwiftBridge's download.
`swiftbridge install` fetches it for someone who asks for it and has agreed
to its warnings, and then runs it; the
[main README](../README.md#on-your-own-iphone) says what those warnings are.
It can be run by hand as well, which is what this page is about.

## What it needs

- Rust with the MSVC toolchain, the same as SwiftBridge. Nothing else to
  build it: no OpenSSL, no cmake, no nasm.
- To see an iPhone: Apple's device service, which comes with
  [iTunes](https://apple.co/ms) or with the "Apple Devices" app from the
  Microsoft Store. The helper does not install it.

## Build

```powershell
cargo build --release
```

The program is `target\release\swiftbridge-sideload.exe`. To have a copy of
SwiftBridge that was built from source use it:

```powershell
$env:SWIFTBRIDGE_SIDELOAD = "$PWD\target\release\swiftbridge-sideload.exe"
```

## Sign and install an .ipa

Plug the iPhone in, unlock it, and tap Trust. Then:

```powershell
.\target\release\swiftbridge-sideload.exe install C:\path\to\App.ipa
```

It first says what it is about to do to the Apple ID and asks whether to go
on. Then it asks the helper server for its data, before you have typed
anything. Only when that has answered does it ask for the Apple ID, for its
password (nothing is shown while you type), and for the two-factor code Apple
sends. The password is only ever read from the console: there is no option,
file or environment variable for it, and it is not written anywhere.
SwiftBridge, when it runs this program, passes on the app and the options
below and nothing else.

Add `--verbose` to see isideload's own progress lines, `--udid <UDID>` when
more than one device is on a cable, and `--anisette <URL>` to use another
anisette server than `https://ani.iloader.app`.

## The other commands

None of these needs an Apple ID.

| Command | What it does |
| --- | --- |
| `devices` | Lists the iPhones and iPads this PC can see, and whether each trusts it |
| `check` | Says in one line whether Apple's device service answers; `swiftbridge doctor` asks this |
| `helper` | Asks the helper (anisette) server the way `install` does, and says how long it took. Sends nothing about you |
| `forget` | Removes what the helper kept on this PC; see below |
| `licenses` | Shows the licences of everything the program is built from |
| `--version` | The version, which is SwiftBridge's own |

## When it goes wrong

**The helper server did not answer in time.** These servers are run by
volunteers and are slow at times; isideload gives the connection 30 seconds.
The helper asks up to three times, with a line for each try, and then stops
with the server's address in the message. Apple has not been asked to sign in
at that point, so this says nothing about the password. Run the same command
again, or name another server:

```powershell
.\target\release\swiftbridge-sideload.exe install C:\path\to\App.ipa --anisette https://ani.sidestore.io
```

The first time on a PC is the slow one. Once the server has answered, what it
made is kept (see below) and later runs need only a short request.

Only this step is tried again. The sign-in itself is sent to Apple once: a
refused password or a two-factor code is never repeated by the helper.

**Apple did not accept the sign-in.** Apple answered, and the answer was no:
a wrong Apple ID or password, or a two-factor code that was not right. Apple's
own words are in the lines below the message.

**The sign-in did not finish.** The error names neither Apple's answer nor
the helper server, for example when the PC is offline. The lines below the
message say where it stopped.

**This Apple ID already has as many certificates as it may.** The helper
lists them and asks which to revoke. Revoking one stops the apps signed with
it from opening. Nothing is revoked that you did not choose, and an empty
answer stops the install.

**Cannot reach Apple's device service.** Open the Apple Devices app (or
install it, or iTunes), plug the iPhone in, and try again.

## What it leaves behind

On the Apple ID: this iPhone as a development device, a development
certificate named `swiftbridge-sideload`, and an app ID and an app group for
the app. The app is installed under its bundle identifier with the Apple ID's
team identifier added to the end. Nothing on this PC removes these again.

On this PC, in the Windows Credential Manager, in entries whose names end in
`.swiftbridge-sideload`: the certificate's private key and the anisette state
(what makes Apple see the same "Mac" the next time). The Apple ID and its
password are not kept anywhere. To remove what is kept:

```powershell
.\target\release\swiftbridge-sideload.exe forget
```

It lists the entries and asks before removing them; `--yes` skips the
question, which is how `swiftbridge install --remove` runs it after asking
itself. It also clears what this program kept under the name it had while it
was a probe (`swiftbridge-sideload-probe`). After it, the next install asks
Apple for a new certificate and the helper server for new data.

## Licences

This crate's own source is under the MIT licence, like the rest of
SwiftBridge. The program built from it contains its libraries, and one of
them, `apple-codesign-quick`, is under the LGPL 2.1 or later.
[NOTICES.md](NOTICES.md) lists every library by its licence, with the licence
texts, and says where that library's source is and how to build this program
with a changed copy of it. The same text is built into the program
(`licenses`).

A text that many libraries share is printed once. Copies that differ only in
their copyright lines count as one text, and every copy's lines are listed
with it; a copy of the Apache License is checked against the published text
in `licenses/Apache-2.0.txt`. Anything that differs in another way is printed
as it came.

`NOTICES.md` is written from `Cargo.lock`:

```powershell
cargo run --example notices
```

Run it whenever a dependency changes. A test fails until it has been run, and
the generator stops when a library turns up under another licence of the GPL
family, so that it is noticed.
