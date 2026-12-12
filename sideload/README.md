# swiftbridge-sideload

The optional part of SwiftBridge that puts an app on your own iPhone. It
signs a copy of the `.ipa` that `swiftbridge build --ipa` brings back and
installs it on the iPhone on the USB cable. Automatic signing uses
[`isideload`](https://github.com/nab138/isideload) for personal and paid
teams. Manual signing uses your local files, `apple-codesign-quick` and
`idevice` directly.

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

## Automatic signing

Plug the iPhone in, unlock it, and tap Trust. Then:

```powershell
.\target\release\swiftbridge-sideload.exe install C:\path\to\App.ipa --automatic
```

It first says what it is about to do to the Apple ID and asks whether to go
on. Then it asks the helper server for its data, before you have typed
anything. Only when that has answered does it ask for the Apple ID, for its
password (nothing is shown while you type), and for the two-factor code Apple
sends. The password is read only from the console. There is no option,
file or environment variable for it, and it is not written anywhere.
SwiftBridge, when it runs this program, passes on the app and the options
below and nothing else.

This is the default when you run the helper without a method. If your Apple
ID belongs to several teams, enter the number of the personal or paid team
you want. The helper shows its name and ID, the phone and the bundle ID the
app will use. Confirm with `y` or press Enter to cancel. The same team is
used for registration, signing and provisioning throughout the install.
There is no need to download signing files yourself.

Add `--verbose` to see isideload's own progress lines, `--udid <UDID>` when
more than one device is on a cable, and `--anisette <URL>` to use another
anisette server than `https://ani.iloader.app`.

## Manual signing

```powershell
.\target\release\swiftbridge-sideload.exe install C:\path\to\App.ipa --manual
```

Plug in your registered iPhone and choose **Set up signing**. The helper
asks for a `.p12` and an iOS development `.mobileprovision` outside the app
project. See [Manual signing](../README.md#manual-signing)
for how to obtain them. Check the team, bundle ID, device and dates before
confirming. Only the signed app is sent over USB. There is no Apple ID
sign-in, no anisette request and no fallback to automatic signing.

The profile lists [which entitlements Apple allows](https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles).
For the standard SwiftBridge app the helper signs with its concrete App ID,
team, default keychain group when allowed, and development entitlement. The
phone checks Apple's signature on the profile. Use Xcode for a project that
needs more capabilities or profiles.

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

**The certificate limit was reached.** On a free personal team the helper
lists the certificates and asks which to revoke. Revoking one stops the
apps signed with it from opening. Press Enter to stop without revoking
anything. On a company, paid or unrecognized team the helper stops without
offering to revoke certificates. Ask your team admin or use manual signing
with an existing certificate and profile.

**Cannot reach Apple's device service.** Open the Apple Devices app (or
install it, or iTunes), plug the iPhone in, and try again.

## What it leaves behind

Automatic signing can register this iPhone as a development device on the
team you chose. It also requests a development certificate named
`swiftbridge-sideload` when needed, an app ID and an app group. It adds
the team ID to the app's bundle ID. Removing the helper leaves those
registrations in place.

Windows Credential Manager entries end in `.swiftbridge-sideload`. Automatic
signing keeps the certificate's private key and the anisette state, which
makes Apple see the same "Mac" the next time. The Apple ID and its password
are never saved. Manual signing can remember the file locations per
bundle ID and, if you choose, the `.p12` password. To clear these entries,
run the following command.

```powershell
.\target\release\swiftbridge-sideload.exe forget
```

It lists the entries and asks before removing them; `--yes` skips the
question, which is how `swiftbridge install --remove` runs it after asking
itself. It also clears what this program kept under the name it had while it
was a probe (`swiftbridge-sideload-probe`). The next automatic install asks
Apple for a new certificate and the helper server for new data. Your own
`.p12` and `.mobileprovision` files stay where you put them.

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
