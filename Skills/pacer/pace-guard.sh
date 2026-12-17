#!/usr/bin/env bash
#
# pace-guard.sh — run `claude` only once Pacer says a usage window has
# headroom. A thin wrapper over `pacer wait`: the long waiting happens out
# here in the shell, because a single Claude session cannot sleep for hours.
#
# Usage:  pace-guard.sh [claude args...]
#         pace-guard.sh -p "keep working on the migration"
#
# Env: PACE_THRESHOLD (default: pace's safe limit, just before the limit),
#      plus PACER_API / PACE_TOKEN / PACE_STATE / PACE_RUN / PACE_ACCOUNT.
#      PACE_WINDOW narrows which windows count. Run from a terminal, `wait`
#      reads and writes ~/.claude/pace/state.json; inside a Claude Code
#      session, that session's own state-session-<id>.json.
#
# With an account switcher running (a heartbeat in ~/.claude/pace/rotation.json
# naming its next room), the wait can block for days, until it switches: never
# past the paused window's own reset, nor 7 days.
#
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ARGS=(wait)
[ -n "${PACE_THRESHOLD:-}" ] && ARGS+=(--cap "$PACE_THRESHOLD")
[ -n "${PACE_WINDOW:-}" ] && ARGS+=(--window "$PACE_WINDOW")

"$HERE/pacer" "${ARGS[@]}"; code=$?
case "$code" in
  0|2) exec claude "$@" ;;   # headroom restored, or no Pacer (cannot gate) → go
  20)  echo "pace-guard: pacer wait said to stop (no room within what it waits for; its line above says why) — not launching."
       echo "            Resume later; run: $0 $*" ; exit 20 ;;
  *)   echo "pace-guard: pacer wait exited $code — not launching." ; exit "$code" ;;
esac
