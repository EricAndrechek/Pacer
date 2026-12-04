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
#     have a script.
#
# It opens the store READ-ONLY and sets the view scope ephemerally, so it
# cannot write the user's data or leave their dashboard on a different account.
set -euo pipefail

SCOPES="${1:-auto}"
OUT="${2:-$(pwd)/screenshots/live}"
# The installed app by default. `PACER_RENDER_APP` (make: `RENDER_APP=`) renders
# a branch's own `make app` build instead, so a UI change can be looked at
# without installing it over the owner's app. Same render mode either way:
# read-only store, no window, never activated.
APP="${PACER_RENDER_APP:-/Applications/Pacer.app}"
BIN="$APP/Contents/MacOS/Pacer"

[ -x "$BIN" ] || { echo "no Pacer at $BIN — run 'make install' (or 'make app' for RENDER_APP) first"; exit 1; }

# Re-open the user's Pacer no matter how this exits. `-g` so it comes back
# without stealing focus.
#
# Only when it is NOT already running. `open` on a running Pacer is not a
# no-op: it delivers a reopen event, and `applicationShouldHandleReopen`
# answers it by bringing the dashboard back, so a render (or anything that
# copies this script) would pop the owner's window up on every run.
ensure_running() { pgrep -xq Pacer || open -g -a Pacer 2>/dev/null || true; }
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
grep -E '^\[Pacer (render|live-render)\]' "$OUT/.render.log" || true
rm -f "$OUT/.render.log"

echo
ls -1 "$OUT"/*.png 2>/dev/null | sed 's|^|    |' || echo "    (nothing rendered)"
[ "${status:-0}" -eq 0 ] || { echo "render failed (exit $status)" >&2; exit "$status"; }
