### macOS report — 2026-12-16 (retest 3)

Environment: macOS 27.2.1 (build 26B131), Apple A18 Pro (arm64), engine WKWebView (out-of-process), local Aqua session; binary `target/release/nexus` 23,161,280 bytes (rebuilt 2026-12-16 10:52:30), launched via Herdr terminal (`hc run`) so Local Network permission applies. Origin `192.168.18.100:18080` and `:18082` reachable; Range request now returns `HTTP/1.1 206 Partial Content`.

Summary: pass 30 · fail 1 · blocked 0

| ID | Status | Evidence | Notes |
| --- | --- | --- | --- |
| M1 | PASS | `M1-M5-M6.txt` | `cargo 1.100.1 (3acc79c0c 2026-11-05)` |
| M2 | PASS | `M2-retest-1.log`..`3.log` | 3 exact runs exit 0, every suite ok, 201 passed / 0 failed each |
| M3 | FAIL | `M3-no-window.txt` | Not retested; pre-existing session had `tabs restored: 5`, expected 0 |
| M4 | PASS | `M4-doctor.txt` | `aarch64-macos`, `WKWebView`, loopback proxy |
| M5 | PASS | `M1-M5-M6.txt` | `session.redb` exists |
| M6 | PASS | `M1-M5-M6.txt` | `Mach-O 64-bit executable arm64` |
| M7 | PASS | `M7-front.png`, `M7-M8-M9-window.png` | page rendered, tab `Nexus smoke` |
| M8 | PASS | `M8-statusbar-crop.png` | `proxy filter · 49 rules · 0 blocked WKWebView` |
| M9 | PASS | `M7-tabstrip-crop.png` | traffic lights clear of tab text |
| M10 | PASS | `M10-retest.png` | omnibox loaded HTTP page2, back enabled |
| M11 | PASS | `M11-after-plus.png`, `M11-after-close.png` | one-row strip; close returns |
| M12 | PASS | `M12-split.png` | two live panes; right pane about:blank New Tab |
| M13 | PASS | `M13-retest-vertical-tabs.png` | vertical strip left, both panes reflow, toolbar intact |
| M14 | PASS | `M14-find-enter.png` | `1 matches` + highlight |
| M15 | PASS | `M15-history.png` | http(s) visits only, no about:blank |
| M16 | PASS | `M16-bookmarks.png` | bookmarked, title+URL listed |
| M17 | PASS | `r3-M17-first.png`, `r3-M17-newcontainer.png`, `r3-M17-second.png` | Default tab: `cookie: marker=default`; `New container` tab (`Container 2`): `cookie: (empty)` |
| M18 | PASS | `M18-retest-default.png`, `M18-retest-container2.png` | cores/zone/WebGL vendor+renderer/canvas/pixels differ across containers |
| M19 | PASS | `r3-M19-first.png`, `r3-M19-first-statusbar.png`, `r3-M19-reload.png`, `r3-M19-reload-statusbar.png` | `/page3.html`: ad slot empty, status `1 blocked`; after reload `2 blocked` |
| M20 | PASS | `M20-url-synced.png` | `http://example.com` → `https://example.com/` |
| M21 | PASS | `M21-retest.png`, `M22-retest-digest.txt` | `blob.bin` 1,048,576 bytes, SHA-256 matches |
| M22 | PASS | `r3-M22-running2.png`, `r3-M22-paused.png`, `r3-M22-resumed.png`, `r3-M22-completed.png`, `r3-M22-digest.txt`, `r3-throttle.toml` | `download_kbps=64`: Running at 208/1024 KiB → clicked Pause → `Paused · 240/1024 KiB` with `Resume` button → clicked Resume → Running 400/1024 KiB → Completed 1024/1024 KiB; file 1,048,576 bytes, SHA-256 `631b84027d6b9e52b539c4e8373622d23032dfadc64d60af87339c9037e4f769` |
| M23 | PASS | `M23-vault-saved.png`, `M23-after-reload.png`, `~/.local/share/nexus/vault.json` | form autofilled; vault.json encrypted, no plaintext |
| M24 | PASS | `M24-restored.png` | 7 tabs restored after kill/relaunch |
| M25 | PASS | `sleep.toml`, `M25-idle-72s.png`, `M25-idle-86s.png` | background tabs prefixed `- ` after 72 s idle |
| M26 | PASS | `M26-reader.png` | serif column, nav/sidebar gone, heading once |
| M27 | PASS | `M27-after-pip.png` | native PiP window appeared |
| M28 | PASS | `M28-retest-on.png`, `M28-retest-after-reload.png`, `M28-retest-off.png` | `:lite` hides video, stays hidden after reload, second `:lite` restores |
| M29 | PASS | `M29-retest-on.png`, `M29-retest-off.png` | Dark turned page black with readable light text; off restored white |
| M30 | PASS | `M30-retina-full.png`, `M30-retina-heading-crop.png` | 2× capture, crisp text and status bar |
| M31 | PASS | `M31-memory.txt` | app RSS 53,984 KB (~52.7 MB); WebKit Networking ~22,640 KB, WebContent ~18,432 KB plus helpers |

Failures in detail:
- M3: earlier run of `./target/release/nexus --no-window` with the pre-existing profile saw `tabs restored: 5`, expected `tabs restored: 0`; evidence `M3-no-window.txt`. Not retested on the newest binary (CLI check, outside the three requested GUI retests).

