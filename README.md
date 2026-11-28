# airclip

A shared plain-text clipboard history, with a Rust server and a Rust client core. There are four workspace crates: `airclip-protocol`, `airclip-server`, `airclip-core`, and `airclip-desktop`. The desktop client covers setup, pairing, and sync status. It has no history view and does not yet read or write the system clipboard, apart from its **Copy code** button.

Copies made offline enter local history and a durable upload queue in one SQLite transaction. Sync downloads history without writing the active clipboard. A platform adapter supplies the clipboard writer when the user chooses an old entry.

## Run the server

Build with a current stable Rust toolchain and a C compiler for bundled SQLite:

```sh
cargo build --release -p airclip-server
umask 077
./target/release/airclip-server --database history.sqlite serve
```

The daemon listens on `127.0.0.1:8080`. Put Caddy or another TLS reverse proxy in front of it. `deploy/Caddyfile` is an example; replace its hostname. The shipped CLI rejects non-loopback HTTP listeners. Keep the backend port private and disable proxy request-body and authorization-header logging. The core accepts only HTTPS origins and WSS sync connections, validates certificates, and does not follow pairing redirects. For a private CA, pass its PEM certificate to `pair`; it is then used for both HTTPS and WSS. There is no certificate-validation bypass.

`deploy/airclip.service` runs the Linux binary as an `airclip` system user with a private state directory. Create that user, install the binary and unit, and install your TLS proxy separately.

Administration uses the same database file as the running daemon:

```sh
airclip-server --database /var/lib/airclip/history.sqlite pairing-code
airclip-server --database /var/lib/airclip/history.sqlite devices
airclip-server --database /var/lib/airclip/history.sqlite revoke DEVICE_UUID
```

Run these as the service user. `pairing-code` deliberately prints a secret for the owner to transfer to a client. Codes have 256 bits of randomness, expire after ten minutes, and can be used once. Code consumption and device registration commit together. Each device gets a separate random 256-bit token; the server stores its SHA-256 hash. Clipboard text, tokens, and codes are never emitted as diagnostic logs.

Revocation is checked before every mutation and while streaming. A separate CLI process can revoke a live device; an idle socket closes after the next 250 ms database check. A write already being sent has a five-second timeout. Revoked connections receive a typed authentication error; future upgrades receive HTTP 401. The worker exposes `Unauthorized` and exits. Shut down its handle, call `repair(code, device_name)` with a new pairing code, then restart sync. Re-pairing retains the paired HTTPS origin, trusted CA, history, cursor, and queued mutation IDs and order. The headless example exposes this as the `repair` command.

Each server database has a random stream ID, sent with the sync upgrade. A client remembers the first one it sees. If the database at the same URL is later replaced, the worker exposes `StreamChanged` and exits before applying or uploading anything, whatever the new log's length. To recover, shut down the handle, call `accept_new_stream()` (the example's `accept-stream` command), and restart sync. This replays the new stream from the start and keeps local history and queued work. Entries from the old stream stay below the new ones, local deletions still apply, and work the old server had already acknowledged is not uploaded again. The desktop client reports this state but has no button to recover from it.

The stream ID does not detect a database restored from a backup of itself. A restored log that is shorter than a client's cursor fails with `InvalidCursor`; one that has since grown past it is not detected. A client upgraded from a version without stream IDs trusts the first one it sees.

## Desktop client

```sh
cargo run --release -p airclip-desktop
```

The binary is `airclip`. It is a wxDragon application, so building it needs CMake, Ninja, and the platform toolchain wxDragon requires. See the CI workflow for the Linux packages.

On first launch it asks for the server host and port. The connection is always HTTPS. The port is prefilled with 8080, the server's default, but 8080 is the plain-HTTP loopback backend. With the example Caddy configuration, enter 443. Use 8080 only if your TLS proxy listens there. For a private CA, set `AIRCLIP_CA_FILE` to its PEM file before the first launch; the certificate is then saved with the pairing.

On a server with no master password, the client asks you to create one. Otherwise sign in with it, or choose **Pair with a one-time code**. Signing in pairs the device by issuing and redeeming a one-time code. Afterwards **Server > Generate one-time code...** creates codes for other devices. Only the server origin, the device credential, and the optional CA are saved.

### Administration over HTTPS

| Request | Purpose |
| --- | --- |
| `GET /setup` | Report whether a master password exists |
| `POST /admin/password` | Create the first master password and open an admin session |
| `POST /admin/session` | Open an admin session with the master password |
| `POST /admin/pairing-code` | With the admin bearer token, issue a single-use 6-digit code valid for 120 seconds. Five wrong 6-digit guesses at `/pair` cancel all outstanding 6-digit codes |

**Set the master password as soon as the server is exposed.** Until one exists, anyone who can reach the server can create it and then pair devices.

The server stores an Argon2id hash. It handles one password operation at a time and delays failed sign-ins by one second. Admin sessions are held in memory for 15 minutes, are lost on restart, and cannot open the sync stream. Code expiry has one-second granularity. There is no command to change or reset the password yet; deleting the row in the `admin` table returns the server to the unconfigured state.

