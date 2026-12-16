# Windows retest round 3 — opencode agent brief

Round 2: T2/T3/T4 PASS. T1 (`:lite`) failed because init stylesheets were
dropped on WebView2; fixed: style and lite scripts now defer to DOMContentLoaded
when there is no element yet. Binary: `C:\work\target\release\nexus.exe`.
Budget: 6 screenshots max.

Same reliability rules as round 2 (foreground via Alt-tap + SetForegroundWindow
300 ms before each click, coordinates from GetWindowRect, toolbar Dark x=+1033,
Reload x=+99, omnibox x=+300 y=+70).

| ID | What to do | PASS looks like |
| --- | --- | --- |
| U1 | launch `--url http://192.168.18.100:18080/video.html`, wait 6 s, screenshot; click omnibox, Ctrl+A, type `:lite`, Enter, wait 3 s, screenshot; click Reload, wait 3 s, screenshot | after Enter the video is gone (only heading `PiP test` and the line `Play it, then run pip` on a dark background); after Reload it is still gone. If still visible, FAIL. |
| U2 | write `C:\work\dark.toml` with `[tabs]` / `restore_session = false` / `[appearance]` / `force_dark = true`, launch `--config C:\work\dark.toml --url http://192.168.18.100:18080/page2.html`, wait 6 s, screenshot | page is near-black with white readable heading at startup, without clicking Dark |
| U3 | on the U1 window after it is back to normal (launch fresh with `--url .../page2.html`), click Dark once then again | dark then white again (sanity that the new style script did not break the toggle) — one screenshot of the white state is enough |

Write `C:\work\test-evidence\RETEST-REPORT-3.md` (table ID | Status | Evidence | Notes)
and reply with the same table.
