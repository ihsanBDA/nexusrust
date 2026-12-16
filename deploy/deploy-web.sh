#!/usr/bin/env bash
# Publish the static site and refresh the release manifest, then reload nginx.
#
# Run inside the web container (or any host that holds /var/www/nexusrust):
#   ./deploy/deploy-web.sh
#   ./deploy/deploy-web.sh --src /path/to/checkout/website --root /var/www/nexusrust
#   ./deploy/deploy-web.sh --skip-nginx        # dry run on a laptop
#
# What it does, in order:
#   1. rsync website/ -> <root>/public (delete removed files, fix permissions)
#   2. regenerate <root>/releases/latest.json if any release exists
#   3. nginx -t and systemctl reload nginx
#   4. local HTTP smoke check

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

SRC="$REPO_DIR/website"
ROOT="/var/www/nexusrust"
SKIP_NGINX=0
SITE_URL="${SITE_URL:-https://nexusrust.defortz.my.id}"

say() { printf '==> %s\n' "$1"; }
die() { printf 'deploy-web: %s\n' "$1" >&2; exit 1; }
warn() { printf 'deploy-web: %s\n' "$1" >&2; }

while [ $# -gt 0 ]; do
  case "$1" in
    --src) SRC="${2:-}"; shift 2 ;;
    --root) ROOT="${2:-}"; shift 2 ;;
    --skip-nginx) SKIP_NGINX=1; shift ;;
    -h|--help) sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done

SRC="$(cd "$SRC" 2>/dev/null && pwd)" || die "source directory not found"
[ -f "$SRC/index.html" ] || die "$SRC/index.html missing: is this the website directory?"
command -v rsync >/dev/null || die "rsync is required (apt-get install rsync)"

PUBLIC="$ROOT/public"
RELEASES="$ROOT/releases"

if [ "$SKIP_NGINX" -eq 0 ]; then
  [ "$(id -u)" -eq 0 ] || die "run as root, or pass --skip-nginx"
fi

mkdir -p "$PUBLIC" "$RELEASES"

# --- 1. site ---------------------------------------------------------------

say "Publishing $SRC -> $PUBLIC"
rsync -a --delete --chmod=D755,F644 \
  --exclude '.DS_Store' --exclude '*.swp' --exclude '*~' --exclude '.hallmark' \
  "$SRC"/ "$PUBLIC"/

if [ "$(id -u)" -eq 0 ]; then
  chown -R root:www-data "$PUBLIC" "$RELEASES" 2>/dev/null || \
    warn "could not chown to root:www-data (group missing?)"
fi

# --- 2. manifest -----------------------------------------------------------

MANIFEST="$REPO_DIR/scripts/release/generate-manifest.sh"
if [ -x "$MANIFEST" ]; then
  if find "$RELEASES" -mindepth 2 -maxdepth 2 -type f -print -quit | grep -q .; then
    say "Regenerating latest.json"
    "$MANIFEST" --root "$RELEASES" --site-url "$SITE_URL"
  else
    warn "no release artefacts under $RELEASES — keeping the download page in its empty state"
  fi
else
  warn "$MANIFEST not executable; skipped manifest generation"
fi

# --- 3. nginx --------------------------------------------------------------

if [ "$SKIP_NGINX" -eq 1 ]; then
  say "Skipping nginx (--skip-nginx)"
else
  command -v nginx >/dev/null || die "nginx is not installed"
  say "Validating and reloading nginx"
  nginx -t
  systemctl reload nginx
fi

# --- 4. smoke check --------------------------------------------------------

if [ "$SKIP_NGINX" -eq 0 ] && command -v curl >/dev/null; then
  code="$(curl -fsS -o /dev/null -w '%{http_code}' http://127.0.0.1/ || true)"
  manifest="$([ -f "$RELEASES/latest.json" ] && echo present || echo 'not published yet')"
  printf '\nLocal check: HTTP %s · manifest: %s\n' "${code:-failed}" "$manifest"
  [ "$code" = "200" ] || die "local smoke check failed (HTTP ${code:-none})"
fi

say "Done"
printf 'site:     %s\nreleases: %s\n' "$PUBLIC" "$RELEASES"