## Exercise two clients

The headless example uses the real core, including its persistent storage and sync worker. Use separate directories. Pair each with its own server-generated code:

```sh
cargo run -p airclip-core --example client -- ./client-a pair https://clipboard.example.com/
cargo run -p airclip-core --example client -- ./client-b pair https://clipboard.example.com/
```

Each command reads the pairing code from standard input. An optional final filename supplies a private CA PEM. Capture text while offline:

```sh
printf 'one' | cargo run -p airclip-core --example client -- ./client-a capture
printf 'two' | cargo run -p airclip-core --example client -- ./client-a capture
printf 'three' | cargo run -p airclip-core --example client -- ./client-a capture
cargo run -p airclip-core --example client -- ./client-a sync
```

Press Enter after uploads have time to finish, then run `sync` for client B. `history` explicitly displays saved text; `delete UUID` queues a deletion. Each directory can be opened by one process at a time, so stop its sync command before issuing another command for that directory. The example reads text from stdin; native clipboard observation belongs in future platform clients.

## Embed the core

Use `Core::open(path, Some(pairing))` after `pair`, then reopen with `None`. Windows and macOS hosts obtain the path from `application_directory()`, which uses `homeport`. `AIRCLIP_DATA_DIR` overrides homeport's installation/portable-directory detection. Linux hosts pass a private data directory; iOS and Android hosts pass a directory inside their app sandbox.

The public API uses ordinary Rust values and callbacks; it exposes no Tokio types. `start_sync()` owns a private worker thread and runtime. Dropping the handle or calling `request_stop()` requests cancellation without waiting. `shutdown()` cancels, joins the worker, and reports a worker panic; call it off the UI thread. A guard owns the sync slot until the worker actually exits, including panic unwind. A new start can briefly report that sync is still active after a nonblocking drop. Cancellation interrupts connection waits, socket operations, and retry backoff. Re-pairing uses the same exclusive slot.

Call `capture(text)` for an unmarked user copy, `history()` to read entries, and `delete(id)` to queue removal. `copy_to(id, writer)` passes text and an opaque `ClipboardWrite` marker to the platform writer, which returns an optional clipboard revision. It does not queue a mutation.

Adapters serialize writes and observations. Drain queued older observations before each restore. During the writer callback, retain notifications in the adapter and deliver them through `observe(text, ClipboardEvent)` only after `copy_to()` returns. Keep an observation until the core accepts it; calling `observe()` during a restore returns an ordering error without recording anything. Deliver revision-bearing snapshots in increasing revision order, normalizing platform counters to monotonically increasing values for this process. This includes genuine copies observed during the write: a deferred user revision preceding the returned own-write revision is still captured.

Tracking has constant size: one process owner, a write counter, the current own revision, and an observation watermark. Marker-only duplicates remain recognizable without storing pending marker IDs. Missing revision notifications retire when the next serialized restore begins, after the adapter has drained earlier observations. When a revision is available it takes precedence over metadata, so a later real copy is captured even if it retains an old marker. For marker-only observations, pass the marker as provenance for an actual AirClip write; strip it when reporting a known external copy. Identical text alone never suppresses a capture.

On platforms exposing neither metadata nor revisions, the adapter must identify its own write events. Unmarked observations are always captured; the core does not guess from text. Native clipboard adapters remain host responsibilities. Sync has no platform clipboard writer and never calls `copy_to`.

## Persistence and sync boundaries

