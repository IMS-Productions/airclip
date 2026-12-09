# Android app

The app sets a device up, shows the synced history, and does what the desktop client does with it: copy, rename, lock and delete entries, issue one-time codes, and play the same sounds. It needs Android 9 (API 28) or later.

Android does not let a background app read the clipboard, so nothing is captured automatically and there is no pause command. **Paste clipboard** adds the current clipboard text.

## Building

You need the Android SDK with NDK 30.0.16248370, a JDK, [cargo-ndk](https://github.com/bbqsrc/cargo-ndk), and the Rust Android targets:

```sh
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk
```

Gradle finds the SDK through `ANDROID_HOME` or an `sdk.dir` line in `android/local.properties`, which Git ignores. Then, in `android/`:

```sh
./gradlew installDebug    # build and install on a connected device or emulator
./gradlew assembleRelease # unsigned release APK
```

Every build runs `cargo ndk` for `arm64-v8a` and `x86_64` with the release profile, so the first one takes several minutes. The sounds are read from `crates/airclip-desktop/assets`, not copied.

## Local network

The app targets Android 17, which blocks connections to the local network without the Nearby devices permission; they only time out. When the server's host is a `.local` name or resolves to a private IPv4 or link-local address, the app asks for the permission before connecting. If it is refused, setup and sync say so and point to Settings. Servers on the internet or reached through a VPN such as Tailscale need no permission.

## Structure

- `crates/airclip-android`: a JNI library with three functions, `create`, `call` and `free`, around the iOS bridge's `AirClip::call`. Requests and replies are the same JSON as on iOS.
- `android/`: the Jetpack Compose app. `Bridge.kt` declares the native functions; `AirClipClient.kt` turns them into typed calls on a background thread.

Protocol, sync, history order, previews and storage stay in Rust. Kotlin owns the screens, the app lifecycle and the credential.

## Credentials

The pairing, which holds the device token, is encrypted with AES-GCM under an Android Keystore key that never leaves the device, and written to the no-backup directory. The core opens with it the same way as on iOS. Backups and device transfer are turned off, so a restored phone starts unpaired.

## Screens and TalkBack

### Setup

"Connect to airclip": server host name, port (prefilled with 443) and Connect. Then "Pair this device":

- Server with a password: master password, "Sign in and pair", one-time code, "Pair with code".
- Server without one: new password, confirm password, "Set password and pair".

Errors take focus so they are read. While a request runs, a progress row says what is happening and is announced.

### History

The sync status sits above the list, so it is reachable however far the history is scrolled. Then "Pair again" or "Try again" when sync has stopped, "Paste clipboard", and one row per entry.

- Each row is one TalkBack stop: name and preview, then when and where it was added. Double-tap opens it. Copy, Rename, Lock and Delete are in TalkBack's actions menu and in a long-press menu, which the Menu key and Shift+F10 also open.
- "Generate one-time code" is in the top bar.
- Results are announced: added, copied, renamed, locked, deleted, and newly paired devices. Changes between connected, offline and the states that stop sync are announced; reconnecting with the same outcome is not.

### Entry

The entry's name, when and where it was added, the action buttons, then the full text. A locked entry shows a password field and "Unlock". The unlocked text is dropped when the app goes to the background, and if the entry is deleted or locked while open.

### Entry actions

- Rename, lock, and copying a locked entry open a short form. When it closes, focus returns to where it came from, and then the result is announced.
- Delete asks first. Cancelling it, closing an error, closing the one-time code form or cancelling Pair again returns focus to where it was.
- Text from a locked entry or a one-time code is copied marked as sensitive, and Paste refuses it until the app process ends.
- A one-time code is announced when it expires, and focus moves to "Generate a new code".

### Verification

- Built and run once on a Pixel 7 with Android 17, signed in to a test server with a master password. There are no UI tests.
