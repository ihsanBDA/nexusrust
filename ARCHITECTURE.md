# NexusRust — architecture and plan

A lean, private, cross-platform desktop browser in Rust. No telemetry, no
bundled services, no bloat. Phase 0 (this tree) fixes the workspace, the trait
boundaries between crates and the test strategy before any engine code is
written.

## 1. Locked decisions

| Decision | Choice | Why |
| --- | --- | --- |
| Web engine | `wry` over WebKitGTK (Linux), WebView2 (Windows), WKWebView (macOS) | Real web compatibility today: HTML5, CSS3, WebGL, WASM, media. Small distribution size. A pure-Rust engine is not yet able to render the modern web, and `CEF` alone is >150 MB with many helper processes, which conflicts with the RAM and cold-start targets. |
| Engine boundary | `nexus-engine::WebViewBackend` trait, no engine types in UI or core | A future Servo/Blitz backend is a second implementation, not a rewrite. |
| Chrome UI | `egui` + `wgpu` + `winit` | GPU accelerated, mature, one dependency stack for all three platforms. |
| Webview placement | `wry` child views positioned inside the `winit` window content area | The chrome is drawn by `egui`; pages are real platform views. |
| Persistence | `redb` for history, bookmarks and sessions | Pure Rust, one file, no C toolchain, fast point reads. |
| Vault crypto | Argon2id + ChaCha20-Poly1305 | Standard, memory-hard KDF; no proprietary store. |

Phase 0 adds no engine dependency yet: `cargo check` stays fast and the traits
are proven by unit tests first. Each heavy dependency lands in the phase that
implements it.

## 2. Workspace

```text
crates/
  nexus-core      ids, event bus, config, profiles, tab state machine
  nexus-net       http client, interceptor, adblock, proxy, rate limit, downloads
  nexus-storage   history, bookmarks, sessions, encrypted vault
  nexus-privacy   containers, partitions, cookie scoping, fingerprints
  nexus-engine    WebViewBackend, user scripts, reader mode, IPC
  nexus-ui        split layout, omnibox, shell actions, PiP state
  nexus-ext       WASM plugin runtime, WebExtension adapter
  nexus-cli       entrypoint + diagnostics (binary: nexus)
```

Dependency direction is one-way and acyclic:

```text
cli -> ui, engine, net, storage, privacy, ext
ui  -> core, engine
engine, net, storage, privacy, ext -> core
core -> (serde, toml, url)
```

`core` never depends on a workspace crate. No crate depends on `cli`.

## 3. Trait boundaries

Each boundary exists so the layer above can be tested without the layer below,
and so an implementation can be swapped (engine, storage backend, filter
engine) without touching callers.

| Crate | Trait | Responsibility | Implemented in |
| --- | --- | --- | --- |
| core | `EventListener` / `EventBus` | one-way fan-out of `BrowserEvent` | Phase 0 (concrete bus) |
| core | `Clock` | monotonic time for tab sleeping | Phase 0 (system clock) |
| core | `ConfigStore` | load/validate/save TOML | Phase 1 |
| core | `ProfileStore` | profile CRUD | Phase 2 |
| engine | `WebViewBackend` | navigation, zoom, find, suspend, screenshot | Phase 1 (`wry`) |
| engine | `WebViewFactory` | create one view per tab | Phase 1 |
| engine | `WebViewHost` | engine -> browser callbacks (load, title, popup, download, media) | Phase 1 |
| engine | `ReaderExtractor` | page HTML -> clean article | Phase 3 |
| engine | `ScriptProvider` | user scripts per URL | Phase 1 |
| engine | `IpcBridge` | page <-> chrome messages | Phase 3 |
| net | `HttpClient` | HTTP/2, HTTP/3, rustls, proxy | Phase 2 |
| net | `FilterEngine` | ad/tracker matching (`adblock-rust`) | Phase 2 |
| net | `ProxyRouter` | per-container / private / global proxy | Phase 2 |
| net | `RateLimiter` | bandwidth token bucket | Phase 3 |
| net | `DownloadManager` | segmented, resumable, verified downloads | Phase 3 |
| storage | `HistoryStore` | searchable visit log | Phase 2 |
| storage | `BookmarkStore` | hierarchical bookmarks + tags | Phase 1 |
| storage | `SessionStore` | single saved session | Phase 1 |
| storage | `PasswordVault` | locked-by-default credential vault | Phase 2 |
| privacy | `ContainerStore` | multi-account containers | Phase 2 |
| privacy | `PartitionManager` | partition lifecycle | Phase 2 |
| privacy | `FingerprintPolicy` | per-container fingerprint identity | Phase 3 |
| ui | `ActionSink` | chrome -> controller intents | Phase 1 |
| ext | `PluginRuntime` | sandboxed WASM plugin calls | Phase 4 |
| ext | `WebExtensionAdapter` | WebExtension manifest translation | Phase 4 |

