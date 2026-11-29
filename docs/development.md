# Development

The workspace has four crates: `airclip-protocol` (wire types and limits), `airclip-server`, `airclip-core` (the client library), and `airclip-desktop`.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

CI does not run on pushes or pull requests. Start it from the repository's Actions tab, or:

```sh
gh workflow run Rust --ref main
```

## Status

- On Windows (`x86_64-pc-windows-msvc`, Rust 1.99.1), these checks have passed with the tests run using `--test-threads=1`.
- [CI](../.github/workflows/ci.yml) passed on Linux, Windows, and macOS for commit `2f01635`; later changes have no completed CI run.
- iOS and Android builds are unverified. They need their target standard libraries and C toolchains (Xcode or the NDK).

## Headless client

The example runs the real core without a UI. Give each client its own directory and pairing code. It reads the code from standard input, and an optional final filename supplies a private CA PEM.

```sh
cargo run -p airclip-core --example client -- ./client-a pair https://clipboard.example.com/
cargo run -p airclip-core --example client -- ./client-b pair https://clipboard.example.com/
printf 'one' | cargo run -p airclip-core --example client -- ./client-a capture
cargo run -p airclip-core --example client -- ./client-a sync
```

Press Enter once uploads have had time to finish, then run `sync` for client B. Other commands are `history`, `delete UUID`, `repair`, and `accept-stream`. A directory can be open in only one process at a time.