`history.sqlite` stores history, deletion tombstones, the ordered outbox (each row's payload, kind, and clip ID), the committed sync cursor and stream ID, and a private pairing record containing the HTTPS origin, token, device ID, and trusted CA. Local capture and outbox insertion commit together. Incoming history and cursor advancement commit together. A server acknowledgment removes only the matching upload and finalizes an accepted delete in the same transaction; it never advances the download cursor. Settings cannot change pairing identity or destination. The client constructs its WSS endpoint from the private paired origin, validates TLS, and does not follow redirects with the bearer token. The server derives identity solely from that token.

`state.json` contains only user-editable preferences: an object with a `settings` member. Edit it while the core is closed, or use `set_settings()` while running. Writes use a synchronized temporary file and atomic replacement, serialized under the core's state lock. In-memory preferences change only after the write succeeds. Sync never writes JSON. The reusable `json::JsonFile` writer remains available to platform hosts.

Migration reads the old authoritative SQLite state row, even when the old JSON snapshot has stale settings, credentials, or a cursor. Schema changes and private-state import commit together without rewriting history or outbox rows. While `preferences_import` contains staged preferences, every restart writes those values to JSON, even if an existing preferences-only document is valid. After durable file replacement, one SQLite transaction clears the staging row and drops the old state table. Once that transaction commits, subsequent restarts load preferences from JSON and retain user edits.

Opening an older client database moves each queued mutation's kind and clip ID into columns, in the same transaction as the other schema changes. Older client versions cannot use the database afterward.

The JSON helper syncs the temporary file before replacement and the containing directory afterward on Unix. Windows uses a replacement rename with [MoveFileExW's write-through flag](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw). A failed replacement or sync leaves the staged import pending.

SQLite uses WAL and FULL synchronous commits. There is no per-write compression or vacuum. Windows hosts inherit the chosen directory's ACL. Newly created client directories use mode 0700 on Unix; existing caller-supplied directories retain their permissions. Back up databases with SQLite's backup facilities or stop all clients/the server before copying their database and WAL files.

All sync uses one authenticated WebSocket per core. The server sends ordered replay changes, then `Ready { through }` when its log query is caught up. Writes committed after that query are read as live changes from the same cursor; notifications and a server-side poll also catch other processes' commits. The client verifies contiguous sequences and the Ready cursor before reporting readiness or uploading. Committed log inserts are contiguous because failed transactions roll back their sequence allocation, retries do not insert, and log rows are never pruned.

A mutation keeps its UUID across retries and re-pairing. The server checks IDs across this single-owner server within the commit transaction, compares the decoded mutation rather than its JSON text, and acknowledges only durable mutations. A unique index enforces global IDs. An existing database that already reuses an ID keeps working without that index and prints a warning, because its log cannot be rewritten. Client enqueue commits wake the worker directly. It checks existing work after Ready and keeps one mutation in flight, matching acknowledgments by ID. Replay and buffers are bounded. Recoverable failures retry with jitter and exponential backoff; the delay resets only after thirty uninterrupted seconds in Ready. Invalid private pairing records, malformed tokens, and invalid CA configuration expose terminal `Failed` status. An idle connection sends one heartbeat probe and waits up to ten seconds for its matching pong. Resume and other writes have five-second deadlines. The replay stall deadline refreshes only when a newly committed change advances the cursor; duplicate frames do not count as progress.

Permanent mutation errors include the mutation ID and a typed reason. The core preserves the payload and queue position, marks that row rejected, and proceeds with unrelated uploads. `rejections()` exposes mutation and clip IDs without text. `retry_rejected(id)` explicitly retries the same mutation; `discard_rejected(id)` resolves it without another upload. A rejected add blocks its dependent queued deletes, which could otherwise delete a conflicting server entry. Discarding that add cancels those dependent deletes. Its text stays in local history; unless the server already holds the same text under that clip ID, it moves to a new local-only ID, which `discard_rejected` returns. `pending_count()` includes rejected and dependent rows. Authentication errors stop retries; invalid cursor or protocol state exposes `Failed`. The existing WSS message flow is unchanged by this cleanup.

Queued deletes hide entries through a history view while retaining their text. Rejection makes that text visible again unless another pending or accepted delete still applies. Only an accepted delete clears the text and creates a committed tombstone. An add followed by a delete remains hidden during upload, acknowledgment, and replay. This protects future deletes; text already cleared by an older version cannot be reconstructed from local storage when no copy remains.

Deletions leave tombstones so a delayed offline addition cannot resurrect a deleted entry. For a live entry, the server's text replaces the optimistic local text with the same clip ID; unsent text remains in the outbox. The server retains its change log, including original text after deletion, to support indefinitely offline clients. Deletion removes entries from visible history; it is not secure erasure or a retention policy. Log pruning and compaction need an explicit offline-device policy before implementation.

## Verification

Run:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Tests use real cores over certificate-validated HTTPS/WSS and cover offline restart, deletion, lost acknowledgments after commit, concurrent replay and Ready gating, transient commit failures, permanent rejection followed by valid uploads, revocation and re-pairing, and retrying an old committed mutation under a replacement device token. A silent peer exercises heartbeat timeout, cancellation during socket waits and backoff, nonblocking drop, and restart. A duplicate-only replay peer verifies that thirty seconds without cursor progress times out even while frames keep arriving. Rejected-delete recovery is exercised through the real server. Unit tests cover interrupted migration with stale but valid JSON, preference-write failure, commit rollback, queued IDs and order, early and duplicate clipboard notifications, bounded tracking, rejected add/delete dependencies, invalid pairing data, and worker panic cleanup. Unix directory-permission tests are conditional on Unix.

Verified on Windows (`x86_64-pc-windows-msvc`, Rust 1.99.1): all 43 workspace tests passed, including the HTTPS/WSS integration tests. Formatting, Clippy with warnings denied, and the workspace release build with all targets/examples passed. `Cargo.lock` pins the resolved dependencies.

Linux, macOS, iOS, and Android builds remain unverified. The macOS attempt initially stopped at dependency resolution; no Apple SDK, Linux runtime, or Android NDK is available on this host. Mobile builds need their target standard libraries and C toolchains for SQLite and ring; iOS needs Xcode and Android needs the NDK. The desktop CI workflow runs formatting, Clippy, tests, and release builds on Linux, Windows, and macOS. CI results are not available yet. Keep UI work behind a successful Linux integration run and actual mobile builds.