Rules that hold at every boundary:

- Errors are typed enums per crate. No `unwrap`, no `expect`, no silent
  fallback in library code. A failure the UI can surface is a variant, not a
  log line.
- An unsupported capability is reported (`EngineError::Unsupported`,
  `NetError::ProxyUnavailable`), never emulated with a no-op.
- Trust boundaries validate: config ranges, container names, URL schemes,
  plugin ids, manifest hashes, playback rates, pane counts.

## 4. Behaviour already enforced by tests

Phase 0 ships 108 unit assertions. The ones that encode a product rule:

- `partition_key`: two containers or two profiles never share a partition; a
  private partition can never collide with a persistent one.
- `TabManager`: closing the active tab activates its neighbour; the active tab
  is never a suspend candidate; pinned and audible tabs are not suspended;
  hostless tabs do not merge into one island.
- `CookiePolicy`: third-party cookies are partitioned by top-level site, or
  dropped when the policy says so.
- `HttpsOnly`: `http:` is upgraded, default port 80 is dropped, `javascript:`
  is blocked, internal schemes are allowed.
- `TokenBucket`: a burst is immediate, over-capacity reports the wait, rate 0
  means unlimited.
- `LiteModePolicy`: text-only keeps documents, CSS and first-party scripts and
  drops images, media, fonts and third-party scripts.
- `parse_omnibox`: precedence is command, calculator, URL, search; `2.5` is a
  search, not an IPv4 address.
- `SplitLayout`: 2 to 4 panes, panes tile the area exactly, a divider cannot
  collapse a pane below 10 %.
- `PluginManifest`: ids are lowercase, versions are `major.minor.patch`, an
  all-zero SHA-256 is refused, permissions are deduplicated.
- `SecretString`: `Debug` is redacted, memory is zeroed on drop.

## 5. Phases and acceptance criteria

### Phase 0 — spec, workspace, contracts (this tree)

Done when: `cargo fmt --check`, `cargo clippy --workspace --all-targets -D
warnings`, `cargo test --workspace` pass; the CLI diagnostics cases pass; no
`unsafe`, no `todo!`.

