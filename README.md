# airclip

airclip is a self-hosted, shared clipboard history for macOS, Windows, and iOS. A server you run keeps the history, and your devices sync it over HTTPS. Use it when you want to copy something on one device and find it later on another.

- Captures copied text on Windows and macOS. Linux builds show and copy history but do not capture.
- Keeps working offline: copies are queued and uploaded when the server is reachable.
- Lists history oldest first and opens on the newest entry.
- Lets you name, delete, and password-lock entries.
- Plays [sounds](docs/desktop.md#sounds) when it connects, pairs with a code, receives an entry, or an entry is deleted.
- Announces connection changes and [newly paired devices](docs/desktop.md#new-devices) to your screen reader.

**Copied text is sent to your server, which keeps it readable, even after deletion, unless you lock the entry. A locked entry is kept, encrypted.** Read [what gets captured](docs/desktop.md#what-gets-captured) before you copy secrets.

## Building

Every build needs [Rust](https://rustup.rs) 1.89 or later and Git. The first desktop build downloads the wxWidgets source from GitHub and compiles it, so it needs a network connection and takes a while.

```sh
git clone https://github.com/IMS-Productions/airclip
cd airclip
```

### macOS

1. Install the Xcode command line tools and CMake. The second command uses [Homebrew](https://brew.sh):

   ```sh
   xcode-select --install
   brew install cmake
   ```

2. Build the app:

   ```sh
   cargo xtask bundle
   ```

3. Open `target/release/airclip.app`, or drag it into Applications.

`cargo build --release` builds only the bare executables, not the app. To make a signed and notarized disk image for other Macs, set up your Apple credentials and run `cargo xtask release`; see [macOS app](docs/development.md#macos-app). Builds are for the architecture of the Mac that makes them.

### Windows

1. Install Rust with the MSVC toolchain, Visual Studio Build Tools with **Desktop development with C++** (including the Windows SDK), CMake, Ninja, and LLVM:

   ```powershell
   winget install Rustlang.Rustup
   winget install Microsoft.VisualStudio.2022.BuildTools
   winget install Kitware.CMake
   winget install Ninja-build.Ninja
   winget install LLVM.LLVM
   ```

   The C++ workload is chosen in the Visual Studio Installer.

2. Open **Developer PowerShell for VS**, go to the repository, and build:

   ```powershell
   cargo build --release -p airclip-desktop
   ```

3. Run `target\release\airclip.exe`.

There is no Windows installer. If the build cannot find `libclang`, set `LIBCLANG_PATH` to LLVM's `bin` folder.

### Linux

The desktop client also builds on Linux but does not capture copies. The [CI workflow](.github/workflows/ci.yml) lists the packages it needs, in addition to CMake.

### iOS

The [iOS app](docs/ios.md) shows history and copies, renames, locks and deletes entries. iOS does not allow automatic capture; a Paste button adds the clipboard. Building it needs an Apple silicon Mac with Xcode and [XcodeGen](https://github.com/yonaskolb/XcodeGen):

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
cd ios
xcodegen generate
open AirClip.xcodeproj
```

It accepts only certificates from public authorities; a private CA installed on the phone is not used.

### Android

The [Android app](docs/android.md) does the same as the iOS app, with a Paste button in place of automatic capture. Building it needs the Android SDK and NDK, a JDK, and [cargo-ndk](https://github.com/bbqsrc/cargo-ndk). With a phone connected over USB debugging:

```sh
rustup target add aarch64-linux-android x86_64-linux-android
cd android
./gradlew installDebug
```

## Setting up

You need a server with a TLS reverse proxy such as Caddy. Building the server needs Rust and a C compiler for bundled SQLite.

1. On the server, build and start the daemon:

   ```sh
   cargo build --release -p airclip-server
   umask 077
   ./target/release/airclip-server --database history.sqlite serve
   ```

2. The daemon listens on `127.0.0.1:8080` over plain HTTP. Put a TLS proxy in front of it. [`deploy/Caddyfile`](deploy/Caddyfile) is an example; replace its hostname.

3. On each device, [build](#building) and start the desktop client.

4. Enter the server host and port. The connection is always HTTPS. The port is prefilled with 443; change it if your TLS proxy listens elsewhere.

5. On the first device, create the master password. **Do this as soon as the server is exposed.** Until one exists, anyone who can reach the server can create it and then pair devices. On later devices, sign in with it or choose **Pair with a one-time code**.

To pair more devices with a code, choose **Server > Generate one-time code...** on a device that is already set up. If the server revokes a device or is reset, choose [**Server > Pair again**](docs/desktop.md#pairing-again) on that device.

## History commands

These are in the **Clipboard** menu, also opened on an entry with the Applications key or Shift+F10.

| Command | Key |
| --- | --- |
| Copy the full text to the clipboard | Ctrl+C or Ctrl+Insert (Command+C on macOS) |
| Show the contents in a read-only box | Enter |
| Rename; an empty name removes it | F2 |
| Lock the entry with a password | Ctrl+L (Command+L on macOS) |
| Delete from every device, after a confirmation | Delete (on macOS, the key labelled Delete) |

Double-clicking an entry also shows its contents. **File > Minimize to tray** (Ctrl+M, Command+Shift+M on macOS) keeps airclip running out of the way.

**A forgotten lock password cannot be recovered, and a lock cannot be removed.**

## More

- [iOS app](docs/ios.md): screens, entry actions, VoiceOver behavior, structure
- [Android app](docs/android.md): building, screens, entry actions, TalkBack behavior, structure
- [Desktop client](docs/desktop.md): capture, pausing, locked entries, sounds, announcements, pairing again, tray, settings
- [Server](docs/server.md): deployment, devices, passwords, upgrades, backups
- [Development](docs/development.md): checks, macOS packaging, test status, headless client
- [Embedding the core](docs/embedding.md): using `airclip-core` in another app
- [Sync and storage](docs/sync.md): what is stored and how devices stay consistent
