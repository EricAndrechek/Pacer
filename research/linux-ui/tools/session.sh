#!/usr/bin/env bash
# What a desktop would have, headless: an X server, a session bus and a tray watcher.
# Writes $RUN/env to source. Run it in tmux, it stays in the foreground: Ctrl-C ends all three.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
RUN=${RUN:-$HOME/w/run}
mkdir -p "$RUN"
rm -f "$RUN/bus"
Xvfb :99 -screen 0 1280x800x24 -nolisten tcp >"$RUN/xvfb.log" 2>&1 &
dbus-daemon --session --address="unix:path=$RUN/bus" --nofork >"$RUN/dbus.log" 2>&1 &
for _ in $(seq 50); do [ -S "$RUN/bus" ] && [ -e /tmp/.X11-unix/X99 ] && break; sleep 0.1; done
cat >"$RUN/env" <<EOF
export DISPLAY=:99
export DBUS_SESSION_BUS_ADDRESS=unix:path=$RUN/bus
export XDG_RUNTIME_DIR=$RUN/xdg
EOF
mkdir -p "$RUN/xdg" && chmod 700 "$RUN/xdg"
# shellcheck source=/dev/null
. "$RUN/env"
python3 "$here/sni.py" watch >"$RUN/watcher.log" 2>&1 &
trap 'kill $(jobs -p) 2>/dev/null' EXIT
wait
