### Windows retest round 2 — 2026-12-16

Build under test: `C:\work\target\release\nexus.exe`, 22,755,840 bytes,
LastWriteTime 2026-12-16 11:35:57 (local). Profile
`C:\Users\ihsan\AppData\Local\nexus`. Origin
`http://192.168.18.100:18080/index.html` → `200 OK` before the first check.
Interactive desktop (RDP session 2, `ihsan`), display 1636×1024 at 100%
scaling (AppliedDPI 96). All clicks computed from `GetWindowRect` because the
window opened at (130,130), (26,26) and (156,156) on different launches.

Summary: pass 3 · fail 1 · blocked 0.

| ID | Status | Evidence | Notes |
| --- | --- | --- | --- |
| T1 | FAIL | `retest2-t1-initial.png`, `retest2-t1-lite.png`, `retest2-t1-reload.png`; repeat run `retest2-t1b-initial.png`, `retest2-t1b-enter20.png`, `retest2-t1b-reload.png`; URL-row crop `retest2-t1b-row.png` | Video visible before `:lite` (video-slot saturation 64.2 %). After Enter the video was still visible and playing (71.1 %) and the bottom-left status bar was empty at +0.3 s, +1 s and +2 s (0 dark pixels). After Reload the video was still visible (71.1 %). `:lite` is accepted (the address field reverts to `…/video.html`, i.e. the submit ran) but the page never re-renders in text-only mode. |
| T2 | PASS | `retest2-t2-before.png`, `retest2-t2-dark1.png`, `retest2-t2-light.png` | First **Dark** click: page-area mean brightness 253.1 → 1.9 (of 255), white heading on near-black, `Dark` label highlighted (button-region mean 237 → 198). Second **Dark** click (foreground re-asserted 300 ms before the click): 1.9 → 253.1, pixel-identical to the pre-click frame (0.00 % diff), `Dark` label back to its unhighlighted value (237 with the cursor moved off the button). Both clicks registered. |
| T3 | PASS | `retest2-t3-article.png` (plus `retest2-t3-before.png`, `retest2-t3-typed.png`) | Same window as T2. Clicked the omnibox, Ctrl+A, typed `http://192.168.18.100:18080/article.html`, Enter. The article page loaded: `The article heading`, `By Ada Example`, paragraphs 1–8, nav/sidebar present, address row reads `http://192.168.18.100:18080/article.html`; page-area 16.2 % pixel change vs the previous page (mean 244.3). Enter is no longer a no-op. |
| T4 | PASS | `retest2-t4-start.png`, `retest2-t4-secondtab.png`, `retest2-t4-afterclose.png`; config output below | `+` opened a second tab (tab strip 9.16 % changed, new blank tab became active, page white, hint `Search or enter address (Ctrl+L)`); clicking the first tab's `x` closed it (strip 18.94 % changed, first tab gone, `New Tab` still active). Process stayed alive and responsive (`pid 14404`, title `NexusRust`, `Responding=True`), no dialog/crash. `nexus.exe config --config C:\work\sleep.toml` printed `[tabs]` / `layout = "horizontal"` (43 TOML lines), `EXIT=0`; no unknown-argument error. |

Failures in detail:

**T1 — `:lite` never hides the video, and does not survive Reload.**
Did: `Stop-Process -Name nexus -Force`, launched
`nexus.exe --url http://192.168.18.100:18080/video.html`, waited 6 s, clicked the
omnibox (+300/+70 from the window rect, `SetForegroundWindow` + 300 ms first),
Ctrl+A, typed `:lite` at 20 ms/char, pressed Enter, waited 2 s, screenshot; then
clicked **Reload** (+99/+71), waited 3 s, screenshot. The whole sequence was run
twice (second run: extra captures at +0.3 s, +1 s and +2 s after Enter).
Saw: the video was visible in every state — video-slot saturation 64.2 % before,
71.1 % after Enter, 71.1 % after Reload (a hidden video would leave only the
`#111` page background, ~0 %). The status bar never showed `lite mode: on`; the
bottom-left strip contained 0 dark pixels at +0.3 s, +1 s and +2 s, while a
control submission (`:nope`, screenshot `diag-status-nope.png`) produced a
150 px-wide status message, so the status bar works and Enter does submit
commands. A crop of the address row after Enter (`retest2-t1b-row.png`) shows
`http://192.168.18.100:18080/video.html`, i.e. the submit path ran and reset the
field. The video also kept its playback position/controls state, so the page
looks like it was never re-rendered in text-only mode.
Expected: after Enter the video disappears and the status bar reads
`lite mode: on`; after Reload the video is still hidden (PASS only if hidden
after Reload).
Evidence: `retest2-t1-initial.png`, `retest2-t1-lite.png`, `retest2-t1-reload.png`,
`retest2-t1b-*.png`.
Likely cause (read-only inspection, nothing modified): lite mode is implemented
only as a WebView init script (`nexus_ui::lite_mode_script` →
`with_initialization_script`, `crates/nexus-engine/src/wry_backend.rs:169`), added
when the view is rebuilt by `toggle_lite` (`crates/nexus-cli/src/browser/mod.rs:645`).
The status line it sets is immediately overwritten by the load events of the
rebuilt view (`on_load` sets `loading…`, then clears it), and the injected
stylesheet never takes effect. An extra launch with
`[lite_mode] enabled=true, text_only=true` supplied via `--config` also showed
the video after 6 s (same 64.2 % saturation), which points at the init-script
injection rather than at the toggle. Separately, starting with
`[appearance] force_dark = true` produced a white page, i.e. the same
init-script path appears not to run at all on this build.

Other observations:

- Foreground handling still needs a workaround: `SetForegroundWindow` alone left
  the console as the foreground window, so every click/keystroke sequence first
  sent a synthetic Alt tap (foreground-lock release) and then
  `SetForegroundWindow`, and re-asserted it 300 ms before each click. With that,
  both T2 clicks and all typing landed where intended (verified for typing by
  pixel-diffing the address row, 15.9 % change, and by cropping it).
- Toolbar coordinates in the brief are slightly off for this window size: the
  measured label runs were Find ≈ +1008, Dark ≈ +1058, Tabs ≈ +1108,
  Split ≈ +1158, Default ≈ +1217 (brief: 967/1033/1080/1130/1188). The brief's
  `+1033/+68` still hit the `Dark` button's padded area, and `+99/+71` hit the
  `Reload` label, so the specified coordinates were used unchanged and worked.
- The profile has no `config.toml`, so lite/dark settings are not persisted
  between launches; each launch started with defaults (session restore on, six
  to eight restored tabs).
- The `nexus config --config … | Select-Object -First 2` form prints TOML but
  reports `EXIT=-1`: `Select-Object -First` terminates the native process as soon
  as two lines arrive, so the exit code is a pipeline artifact. Running the same
  command without the truncating pipe gives `EXIT=0` (43 lines).
- Screenshot budget respected: 8 screenshots viewed out of the 8 allowed
  (`retest2-t1-initial`, `retest2-t1-lite`, `retest2-t1-typed-row`,
  `retest2-t1-reload`, `retest2-t1b-row`, `retest2-t3-article`,
  `retest2-t2-dark1`, `retest2-t4-afterclose`). All other verdicts above use
  pixel measurements (mean brightness, saturation, pixel-diff percentages,
  status-strip glyph pixels) rather than viewed images.
