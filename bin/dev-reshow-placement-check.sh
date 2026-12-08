#!/bin/bash
# The on-machine check for #586: a dashboard Pacer closed at launch (it was
# closed at quit) and that is then shown again comes back at its remembered
# frame, not at SwiftUI's default.
#
# It CLOSES THE DASHBOARD AND QUITS AND RELAUNCHES THE RUNNING PACER, so it
# runs only with the machine owner's go-ahead, for that run (AGENTS.md, "Never
# take over the machine"). Bare, it prints its plan and exits. APPROVED=1 runs
# it. Under a minute. The verdict is read from the window server's list
# (CGWindowListCopyWindowInfo: bounds only, no pixels, through
# bin/pacer-window-frames.swift) and from the log, never from a picture. The
# dashboard is closed and reopened by Pacer itself, on its own distributed
# request (bin/pacer-select-tab.swift --window), as `make record` does: no
# input events, no activation.
#
# Install the build under test first (`make install`).
set -uo pipefail

APP="/Applications/Pacer.app"
DOMAIN="com.ericandrechek.pacer"
LOG="$HOME/Library/Logs/Pacer/Pacer.err.log"
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"

plan() {
    cat <<EOF
Dashboard re-show placement check (#586). With APPROVED=1 it will, in under
a minute:

  0. Check that one Pacer is running and that it remembers a dashboard frame
     (PacerMainWindowFrame) on a connected display. If not, stop and change
     nothing.
  1. If the dashboard is open, ask Pacer to close it (its own "close"
     request). Pass: no Pacer window on screen within 5 s.
  2. Quit Pacer the way make install does (bin/dev-quit-app.sh). Pass: it
     recorded the dashboard as closed (PacerMainWindowWasOpen = 0), so the
     launch closes SwiftUI's window: the #586 scenario.
  3. Launch it in the background: open -g (it is not running, so a launch).
  4. Wait up to 15 s for a dashboard window, then 3 s for the placement hold
     to finish. Pass: its frame is the remembered frame (to 1 pt), read from
     the window server's list. If no window appears (the launch close held
     this time), ask Pacer to reopen it in the background (its own "reopen"
     request) and judge that showing instead.
  5. Print the [Placement] log lines since the launch. Pass: one names what
     showed the dashboard that was closed at launch.

What you will see: the dashboard closes, the menu-bar item disappears and
comes back, and the dashboard reappears where you keep it. Nothing is clicked
or typed, and Pacer never takes the front. Leaves Pacer running, with the
dashboard open if it was open before (closed again otherwise).

Run it with: APPROVED=1 $0
EOF
}

if [ "${APPROVED:-}" != "1" ]; then
    plan
    exit 0
fi

WORK="$(mktemp -d)"
WAS_SHOWN=0
finish() {
    # Pacer keeps recording only while it runs; never leave it quit.
    pgrep -xq Pacer || open -g "$APP" 2>/dev/null || true
    # Closed before the run: closed after it.
    if [ "$WAS_SHOWN" = "0" ] && [ -x "$WORK/request" ] && pgrep -xq Pacer; then
        "$WORK/request" --window close 2>/dev/null || true
    fi
    rm -rf "$WORK"
}
trap finish EXIT

swiftc -O "$REPO_ROOT/bin/pacer-window-frames.swift" -o "$WORK/frames" 2>/dev/null \
    || { echo "STOP  could not build bin/pacer-window-frames.swift"; exit 2; }
swiftc -O "$REPO_ROOT/bin/pacer-select-tab.swift" -o "$WORK/request" 2>/dev/null \
    || { echo "STOP  could not build bin/pacer-select-tab.swift"; exit 2; }

FAILED=0
pass() { echo "PASS  $*"; }
fail() { echo "FAIL  $*"; FAILED=1; }
pacer_pid() { pgrep -x Pacer | head -1; }
pacer_running() { pgrep -xq Pacer; }
# Pacer's normal-level windows on screen, "x y w h" each, Cocoa coordinates.
frames() { local p; p="$(pacer_pid)"; [ -n "$p" ] && "$WORK/frames" "$p"; }
dashboard_shown() { [ -n "$(frames)" ]; }
dashboard_hidden() { [ -z "$(frames)" ]; }
wait_until() {   # seconds, command...
    local limit="$1"; shift
    local end=$(( $(date +%s) + limit ))
    while [ "$(date +%s)" -lt "$end" ]; do "$@" && return 0; sleep 0.25; done
    "$@"
}

