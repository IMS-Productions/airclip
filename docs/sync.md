# Sync and storage

## Client files

- `history.sqlite`: history, deletion tombstones, the upload queue, the sync position, and the private pairing record, including the device token. A host that uses `Core::open_with_credential`, as the iOS app does, keeps the token itself.
- `state.json`: user preferences only. Edit it while the app is closed.

A local copy and its queued upload are saved together, as are an incoming change and the sync position. Databases from older versions are migrated on open, after which older versions cannot use them.

## Protocol

Each client holds one authenticated WebSocket. The server replays its change log from the client's position, sends `Ready`, then streams live changes. The client checks that sequence numbers have no gaps, and uploads one change at a time after `Ready`.

When a device pairs, the server sends `DevicePaired` with its name to every client connected at that moment. It is not part of the change log, so a client that is offline never hears of it.

Lost connections retry with exponential backoff. A revoked device, a replaced server database, or an invalid sync state stops retries.

## Consistency rules

- Every change keeps its ID across retries and re-pairing, so a retry is not applied twice.
- Delete wins over a late add.
- For a live entry, the server's text replaces the local text.
- A queued delete hides its entry. The text is cleared only once the server accepts it.
- A rejected upload stays queued until retried or discarded. A rejected add blocks later changes to that entry.
- A locked entry never takes plaintext back.

## Retention

The server never prunes its change log, so deletion is not secure erasure. Locking is the only operation that rewrites logged text.
