### Windows retest round 3 — 2026-12-16

Build under test: `C:\work\target\release\nexus.exe`, 22,755,840 bytes,
LastWriteTime 2026-12-16 11:47:36 (local) — i.e. the build that defers the lite
and force-dark stylesheets to `DOMContentLoaded`.
Origin `http://192.168.18.100:18080/index.html` → `200 OK` before the first check.
Interactive desktop, session 2 (`ihsan`), display 1636×1024 at 100 % scaling.
Profile `C:\Users\ihsan\AppData\Local\nexus` (no `config.toml`, so every launch
started from defaults and restored the previous session's tabs; the `--url` tab
became the active one). All clicks were computed from `GetWindowRect` (the window
opened at (26,26), (52,52), (78,78), (104,104), (130,130), (156,156) and (182,182)
on different launches). `C:\work\dark.toml` was written exactly as specified;
nothing else outside `C:\work\test-evidence\` was modified.

Summary: pass 3 · fail 0 · blocked 0.

| ID | Status | Evidence | Notes |
| --- | --- | --- | --- |
| U1 | PASS | `r3-u1-initial.png`, `r3-u1-typed.png`, `r3-u1-lite.png`, `r3-u1-reload.png` (viewed), plus `r3-u1-selected.png`, `r3-u1-row.png`, `r3-u1-load-120.png` | Did: launched `--url http://192.168.18.100:18080/video.html`, waited 6 s, captured (video playing, colour bars: page mean 41.2, 16.8 % colourful pixels, 3,636 colours); clicked the omnibox (rect+300,+70), Ctrl+A, typed `:lite`, Enter. The command really landed: the address row changed 15.68 % on Ctrl+A (selection) and a further 20.76 % while typing (`r3-u1-row.png` is the 2× crop of the entered `:lite`). After Enter + 3 s the video was **gone**: page mean 17.4, colourful **0.1 %**, 90 colours — only the `PiP test` heading and `Play it, then run :pip` on the `#111` background. Reload (rect+99,+71) + 3 s: identical frame (0.00 % page diff), still mean 17.4 / 0.1 % colourful, video still gone. The Reload click was verified to have started a load: the Reload button region changed 19.03 % at +120 ms (label flips to `Stop` while `is_loading`) and was back to 0 % at +250 ms and at +3 s. |
| U2 | PASS | `r3-u2-startup-dark.png` (viewed) | Did: wrote `C:\work\dark.toml` with `[tabs]` / `restore_session = false` / `[appearance]` / `force_dark = true`, launched `--config C:\work\dark.toml --url …/page2.html`, waited 6 s, captured without touching **Dark**. Result: page area mean brightness **1.8/255**, 99.2 % dark pixels, 0 % colourful; white bold heading `Second page reached from the omnibox` clearly readable on near-black at first paint. Config honoured: only `New Tab` + `Second page` (no restored tabs). The `Dark` toolbar label showed as selected, i.e. the forced-dark state was live from startup. |
| U3 | PASS | `r3-u3-before.png`, `r3-u3-dark.png`, `r3-u3-light.png` (viewed) | Did: fresh launch `--url …/page2.html`, waited 6 s, clicked `Dark` once, then again. Page area mean 253.2 → **1.8** (dark) → **253.2** (white again); dark→light diff 100 %, and the final white frame is pixel-identical to the pre-click frame (0.00 % diff), so nothing else changed. Process stayed responsive (`pid 6756`, `Responding=True`). The new style script did not break the toggle. |

Failures in detail: none.

Other observations:

- **Input injection needed a stronger focus workaround than round 2.** In this
  build the WebView2 child window (`Chrome_WidgetWin_1`, `with_focused(true)`)
  keeps the OS keyboard focus. While it does, the egui toolbar is inert: clicks
  on `Dark`/`Find` do nothing and typed characters never reach the omnibox
  (verified: click gives no focus ring, `Ctrl+A` produces no selection, `SendKeys`
  and posted `WM_CHAR` change 0 pixels). Alt-tap + `SetForegroundWindow` alone —
  round 2's recipe — was not enough this time. Attaching the calling thread to the
  foreground/focus thread, then `SetFocus` on the host HWND, restores input
  immediately (Ctrl+A selection 15.95 %, typed text 11.03 %, clicks 91–100 %).
  Every click and keystroke of the three checks above was preceded by that. This
  is an automation/focus note, not a check result; it is also why the first two
  U1 attempts looked like a FAIL before the focus fix was in place.
- **`Dark` hit target moves when it is selected.** Unselected it is at
  `rect+1033,+68`; once selected (blue pill) the label shifts ~7 px right and
  4 px up, so a second click at the same coordinate misses and the page stays
  dark. `rect+1040,+64` hits it in the selected state. Round 2's fixed
  `+1033/+68` therefore only works for the first click.
- `:lite` reached the video page through the normal path (no config), and it
  survives Reload, which is the round-2 T1 defect now fixed. No status-bar
  message was required: the brief's PASS criterion is the missing video.
- Tab count grows between launches because session restore is on by default
  (`-` prefixed sleeping tabs accumulate); the `--url` tab is always active, so
  this did not affect any check.
- Screenshot budget respected: 6 images viewed out of the 6 allowed
  (`r3-u1-initial`, `r3-u1-lite`, `r3-u1-reload`, `r3-u2-startup-dark`,
  `r3-u3-light`, plus `r3-diag-reload` from the exploratory first pass). All
  other verdicts above come from pixel measurements (mean brightness, colourful
  pixel share, colour count, pixel-diff percentages, button/status-region diffs)
  rather than from viewed images.
- Diagnostic captures that are not evidence of a check are kept for auditing:
  `r3-probe-*.png`, `r3-diag-*.png`, `r3-u1-load-*.png`, `r3-u3-attempt*.png`.
