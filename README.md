# NexusRust

A lean, private, cross-platform desktop browser in Rust. Target: cold start
under 500 ms, under 150 MB idle RAM, zero telemetry, per-container isolation.

Phase 0 fixed the workspace, the crate boundaries and the test strategy.
Phase 1 adds the window: an `egui` shell around one real `wry` view per visible
pane, with `redb` session restore. The network stack, ad blocking, containers
and the remaining features arrive phase by phase; see
[ARCHITECTURE.md](ARCHITECTURE.md).

## Status

- Workspace: 8 crates. Phase 0 contracts, Phase 1 window shell.
- Window: tab strip (horizontal or vertical), omnibox with suggestions,
  back/forward/reload/stop, find-in-page, force dark, two-pane split view,
  session restore.
- Network: `adblock-rust` filter engine, loopback filtering proxy (WebKitGTK has
  no request hook), HTTPS-only, starter list plus `<profile>/filters/*.txt`.
- Privacy: multi-account containers, one storage partition each; the toolbar
  switcher colours the tabs by container. Per-container fingerprint noise on
  canvas, audio, WebGL strings, core count and timezone.
- Storage: `redb` history (`:history`), bookmarks (Ctrl+D, `:bookmarks`), and an
  encrypted password vault (`:vault`) with Argon2id + XChaCha20-Poly1305.
- Verification: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Spec cases for the CLI diagnostics surface pass; they need the approval step
  below before `spec check` calls the app done.

## Build and test

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p nexus-cli -- limits
cargo run -p nexus-cli -- doctor
cargo run -p nexus-cli -- config
cargo run -p nexus-cli                       # opens the window
cargo run -p nexus-cli -- --no-window        # CI startup check, no window
```

Linux needs the WebKitGTK 4.1 development headers to build the window:

```sh
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev
```

`cargo build -p nexus-cli --no-default-features` builds the diagnostics
surface against no GUI toolkit.

Approve the behavioural cases (the user's step, not the agent's):

```sh
rust-anything spec approve crates/nexus-cli
rust-anything spec check crates/nexus-cli
```

## Layout

```text
crates/nexus-core      ids, events, config, profiles, tab state machine
crates/nexus-net       http, interception, adblock, proxy, rate limit, downloads
crates/nexus-storage   history, bookmarks, sessions, encrypted vault
crates/nexus-privacy   containers, partitions, cookies, fingerprints
crates/nexus-engine    WebViewBackend, scripts, reader mode, IPC
crates/nexus-ui        split layout, omnibox, shell actions, PiP
crates/nexus-ext       WASM plugins, WebExtension adapter
crates/nexus-cli       entrypoint and diagnostics
```
