#!/usr/bin/env bash
# Measures one prototype the way the others are measured, against a fresh invented history.
#   measure.sh NAME -- COMMAND...
# Needs session.sh running (X, the session bus, the tray watcher) and nothing else running.
# Writes $RUN/NAME/ (logs, pictures, results.txt). About 25 minutes; QUICK=1 shortens every
# stretch (idle 2+2 min, tray 1 min, busy 2 min) for the variants, about 10.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
name=$1
shift 2
RUN=${RUN:-$HOME/w/run}
F=${F:-$HOME/d/h}
out="$RUN/$name"
rm -rf "$out" && mkdir -p "$out"
# shellcheck source=/dev/null
. "$RUN/env"
export PACER_SOCKET="$F/data/pacer.sock"
results="$out/results.txt"
say() { echo "$*" | tee -a "$results"; }
stats() { python3 "$here/procstats.py" "$@"; }

daemon() { # a fresh history that ends now, the same every time (dev-invented.py's seed)
  tmux kill-session -t daemon 2>/dev/null || true
  sleep 1
  rm -rf "$F"
  tmux new -d -s daemon "cd $repo && python3 bin/dev-invented.py $F $* > $out/daemon$*.log 2>&1"
  for _ in $(seq 300); do grep -q ready "$out/daemon$*.log" 2>/dev/null && break; sleep 0.5; done
  # Let it finish what it does after it is ready (forecasts), as it would have long before a window.
  sleep 20
}

start() { # THEME LOG
  local theme=$1 log=$2
  : >"$log"
  PROTO_T0_MS=$(date +%s%3N) PROTO_THEME=$theme "${command[@]}" >"$log" 2>&1 &
  pid=$!
  for _ in $(seq 1200); do grep -q 'first-frame' "$log" && return 0; kill -0 "$pid" 2>/dev/null || return 1; sleep 0.05; done
  return 1
}
stop() { kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; sleep 1; }
picture() { # FILE
  local window
  window=$(python3 "$here/xwin.py" find "$pid" Pacer)
  import -window "$window" "$1"
}
command=("$@")

say "toolkit $name: ${command[*]}"
say "binary $(stat -c %s "${command[0]}") bytes"
daemon

# Starting: five times, the first one counted apart (its files are not in the page cache yet).
starts="1 2 3 4 5 6"
[ "${QUICK:-0}" = 1 ] && starts="1 2 3"
for nth in $starts; do
  start light "$out/start-$nth.log" || say "start $nth: no first frame marked within 60 s"
  sleep 2
  [ "$nth" = 1 ] && picture "$out/$name-light.png"
  stop
  say "start $nth: $(grep -h 'proto:' "$out/start-$nth.log" | tr '\n' ' ')"
done
start dark "$out/dark.log" && sleep 2 && picture "$out/$name-dark.png" && stop

# Open and idle.
start light "$out/idle.log" || say "idle: no first frame marked within 60 s"
began=$(date +%s)
stats libs "$pid" >"$out/libs.txt"
sleep $((began + 120 - $(date +%s)))
say "idle 2 min: $(stats mem "$pid")"
if [ "${QUICK:-0}" = 1 ]; then
  say "idle cpu 2-4 min: $(stats cpu "$pid" 120)"
  say "idle 4 min: $(stats mem "$pid")"
else
  sleep $((began + 300 - $(date +%s)))
  say "idle cpu 5-10 min: $(stats cpu "$pid" 300)"
  say "idle 10 min: $(stats mem "$pid")"
fi
picture "$out/$name-after-10-min.png"

# The tray: what a desktop would show of it.
python3 "$here/sni.py" items >"$out/tray.txt" 2>&1 || true
python3 "$here/sni.py" menu >>"$out/tray.txt" 2>&1 || true
busctl --user list 2>/dev/null | grep -iE 'StatusNotifier|NAME' >>"$out/tray.txt" || true
say "tray: $(tr '\n' '|' <"$out/tray.txt")"

# Closed: only the tray is left, as most of the time.
python3 "$here/xwin.py" close "$(python3 "$here/xwin.py" find "$pid" Pacer)"
sleep 5
if kill -0 "$pid" 2>/dev/null; then
  say "closed: the window went, the program stays"
  if [ "${QUICK:-0}" = 1 ]; then sleep 55; else sleep 115; fi
  say "tray only: $(stats mem "$pid")"
  say "tray only cpu 60 s: $(stats cpu "$pid" 60)"
  python3 "$here/sni.py" click Open >>"$out/tray.txt" 2>&1 || true
  sleep 5
  picture "$out/$name-reopened.png" && say "reopened from the tray's Open" || say "no window after Open"
  python3 "$here/sni.py" click Quit >>"$out/tray.txt" 2>&1 || true
  for _ in $(seq 100); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
  kill -0 "$pid" 2>/dev/null && say "Quit: still running" || say "Quit from the tray ended it"
else
  say "closed: the program ended with its window"
fi
stop

# Busy: an answer every two seconds and a reading every twenty, as the invented daemon's --busy.
daemon --busy
start light "$out/busy.log" || say "busy: no first frame marked within 60 s"
sleep 60
daemon_pid=$(pgrep -f "pacerd daemon" | head -1)
busy=300
[ "${QUICK:-0}" = 1 ] && busy=120
stats cpu "$daemon_pid" "$busy" >"$out/daemon-cpu.txt" &
daemon_stats=$!
say "busy cpu: $(stats cpu "$pid" "$busy")"
# Only that one: a bare `wait` would wait for the program too.
wait "$daemon_stats"
say "busy daemon cpu: $(cat "$out/daemon-cpu.txt")"
say "busy mem: $(stats mem "$pid")"
stop
tmux kill-session -t daemon 2>/dev/null || true
say "done"
