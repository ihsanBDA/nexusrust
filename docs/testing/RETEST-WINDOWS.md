# Windows trimmed retest — opencode agent brief

You are testing **NexusRust** on this Windows desktop. The full W1–W30 run has
already been done once; the earlier agent died at the end with
`Exceeded limit on max number of data-uri items : 250` because it embedded too
many screenshots. **Hard budget: at most 12 screenshots viewed in total.** Save
each to `C:\work\test-evidence\retest-<name>.png`, view it once, move on. If a
step fails twice, mark it FAIL and continue; do not loop.

- Binary (latest build): `C:\work\target\release\nexus.exe`
- Profile: `C:\Users\ihsan\AppData\Local\nexus`
- Test origin: `http://192.168.18.100:18080` (pages) and
  `http://192.168.18.100:18082/blob.bin` (1 MiB attachment, byte ranges, 206)
- Expected digest: `631b84027d6b9e52b539c4e8373622d23032dfadc64d60af87339c9037e4f769`
- Before starting: `Stop-Process -Name nexus -Force -ErrorAction SilentlyContinue`
- You are already in the interactive desktop session (ihsan); GUI windows show.
- Helper for a screenshot:

```powershell
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
$b = [System.Windows.Forms.SystemInformation]::VirtualScreen
$bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)
$bmp.Save('C:\work\test-evidence\retest-NAME.png')
```

To type in the omnibox: click the address bar (around x=400, y=42), press
Ctrl+A, type, Enter. Wait 2–3 seconds after each action before taking a shot.

## Checks

| ID | What to do | PASS looks like |
| --- | --- | --- |
| R1 throttle config | write `C:\work\throttle.toml`:

```
[limits]
download_kbps = 64
``` | file exists |
| R2 download pause/resume | run `.\target\release\nexus.exe --config C:\work\throttle.toml --url http://192.168.18.100:18082/blob.bin`; wait ~2 s; screenshot (Running N/1024 KiB with Pause); click **Pause**; screenshot (Paused with Resume); click **Resume**; wait until Completed; screenshot; then check `$env:LOCALAPPDATA\nexus\Downloads\blob.bin` size and `Get-FileHash -Algorithm SHA256` | progress moved, Paused state shown, Resume finished, file 1048576 bytes, digest matches, **exactly one** `blob*.bin` in Downloads, no stray `blob (N).bin` in `C:\work` or the process cwd |
| R3 sleeping tabs | write `C:\work\sleep.toml`:

```
[tabs]
restore_session = false
[sleeping_tabs]
enabled = true
idle_minutes = 1
```

run `.\target\release\nexus.exe --config C:\work\sleep.toml --url http://192.168.18.100:18080/page2.html`; click `+` in the tab strip (around x=68, y=14); wait 80 s; screenshot | the background tab label starts with `- ` (suspended), the active one does not |
| R4 lite survives reload | run `.\target\release\nexus.exe --url http://192.168.18.100:18080/video.html`; wait; screenshot (video visible); click omnibox, Ctrl+A, type `:lite`, Enter; wait 2 s; screenshot (video hidden); click **Reload** (around x=97, y=42); wait 3 s; screenshot | after Reload the video is still hidden (page shows heading `PiP test` and no video). If the video is visible after Reload, FAIL. |
| R5 dark mode | run `.\target\release\nexus.exe --url http://192.168.18.100:18080/page2.html`; wait; click **Dark** in the toolbar (around x=1058, y=42 on a 1280-wide window); wait 2 s; screenshot | page background is near-black with white readable heading (not light grey with white text). Clicking Dark again restores the white page. |
| R6 CLI sanity | `.\target\release\nexus.exe --no-window` with fresh `NEXUS_DATA_DIR` (e.g. `$env:NEXUS_DATA_DIR='C:\work\p-retest'`) | `tabs restored: 0`, `filters: 1 lists, 49 rules`; after exit, delete `C:\work\p-retest` |

## Rules

- Do not modify source under `C:\work`; only create the toml files, screenshots
  in `C:\work\test-evidence\`, and the profile files the app itself writes.
- Do not install anything.
- A step you cannot observe is `BLOCKED`, not `PASS`.
- Kill nexus between checks: `Stop-Process -Name nexus -Force`.

## Report

Write `C:\work\test-evidence\RETEST-REPORT.md` (create the folder):

````markdown
### Windows retest — <date>

Environment: OS build, WebView2 version, session, binary size/date.

| ID | Status | Evidence | Notes |
| --- | --- | --- | --- |
| R1 | PASS/FAIL/BLOCKED | | |
| R2 | PASS/FAIL/BLOCKED | | |
| R3 | PASS/FAIL/BLOCKED | | |
| R4 | PASS/FAIL/BLOCKED | | |
| R5 | PASS/FAIL/BLOCKED | | |
| R6 | PASS/FAIL/BLOCKED | | |

Failures in detail (did … saw … expected … evidence):

Other observations:
````

Then reply with the same table in your final message.
