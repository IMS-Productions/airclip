# airclip

AirClip is a self-hosted, shared history of the plain text you copy. A server you run keeps the history, and your devices sync it over HTTPS. Use it when you want to copy something on one computer and find it later on another.

- Captures copied text on Windows and macOS. Linux builds show and copy history but do not capture.
- Keeps working offline: copies are queued and uploaded when the server is reachable.
- Lets you name, delete, and password-lock entries.

**Copied text is sent to your server, which keeps it readable, even after deletion, unless you lock the entry. A locked entry is kept, encrypted.** Read [what gets captured](docs/desktop.md#what-gets-captured) before you copy secrets.

## Quick start

You need Rust 1.89 or later and a TLS reverse proxy such as Caddy. The server also needs a C compiler for bundled SQLite. The desktop client needs CMake, Ninja, and the platform toolchain wxDragon requires; the [CI workflow](.github/workflows/ci.yml) lists the Linux packages.

1. On the server, build and start the daemon:

   ```sh
   cargo build --release -p airclip-server
   umask 077
   ./target/release/airclip-server --database history.sqlite serve
   ```

2. The daemon listens on `127.0.0.1:8080` over plain HTTP. Put a TLS proxy in front of it. [`deploy/Caddyfile`](deploy/Caddyfile) is an example; replace its hostname.

3. On each device, start the desktop client:

   ```sh
   cargo run --release -p airclip-desktop
   ```

4. Enter the server host and port. The connection is always HTTPS. The port is prefilled with 443; change it if your TLS proxy listens elsewhere.

5. On the first device, create the master password. **Do this as soon as the server is exposed.** Until one exists, anyone who can reach the server can create it and then pair devices. On later devices, sign in with it or choose **Pair with a one-time code**.

To pair more devices with a code, choose **Server > Generate one-time code...** on a device that is already set up.

## History commands

These are in the **Clipboard** menu, also opened on an entry with the Applications key or Shift+F10.

| Command | Key |
| --- | --- |
| Copy the full text to the clipboard | Enter, Ctrl+C, Ctrl+Insert |
| Show the contents in a read-only box | Shift+Enter |
| Rename; an empty name removes it | F2 |
| Lock the entry with a password | Ctrl+L |
| Delete from every device, after a confirmation | Delete (on macOS, the key labelled Delete) |

**A forgotten lock password cannot be recovered, and a lock cannot be removed.**

## More

- [Desktop client](docs/desktop.md): capture, pausing, locked entries, tray, settings
- [Server](docs/server.md): deployment, devices, passwords, upgrades, backups
- [Development](docs/development.md): checks, test status, headless client
- [Embedding the core](docs/embedding.md): using `airclip-core` in another app
- [Sync and storage](docs/sync.md): what is stored and how devices stay consistent
