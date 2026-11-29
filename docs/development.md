# Development

The workspace has six crates: `airclip-protocol` (wire types and limits), `airclip-server`, `airclip-core` (the client library), `airclip-desktop`, `airclip-ios` (the C interface for the [iOS app](ios.md)), and `xtask` (packaging).

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

The Linux packages the desktop app needs are listed in [CI](../.github/workflows/ci.yml).

CI does not run on pushes or pull requests. Start it from the repository's Actions tab, or:

```sh
gh workflow run Rust --ref main
```

## macOS app

On a Mac, this builds `target/release/AirClip.app` for the Mac's own architecture:

```sh
cargo xtask bundle
```

The app is signed ad hoc, which is enough to run it on the Mac that built it. Set `MACOS_SIGN_IDENTITY` to sign with a Developer ID certificate instead.

To build a notarized disk image, `target/release/AirClip-<version>-<arch>.dmg`:

```sh
cargo xtask release
```

It needs `MACOS_SIGN_IDENTITY` (a Developer ID Application certificate's name, or its hash if the name is ambiguous) and an App Store Connect API key: `APPSTORE_API_KEY_BASE64` (the `.p8` file, base64-encoded), `APPSTORE_API_KEY_ID`, and `APPSTORE_API_ISSUER_ID`. Never commit these.

`cargo xtask` also reads them from a `.env` file at the repository root, which Git ignores. Write one `NAME=value` per line, without quotes. There, `APPSTORE_API_KEY_PATH` can give the full path to the `.p8` file in place of `APPSTORE_API_KEY_BASE64`. Variables already set in your shell win. With `MACOS_SIGN_IDENTITY` in `.env`, `bundle` signs with Developer ID too.

## Status

- On Windows (`x86_64-pc-windows-msvc`, Rust 1.99.1), these checks have passed with the tests run using `--test-threads=1`.
- [CI](../.github/workflows/ci.yml) passed on Linux, Windows, and macOS for commit `8796f99`; later changes have no completed CI run.
- The [iOS app](ios.md) has been built for devices and the simulator with Xcode 27, and run only on the simulator. It has no committed UI tests.
- Android builds are unverified. They need their target standard libraries and the NDK.

## Testing the iOS app

Debug builds read a private CA from `AIRCLIP_CA_FILE`, so the simulator can use a test server:

```sh
SIMCTL_CHILD_AIRCLIP_CA_FILE=/path/to/ca.pem xcrun simctl launch booted com.ims-productions.airclip
```

The CA is saved with the pairing, so later launches do not need the variable.

## Headless client

The example runs the real core without a UI. Give each client its own directory and pairing code. It reads the code from standard input, and an optional final filename supplies a private CA PEM.

```sh
cargo run -p airclip-core --example client -- ./client-a pair https://clipboard.example.com/
cargo run -p airclip-core --example client -- ./client-b pair https://clipboard.example.com/
printf 'one' | cargo run -p airclip-core --example client -- ./client-a capture
cargo run -p airclip-core --example client -- ./client-a sync
```

Press Enter once uploads have had time to finish, then run `sync` for client B. Other commands are `history`, `delete UUID`, `repair`, and `accept-stream`. A directory can be open in only one process at a time.
