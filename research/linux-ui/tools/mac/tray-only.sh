#!/usr/bin/env bash
# Only the menu bar part of measure-mac.sh again, for one program: open 2 min, closed 2 min,
# then memory and a minute of CPU.   tray-only.sh NAME BINARY
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../../.." && pwd)
name=$1 binary=$2
RUN=${RUN:-$HOME/w/run}
F=${F:-$HOME/d/h}
UI=${UI:-$HOME/w/ui}
out="$RUN/$name-tray-only.txt"
export PACER_SOCKET="$F/data/pacer.sock"
tmux kill-session -t daemon 2>/dev/null; sleep 1; rm -rf "$F"
tmux new -d -s daemon "cd $repo && python3 bin/dev-invented.py $F > $RUN/$name-tray-daemon.log 2>&1"
for _ in $(seq 300); do grep -q ready "$RUN/$name-tray-daemon.log" 2>/dev/null && break; sleep 0.5; done
sleep 20
"$binary" >/dev/null 2>&1 &
pid=$!
sleep 120
echo "open 2 min: $(python3 "$here/macstats.py" mem "$pid")" | tee "$out"
"$UI" close "$pid"
sleep 120
echo "menu bar only: $(python3 "$here/macstats.py" mem "$pid")" | tee -a "$out"
echo "menu bar only cpu 60 s: $(python3 "$here/macstats.py" cpu "$pid" 60)" | tee -a "$out"
kill "$pid"; wait "$pid" 2>/dev/null
tmux kill-session -t daemon 2>/dev/null
echo done >>"$out"
