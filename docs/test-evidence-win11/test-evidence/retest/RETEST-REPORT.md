### Windows retest — 2026-12-16

Environment: Windows 11 Pro 10.0.26300 (build 26300), WebView2 Runtime 159.4402.55,
interactive desktop session (user `remote-defortz\ihsan`), binary
`C:\work\target\release\nexus.exe` 22,753,792 bytes, built 2026-12-16 11:14:30,
profile `C:\Users\ihsan\AppData\Local\nexus`, test origin
`http://192.168.18.100:18080` (200) and `/blob.bin` 1 MiB (200).
Screenshots viewed: 10 of the 12 allowed.

| ID | Status | Evidence | Notes |
| --- | --- | --- | --- |
| R1 | PASS | `C:\work\throttle.toml` (28 B) with `[limits] download_kbps = 64`; `nexus.exe doctor --config C:\work\throttle.toml` → `config: ok` | File written as specified and accepted by the config loader. `nexus config` takes `--path`, not `--config`, so validation was done with `doctor`. |
| R2 | PASS | `retest-r2-running.png` ("Running · 576/1024 KiB · 73405/s" + Pause), `retest-r2-paused.png` ("Paused · 112/1024 KiB · 148459/s" + Resume + Cancel), `retest-r2-completed.png` ("Completed · 1024/1024 KiB · 0/s") | Progress moved; Pause froze the transfer at 112 KiB; Resume finished it. `%LOCALAPPDATA%\nexus\Downloads\blob.bin` = 1,048,576 bytes, SHA256 `631B84027D6B9E52B539C4E8373622D23032DFADC64D60AF87339C9037E4F769` (matches expected). Exactly one `blob*.bin` in Downloads. No new stray `blob (N).bin` in `C:\work`: the six existing ones are all dated 07:39:50 (created by the earlier W1–W30 run, before this retest) and were not touched. Throttle engaged only after resume (912 KiB in 13.5 s ≈ 69 KiB/s); the first ~112 KiB arrived unthrottled at 148 KB/s. |
| R3 | PASS | `retest-r3-sleeping.png` | `C:\work\sleep.toml` written as specified. Background tab label reads `- New Tab` (leading `- `), active tab reads `Second page` with no prefix, 80 s after opening the second tab. |
| R4 | FAIL | `retest-r4-video.png` (video visible before), `retest-r4-lite.png` (video still visible after `:lite`), `retest-r4-reload.png` (video still visible after Reload) | `:lite` + Enter never took effect; the page still showed `PiP test` with the playing video after Reload. Root cause isolated: Enter in the omnibox is a no-op in this build (also verified with a plain URL: typing `http://…/page2.html` + Enter produced no navigation). `retest-diag-urlenter.png` is the after-state of that URL test. |
| R5 | FAIL | `retest-r5-dark.png` (near-black page, white readable heading `Second page reached from the omnibox`, Dark label highlighted) | The dark rendering itself is correct: page-area mean brightness 762.1 → 2.9 (out of 765) after clicking Dark. But the second half of the pass criterion fails: clicking **Dark** again never restores the white page (brightness stayed 2.9 after clicks 2 and 3, and the label stayed highlighted: button mean 712.5 when off vs 663.5 when on, unchanged by further clicks). |
| R6 | PASS | `NEXUS_DATA_DIR=C:\work\p-retest .\target\release\nexus.exe --no-window` → `window: skipped (--no-window)`, `profile: C:\work\p-retest`, `config: ok`, `tabs restored: 0`, `filters: 1 lists, 49 rules`, exit 0 | Only `session.redb` was created; `C:\work\p-retest` deleted afterwards. |

Failures in detail (did … saw … expected … evidence):

