#!/bin/bash
# Is a newer claude-swap released? Prints one line per new release, once, and
# nothing otherwise. watch.sh runs it every CSWAP_CHECK_EVERY seconds (6 h), so
# the supervisor hears of a release and can read its notes, upgrade and check
# the controller still reads cswap (cswap-verify.sh). The upgrade itself is
# never automatic: the controller parses `cswap list --json`, `cswap status` and
# `cswap switch` output, and a release can change them.
#
#   cswap-check.sh            print a new release, if any, and remember it
#   cswap-check.sh --force    ignore the 6-hour spacing and what was reported
set -u
ROTATE_HOME=${ROTATE_HOME:-$HOME/.local/state/pacer-account-rotation}
STATE=$ROTATE_HOME/state
EVERY=${CSWAP_CHECK_EVERY:-21600}
mkdir -p "$STATE"
now=$(date +%s)
if [ "${1:-}" != --force ]; then
  last=$(cat "$STATE/cswap.checked" 2>/dev/null || echo 0)
  [[ $last =~ ^[0-9]+$ ]] || last=0
  [ $(( now - last )) -ge "$EVERY" ] || exit 0
fi
echo "$now" >"$STATE/cswap.checked"
inst=$(cswap --version 2>/dev/null | awk 'NR == 1 { print $NF }')
latest=$(curl -s -m 10 https://pypi.org/pypi/claude-swap/json | jq -r '.info.version // empty' 2>/dev/null)
[ -n "$inst" ] && [ -n "$latest" ] || exit 0
[ "$inst" = "$latest" ] && exit 0
# Only a newer release (sort -V), and each one once.
[ "$(printf '%s\n%s\n' "$inst" "$latest" | sort -V | tail -1)" = "$latest" ] || exit 0
if [ "${1:-}" != --force ] && [ "$(cat "$STATE/cswap.seen" 2>/dev/null)" = "$latest" ]; then exit 0; fi
echo "$latest" >"$STATE/cswap.seen"
echo "cswap $latest is out (installed $inst): https://github.com/realiti4/claude-swap/releases/tag/v$latest"
