#!/usr/bin/env bash
#
# dev-render-live.sh — render Pacer's real cards, against the real store, to
# PNGs. For looking at the app without asking a human to look at it.
#
#   bin/dev-render-live.sh [scopes] [outdir]      (or: make render-live)
#
# `scopes` is `auto` (all-accounts plus every account, the default), or a
# comma-separated list of `all` and account ids. Output defaults to
# ./screenshots/live. `PACER_RENDER_PAGES=menu,pace` (make: `PAGES=`) renders
# only those pages (`LiveRenderMode.Page`); `menu` is the menu bar's dropdown,
# written as live-menu-<scope>.png. The live meter is built once from the
# read-only store first, so the renders show estimates as the app does.
# `PACER_RENDER_UNPRICED=<model>,…` (make: `UNPRICED=`) draws those models as
# having no price yet, so the "price pending" mark shows on real rows.
#
# Why this is a script and not a one-liner
# ---------------------------------------
# It runs a SECOND PROCESS OF THE SAME BUNDLE beside the app the user is
# working in, and getting that wrong is disruptive in a way that is not
# obvious until someone is staring at it:
#
#   - The render process must be `.prohibited`, not `.accessory`. With
#     `.accessory`, macOS still treats it as an activatable instance of Pacer —
#     launching it pulled the real window onto the active Space and left it out
#     of place when the render exited. `LiveRenderMode` sets this; the note is
#     here because the symptom shows up at the command line.
#   - The real app is re-opened on the way out, whatever happens — success,
#     failure, or Ctrl-C. That is the `trap`, and it is the whole reason to
#     have a script. Only if it is not running: the user may have opened
#     Pacer during the render, and an open that reaches the render is handed
#     on to a real Pacer, started then if need be (`LaunchHandoff`; the
#     render's `Handoff` log lines are printed below).
#
# It opens the store READ-ONLY and sets the view scope ephemerally, so it
# cannot write the user's data or leave their dashboard on a different account.
set -euo pipefail

SCOPES="${1:-auto}"
OUT="${2:-$(pwd)/screenshots/live}"
APP="/Applications/Pacer.app"
BIN="$APP/Contents/MacOS/Pacer"

[ -x "$BIN" ] || { echo "no installed Pacer at $BIN — run 'make install' first"; exit 1; }

# Re-open the user's Pacer no matter how this exits. `-g` so it comes back
# without stealing focus.
#
# Only when it is NOT already running. `open` on a running Pacer is not a
# no-op: it delivers a reopen event, and `applicationShouldHandleReopen`
# answers it by bringing the dashboard back, so a render (or anything that
# copies this script) would pop the owner's window up on every run.
#
# "Running" means the user's own Pacer: the process holding the instance lock,
# which records its pid in the lock file (`InstanceLock`). Not `pgrep -x
# Pacer`, which also matches a diagnostic process of the bundle (another
# render, a probe). And `-n`, because a plain `open` goes to whichever process
# of the bundle Launch Services picks, and a diagnostic one would only hand it
# on, activating what it starts. An installed build from before the lock has
# no lock file and keeps the old test, and the plain `open` its gate expects:
# with `-n` beside a running Pacer, that gate brings the running one forward.
LOCK="$HOME/Library/Group Containers/YZXWMJ5VBY.com.ericandrechek.pacer/instance.lock"
real_pacer_running() {
  [ -f "$LOCK" ] || { pgrep -xq Pacer; return; }
  local pid comm
  pid=$(tr -dc '0-9' < "$LOCK" 2>/dev/null | head -c 10)
  [ -n "$pid" ] || return 1
  comm=$(ps -p "$pid" -o comm= 2>/dev/null) || return 1
  [ "${comm##*/}" = Pacer ]
}
# `open` hands the app it starts its own environment, and make exports
# PACER_RENDER_PAGES and friends to this script: start the user's Pacer without
# any launch-mode variable (`LaunchMode.isLaunchModeVariable`, the same rule;
# LaunchModeEnvironmentTests holds the two together), or it could start as a
# diagnostic run itself (#570).
open_users_pacer() {
  local strip=() v
  for v in $(compgen -e); do
    case "$v" in PACER_*|DYLD_*|TZ|CLAUDE_CONFIG_DIR) strip+=(-u "$v");; esac
  done
  env ${strip[@]+"${strip[@]}"} open "$@"
}
ensure_running() {
  real_pacer_running && return 0
  if [ -f "$LOCK" ]; then open_users_pacer -n -g "$APP"; else open_users_pacer -g "$APP"; fi 2>/dev/null || true
}
restore() { ensure_running; }
trap restore EXIT INT TERM

mkdir -p "$OUT"
# Stale PNGs from an earlier run would be listed as this one's output.
# Only this script's own renders (LiveRenderMode names them live-<page>-<scope>):
# $OUT can be any folder the caller passes, and other PNGs in it are not ours.
rm -f "$OUT"/live-*.png

# The render opens the store read-only, and SwiftData needs a *write* to apply
# a schema migration — so the first render after a model change fails until the
# app has launched once and migrated. Make sure it has.
ensure_running

echo "==> Rendering scopes [$SCOPES] to $OUT"
PACER_SCREENSHOT_MODE=1 \
PACER_RENDER_LIVE="$SCOPES" \
PACER_SCREENSHOT_DIR="$OUT" \
  "$BIN" > "$OUT/.render.log" 2>&1 && status=0 || status=$?
grep -E '^\[Pacer (render|live-render)\]|\[render:Handoff\]' "$OUT/.render.log" || true
rm -f "$OUT/.render.log"

echo
ls -1 "$OUT"/*.png 2>/dev/null | sed 's|^|    |' || echo "    (nothing rendered)"
[ "${status:-0}" -eq 0 ] || { echo "render failed (exit $status)" >&2; exit "$status"; }
