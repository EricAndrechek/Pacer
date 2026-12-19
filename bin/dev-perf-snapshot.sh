#!/usr/bin/env bash
#
# dev-perf-snapshot.sh — what Pacer costs this Mac right now: processor time and memory of the
# app and of its engine, where the app spends its time, and what it says of hangs. Only looks,
# from outside: no window, click or focus.
#
#   bin/dev-perf-snapshot.sh [seconds]     (or: make perf-snapshot)   30 seconds by default
#
# Everything lands in ~/Library/Logs/Pacer/perf-snapshots/<time>/, with `summary.txt` the file
# to read.
set -euo pipefail

SECONDS_LONG="${1:-30}"
LOG_DIR="$HOME/Library/Logs/Pacer"
OUT="$LOG_DIR/perf-snapshots/$(date +%Y%m%d-%H%M%S)"

APP="$(pgrep -U "$(id -u)" -f '/Pacer\.app/Contents/MacOS/Pacer$' | head -1 || true)"
[ -n "$APP" ] || { echo "Pacer is not running" >&2; exit 1; }
# Whichever answers, as it can be another Pacer's (`pacer setup`).
ENGINE="$(lsof -t "$HOME/Library/Application Support/pacer-core/pacer.sock" 2>/dev/null | head -1 || true)"
mkdir -p "$OUT"

# Processor time since the process began, in seconds: the difference is exact, where `top` guesses.
used() { ps -o time= -p "$1" | awk '{ n = split($1, t, ":"); s = 0; for (i = 1; i <= n; i++) s = s * 60 + t[i]; print s }'; }
footprint_of() { footprint "$1" 2>/dev/null | awk '/Footprint:/ { for (i = 1; i <= NF; i++) if ($i == "Footprint:") print $(i + 1), $(i + 2) }' | head -1; }

app_before="$(used "$APP")"
engine_before=0
[ -z "$ENGINE" ] || engine_before="$(used "$ENGINE")"
sample "$APP" "$SECONDS_LONG" -mayDie -file "$OUT/sample.txt" >/dev/null 2>&1 || sleep "$SECONDS_LONG"

line() { # <name> <pid> <processor time before>
  local after; after="$(used "$2")"
  awk -v name="$1" -v pid="$2" -v a="$3" -v b="$after" -v s="$SECONDS_LONG" -v mem="$(footprint_of "$2")" \
    'BEGIN { printf "  %-7s pid %-6s %6.2f%% of one core   %s\n", name, pid, (b - a) / s * 100, mem }'
}
{
  echo "Pacer over ${SECONDS_LONG} s"
  line app "$APP" "$app_before"
  if [ -n "$ENGINE" ]; then line engine "$ENGINE" "$engine_before"; else echo "  engine  none answers"; fi
  echo
  echo "Last hangs and stalls in the log"
  grep -hE '\[(Hang|MainThread)\]' "$LOG_DIR/Pacer.err.log" 2>/dev/null | tail -10 | sed 's/^/  /' || true
} | tee "$OUT/summary.txt"
echo
echo "In $OUT (sample.txt: where the app spent its time)"
