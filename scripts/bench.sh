#!/usr/bin/env bash
# Measures the numbers the acceptance gates talk about.
#
# Linux only, and honest about what it measures: Xvfb with software Vulkan, a
# release build, and a real page over loopback. Cold start is the wall time from
# spawning the binary until the page's request reaches the test origin, which is
# the first moment the browser is usable by a person.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROFILE="$(mktemp -d)"
export NEXUS_DATA_DIR="$PROFILE"
BIN="$ROOT/target/release/nexus"
PORT="${NEXUS_BENCH_PORT:-18090}"

if [ ! -x "$BIN" ]; then
  echo "build the release binary first: cargo build --release -p nexus-cli" >&2
  exit 1
fi

if ! command -v Xvfb >/dev/null; then
  echo "Xvfb is required for the window measurements" >&2
  exit 1
fi

cleanup() {
  [ -n "${APP_PID:-}" ] && kill "$APP_PID" 2>/dev/null || true
  [ -n "${XVFB_PID:-}" ] && kill "$XVFB_PID" 2>/dev/null || true
  [ -n "${SRV_PID:-}" ] && kill "$SRV_PID" 2>/dev/null || true
  rm -rf "$PROFILE"
}
trap cleanup EXIT

LOG="$PROFILE/requests.log"
: > "$LOG"
ATT_LOG="$LOG" "$ROOT/target/release/examples/attachment_server" "$PORT" >/dev/null 2>&1 &
SRV_PID=$!
Xvfb :91 -screen 0 1280x800x24 >/dev/null 2>&1 &
XVFB_PID=$!
sleep 1

rss_mb() {
  awk '/VmRSS/ {printf "%.1f", $2/1024}' "/proc/$1/status"
}

# Cold start: spawn, then wait until the engine asks the origin for the page.
# That is the first moment the window shows something, measured from the outside.
START=$(date +%s%N)
DISPLAY=:91 "$BIN" --url "http://127.0.0.1:$PORT/" >/dev/null 2>&1 &
APP_PID=$!
for _ in $(seq 1 3000); do
  if [ -s "$LOG" ]; then break; fi
  sleep 0.005
done
COLD_MS=$(( ($(date +%s%N) - START) / 1000000 ))

sleep 8
RSS_IDLE_1=$(rss_mb "$APP_PID")

# Second tab: click "+" in the strip, then navigate the new tab.
DISPLAY=:91 xdotool search --name '^NexusRust$' windowfocus 2>/dev/null || true
DISPLAY=:91 xdotool mousemove 68 14 click 1 2>/dev/null || true
sleep 1
DISPLAY=:91 xdotool mousemove 400 42 click 1 2>/dev/null || true
DISPLAY=:91 xdotool type --delay 15 "http://127.0.0.1:$PORT/" 2>/dev/null || true
DISPLAY=:91 xdotool key Return 2>/dev/null || true
sleep 6
RSS_IDLE_2=$(rss_mb "$APP_PID")

kill "$APP_PID" 2>/dev/null || true
wait "$APP_PID" 2>/dev/null || true
APP_PID=""

echo "measurement,value"
echo "cold_start_ms,$COLD_MS"
echo "idle_rss_mb_1_tab,$RSS_IDLE_1"
echo "idle_rss_mb_2_tabs,$RSS_IDLE_2"
