#!/usr/bin/env bash
#
# dev-render-live.sh — draw Pacer's own views, with the numbers a daemon has, to PNGs. For
# looking at the app without asking a human to look at it, and without a window, a click or the
# front: `LiveRenderMode`.
#
#   bin/dev-render-live.sh [scopes] [outdir]      (or: make render-live)
#
#   scopes               `auto` (all accounts together, then each; the default), or a comma-separated
#                        list of `all` and account ids
#   PACER_RENDER_PAGES   only these pages, as `menu,label` (`LiveRenderMode.Page`). make: PAGES=
#   PACER_RENDER_WINDOW  the limit whose compare panel PAGES=compare opens, as `seven_day`.
#   PACER_RENDER_APP     the Pacer.app to draw with, instead of the installed one. make: APP=
#   PACER_RENDER_HOLD    draw nothing to a file: keep each page mounted for so many seconds and say
#                        what that cost: processor, memory and its peak, what was asked of the
#                        daemon and which reads were drawn again. make: HOLD=
#                        With scopes named the pages are held for each in turn (a walk of the tabs
#                        and a switch of the account); PAGES=open is all that is there while the
#                        window is open, and strip, pace, today, days the Dashboard's cards apart.
#   PACER_RENDER_SETTINGS settings for this run only, which it does not keep:
#                        `pacer.models.grouping=family pacer.history.range=7d`. make: SETTINGS=
#   PACER_WIDGET_FILE    what the widgets are drawn from; the one that bin/dev-invented.py names
#   PACER_SOCKET         another daemon than this Mac's own. Nothing is ever written to either.
#   PACER_RENDER_STILL   with the clock of the README's pictures, for the history that
#                        bin/dev-invented.py --still made. make: STILL=1
#
# A build that nobody signed may not read Pacer's settings, and macOS would ask the person at the
# Mac about it: run it with PACER_ISOLATED_DEFAULTS=1.
#
# It runs beside the Pacer that the person works with and never stops it. An open that reaches the
# render is handed on to that one (`LaunchHandoff`; the `Handoff` lines are printed below).
set -euo pipefail

SCOPES="${1:-auto}"
OUT="${2:-$(pwd)/screenshots/live}"
APP="${PACER_RENDER_APP:-/Applications/Pacer.app}"
BIN="$APP/Contents/MacOS/Pacer"

[ -x "$BIN" ] || { echo "no Pacer at $BIN — run 'make install' first, or name one with APP="; exit 1; }
# An app from before the daemon does not know PACER_SOCKET: it would draw the numbers of the person
# at this Mac where an invented history was meant.
[ -x "$APP/Contents/MacOS/pacerd" ] || { echo "$APP is from before the daemon. Build one with 'make verify' and name it with APP="; exit 1; }
[ -z "${PACER_SOCKET:-}" ] || [ -n "${PACER_RENDER_APP:-}" ] || { echo "PACER_SOCKET without APP=: name the app that is to draw"; exit 1; }

mkdir -p "$OUT"
# Or the last run's would be listed as this one's. Only this script's own (live-<page>-<scope>):
# the folder can be any.
rm -f "$OUT"/live-*.png

settings=()
for setting in ${PACER_RENDER_SETTINGS:-}; do settings+=("-${setting%%=*}" "${setting#*=}"); done

still=()
if [ -n "${PACER_RENDER_STILL:-}" ]; then
  while IFS= read -r line; do still+=("$line"); done < <("$(dirname "${BASH_SOURCE[0]}")/fixed-clock.sh")
fi

# The allocator as the app has it: Launch Services starts Pacer with the `LSEnvironment` of its
# Info.plist, and a binary started from here gets none of that. Without it the heap keeps more of
# what it freed: after a walk of the tabs the label alone read 81 MB, and 58 MB with it.
echo "==> Rendering scopes [$SCOPES] to $OUT"
env ${still[@]+"${still[@]}"} \
  MallocSpaceEfficient="${MallocSpaceEfficient:-1}" \
  PACER_SCREENSHOT_MODE=1 \
  PACER_RENDER_LIVE="$SCOPES" \
  PACER_SCREENSHOT_DIR="$OUT" \
  "$BIN" ${settings[@]+"${settings[@]}"} > "$OUT/.render.log" 2>&1 && status=0 || status=$?
grep -E '^\[Pacer (render|live-render)\]|\[render:Handoff\]' "$OUT/.render.log" || true
rm -f "$OUT/.render.log"

[ -z "${PACER_RENDER_HOLD:-}" ] || exit "$status"
echo
ls -1 "$OUT"/live-*.png 2>/dev/null | sed 's|^|    |' || echo "    (nothing rendered)"
[ "$status" -eq 0 ] || { echo "render failed (exit $status)" >&2; exit "$status"; }
