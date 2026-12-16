# Test brief — macOS agent

You are testing **NexusRust**, a desktop browser in Rust, on this Mac.
Report results back exactly in the format at the bottom. Do not fix code, do not
change the source tree, do not commit anything.

## Environment

- Source: `~/NexusRust` (release build already present).
- Binary: `~/NexusRust/target/release/nexus` (arm64, ~22 MB).
- Toolchain: rust 1.100.1 in `~/.cargo/bin`; Command Line Tools installed.
- Profile created by the app: `~/.local/share/nexus`
- Engine: WKWebView, out-of-process (the page lives in a separate WebKit
  process; `nexus` itself sits around 60 MB).
- **The window must be launched from a local Terminal session (Aqua).** A
  process started over SSH may run but cannot show a window. If you are on SSH
  only, run the CLI checks and mark the GUI checks `BLOCKED`.
- **Local Network permission (macOS 15+).** The browser now sends every request
  through its in-process filtering proxy, and its downloader dials the origin
  itself. Both count as local-network access when the target is a LAN address
  like `192.168.18.100`. macOS asks once; allow it for your terminal app under
  System Settings → Privacy & Security → Local Network. Without it, LAN pages
  and downloads fail with a connect error while loopback and internet work.
- Test origin (Linux host on the LAN): `http://192.168.18.100:18080` and
  `http://192.168.18.100:18082` (Tailscale fallback: `http://100.67.24.122:...`).
  Check `curl -sI http://192.168.18.100:18080/index.html` first. If it does not
  answer, report `BLOCKED: origin unreachable`.

Pages on the origin:

| Path | What it is for |
| --- | --- |
| `/index.html` | basic render + JS |
| `/page2.html` | second page for split/back |
| `/page3.html` | contains an image from `ads.doubleclick.net` (ad filter) |
| `/article.html` | long article (reader mode) |
| `/login.html` | login form (autofill) |
| `/cookies.html?set=default` | sets a cookie (container isolation) |
| `/fp.html` | prints cores, timezone, WebGL strings, canvas hash |
| `/video.html` | playing video (picture-in-picture) |
| `:18082/blob.bin` | 1 MiB attachment, byte ranges enabled |

Expected digest of the downloaded file:
`631b84027d6b9e52b539c4e8373622d23032dfadc64d60af87339c9037e4f769`

## Where to put evidence

Create `~/NexusRust/test-evidence/` and save screenshots and logs there.
Screenshots need Screen Recording permission for the terminal app; if
`screencapture` refuses, say so and mark visual checks `BLOCKED`.

```sh
mkdir -p ~/NexusRust/test-evidence
screencapture -x ~/NexusRust/test-evidence/step3.png
```

## Phase A — CLI checks (no window needed)

| ID | Check | Command | Pass looks like |
| --- | --- | --- | --- |
| M1 | toolchain | `cargo --version` | `cargo 1.100.1` or newer |
| M2 | workspace tests | `cd ~/NexusRust && cargo test --workspace` | every suite `ok`, 0 failed, 199 passed in total |
| M3 | headless start | `./target/release/nexus --no-window` | `config: ok`, `tabs restored: 0`, `filters: 1 lists, 49 rules` |
| M4 | diagnostics | `./target/release/nexus doctor` | `target: aarch64-macos`, `engine: WKWebView`, `request interception: loopback proxy` |
| M5 | profile created | `ls ~/.local/share/nexus/session.redb` | file exists |
| M6 | arm64 binary | `file target/release/nexus` | `Mach-O 64-bit executable arm64` |

## Phase B — GUI checks (local Terminal session)

Start: `cd ~/NexusRust && ./target/release/nexus --url http://192.168.18.100:18080/index.html`

