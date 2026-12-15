#!/usr/bin/env bash
# Build /var/www/nexusrust/releases/latest.json from the artefacts on disk.
# Also refreshes SHA256SUMS inside the version folder, so the manifest and the
# human-readable checksum file can never disagree.
#
# Usage:
#   generate-manifest.sh [--root DIR] [--version VER] [--channel NAME]
#                        [--site-url URL] [--out FILE]
#
# Pure bash + GNU coreutils: no jq, no python, nothing to install on the LXC.
# Fails loudly instead of publishing an empty or partial manifest.

set -euo pipefail

ROOT="/var/www/nexusrust/releases"
VERSION=""
CHANNEL="stable"
SITE_URL="https://nexusrust.defortz.my.id"
OUT=""

die() { printf 'generate-manifest: %s\n' "$1" >&2; exit "${2:-1}"; }
warn() { printf 'generate-manifest: %s\n' "$1" >&2; }

while [ $# -gt 0 ]; do
  case "$1" in
    --root) ROOT="${2:-}"; shift 2 ;;
    --version) VERSION="${2:-}"; shift 2 ;;
    --channel) CHANNEL="${2:-}"; shift 2 ;;
    --site-url) SITE_URL="${2:-}"; shift 2 ;;
    --out) OUT="${2:-}"; shift 2 ;;
    -h|--help) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) die "unknown argument: $1" 3 ;;
  esac
done

[ -d "$ROOT" ] || die "release root not found: $ROOT"
ROOT="$(cd "$ROOT" && pwd)"
SITE_URL="${SITE_URL%/}"
[ -n "$OUT" ] || OUT="$ROOT/latest.json"

for tool in find sort sha256sum stat date; do
  command -v "$tool" >/dev/null 2>&1 || die "missing required tool: $tool"
done

# --- pick the version -------------------------------------------------------

is_semver() { [[ "$1" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.+-]+)?$ ]]; }

if [ -z "$VERSION" ]; then
  VERSION="$(
    find "$ROOT" -mindepth 1 -maxdepth 1 -type d -name 'v*' -printf '%f\n' \
      | sed -n 's/^v//p' \
      | while IFS= read -r candidate; do is_semver "$candidate" && printf '%s\n' "$candidate"; done \
      | sort -V | tail -n 1
  )"
fi

[ -n "$VERSION" ] || die "no v<semver> directory under $ROOT; pass --version"
is_semver "$VERSION" || die "not a semantic version: $VERSION"

VDIR="$ROOT/v$VERSION"
[ -d "$VDIR" ] || die "version directory not found: $VDIR"

# --- classify artefacts -----------------------------------------------------

declare -a JSON_PLATFORM=()
declare -a JSON_FILE=()
declare -a CHECKSUM_LINES=()
declare -a SIZES=()
declare -a MTIMES=()

FOUND=0
for path in "$VDIR"/*; do
  [ -f "$path" ] || continue
  name="${path##*/}"

  # Never publish publish-metadata or signature sidecars as a download.
  case "$name" in
    SHA256SUMS|SHA256SUMS.*|*.sha256|*.sig|*.asc|*.json|*.txt|*.blockmap|*.part|*.tmp|*.download)
      continue ;;
  esac

  # Guard the JSON writer: only boring filenames reach it.
  if ! [[ "$name" =~ ^[A-Za-z0-9][A-Za-z0-9._+-]*$ ]]; then
    warn "skipping unsafe filename: $name"
    continue
  fi

  size="$(stat -c %s "$path")"
  if [ "$size" -le 0 ]; then
    warn "skipping empty file: $name"
    continue
  fi

  case "$name" in
    *.msi)      platform="windows"; kind="msi";      label="Installer (.msi)";        primary="true" ;;
    *.exe)      platform="windows"; kind="exe";      label="Installer (.exe)";        primary="false" ;;
    *.zip)      platform="windows"; kind="zip";      label="Portable (.zip)";         primary="false" ;;
    *.dmg)      platform="macos";   kind="dmg";      label="Disk image (.dmg)";       primary="true" ;;
    *.AppImage) platform="linux";   kind="appimage"; label="AppImage";                primary="true" ;;
    *.deb)      platform="linux";   kind="deb";      label="Debian package (.deb)";   primary="false" ;;
    *.rpm)      platform="linux";   kind="rpm";      label="RPM package (.rpm)";      primary="false" ;;
    *.tar.gz|*.tgz) platform="linux"; kind="tarball"; label="Tarball (.tar.gz)";     primary="false" ;;
    *) continue ;;
  esac

  case "$name" in
    *arm64*|*aarch64*) arch="aarch64" ;;
    *universal*)       arch="universal" ;;
    *amd64*|*x86_64*)  arch="x86_64" ;;
    *)                 arch="unknown" ;;
  esac

  sha="$(sha256sum "$path" | cut -d' ' -f1)"
  CHECKSUM_LINES+=("$sha  $name")
  SIZES+=("$size")
  MTIMES+=("$(stat -c %Y "$path")")
  JSON_FILE+=("$platform|$kind|$label|$name|$size|$sha|$primary|$arch")
  FOUND=$((FOUND + 1))
done

[ "$FOUND" -gt 0 ] || die "no publishable artefacts in $VDIR (leaving the old manifest untouched)" 2

# Newest artefact mtime is the release timestamp: stable across re-runs.
newest_mtime="$(printf '%s\n' "${MTIMES[@]}" | sort -n | tail -n 1)"
RELEASED_AT="$(date -u -d "@$newest_mtime" +%Y-%m-%dT%H:%M:%SZ)"

