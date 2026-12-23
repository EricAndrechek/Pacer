#!/usr/bin/env bash
# Launches one prototype, waits for its first frame with data, and takes a picture of its window.
#   shot.sh NAME THEME OUT.png -- COMMAND...
# Leaves it running and prints its pid when KEEP=1; ends it otherwise.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
name=$1 theme=$2 out=$3
shift 4
RUN=${RUN:-$HOME/w/run}
# shellcheck source=/dev/null
. "$RUN/env"
log="$RUN/$name-$theme.log"
PROTO_T0_MS=$(date +%s%3N) PROTO_THEME=$theme "$@" >"$log" 2>&1 &
pid=$!
for _ in $(seq 600); do grep -q 'first-frame' "$log" && break; kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
grep 'proto:' "$log" || true
window=$(python3 "$here/xwin.py" find "$pid" Pacer)
# Settle: fonts, a second layout pass, the web view's paint.
sleep "${SETTLE:-3}"
import -window "$window" "$out"
echo "picture $out of window $window"
if [ "${KEEP:-0}" = 1 ]; then echo "pid $pid"; else kill "$pid"; wait "$pid" 2>/dev/null || true; fi
