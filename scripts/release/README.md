# Release scripts

## `generate-manifest.sh`

Scans `/var/www/nexusrust/releases/v<VERSION>/`, hashes every publishable
artefact, writes `SHA256SUMS` next to the builds, and emits
`/var/www/nexusrust/releases/latest.json`. The website and the desktop
auto-updater read the same file, so neither is edited by hand.

```sh
# newest v<semver> folder, stable channel
./scripts/release/generate-manifest.sh

# explicit version and channel
./scripts/release/generate-manifest.sh --version 0.1.0 --channel beta

# dry run against a scratch tree
./scripts/release/generate-manifest.sh --root /tmp/releases --version 0.1.0
```

Flags: `--root`, `--version`, `--channel`, `--site-url`, `--out`. It needs
bash, `find`, `sort`, `sha256sum`, `stat` and `date` only — no jq or Python on
the LXC.

Behaviour worth knowing:

- It refuses to publish when the version folder has no artefacts, and leaves the
  old `latest.json` in place. A failed build cannot blank the download page.
- Dotfiles, `SHA256SUMS`, `*.sha256`, `*.sig`, `*.asc`, `*.json`, `*.txt`,
  `*.blockmap` and partial files (`*.part`, `*.tmp`, `*.download`) are skipped.
- `released_at` is the newest artefact mtime, so re-running the script does not
  change the release timestamp.
- Platforms are classified by extension: `.msi`/`.exe`/`.zip` → Windows,
  `.dmg` → macOS, `.AppImage`/`.deb`/`.rpm`/`.tar.gz` → Linux. The primary
  download per platform is `.msi`, `.dmg` and `.AppImage`.
- Architecture is read from the filename (`x86_64`, `amd64`, `aarch64`,
  `arm64`, `universal`). Keep the `NexusRust-<version>-<arch>.<ext>` convention
  or the manifest will report `unknown`.

Manifest shape (abridged):

```json
{
  "product": "NexusRust",
  "version": "0.1.0",
  "channel": "stable",
  "released_at": "2026-12-16T09:00:00Z",
  "download_page": "https://nexusrust.defortz.my.id/downloads.html",
  "notes_url": "https://nexusrust.defortz.my.id/changelog.html#v0-1-0",
  "base_path": "/releases/v0.1.0",
  "platforms": [
    {
      "id": "windows",
      "label": "Windows",
      "requirement": "Windows 10 22H2 or newer · WebView2 runtime",
      "architectures": ["x86_64"],
      "files": [
        {
          "kind": "msi",
          "label": "Installer (.msi)",
          "name": "NexusRust-0.1.0-x86_64.msi",
          "url": "/releases/v0.1.0/NexusRust-0.1.0-x86_64.msi",
          "absolute_url": "https://nexusrust.defortz.my.id/releases/v0.1.0/NexusRust-0.1.0-x86_64.msi",
          "size": 12345678,
          "sha256": "…64 hex…",
          "primary": true
        }
      ]
    }
  ],
  "files": [
    { "platform": "windows", "arch": "x86_64", "kind": "msi", "name": "…", "url": "https://…", "size": 12345678, "sha256": "…" }
  ],
  "checksums": [{ "name": "…", "sha256": "…" }]
}
```

`platforms` is for the web page; `files` is the flat list a desktop updater
wants; `url` inside `files` is absolute on purpose.

## `.github/workflows/release.yml`

Triggered by a `v*` tag or a manual dispatch with a version. Jobs:

1. `verify` — fmt, clippy `-D warnings`, workspace tests, headless build.
2. `build` — Windows, macOS and Linux in parallel, each producing its own
   artefacts and a `SHA256SUMS.txt`.
3. `publish` — assembles `releases/v<version>/`, runs `generate-manifest.sh`,
   and creates the GitHub release with every artefact plus `latest.json`.

Packaging notes that will bite if skipped:

- **MSI**: the Windows job runs `cargo wix` only when `wix/main.wxs` exists.
  Create it once locally with `cargo wix init -p nexus-cli`, commit it, and the
  installer builds. Without it the job fails rather than shipping without the
  installer the release notes promise.
- **DMG**: hand-built `.app` bundle, universal binary via `lipo`, ad-hoc
  signature. Add a Developer ID certificate and a `notarytool` step before
  claiming a signed build; until then Gatekeeper needs a right-click → Open.
- **AppImage / deb / rpm**: the binary is linked against the system WebKitGTK
  4.1, so the AppImage is not a fully self-contained bundle — the `deb` and
  `rpm` declare the same dependency. Bundling WebKitGTK is a separate decision,
  not a packaging bug.
- **No signing keys in the repo.** Everything here is unsigned except the macOS
  ad-hoc signature.

To deploy a published release on the server, copy `releases/v<version>/` from
the GitHub release into `/var/www/nexusrust/releases/v<version>/`, then run
`deploy/deploy-web.sh` (it regenerates `latest.json` and reloads nginx).
## Pending task: code signing

v0.1.0 is published unsigned on purpose:

- **macOS** uses an ad-hoc `codesign --force --deep --sign -`, so the first
  launch needs Gatekeeper's "Open Anyway" (`System Settings → Privacy &
  Security`). Add a Developer ID Application certificate + App Store Connect
  API key as repository secrets, then in `release.yml` replace the ad-hoc step
  with `codesign --deep --force --options runtime --sign "$MACOS_CERT"`,
  submit `xcrun notarytool submit ... --wait`, and staple with
  `xcrun stapler staple`.
- **Windows** ships an unsigned `.msi` and portable zip, so SmartScreen shows
  "Windows protected your PC". Add an EV or OV Authenticode certificate (or
  Azure Trusted Signing) as repository secrets and sign `NexusRust.exe` plus
  the `.msi` with `signtool sign /fd sha256 /tr http://timestamp.digicert.com`.
- **Linux** packages are unsigned; add a detached GPG signature (`*.asc` or
  `*.sig`, both skipped by `generate-manifest.sh`) once a release key exists.

Once the secrets are configured, remove this section and update the
publication checklist.