Other observations:
- Retest 3 verified: M17 container cookie isolation fixed (`cookie: (empty)` in Container 2); M19 blocked counter now increments 1 per ad request (`1 blocked` → `2 blocked` after reload); M22 Pause/Resume works with `limits.download_kbps = 64` (`Running` → `Paused`/`Resume` → `Running` → `Completed`) and digest matches.
- Progress in M22 screenshots: 208 KiB (Running), 240 KiB (Paused), 400 KiB (Running after Resume), 1024/1024 KiB (Completed); `.part` on disk matched `Paused` size 245,760 bytes (240 KiB).
- No source files modified; evidence files under `~/NexusRust/test-evidence/` only.

```json
{"platform":"macos","summary":{"pass":30,"fail":1,"blocked":0},"results":[{"id":"M1","status":"PASS","evidence":"M1-M5-M6.txt","notes":"cargo 1.100.1"},{"id":"M2","status":"PASS","evidence":"M2-retest-1.log; M2-retest-2.log; M2-retest-3.log","notes":"3 runs exit 0, 201 passed/0 failed each"},{"id":"M3","status":"FAIL","evidence":"M3-no-window.txt","notes":"tabs restored: 5 expected 0; not retested"},{"id":"M4","status":"PASS","evidence":"M4-doctor.txt","notes":"aarch64-macos, WKWebView, loopback proxy"},{"id":"M5","status":"PASS","evidence":"M1-M5-M6.txt","notes":"session.redb exists"},{"id":"M6","status":"PASS","evidence":"M1-M5-M6.txt","notes":"arm64 Mach-O"},{"id":"M7","status":"PASS","evidence":"M7-front.png","notes":"window/page/JS/tab title ok"},{"id":"M8","status":"PASS","evidence":"M8-statusbar-crop.png","notes":"proxy filter 49 rules 0 blocked WKWebView"},{"id":"M9","status":"PASS","evidence":"M7-tabstrip-crop.png","notes":"traffic lights clear"},{"id":"M10","status":"PASS","evidence":"M10-retest.png","notes":"omnibox HTTP page2 loaded, back enabled"},{"id":"M11","status":"PASS","evidence":"M11-after-plus.png; M11-after-close.png","notes":"one row, close returns"},{"id":"M12","status":"PASS","evidence":"M12-split.png","notes":"two panes side by side"},{"id":"M13","status":"PASS","evidence":"M13-retest-vertical-tabs.png","notes":"vertical strip left, panes reflow"},{"id":"M14","status":"PASS","evidence":"M14-find-enter.png","notes":"1 matches + highlight"},{"id":"M15","status":"PASS","evidence":"M15-history.png","notes":"http(s) only"},{"id":"M16","status":"PASS","evidence":"M16-bookmarks.png","notes":"bookmark listed title+URL"},{"id":"M17","status":"PASS","evidence":"r3-M17-first.png; r3-M17-newcontainer.png; r3-M17-second.png","notes":"Default marker=default, Container 2 cookie: (empty)"},{"id":"M18","status":"PASS","evidence":"M18-retest-default.png; M18-retest-container2.png","notes":"all fingerprint fields differ"},{"id":"M19","status":"PASS","evidence":"r3-M19-first-statusbar.png; r3-M19-reload-statusbar.png","notes":"1 blocked then 2 blocked after reload, ad slot empty"},{"id":"M20","status":"PASS","evidence":"M20-url-synced.png","notes":"https://example.com/"},{"id":"M21","status":"PASS","evidence":"M21-retest.png; M22-retest-digest.txt","notes":"blob.bin 1048576 bytes, digest matches"},{"id":"M22","status":"PASS","evidence":"r3-M22-running2.png; r3-M22-paused.png; r3-M22-resumed.png; r3-M22-completed.png; r3-M22-digest.txt","notes":"kbps=64: Running 208 -> Paused 240/1024 Resume -> Running 400 -> Completed 1024/1024, SHA-256 matches"},{"id":"M23","status":"PASS","evidence":"M23-vault-saved.png; M23-after-reload.png; vault.json","notes":"autofill works; encrypted vault"},{"id":"M24","status":"PASS","evidence":"M24-restored.png","notes":"7 tabs restored"},{"id":"M25","status":"PASS","evidence":"sleep.toml; M25-idle-72s.png; M25-idle-86s.png","notes":"prefix - after 72 s"},{"id":"M26","status":"PASS","evidence":"M26-reader.png","notes":"serif reader mode"},{"id":"M27","status":"PASS","evidence":"M27-after-pip.png","notes":"native PiP appeared"},{"id":"M28","status":"PASS","evidence":"M28-retest-on.png; M28-retest-after-reload.png; M28-retest-off.png","notes":"lite hides after reload, restores"},{"id":"M29","status":"PASS","evidence":"M29-retest-on.png; M29-retest-off.png","notes":"dark page readable; off restores"},{"id":"M30","status":"PASS","evidence":"M30-retina-full.png","notes":"2x crisp"},{"id":"M31","status":"PASS","evidence":"M31-memory.txt","notes":"app RSS 53984 KB (~52.7 MB)"}]}
```
