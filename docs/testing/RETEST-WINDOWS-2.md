# Windows retest round 2 — opencode agent brief

The previous retest (`RETEST-REPORT.md`) passed R1, R2, R3, R6 and failed
R4/R5. The build changed since: `omnibox Enter` now submits on either focus
ordering, `Cancel` is gone on finished downloads, `nexus config --config` works.

Binary: `C:\work\target\release\nexus.exe` (fresh build).
Profile: `C:\Users\ihsan\AppData\Local\nexus`.
Origin: `http://192.168.18.100:18080`.
Keep the same screenshot budget: **at most 8 screenshots viewed this round**.

## Reliability rules (the earlier R4/R5 failures were automation, not clicks)

- Always `Stop-Process -Name nexus -Force` before a launch.
- Windows places the window at a different position each launch. Get the rect
  with `GetWindowRect`, move the cursor to `left + offsetX, top + offsetY`, and
  **before every click** call `[Win]::SetForegroundWindow($hwnd)` and wait
  300 ms. If the mouse click does not change the pixel signature after two
  tries, verify the foreground window title is `NexusRust`.
- Toolbar offsets inside the client area at 100% scale: toolbar row y = +68
  from window top (client), Find x = +967, Dark x = +1033, Tabs x = +1080,
  Split x = +1130, Default x = +1188. Omnibox row: x = +300, y = +70.
- To type in the omnibox: click it, wait 300 ms, `Ctrl+A`, type text (SendKeys
  slow, 20 ms/char), wait 200 ms, press Enter (`SendWait("{ENTER}")`), wait 3 s.

## Checks

| ID | What to do | PASS looks like |
| --- | --- | --- |
| T1 | launch `--url http://192.168.18.100:18080/video.html`, wait 6 s, screenshot; click omnibox, Ctrl+A, type `:lite`, press Enter, wait 2 s, screenshot; click **Reload** (x = +99, y = +71), wait 3 s, screenshot | after Enter the video is hidden and status bar (bottom left) says `lite mode: on`; after Reload the video is **still** hidden. PASS only if hidden after Reload. |
| T2 | launch `--url http://192.168.18.100:18080/page2.html`, wait 6 s; click **Dark**, wait 2 s, screenshot (dark page, near-black); click **Dark** again (ensure foreground first), wait 2 s, screenshot | first click: page near-black with white text; second click: page back to white with black text and the Dark button no longer highlighted. Both clicks must register. |
| T3 | in the same session as T2, click omnibox, Ctrl+A, type `http://192.168.18.100:18080/article.html`, Enter | the article page loads (plain URL navigation via Enter works — this was the R4 "Enter is a no-op" claim; if it still fails, report exactly what the address bar shows). |
| T4 | launch `--url http://192.168.18.100:18080/index.html`; open a second tab with `+`; click the first tab's `x` to close it (or just close via `x` on active); check no crash; then run `.\target\release\nexus.exe config --config C:\work\sleep.toml | Select-Object -First 2` | tabs open and close cleanly; the config command prints TOML (exit 0) instead of an unknown-argument error. |

Report to `C:\work\test-evidence\RETEST-REPORT-2.md` with the same table format
(ID | Status | Evidence | Notes) and a short failure detail per FAIL. Also state
which build you tested (`Get-Item C:\work\target\release\nexus.exe | Select Length,LastWriteTime`).
