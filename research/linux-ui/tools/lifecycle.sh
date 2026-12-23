#!/usr/bin/env bash
# A quick check that a prototype closes to the tray, opens again from it and quits from it.
#   lifecycle.sh NAME -- COMMAND...
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
name=$1
shift 2
RUN=${RUN:-$HOME/w/run}
# shellcheck source=/dev/null
. "$RUN/env"
log="$RUN/$name-lifecycle.log"
PROTO_T0_MS=$(date +%s%3N) "$@" >"$log" 2>&1 &
pid=$!
for _ in $(seq 300); do grep -q first-frame "$log" && break; sleep 0.1; done
window=$(python3 "$here/xwin.py" find "$pid" Pacer)
echo "window $window"
python3 "$here/xwin.py" close "$window"
sleep 3
kill -0 "$pid" 2>/dev/null && echo "after close: running" || echo "after close: ENDED"
xwininfo -root -tree | grep -c '"Pacer"' | sed 's/^/windows named Pacer: /'
python3 "$here/sni.py" click Open
sleep 4
python3 "$here/xwin.py" find "$pid" Pacer >/dev/null && echo "after Open: a window" || echo "after Open: NO window"
python3 "$here/sni.py" click Quit
for _ in $(seq 50); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
kill -0 "$pid" 2>/dev/null && { echo "after Quit: STILL RUNNING"; kill "$pid"; } || echo "after Quit: ended"
