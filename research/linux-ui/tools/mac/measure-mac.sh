#!/usr/bin/env bash
# measure.sh's protocol on macOS: one prototype, against a fresh invented history.
#   measure-mac.sh NAME -- COMMAND...
# Only on a disposable macOS box with nobody at it, started from an ssh session that may record
# the screen and use Accessibility (`ui` opens menus and closes windows). Writes $RUN/NAME/.
# Memory is phys_footprint (macOS has no PSS), summed over the program and its WebKit processes.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../../.." && pwd)
name=$1
shift 2
RUN=${RUN:-$HOME/w/run}
F=${F:-$HOME/d/h}
UI=${UI:-$HOME/w/ui}
out="$RUN/$name"
rm -rf "$out" && mkdir -p "$out"
export PACER_SOCKET="$F/data/pacer.sock"
results="$out/results.txt"
say() { echo "$*" | tee -a "$results"; }
stats() { python3 "$here/macstats.py" "$@"; }
now_ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time * 1000'; }

daemon() { # a fresh history that ends now, the same every time (dev-invented.py's seed)
  tmux kill-session -t daemon 2>/dev/null || true
  sleep 1
  rm -rf "$F"
  tmux new -d -s daemon "cd $repo && python3 bin/dev-invented.py $F $* > $out/daemon$*.log 2>&1"
  for _ in $(seq 300); do grep -q ready "$out/daemon$*.log" 2>/dev/null && break; sleep 0.5; done
  sleep 20
}

start() { # THEME LOG
  local theme=$1 log=$2
  : >"$log"
  PROTO_T0_MS=$(now_ms) PROTO_THEME=$theme "${command[@]}" >"$log" 2>&1 &
  pid=$!
  for _ in $(seq 1200); do grep -q 'first-frame' "$log" && return 0; kill -0 "$pid" 2>/dev/null || return 1; sleep 0.05; done
  return 1
}
stop() { kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; sleep 2; }
picture() { # FILE
  local window
  window=$("$UI" find "$pid") && screencapture -x -o -l "$window" "$1"
}
command=("$@")

say "toolkit $name: $(basename "${command[0]}")"
say "binary $(stat -f %z "${command[0]}") bytes"
otool -L "${command[0]}" | tail -n +2 | awk '{print $1}' >"$out/libs.txt"
daemon

# Cold: nothing of it in the file cache (`purge`), three times.
for nth in 1 2 3; do
  sync && sudo -n purge
  start light "$out/cold-$nth.log" || say "cold $nth: no first frame marked within 60 s"
  sleep 2
  stop
  say "cold $nth: $(grep -h 'proto:' "$out/cold-$nth.log" | grep -E 'main-ms|first-frame' | tr '\n' ' ')"
done
# Warm: five more.
for nth in 1 2 3 4 5; do
  start light "$out/start-$nth.log" || say "start $nth: no first frame marked within 60 s"
  sleep 2
  if [ "$nth" = 1 ]; then picture "$out/$name-light.png" || say "no light picture"; fi
  stop
  say "start $nth: $(grep -h 'proto:' "$out/start-$nth.log" | grep -E 'main-ms|first-frame' | tr '\n' ' ')"
done
start dark "$out/dark.log" || say "dark: no first frame marked within 60 s"
sleep 2
picture "$out/$name-dark.png" || say "no dark picture"
stop

# Open and idle.
start light "$out/idle.log" || say "idle: no first frame marked within 60 s"
began=$(date +%s)
sleep $((began + 120 - $(date +%s)))
say "idle 2 min: $(stats mem "$pid")"
sleep $((began + 300 - $(date +%s)))
say "idle cpu 5-10 min: $(stats cpu "$pid" 300)"
say "idle 10 min: $(stats mem "$pid")"
picture "$out/$name-after-10-min.png" || true

# The menu bar item, as a person would open it.
"$UI" menu "$pid" >"$out/menu.txt" 2>&1 || true
say "menu: $(tr '\n' '|' <"$out/menu.txt")"

# Closed: only the menu bar item is left.
"$UI" close "$pid" || say "close: no close button"
sleep 5
if kill -0 "$pid" 2>/dev/null; then
  say "closed: the window went, the program stays ($("$UI" find "$pid" >/dev/null && echo 'a window is still on screen' || echo 'no window on screen'))"
  sleep 115
  say "menu bar only: $(stats mem "$pid")"
  say "menu bar only cpu 60 s: $(stats cpu "$pid" 60)"
  "$UI" click "$pid" Open >>"$out/menu.txt" 2>&1 || true
  sleep 5
  picture "$out/$name-reopened.png" && say "reopened from the menu's Open" || say "no window after Open"
  "$UI" click "$pid" Quit >>"$out/menu.txt" 2>&1 || true
  for _ in $(seq 100); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
  kill -0 "$pid" 2>/dev/null && say "Quit: still running" || say "Quit from the menu ended it"
else
  say "closed: the program ended with its window"
fi
stop

# Busy: an answer every two seconds and a reading every twenty, as the invented daemon's --busy.
daemon --busy
start light "$out/busy.log" || say "busy: no first frame marked within 60 s"
sleep 60
daemon_pid=$(pgrep -f "pacerd daemon" | head -1)
stats cpu "$daemon_pid" 300 >"$out/daemon-cpu.txt" &
daemon_stats=$!
say "busy cpu: $(stats cpu "$pid" 300)"
wait "$daemon_stats"
say "busy daemon cpu: $(cat "$out/daemon-cpu.txt")"
say "busy mem: $(stats mem "$pid")"
say "busy: the menu's rows were set $(grep -c 'menu rows' "$out/busy.log" || true) times"
stop
tmux kill-session -t daemon 2>/dev/null || true
say "done"
