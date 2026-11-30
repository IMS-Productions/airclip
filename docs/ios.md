# iOS app

The app sets a device up, shows the synced history, and does what the desktop client does with it: copy, rename, lock and delete entries, issue one-time codes, and play the same sounds.

iOS does not let an app watch the clipboard, so nothing is captured automatically and there is no pause command. **Paste clipboard** adds the current clipboard text. It is Apple's paste button, so iOS does not ask for permission each time, and it shows as "Paste".

## Structure

- `crates/airclip-ios`: a static library around `airclip-core` with a four-function C interface. Requests and replies are JSON.
- `ios/`: the SwiftUI app. `project.yml` generates the Xcode project, and Xcode builds the Rust library.

Protocol, sync, history order, previews and storage stay in Rust. Swift owns the screens, the app lifecycle and the Keychain item.

## Credentials

The pairing, which holds the device token, is one Keychain item (this device only). The core opens with it through `Core::open_with_credential`, which stores the pairing in `history.sqlite` without the token. The history directory is excluded from backups.

## Screens and VoiceOver plan

### Setup

Native `Form` in a `NavigationStack`. Swipe order, first to last:

1. Title "Connect to airclip"
2. Error, only after a failure
3. Server host name field
4. Port field, prefilled with 443
5. Connect button

After Connect, a pushed "Pair this device" screen. The system back button returns to the address. The order is back, title, error, then:

- Server with a password: master password, "Sign in and pair", one-time code, "Pair with code".
- Server without one: new password, confirm password, "Set password and pair".

Focus moves only to an error, so it is read. While a request runs, the buttons are disabled and a progress row says what is happening.

### History

Sync status above a table of entries, newest first as the core returns them. Swipe order:

1. Title "History"
2. Sync status, one element
3. "Pair again" or "Try again", only when sync has stopped
4. "Paste clipboard"
5. One element per entry: name and preview, then when and where it was added. On screen the preview has up to two lines, and the date and device up to two, or four at the accessibility text sizes

- The status has its own space above the table, so it is reachable however far the history is scrolled.
- Right after pairing, focus goes to the sync status. On relaunch the system chooses.
- The table is a `UITableView`, not a SwiftUI `List`, which moves the rows being read when entries are inserted above them. Rows are identified by entry ID. At the top, new entries come into view; further down, the first visible row stays where it is. Rows have one fixed height for the current text size, because estimated heights let that position jump. Long text is cut off on screen but not for VoiceOver.
- Each row has the actions Copy, Rename, Lock and Delete, in VoiceOver's actions rotor and in a long-press menu. There are no swipe actions, which would list each one twice.
- "Generate one-time code" is in the navigation bar.
- Results are announced: added, copied, renamed, locked, deleted, and newly paired devices. After a deletion, focus goes to the next entry.
- Changes between connected, offline and the states that stop sync are announced. Reconnecting with the same outcome, as on returning to the app, is not. New entries are not.
- A failure to read history appears under the status and is announced, without moving focus.
- With no entries, the table shows one row: loading, no saved history, or no entries.

### Entry

Back, title (the entry's name, or "Entry"), when and where it was added, the Copy, Rename, Lock and Delete buttons, then the full text in a read-only `UITextView`, which supports the character, word and line rotors and text selection.

A locked entry shows a password field and an "Unlock" button. A wrong password moves focus to the error, and success moves it to the text. The text is hidden again when the app goes to the background. Unlocking is announced. If the entry is deleted while open, the screen says so and announces it.

### Entry actions

- Rename, lock, and copying a locked entry open a short form. Errors stay in the form and take focus. When it closes, even by Cancel, focus returns to the row or button it came from, and then the result is announced. After locking an open entry, focus goes to the password field.
- Delete asks first.
- Text from a locked entry or a one-time code is copied for this device only, and Paste refuses it until the app is quit.
- A one-time code is read digit by digit. It needs the master password if the app has not used it since launching. When it expires, focus moves to "Generate a new code".
- When the app leaves the foreground with something not yet uploaded, it keeps syncing for up to ten seconds.

### Sounds

The desktop client's four sounds, on pairing with a code, connecting, a new entry and a deletion. They follow the silent switch. They are started off the main thread, because starting audio can block for seconds.

### Verification

- Committed: Rust tests for credential handling, and for the bridge against a real server over TLS.
- Done once, not committed: device and simulator builds, and temporary UI tests on a simulator against a local server covering setup, errors, relaunch, offline, pairing again, live sync while scrolled, pasting, copying, renaming, locking, deleting, one-time codes, and `performAccessibilityAudit()`.
- Not done: VoiceOver does not run in the Simulator. Speech, swipe order and focus movement need a physical device. The rotor actions in particular have not been exercised.