# Human-readable checksum file, sorted so a re-run is a no-op.
printf '%s\n' "${CHECKSUM_LINES[@]}" | sort -k2 > "$VDIR/SHA256SUMS.tmp"
mv "$VDIR/SHA256SUMS.tmp" "$VDIR/SHA256SUMS"
chmod 0644 "$VDIR/SHA256SUMS"

# --- build the JSON ---------------------------------------------------------

json_escape() {
  local s="${1//\\/\\\\}"
  s="${s//\"/\\\"}"
  s="${s//$'\n'/\\n}"
  s="${s//$'\r'/\\r}"
  s="${s//$'\t'/\\t}"
  printf '%s' "$s"
}

anchor="v${VERSION//./-}"
anchor="${anchor//+/}"

tmp="$(mktemp "$ROOT/.latest.json.XXXXXX")"
{
  printf '{\n'
  printf '  "product": "NexusRust",\n'
  printf '  "version": "%s",\n' "$(json_escape "$VERSION")"
  printf '  "channel": "%s",\n' "$(json_escape "$CHANNEL")"
  printf '  "released_at": "%s",\n' "$RELEASED_AT"
  printf '  "download_page": "%s/downloads.html",\n' "$SITE_URL"
  printf '  "notes_url": "%s/changelog.html#%s",\n' "$SITE_URL" "$anchor"
  printf '  "base_path": "/releases/v%s",\n' "$VERSION"
  printf '  "platforms": [\n'

  first_platform=1
  for pid in windows macos linux; do
    declare -a rows=()
    for row in "${JSON_FILE[@]}"; do
      IFS='|' read -r p _ _ _ _ _ _ _ <<< "$row"
      [ "$p" = "$pid" ] && rows+=("$row")
    done
    [ "${#rows[@]}" -gt 0 ] || continue

    case "$pid" in
      windows) plabel="Windows";  preq="Windows 10 22H2 or newer · WebView2 runtime" ;;
      macos)   plabel="macOS";    preq="macOS 12 or newer · universal (Apple Silicon + Intel)" ;;
      linux)   plabel="Linux";    preq="Linux x86_64 · AppImage bundles its own runtime; deb/rpm need WebKitGTK 4.1" ;;
    esac

    [ "$first_platform" -eq 1 ] || printf ',\n'
    first_platform=0
    printf '    {\n'
    printf '      "id": "%s",\n' "$pid"
    printf '      "label": "%s",\n' "$plabel"
    printf '      "requirement": "%s",\n' "$preq"

    declare -a archs=()
    for row in "${rows[@]}"; do
      IFS='|' read -r _ _ _ _ _ _ _ arch <<< "$row"
      case " ${archs[*]-} " in
        *" $arch "*) ;;
        *) archs+=("$arch") ;;
      esac
    done
    printf '      "architectures": ['
    a_first=1
    for arch in "${archs[@]}"; do
      [ "$a_first" -eq 1 ] || printf ', '
      a_first=0
      printf '"%s"' "$arch"
    done
    printf '],\n'

    printf '      "files": [\n'
    f_first=1
    for row in "${rows[@]}"; do
      IFS='|' read -r _ kind label fname fsize fsha fprimary _ <<< "$row"
      [ "$f_first" -eq 1 ] || printf ',\n'
      f_first=0
      printf '        {"kind": "%s", "label": "%s", "name": "%s",' "$kind" "$(json_escape "$label")" "$(json_escape "$fname")"
      printf ' "url": "/releases/v%s/%s",' "$VERSION" "$(json_escape "$fname")"
      printf ' "absolute_url": "%s/releases/v%s/%s",' "$SITE_URL" "$VERSION" "$(json_escape "$fname")"
      printf ' "size": %s, "sha256": "%s", "primary": %s}' "$fsize" "$fsha" "$fprimary"
    done
    printf '\n      ]\n'
    printf '    }'
  done
  printf '\n  ],\n'

  # Flat list for desktop auto-updaters: one row per artefact.
  printf '  "files": [\n'
  f_first=1
  for row in "${JSON_FILE[@]}"; do
    IFS='|' read -r platform kind label fname fsize fsha _ arch <<< "$row"
    [ "$f_first" -eq 1 ] || printf ',\n'
    f_first=0
    printf '    {"platform": "%s", "arch": "%s", "kind": "%s", "name": "%s",' "$platform" "$arch" "$kind" "$(json_escape "$fname")"
    printf ' "url": "%s/releases/v%s/%s",' "$SITE_URL" "$VERSION" "$(json_escape "$fname")"
    printf ' "size": %s, "sha256": "%s"}' "$fsize" "$fsha"
  done
  printf '\n  ],\n'

  printf '  "checksums": [\n'
  c_first=1
  for row in "${JSON_FILE[@]}"; do
    IFS='|' read -r _ _ _ fname _ fsha _ _ <<< "$row"
    [ "$c_first" -eq 1 ] || printf ',\n'
    c_first=0
    printf '    {"name": "%s", "sha256": "%s"}' "$(json_escape "$fname")" "$fsha"
  done
  printf '\n  ]\n'
  printf '}\n'
} > "$tmp"

chmod 0644 "$tmp"
mv "$tmp" "$OUT"

printf 'manifest: %s\n' "$OUT"
printf 'version:  %s (%s)\n' "$VERSION" "$CHANNEL"
printf 'artefacts: %s, released_at: %s\n' "$FOUND" "$RELEASED_AT"
printf 'checksums: %s\n' "$VDIR/SHA256SUMS"