**R4 — `:lite` cannot be submitted, so it cannot survive a reload.**
Did: launched with `--url …/video.html`, waited (video visible, `retest-r4-video.png`), clicked the address bar, Ctrl+A, typed `:lite`, Enter, waited 3 s, screenshot, then clicked **Reload** (button position derived from `GetWindowRect`, `x=left+99, y=top+71`), waited 4 s, screenshot.
Saw: the video was still visible both before and after Reload; the URL bar still read `…/video.html`; the page text was left selected from the Ctrl+A, i.e. the keystrokes never reached the omnibox in that attempt. After forcing OS keyboard focus onto the egui host window, typing demonstrably landed in the omnibox (verified by pixel-diffing the address row: the literal string `abc` rendered), yet Enter still did nothing — repeated with a plain URL (`http://192.168.18.100:18080/page2.html`) and the page-area pixel signature was byte-for-byte unchanged (`light=824 dark=10869` before and after), so no navigation happened either.
Expected: after Reload the page shows only the heading `PiP test`, no video.
Evidence: `retest-r4-lite.png`, `retest-r4-reload.png`, `retest-diag-urlenter.png`.
Likely cause (read-only inspection, no source modified): `crates/nexus-cli/src/browser/mod.rs:1621` submits only on `response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))`. egui surrenders focus on the Enter frame and reports `lost_focus()` on the *following* frame, so the two conditions are never true in the same frame and `submit_omnibox` is never called. A secondary defect makes this hard to even reach: the WebView2 is created with `.with_focused(true)` (`crates/nexus-engine/src/wry_backend.rs:135`) and nothing hands keyboard focus back to the egui host, so clicking the address bar leaves the OS focus on the child HWND — Ctrl+A then selects page text and typing is discarded. I had to `AttachThreadInput` + `SetFocus(parent_hwnd)` to type at all.

**R5 — force-dark cannot be turned off from the toolbar.**
Did: launched `--url …/page2.html`, waited, clicked **Dark**, waited 2–3 s, screenshot; then clicked **Dark** again (same window, same coordinates, 3 s apart), twice.
Saw: dark applied correctly, but the page stayed near-black (mean 2.9/765) after the second and third clicks and the `Dark` toolbar label stayed in its highlighted state (measured button-region mean 712.5 before the first click, 663.5 after it, and 663.5 after each further click).
Expected: clicking Dark again restores the white page.
Evidence: `retest-r5-dark.png` (dark state) plus the brightness measurements above.

Other observations:

- Download bar: in the completed state the row shows a single **Cancel** button where **Pause** used to be. Clicking that spot after the transfer finished deleted the finished file (`Downloads\blob.bin` disappeared along with `blob.bin.part`). I hit this once by accident on the first R2 attempt and had to redo the run.
- `[limits] download_kbps = 64` is honoured only for the resume phase; the initial burst ran at 148 KB/s and delivered 112 KiB before the limiter engaged.
- Pause/Resume state text and the rate display are correct and update promptly (`73405/s` → `148459/s` → `0/s`).
- Session restore stayed on for the R2/R4/R5 launches (no `restore_session=false`), so those windows opened with several restored tabs; only R3 used `sleep.toml` with `restore_session = false`.
- The window does not open at a fixed position: observed top-left corners 52,52 / 26,26 / 130,130 / 156,156 / 234,234 across launches, so the absolute coordinates in the brief (x=68/y=14 for `+`, x=400/y=42 for the omnibox, x=1058/y=42 for Dark) did not apply literally. All clicks were computed from `GetWindowRect`; the reported offsets were `+` = left+714/top+45, omnibox row = top+68, Reload = left+99/top+71, Dark = left+1033/top+68.
- Pre-existing debris in `C:\work` from the earlier run is untouched: `blob.bin`, `blob (1..5).bin` (all 07:39:50 today). Nothing outside `throttle.toml`, `sleep.toml`, the screenshots in `test-evidence\` and the app's own profile files was written or deleted.
- `nexus.exe config` does not accept `--config` (`error: unexpected argument '--config' found`); it uses `--path`. Worth aligning with the window's `--config` flag.
- Screenshot budget respected: 10 images viewed (`retest-r2-running`, `retest-r2-paused`, `retest-r2-completed`, `retest-r3-sleeping`, `retest-r4-video`, `retest-r4-lite`, `retest-r4-reload`, `retest-r5-dark`, plus one earlier superseded `retest-r2-paused` capture and one re-view of `retest-r4-lite`).
