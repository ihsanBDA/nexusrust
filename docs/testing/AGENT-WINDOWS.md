# Test brief — Windows agent

You are testing **NexusRust**, a desktop browser in Rust, on this Windows machine.
Report results back exactly in the format at the bottom. Do not fix code, do not
change the source tree, do not commit anything.

## Environment

- Source: `C:\work` (throwaway copy; the canonical tree is on the Linux host).
- Binary: `C:\work\target\release\nexus.exe`
- Toolchain: rust 1.100.1 (`%USERPROFILE%\.cargo\bin`), VS 18 Build Tools.
- Profile created by the app: `%LOCALAPPDATA%\nexus` (for `adminremote`:
  `C:\Users\adminremote\AppData\Local\nexus`)
- WebView2 runtime: 158.x (already installed).
- **GUI checks require the interactive RDP session.** SSH lands in session 0,
  which has no desktop: the window fails with `Invalid surface`. If you are not
  in a desktop session, mark every GUI check `BLOCKED` and say so.
- Test origin (Linux host on the LAN): `http://192.168.18.100:18080` and
  `http://192.168.18.100:18082` (Tailscale fallback: `http://100.67.24.122:...`).
  Verify with `curl.exe -sI http://192.168.18.100:18080/index.html` before
  starting. If it does not answer, report `BLOCKED: origin unreachable`.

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

Create `C:\work\test-evidence\` and save every screenshot and log there. Capture
screenshots with PowerShell:

```powershell
Add-Type -AssemblyName System.Drawing
$b = [System.Windows.Forms.SystemInformation]::VirtualScreen
$bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)
$bmp.Save("C:\work\test-evidence\step3.png")
```

## Phase A — headless checks (no desktop needed)

| ID | Check | Command | Pass looks like |
| --- | --- | --- | --- |
| W1 | toolchain | `cargo --version` | `cargo 1.100.1` or newer |
| W2 | workspace tests | `cd C:\work; cargo test --workspace` | `test result: ok` on every suite, 0 failed, 199 passed in total |
| W3 | headless start | `.\target\release\nexus.exe --no-window` | `config: ok`, `tabs restored: 0`, `filters: 1 lists, 49 rules` |
| W4 | diagnostics | `.\target\release\nexus.exe doctor` | `target: x86_64-windows`, `engine: WebView2`, `request interception: loopback proxy` |
| W5 | profile created | `Test-Path "$env:LOCALAPPDATA\nexus\session.redb"` | `True` |
| W6 | no telemetry strings | `Select-String -Path C:\work\crates\**\*.rs -Pattern 'analytics\|telemetry\|sentry'` | only comments/docs, no client code |

If `cargo test` fails after a source sync, note the error; a known trap is stale
mtimes after `tar -x` (touch the tree or `cargo clean`), but do not fix source.

## Phase B — GUI checks (desktop session)

Start: `cd C:\work; .\target\release\nexus.exe --url http://192.168.18.100:18080/index.html`

| ID | Check | Action | Pass looks like |
| --- | --- | --- | --- |
| W7 | window opens | launch | window appears, page renders, title `NexusRust smoke page (JS ran)` in the tab |
| W8 | status bar | look bottom right | `proxy filter · 49 rules · N blocked` and `WebView2` |
| W9 | omnibox | click address bar, type `192.168.18.100:18080/page2.html`, Enter | page 2 renders, back button becomes enabled |
| W10 | tabs | click `+` in the strip, then the `x` on the new tab | strip stays one row, close returns to the previous tab |
| W11 | split view | click `Split` | two live pages side by side |
| W12 | vertical tabs | click `Tabs` | tab strip moves to the left, both panes reflow |
| W13 | find | click `Find`, type `smoke` | a match count appears |
| W14 | history | `:history` | list of visits, only http(s) URLs, no `about:blank` |
| W15 | bookmark | `Ctrl+D`, then `:bookmarks` | entry listed with title and URL |
| W16 | container isolation | open `/cookies.html?set=default`, then container button → `New container`, open `/cookies.html` there | first tab shows `cookie: marker=default`, second `cookie: (empty)` |
| W17 | fingerprint | open `/fp.html` in two different containers | cores / timezone / WebGL strings / canvas hash differ |
| W18 | ad filter | open `/page3.html` | status bar `1 blocked`, the ad image slot stays empty |
| W19 | HTTPS-only | type `http://example.com` | address becomes `https://example.com` |
| W20 | download | open `http://192.168.18.100:18082/blob.bin` | Downloads panel shows progress, then the file appears in `%LOCALAPPDATA%\nexus\Downloads\blob.bin`, size 1048576, `Get-FileHash -Algorithm SHA256` matches the digest above |
| W21 | download pause/resume | download again, hit `Pause` then `Resume` | file completes, digest still matches |
| W22 | vault | `:vault`, set a master password, `Save this page`, then reload `/login.html` | login saved; with the vault open the form fills itself |
| W23 | session restore | kill the process, relaunch with no URL | previous tabs come back |
| W24 | sleeping tabs | write `C:\work\sleep.toml` (below), run with `--config C:\work\sleep.toml`, open two tabs, idle 80 s | background tab label gets a `- ` prefix |
| W25 | reader mode | open `/article.html`, run `:reader` | serif column, nav and sidebar gone, heading appears once |
| W26 | picture-in-picture | open `/video.html`, press play, run `:pip` | the platform PiP window appears, or the status bar says it is unsupported |
| W27 | lite mode | run `:lite` then reload | images and video are gone; running it again restores them |
| W28 | dark mode | click `Dark` | page turns dark |
| W29 | HiDPI | set display scaling to 150% (Settings → Display), relaunch | toolbar and page are sharp, nothing shifts or clips |
| W30 | memory | with one tab idle, `(Get-Process nexus).WorkingSet64 / 1MB` | record the number; compare with 150 MB and say whether it is under |

`sleep.toml`:

```toml
[tabs]
restore_session = false
[sleeping_tabs]
enabled = true
idle_minutes = 1
```

## Rules

- Do not edit anything under `C:\work` except creating `sleep.toml`,
  `test-evidence\`, and the app's own profile.
- Do not install extra software. If a tool is missing, mark the check `BLOCKED`
  and name the tool.
- A check that cannot be observed must be `BLOCKED`, never `PASS`.
- Every `FAIL` needs: what you did, what you saw, what you expected, and the
  screenshot or log path.

## Report format — paste this back verbatim

````markdown
### Windows report — <date>

Environment: OS build, WebView2 version, GPU, session (RDP/console), binary size.

Summary: pass N · fail N · blocked N

| ID | Status | Evidence | Notes |
| --- | --- | --- | --- |
| W1 | PASS/FAIL/BLOCKED | file path / line of output | |

Failures in detail:
- W<id>: did …, saw …, expected …, evidence …
- stderr / log excerpt (short)

Other observations (crashes, warnings, visual glitches):

```json
{"platform":"windows","summary":{"pass":0,"fail":0,"blocked":0},"results":[{"id":"W1","status":"PASS","evidence":"","notes":""}]}
```
````