Status: all green. Three spec cases pass; they wait for the user's `spec
approve` before they count.

### Phase 1 — MVP shell

- `wry` backend implementing `WebViewBackend` for one window.
- `egui` chrome: omnibox with suggestions, back/forward/reload/stop, horizontal
  and vertical tab strip, two-pane split view, find-in-page.
- `redb` session store; start restores the last session.
- `nexus` opens the window; `nexus --no-window` stays headless for tests.

Acceptance: cold start < 500 ms (p95 over 100 runs), idle RSS < 150 MB with one
tab, tab switch < 50 ms, omnibox keypress to suggestion < 16 ms p95.

Status: built and smoke-tested on Linux. `wry` views are hosted through
`eframe` 0.38 embedded views: `App::ui` reserves a rect per pane,
`App::output_hook` moves the platform view to it. One `WebViewContext` per
partition, so two containers cannot share cookies even though the code path is
already there. Verified under Xvfb with software Vulkan: the page renders and
runs JavaScript inside the shell, the omnibox navigates, the title reaches the
tab strip, split view shows two live pages, vertical tabs reflow both, and a
hard kill of the process leaves a session that restores on the next start.

Honest limits of this phase, none of them silent:

- **A focused page owns the keyboard.** `Ctrl+T` and friends are read from the
  egui context, so while the WebKit view has focus the browser shortcuts do not
  fire. Capturing them needs an accelerator layer on the GTK side; that work is
  Phase 2, and until then the toolbar buttons are the reliable path.
- **One view per opened tab, no sleeping yet.** Every tab that has been shown
  keeps its process alive, so idle RAM grows with the tab count. Tab sleeping
  and the memory gate are Phase 3; the `< 150 MB` idle target above is not met
  yet and is not claimed.
- **The shell owns the GTK main loop.** `wry` on Linux needs GTK initialised and
  pumped, and `eframe` does not pump it. The shell calls `gtk::init`, drains
  `gtk::main_iteration_do` each frame and asks for a fast repaint while a page
  loads. GTK's frame-clock warnings under Xvfb are cosmetic; they do not appear
  with a real display server.
- **Session is written eagerly.** It is saved on tab change, on page load
  completion and on exit, so a crash costs at most the current page rather than
  the whole window. That is a small redb write per event; if it shows up in a
  profile, debounce it.
- **Toolbar labels are ASCII** because the bundled egui fonts have no glyphs for
  the icon characters that were tried first. An icon font arrives with the
  restyle.

### Phase 2 — network, adblock, containers, storage

- `hyper` + `rustls` client; HTTP/2, HTTP/3 via `quinn` where offered.
- `adblock-rust` behind `FilterEngine`; EasyList + EasyPrivacy + uBlock lists.
- Request paths: direct engine interception where the platform supports it,
  otherwise a loopback filtering proxy. `EngineCapabilities::request_interception`
  decides; the UI shows which mode is active.
- Multi-account containers wired to partitions; HTTPS-only on by default.
- History full-text search, bookmark tree with tags, encrypted vault.

Status (in progress): the filter engine (`adblock-rust` behind `FilterEngine`),
the loopback filtering proxy and the starter list are built and wired into the
shell. Verified on Linux: a page carrying a `doubleclick.net` image loads
through the proxy, the image request is refused before any upstream connection,
and the status bar reports `proxy filter · 49 rules · 1 blocked`. Lists in
`<profile>/filters/*.txt` are loaded next to the starter list, so EasyList drops
in unchanged. Also built: HTTPS-only (a 307 upgrade in the proxy, an upgrade before the view
sees a typed URL, loopback exempt) and multi-account containers with a
JSON-backed store, a container switcher in the toolbar, container-coloured tab
labels and one partition per container. Verified by hand: a page sets
`marker=default` in the default container, and the same page in a second
container reads an empty cookie jar.

Still missing from this phase: engine-level interception on Windows/macOS,
history/bookmark/vault storage, and fingerprint-protection wiring.

What proxy-level filtering can and cannot do is stated where it matters: HTTPS
requests arrive as a CONNECT tunnel, so only the host is matched there. A rule
that needs the path cannot fire over TLS, and the browser does not MITM to make
it possible.

Acceptance: a page with a known ad/tracker set issues zero requests to blocked
hosts (proxy log); two containers stay logged in as two accounts on one site;
history search returns in < 20 ms for 100k rows; vault refuses every operation
while locked.

### Phase 3 — efficiency, reader, media

- Sleeping tabs: suspend drops the platform view and keeps tab state; wake
  re-creates and restores. Timer from `Clock`, policy from `TabManager`.
- Resource limiter: RAM ceiling, CPU thread cap, bandwidth ceiling.
- Segmented download manager with resume and SHA-256.
- Reader mode + typography, force dark, PiP window, lite mode, screenshot.

Acceptance: 10 background tabs after 15 idle minutes release their views and
per-tab RSS falls under 30 MB each; download of a 1 GB file over a localhost
server completes with 4 segments at >= 1.8x the single-connection rate and
resumes after a killed connection; reader extraction on a fixture corpus keeps
the article text and drops ads.

Status: built. Sleeping tabs drop the view and re-create it from the stored URL
(verified with `idle_minutes = 1`); the sleeper also fires early when the process
RSS passes `limits.ram_mb`, which is the enforceable half of the resource
limiter. Downloads: one worker, ranges appended to `<file>.part`, resume from the
recorded offset, SHA-256 verified before the rename, bandwidth ceiling honoured
through the token bucket, and a server that ignores the range is handled by
restarting instead of corrupting. Verified end to end from the shell: a 1 MiB
attachment landed in `<profile>/Downloads` with the expected digest.

Reader mode, picture-in-picture and lite mode are page-side scripts with the
typography, rate clamping and window placement owned by Rust and tested.

Deviations, recorded rather than hidden:

- **No screenshot or PDF surface.** `wry` exposes no capture call on any
  platform, and reaching `WKWebView.takeSnapshot` or WebView2 `CapturePreview`
  needs `unsafe` object bindings the workspace forbids. The contract stays; the
  implementation waits for a safe binding.
- **CPU limiting is a thread cap, not a scheduler.** The browser never spawns
  more worker threads than `limits.cpu_threads`; it does not throttle the
  engine's own processes, which no cross-platform API offers.
- **Memory pressure is measured on Linux and macOS only.** Windows has no cheap
  std-only RSS read; the timer still applies there.

### Phase 4 — extensions, verification

- `wasmtime` plugin runtime, permissions enforced by host functions.
- WebExtension manifest adapter with explicit rejection of unsupported keys.
- Benchmark and gate run: `cargo bench` for hot paths, the app harness for
  startup and RSS (`sysinfo`), report per platform.

Acceptance: an unprivileged plugin cannot read the filesystem or open a socket;
a translated WebExtension that uses an unsupported API is reported, not
silently degraded; all benchmark gates in section 6 pass on Linux, macOS and
Windows.

Status: the plugin runtime is built on `wasmi` instead of `wasmtime`. `wasmtime`
needs a C toolchain and roughly a gigabyte of build artefacts for a sandbox the
browser does not yet stress; `wasmi` is pure Rust and keeps a clean macOS and
Windows build working. The sandbox is stronger than the plan asked for: the
linker is empty, so a module that imports *anything* fails to load, which is what
the acceptance line about filesystem and sockets means in practice. Five tests
cover the ABI round trip, the digest check, an import refusal, unload and hook
ordinals.

Deviations: the WebExtension adapter is still contract-only (the manifest
translation is not implemented), and `cargo bench` is replaced by
`scripts/bench.sh`, which measures the numbers in section 6 from outside the
process. Crypto `ring`-backed provider, no HTTP/3: unchanged from Phase 2.

Measured on 2026-12-16, release build:

| Where | Cold start to first request | App RSS | Engine processes |
| --- | --- | --- | --- |
| Linux, Xvfb, software Vulkan (llvmpipe) | 650 ms | 226 MB | 243 MB WebKit web + 62 MB network |
| macOS arm64, WKWebView | not measured (needs a display) | 61 MB | out-of-process, not attributable from `ps` |
| Windows 11, WebView2 | not measured (no interactive session) | n/a | n/a |

Windows status: `cargo build --release` green (9m48s cold, VS 18 Build Tools,
rust 1.100.1), `cargo test --workspace` green with the same 199 assertions as
Linux, `nexus --no-window` reports `filters: 1 lists, 49 rules`, and `doctor`
reports `target: x86_64-windows`, `engine: WebView2`. The window does **not**
open over SSH: the session has no interactive desktop, so wgpu fails with
`In Surface::configure: Invalid surface`. Setting `WGPU_ADAPTER_NAME` to the WARP
adapter does not change it, which is what a missing desktop looks like rather
than a missing GPU. GUI on Windows therefore stays unverified until it is run in
a logged-in session; the headless surface is verified.

Gotcha worth writing down: `tar -x` restores original mtimes, so a source sync
followed by `cargo build` quietly reuses stale artefacts. Touch the tree after
extracting, or `cargo clean -p <crate>`.

Retest closeout (2026-12-16): the macOS GUI brief finished with 30 pass and
the one remaining "fail" (M3, `tabs restored` on an old profile) re-verified
against a fresh profile (`tabs restored: 0`). The Windows GUI brief passed after
three rounds; the fixes it forced are the https/i18n set, the WebView2 init
stylesheet timing (`style_script` and the lite-mode script now wait for
DOMContentLoaded when no element exists yet), the omnibox Enter focus ordering,
and Cancel no longer deleting a finished download. Test suites: Linux 205,
macOS 206 (one macOS-only test), Windows 205. On Windows the WebView2 child
window keeps OS keyboard focus, so an automation harness has to focus the host
window before clicking or typing; a person clicking the window does the same
thing by activating it.

The honest conclusion: on this VM the two headline gates are **not met**. Cold
start is 650 ms against a 500 ms gate and the Linux process tree is ~519 MB
against a 150 MB idle gate; both numbers come from a software rasteriser with no
GPU, which is the one environment where a WebKit + wgpu stack cannot hit those
figures. On macOS the app process is 61 MB because WKWebView keeps the page in
its own process. What the numbers need before they can be called a verdict is a
run on hardware-accelerated Linux and on Windows; until then the gates are
reported as unverified, not as passed.

Functional follow-up after the retest closeout: browser shortcuts are now
captured inside the page (`keydown`, capture phase) and sent to the host through
the wry IPC bridge (`window.ipc.postMessage`), so Ctrl+T/W/L/F/R, Ctrl+Shift+R,
Ctrl+Tab, F5 and Alt+Left/Right work while the WebView has focus on all three
platforms (an in-page `keydown` is ignored when egui already consumed the key,
so the two paths do not double-fire). Also landed: `:private` and a Private tab
button in the container panel; an arithmetic evaluator for the omnibox
(`2+2*10` shows `22`, no `eval`, tested parser); `:clear` (history + session,
bookmarks/vault/containers kept), `:containers`, `:limits`, `:extensions`,
`:settings`; downloads now run one thread per range segment (true parallel
ranges), persist their plan in `<profile>/downloads.json` after every chunk, and
come back as Paused after a browser restart with a resume from the recorded
offsets.

UI redesign v1 landed (see `docs/design/UI-REDESIGN.md` for what landed and
what did not): token-driven dark/light chrome with an optional accent,
vector-drawn icons, redesigned tab strip, omnibox pill with security icon and
keyboard suggestions, restyled panels with empty states and a download progress
bar, split chooser, transient status notes and a filter pill. New config keys:
`appearance.theme` (`dark`/`light`) and `appearance.accent` (`#rrggbb`).

Proxy routing landed: `ProxyRouterTable` maps a scope (container, private) to
a `ProxyMode` with per-container overrides and an optional private-tab mode.
The shell builds it from `privacy.proxy` and each container's `proxy`; a view
whose route is HTTP or SOCKS5 is created with that proxy via `ViewSpec.proxy`
(`ViewProxy::Http` / `ViewProxy::Socks5`), and `ProxyMode::Tor` points at
`127.0.0.1:9050` (system Tor; no embedded `arti`). An external proxy cannot be
chained behind the loopback filter proxy, so such tabs show
`external proxy · filter off` in the status bar, and the browser's own HTTP
client (downloads, favicons) still refuses non-direct proxy modes. Config
validation requires `host:port` for HTTP/SOCKS5 proxy URLs. Animations follow
`appearance.reduce_motion`.

## 6. Benchmark gates

Measured by a harness in `nexus-cli` (Phase 1), not by feel. Linux uses
`/proc/self/status` for RSS, Windows `GetProcessMemoryInfo`, macOS
`task_info`; `sysinfo` wraps the three.

| Metric | Gate | Method |
| --- | --- | --- |
| Cold start to omnibox focus | < 500 ms p95 | 100 launches, monotonic clock from `main` to first focused frame |
| Idle RSS, 1 tab | < 150 MB | 60 s after load, process tree total |
| Incremental RSS per extra active tab | < 30 MB | 10 tabs, second tab onwards |
| Tab switch | < 50 ms p95 | 200 switches with views resident |
| Omnibox keypress to painted suggestion | < 16 ms p95 | 500 keystrokes |
| Filter decision | < 100 us | 100k requests against full lists |
| Resume after kill | < 2 s | kill connection mid-download |
| Memory after 10 sleeping tabs | < 400 MB total | 15 idle minutes |

A regression over a gate blocks a release; it does not "pass with a note".

## 7. Risks and honest limits

- **Request interception on Linux.** `wry`/WebKitGTK has no cross-platform
  request-interception hook. On Linux the filter runs in the loopback proxy,
  which means a page can bypass it only if it leaves through another path; the
  proxy is the only path the engine is configured with. On Windows and macOS,
  engine-level interception is used where available. This is a real
  architectural cost and is why `EngineCapabilities` exists.
- **Site isolation on Linux.** WebKitGTK's process model is not identical to
  Chromium's site isolation. The per-container partition is enforced by the
  browser, not by the engine. Phase 1 verifies what the platform gives and the
  report states it per platform instead of claiming parity.
- **Suspend means reload.** Dropping a view frees memory fully, but restoring a
  suspended tab re-parses the page. That is the trade Chromium and Edge also
  make for discarded tabs.
- **Cold start on Linux** includes GTK/WebKit initialisation. If the first
  measurement exceeds 500 ms, the fix is a lazy webview (create the engine after
  the chrome paints) rather than relaxing the gate.
- **BSD socket inheritance.** macOS inherits `O_NONBLOCK` from a non-blocking
  listener, so every accepted connection is non-blocking unless it is reset.
  That silently broke the filtering proxy on macOS while every Linux test
  passed. Any future socket code must set the mode explicitly on accept, and the
  macOS test run is not optional.
- **`wry` API churn.** `wry`, `winit`, `egui` and `wgpu` move; versions are
  pinned in `Cargo.toml` and upgraded deliberately, one crate at a time, with
  the Phase 1 acceptance suite re-run.

## 8. Dependency policy

- Workspace-pinned versions only; no crate declares its own.
- No dependency for a few lines: `bare_host`, FNV-1a, the glob matcher and the
  token bucket are in-tree.
- Every heavy dependency is named in the phase that needs it, with the reason
  in the pull request. Nothing heavy is in Phase 0 on purpose.
- `unsafe_code = "forbid"` at workspace level. The `nexus-cli` package
  overrides it to `deny` because `GetProcessMemoryInfo` has no safe binding.
  That call lives in a single function with a `// SAFETY:` comment
  (`crates/nexus-cli/src/memory.rs::windows_rss_mb`); everything else is safe
  Rust. If a second unsafe site appears, split it into its own crate instead
  of widening this.

## 9. Open decisions

- Default search engine (privacy-respecting, no telemetry): DuckDuckGo, Brave
  Search or Startpage.
- Tor via embedded `arti` or the system Tor SOCKS port. `arti` is one less
  external dependency for the user and more code for us.
- PDF rendering: `pdfium` bindings (C build) vs a Rust renderer. Both need a
  licence review before Phase 3.
- Reader extraction: in-tree scorer vs a maintained Rust readability port.
- WebExtension scope: which APIs are worth translating. Anything not
  translated must be reported as unsupported, per the Phase 4 acceptance rule.
