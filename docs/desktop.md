# Desktop client

The binary is `airclip`. On macOS you can also [build it as an app](development.md#macos-app). It saves the server origin, the device credential, and the optional private CA, not the master password.

The history list shows entries oldest first, opening on the newest: the name if there is one, the first 120 characters, when the entry was added, and on which device.

## What gets captured

On Windows and macOS, text you copy while AirClip runs is added to history and synced. Linux builds do not capture.

AirClip skips:

- whatever was on the clipboard before it started
- text over 1 MiB, which it announces
- its own pairing codes and text from locked entries
- copies marked private: `ExcludeClipboardContentFromMonitorProcessing`, `Clipboard Viewer Ignore`, or a zero `CanIncludeInClipboardHistory` or `CanUploadToCloudClipboard` on Windows; the nspasteboard.org concealed, transient, and auto-generated types on macOS

Many programs set no mark, so choose **Clipboard > Pause history** before copying a secret from one of them. Pause lasts until you turn it off, including across restarts, and copies made while paused are never added later. The clipboard is checked every 200 ms, so a copy replaced faster than that is missed.

Deleting an entry removes it from history, but the server's log keeps its text: readable, or encrypted if the entry was locked.

## Locked entries

Locking does not delete the entry. It stays in history, encrypted, on the server and every device, including devices you pair later. Only the readable text is erased.

Locking asks for a password of at least 8 characters, twice. The text is encrypted on your device (Argon2id and XChaCha20-Poly1305). A device that is offline keeps the readable text until it next connects.

Copying or showing a locked entry asks for the password. The entry stays locked, and the copy is marked private on Windows and macOS.

- A forgotten password cannot be recovered, and a lock cannot be removed. To change the password, copy the text out, delete the entry, and save it again.
- Names, times, and device names are not encrypted.
- Erasing the readable text covers AirClip's databases, not backups, clipboards, other programs, other entries with the same text, or blocks an SSD has not reclaimed.
- Anyone with a copy of a database can guess passwords offline, so choose a strong one.

## New devices

When another device pairs with the server, AirClip announces its name to the screen reader.

Announcements go through [live-region](https://github.com/accessware/live-region). Without a screen reader they are silent, and they may not be heard while AirClip is hidden or in the background.

## Pairing again

If the server revokes this device or is reset, sync stops and **Server > Pair again** becomes available. It uses the saved server address, with the master password or a one-time code. History on this device is kept, and changes not yet uploaded are sent. Entries already uploaded before a reset are not sent again.

## Sounds

| Sound | When |
| --- | --- |
| Authenticated | A one-time code you entered paired this device |
| Connected | The status becomes "Connected and synced", including after a reconnect |
| New entry | An entry this device did not have arrives from the server |
| Deleted | The server deletes an entry, whether this device or another asked |

Several entries arriving together share one sound. A device's first download makes none. The sounds are part of the executable and play on the default output.

## Tray

**File > Minimize to tray** (Ctrl+M, Command+Shift+M on macOS) hides AirClip while it keeps capturing and syncing. Bring it back from the tray or menu bar icon, whose menu also has Exit. On macOS the Dock icon works too. Closing the window quits.

## Settings

- `AIRCLIP_CA_FILE`: the PEM file of a private CA. Set it before the first launch; it is saved with the pairing. Apps opened from Finder do not see your shell's variables, so make that first launch from a terminal: `AirClip.app/Contents/MacOS/airclip`.
- `AIRCLIP_DATA_DIR`: where the client keeps its data. On Linux the default is `$XDG_DATA_HOME/airclip`, or `~/.local/share/airclip`.

## Limits

The desktop client cannot move to a different server address or show rejected uploads.
