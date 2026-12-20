#!/bin/zsh
# The pictures of the README, into docs/screenshots (docs/screenshots.md says which and how).
#
# Only on a runner of GitHub's (.github/workflows/screenshots.yml), never on a Mac that somebody
# uses: it shows Pacer's window in front, adds a display, and changes the desktop picture, the
# clock of the Mac and its appearance. What the pictures show can be looked at anywhere, off-screen:
#
#   bin/dev-invented.py /tmp/acme --still --days 100 &      # and wait for "ready"
#   PACER_SOCKET=/tmp/acme/data/pacer.sock PACER_ISOLATED_DEFAULTS=1 \
#       make render-live STILL=1 SCOPES=all APP=$PWD/Build/Products/Debug/Pacer.app
set -u
ROOT=${0:A:h:h}
if [[ ${CI:-} != true ]]; then
    echo "Not here: this shows windows, and changes the clock and the desktop of the Mac it runs on."
    echo "  the README's pictures   gh workflow run screenshots.yml --ref <branch>"
    echo "  what they show          make render-live STILL=1 (bin/dev-screenshots.sh has the whole command)"
    exit 2
fi
OUT=$ROOT/docs/screenshots
WORK=$(mktemp -d)
fail() { print -r -- "ERROR: $*"; exit 1; }

# The widgets of this build show an invented file and nothing else (Widgets/WidgetFixtures.swift).
# By a setting over every target that only this script makes, so no build that ships can.
print -r -- 'SWIFT_ACTIVE_COMPILATION_CONDITIONS = $(inherited) PACER_WIDGET_FIXTURES' > "$WORK/fixtures.xcconfig"
XCODE_XCCONFIG_FILE=$WORK/fixtures.xcconfig make -C "$ROOT" verify || fail "the app does not build"
APP=$(print -rl -- "$ROOT"/Build/**/Products/Debug/Pacer.app(N) | head -1)
[[ -x $APP/Contents/MacOS/Pacer ]] || fail "no Pacer.app under Build/"

HELPER=$ROOT/Build/tools/pacer-screenshot-capture
mkdir -p "${HELPER:h}" "$OUT"
swiftc -O -import-objc-header "$ROOT/bin/screenshot-virtual-display.h" \
    "$ROOT/bin/pacer-screenshot-capture.swift" -o "$HELPER" || fail "the capture helper does not compile"

# Where the engine's history is. The folder is in the pictures, as the place of each project, so it
# is one that could be somebody's.
HISTORY=/Users/Shared/acme
REQUESTS=$WORK/requests
mkdir "$REQUESTS"
pids=()
cleanup() {
    touch "$REQUESTS/stop"
    (( $#pids )) && kill $pids 2>/dev/null
    wait
    rm -rf "$WORK" "$HISTORY"
}
trap cleanup EXIT

# wait_for PID COMMAND… : until the command succeeds. Not if the process ends before, nor for ever.
wait_for() {
    local pid=$1 && shift
    for _ in {1..3000}; do
        "$@" && return 0
        kill -0 $pid 2>/dev/null || return 1
        sleep 0.1
    done
    return 1
}

rm -rf "$HISTORY"
"$ROOT/bin/dev-invented.py" "$HISTORY" --still --days 100 > "$WORK/engine.log" 2>&1 & ENGINE=$!
pids+=($ENGINE)
wait_for $ENGINE grep -q '^ready' "$WORK/engine.log" || { cat "$WORK/engine.log"; fail "no engine with an invented history"; }

"$HELPER" "$REQUESTS" --virtual-display &
wait_for $! test -f "$REQUESTS/ready" || fail "the capture helper is not ready"

# The moment and the time zone of the engine, or a picture would say how long ago it was made.
still=("${(@f)$("$ROOT/bin/fixed-clock.sh")}")
env $still \
    PACER_SCREENSHOT_MODE=1 \
    PACER_SCREENSHOT_DIR="$OUT" \
    PACER_SCREENSHOT_CAPTURE_DIR="$REQUESTS" \
    PACER_SOCKET="$HISTORY/data/pacer.sock" \
    PACER_ISOLATED_DEFAULTS=1 \
    "$APP/Contents/MacOS/Pacer" & APP_PID=$!
# With a clock that stands, whatever waits for a time of day waits for ever. Not the job's whole hour.
( sleep 900; kill $APP_PID 2>/dev/null && echo "ERROR: the run hung, ended after 15 minutes" ) & pids+=($!)
wait $APP_PID || fail "the run failed (exit $?): the lines above say which picture"

"$ROOT/bin/widgetkit-sim-shots.sh" "$APP" "$REQUESTS" "$OUT" || fail "the widgets' pictures failed"
echo "Wrote the pictures to $OUT"
