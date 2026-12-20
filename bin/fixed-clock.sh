#!/usr/bin/env bash
#
# fixed-clock.sh — the moment and the time zone of the README's pictures (`ScreenshotClock`, the
# only copy of both), as variables for a program whose clock has to stand still at it:
#
#   env "${still[@]}" program      with still=() filled from these lines, as bin/dev-render-live.sh does
#
# The clock is bin/fixed-clock.c, put under the program from outside, so that neither Pacer.app nor
# the engine has a door for it. It is built here when it is not there yet. That works for a program
# without hardened runtime, as `make verify` and `make vendor` build them, and for no release.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LIB="$ROOT/Build/tools/libfixedclock.dylib"
CLOCK="$ROOT/PacerCore/Sources/PacerCore/Util/PacerClock.swift"

if [ ! -f "$LIB" ] || [ "$ROOT/bin/fixed-clock.c" -nt "$LIB" ]; then
  mkdir -p "$(dirname "$LIB")"
  # Beside it first: two runs may build it at once.
  clang -dynamiclib -O2 -framework CoreFoundation -o "$LIB.$$" "$ROOT/bin/fixed-clock.c"
  mv "$LIB.$$" "$LIB"
fi
now=$(sed -n 's/.*fixedNowUnix: TimeInterval = \([0-9_]*\).*/\1/p' "$CLOCK" | tr -d _)
zone=$(sed -n 's/.*timeZoneID = "\(.*\)".*/\1/p' "$CLOCK")
[ -n "$now" ] && [ -n "$zone" ] || { echo "fixed-clock.sh: no moment in $CLOCK" >&2; exit 1; }
printf '%s\n' "DYLD_INSERT_LIBRARIES=$LIB" "PACER_FIXED_NOW=$now" "TZ=$zone"
