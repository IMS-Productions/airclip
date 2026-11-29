# Server

## Deploy

[`deploy/airclip.service`](../deploy/airclip.service) runs the Linux binary as an `airclip` system user with a private state directory. Create that user, install the binary and unit, and install a TLS proxy ([example Caddyfile](../deploy/Caddyfile)).

The server refuses to listen on anything but loopback. Keep the backend port private, and turn off proxy logging of request bodies and authorization headers. Clients require HTTPS, validate certificates, and do not follow redirects.

## Devices

Run these as the service user, against the same database as the daemon. Without `--database`, the file is `airclip.sqlite` in the current directory.

```sh
airclip-server --database /var/lib/airclip/history.sqlite pairing-code
airclip-server --database /var/lib/airclip/history.sqlite devices
airclip-server --database /var/lib/airclip/history.sqlite revoke DEVICE_UUID
```

`pairing-code` prints a secret that works once and expires after ten minutes. Revoking a device also cuts off its live connection.

## Master password

The server stores an Argon2id hash. It handles one password operation at a time and delays failed sign-ins by one second. Admin sessions last 15 minutes, are lost on restart, and cannot sync.

There is no command to change or reset the password. Deleting the row in the `admin` table returns the server to the unconfigured state.

## HTTP endpoints

| Request | Purpose |
| --- | --- |
| `GET /setup` | Report whether a master password exists |
| `POST /admin/password` | Create the first master password and open an admin session |
| `POST /admin/session` | Open an admin session with the master password |
| `POST /admin/pairing-code` | With the admin bearer token, issue a single-use 6-digit code valid for 120 seconds. Five wrong 6-digit guesses at `/pair` cancel all outstanding 6-digit codes |
| `POST /pair` | Redeem a pairing code. HTTP 400 means a bad code or device name; 503 means the server failed, with the cause on stderr |
| `GET /sync` | Authenticated WebSocket for sync |

## Upgrades and backups

**Upgrade the server before the clients, then upgrade every client.** An older server drops the connection on a rename or lock, and an older client cannot decode them and stops syncing. A client too old to know `DevicePaired` reconnects when it receives one.

Back up with SQLite's backup facilities, or stop all clients and the server before copying the database and WAL files.

Clients stop syncing if the database at the same URL is replaced. A database restored from its own backup is only detected if its log is shorter than what a client has already seen.
