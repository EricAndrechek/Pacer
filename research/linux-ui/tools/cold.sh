#!/usr/bin/env bash
# First frame with nothing of the program in the page cache: the caches are dropped before each
# launch (sudo), three times for each toolkit, against one invented daemon.
#   cold.sh NAME...   (the binaries in NAME/target/release/pacer-NAME)
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/.."
RUN=${RUN:-$HOME/w/run}
F=${F:-$HOME/d/h}
repo=$(cd "$here/../../.." && pwd)
# shellcheck source=/dev/null
. "$RUN/env"
export PACER_SOCKET="$F/data/pacer.sock"
tmux kill-session -t daemon 2>/dev/null; sleep 1; rm -rf "$F"
tmux new -d -s daemon "cd $repo && python3 bin/dev-invented.py $F > $RUN/cold-daemon.log 2>&1"
for _ in $(seq 300); do grep -q ready "$RUN/cold-daemon.log" 2>/dev/null && break; sleep 0.5; done
sleep 20
for name in "$@"; do
  for nth in 1 2 3; do
    sync; echo 3 | sudo tee /proc/sys/vm/drop_caches >/dev/null
    log="$RUN/cold-$name-$nth.log"; : >"$log"
    PROTO_T0_MS=$(date +%s%3N) "./$name/target/release/pacer-$name" >"$log" 2>&1 &
    pid=$!
    for _ in $(seq 1200); do grep -q first-frame "$log" && break; sleep 0.05; done
    echo "cold $name $nth: $(grep -h 'proto:' "$log" | tr '\n' ' ')"
    kill "$pid"; wait "$pid" 2>/dev/null; sleep 2
  done
done | tee "$RUN/cold.txt"
tmux kill-session -t daemon 2>/dev/null
