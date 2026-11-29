# Embedding the core

`airclip-core` has a blocking API and exposes no Tokio types.

## Open and sync

1. Call `pair`, then `Core::open(path, Some(pairing))`. Reopen later with `None`. A host with its own secret storage keeps the pairing there and calls `Core::open_with_credential` every time instead, which never writes the token to disk.
2. Choose `path`: `application_directory()` on Windows and macOS (`AIRCLIP_DATA_DIR` overrides it), a private data directory on Linux, a directory in the app sandbox on mobile.
3. Call `start_sync()`. `request_stop()` or dropping the handle stops it without waiting. `shutdown()` waits, so call it off the UI thread.

## Entries

- `capture(text)`, `history()`, `delete(id)`, `rename(id, name)`
- `lock_entry(id, password)` and `unlock_text(id, password)` are slow; call them off the UI thread.
- `copy_to(id, writer)` copies an unlocked entry. For a locked one, use `unlock_text` and then `copy_text`.

## Recovery

Stop the sync handle first, then restart sync afterwards.

- `Unauthorized`: call `repair(code, device_name)`. History and queued work are kept. With `open_with_credential`, pair again and reopen with the new pairing.
- `StreamChanged` (the server database was replaced): call `accept_new_stream()`. History and queued work are kept.
- Rejected uploads: `rejections()` lists them; use `retry_rejected(id)` or `discard_rejected(id)`. Discarding an add can move its text to a new local-only ID, which is returned.

## Clipboard adapter rules

You supply the clipboard adapter. Sync never writes the clipboard.

- Serialize writes and observations, and deliver older observations before a restore.
- Hold notifications that arrive during a write, and pass them to `observe(text, event)` after `copy_to()` returns.
- Keep an observation until the core accepts it.
- Revisions must increase for the life of the process. A revision takes precedence over a marker.
- Without revisions, pass the `ClipboardWrite` marker only for AirClip's own writes. Without either, the adapter must recognize its own write events.
- Identical text is never treated as AirClip's own write.