| ID | Check | Action | Pass looks like |
| --- | --- | --- | --- |
| M7 | window opens | launch | window appears, page renders, tab title `NexusRust smoke page (JS ran)` |
| M8 | status bar | look bottom right | `proxy filter · 49 rules · N blocked` and `WKWebView` |
| M9 | title bar | look at the top edge | traffic lights do not overlap the tab strip text |
| M10 | omnibox | click the address bar, type `192.168.18.100:18080/page2.html`, Enter | page 2 renders, back button enabled |
| M11 | tabs | click `+` in the strip, then the `x` on the new tab | strip stays one row, close returns to the previous tab |
| M12 | split view | click `Split` | two live pages side by side |
| M13 | vertical tabs | click `Tabs` | tab strip moves left, both panes reflow |
| M14 | find | click `Find` (the menu shortcut is not reliable while the page holds focus), type `smoke` | match count appears |
| M15 | history | `:history` | visits listed, only http(s), no `about:blank` |
| M16 | bookmark | `Ctrl+D`, and if nothing appears use the result of `:bookmarks` as the failure evidence | entry listed with title and URL |
| M17 | container isolation | open `/cookies.html?set=default`, then container button → `New container`, open `/cookies.html` there | first tab `cookie: marker=default`, second `cookie: (empty)` |
| M18 | fingerprint | open `/fp.html` in two containers | cores / timezone / WebGL strings / canvas hash differ |
| M19 | ad filter | open `/page3.html` | status bar `1 blocked`, ad image slot empty |
| M20 | HTTPS-only | type `http://example.com` | address becomes `https://example.com` |
| M21 | download | open `http://192.168.18.100:18082/blob.bin` | file appears in `~/.local/share/nexus/Downloads/blob.bin`, 1048576 bytes, `shasum -a 256` matches the digest above |
| M22 | download pause/resume | download again, `Pause` then `Resume` | file completes, digest still matches |
| M23 | vault | `:vault`, set a master password, `Save this page`, reload `/login.html` | login saved; form fills when the vault is open; `vault.json` contains no plaintext user or password |
| M24 | session restore | kill the process, relaunch with no URL | previous tabs come back |
| M25 | sleeping tabs | write `~/NexusRust/sleep.toml` (below), run with `--config ~/NexusRust/sleep.toml`, open two tabs, idle 80 s | background tab label gets a `- ` prefix |
| M26 | reader mode | open `/article.html`, run `:reader` | serif column, nav and sidebar gone, heading appears once |
| M27 | picture-in-picture | open `/video.html`, press play, run `:pip` | the native PiP window appears, or the status bar says unsupported |
| M28 | lite mode | run `:lite`, then reload | images and video gone; running it again restores them |
| M29 | dark mode | click `Dark` | page turns dark |
| M30 | Retina sharpness | look at text and the status bar | crisp, nothing blurry or offset |
| M31 | memory | `ps -o rss= -p $(pgrep -x nexus)` | record MB for the app process; also note `ps -Ao rss,comm | grep WebKit` for context |

`sleep.toml`:

```toml
[tabs]
restore_session = false
[sleeping_tabs]
enabled = true
idle_minutes = 1
```

## Rules

- Do not edit anything under `~/NexusRust` except creating `sleep.toml`,
  `test-evidence/`, and the app's own profile under `~/.local/share/nexus`.
- Do not install extra software. Missing tool → `BLOCKED` with the tool named.
- A check you cannot observe is `BLOCKED`, never `PASS`.
- Every `FAIL` needs: what you did, what you saw, what you expected, and the
  screenshot or log path.

## Report format — paste this back verbatim

````markdown
### macOS report — <date>

Environment: macOS version, chip, engine, session (local Terminal / SSH), binary size.

Summary: pass N · fail N · blocked N

| ID | Status | Evidence | Notes |
| --- | --- | --- | --- |
| M1 | PASS/FAIL/BLOCKED | file path / line of output | |

Failures in detail:
- M<id>: did …, saw …, expected …, evidence …
- stderr / log excerpt (short)

Other observations (crashes, warnings, visual glitches):

```json
{"platform":"macos","summary":{"pass":0,"fail":0,"blocked":0},"results":[{"id":"M1","status":"PASS","evidence":"","notes":""}]}
```
````