# 0. Preconditions. Nothing has been touched yet.
[ "$(pgrep -x Pacer | wc -l | tr -d ' ')" = "1" ] || { echo "STOP  expected exactly one running Pacer"; exit 2; }
STORED="$(defaults read "$DOMAIN" PacerMainWindowFrame 2>/dev/null)" \
    || { echo "STOP  no remembered frame (PacerMainWindowFrame): move the dashboard once first"; exit 2; }
read -r SX SY SW SH <<< "$STORED"
"$WORK/frames" --on-display "$SX" "$SY" "$SW" "$SH" \
    || { echo "STOP  the remembered frame ${STORED} is on no connected display; the expected outcome then is a centered window, not this check"; exit 2; }
EXPECTED="$(printf '%.0f %.0f %.0f %.0f' "$SX" "$SY" "$SW" "$SH")"
dashboard_shown && WAS_SHOWN=1
pass "precondition: Pacer $(pacer_pid) running, remembered frame ${EXPECTED}, dashboard $([ "$WAS_SHOWN" = 1 ] && echo open || echo closed)"

# 1. Close the dashboard, by Pacer's own hand.
if [ "$WAS_SHOWN" = "1" ]; then
    "$WORK/request" --window close
    if wait_until 5 dashboard_hidden; then pass "close: the dashboard is off screen"
    else fail "close: a Pacer window is still on screen ($(frames | tr '\n' ';'))"; exit 1; fi
fi

# 2. Quit as make install does.
"$REPO_ROOT/bin/dev-quit-app.sh" >/dev/null
if pacer_running; then fail "quit: Pacer is still running"; exit 1; fi
if [ "$(defaults read "$DOMAIN" PacerMainWindowWasOpen 2>/dev/null)" = "0" ]; then
    pass "quit: the dashboard was recorded as closed"
else
    fail "quit: PacerMainWindowWasOpen is not 0, so the launch will not close the dashboard (not the #586 scenario)"
    exit 1
fi

# 3. Launch in the background.
LAUNCHED="$(date -u +%Y-%m-%dT%H:%M:%S)"
open -g "$APP"
wait_until 20 pacer_running || { fail "launch: Pacer did not start within 20 s"; exit 1; }

# 4. Where the dashboard comes back.
at_remembered_frame() {   # frames on stdin; any one within 1 pt of EXPECTED
    awk -v e="$EXPECTED" 'BEGIN { split(e, x, " ") }
        { ok = 1; for (i = 1; i <= 4; i++) { d = $i - x[i]; if (d < 0) d = -d; if (d > 1) ok = 0 } if (ok) found = 1 }
        END { exit found ? 0 : 1 }'
}
judge() {   # label
    sleep 3   # the hold re-asserts the frame for 2 s after the window appears
    local got; got="$(frames)"
    if at_remembered_frame <<< "$got"; then pass "$1: the dashboard is at the remembered frame (${EXPECTED})"
    else fail "$1: the dashboard is at $(tr '\n' ';' <<< "$got") but the remembered frame is ${EXPECTED}"; fi
}
if wait_until 15 dashboard_shown; then
    judge "closed-at-launch re-show"
else
    echo "INFO  no dashboard within 15 s of the launch: the launch close held this time; asking Pacer to reopen it"
    "$WORK/request" --window reopen
    if wait_until 10 dashboard_shown; then judge "background reopen"
    else fail "reopen: no dashboard within 10 s of Pacer's own reopen request"; fi
fi

# 5. What the log says showed it.
sleep 1
lines="$(cat "${LOG}.1" "${LOG}" 2>/dev/null | awk -v s="$LAUNCHED" '$1 >= s' | grep -F '[Placement]')"
sed 's/^/      /' <<< "$lines"
# A here-string, not a pipe: under pipefail, grep -q exiting at its first
# match fails the writer, and a found line reads as missing.
if grep -qF "the dashboard closed at launch is showing again" <<< "$lines"; then
    pass "log: names what showed the dashboard that was closed at launch"
else
    fail "log: no line naming what showed the dashboard that was closed at launch"
fi

echo
if [ "$FAILED" = "0" ]; then echo "All checks passed."; else echo "Some checks FAILED; the log since ${LAUNCHED}Z is in ${LOG}."; fi
exit "$FAILED"
