# embedded-tls, patched

The TLS 1.3 client the root coordinator reaches its MQTT broker with: [embedded-tls](https://github.com/drogue-iot/embedded-tls) 0.19.0 as published on crates.io (Apache-2.0, see `LICENSE`), with two lines changed (heatbus, 17.12.2026). Both panicked on what the other side sends, and a panic stops the coordinator's network core:

- an encrypted record that holds nothing, or nothing but padding, which anyone answering in the broker's place can send before the client has seen a certificate (`src/connection.rs`);
- a handshake message other than a session ticket after the handshake, even one in the clear (`src/common/decrypted_read_handler.rs`).

Each now ends the connection with an error. `heatbus.patch` is the whole difference from the published `src/`; `Cargo.toml` is the published one less its dev-dependencies, with the warnings about unused code off. `crates/tls/tests/broker.rs` tests both against the copy.

Both workspaces take it in place of the published crate through `[patch.crates-io]`. It is not a workspace member, so our lints and formatting leave it alone. Drop it once a release has both fixes: delete this directory and the two `[patch.crates-io]` entries, and `cargo test -p heatbus-tls` says whether they hold.
