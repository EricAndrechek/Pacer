#!/bin/bash
# After a cswap upgrade: does the controller still read cswap? Checks what
# rotate.sh parses, then runs one dry pass against the live accounts with a
# throwaway state dir (nothing is switched, the real state is not touched).
# Prints PASS/FAIL lines and exits non-zero on any failure. Emails never print.
#
#   cswap-verify.sh [path/to/rotate.sh]
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
ROT=${1:-$HERE/rotate.sh}
ROTATE_HOME=${ROTATE_HOME:-$HOME/.local/state/pacer-account-rotation}
fail=0
ok()  { printf 'PASS  %s\n' "$1"; }
bad() { printf 'FAIL  %s\n' "$1"; fail=1; }

echo "cswap $(cswap --version 2>/dev/null | awk 'NR == 1 { print $NF }')"
json=$(cswap list --json 2>/dev/null)
if [ "$(printf '%s' "$json" | jq -r '.schemaVersion // empty' 2>/dev/null)" = 1 ]; then ok "list --json schemaVersion 1"
else bad "list --json schemaVersion is not 1 (rotate.sh read_cswap assumes it)"; fi
missing=$(printf '%s' "$json" | jq -r '.accounts[] | [
    (if has("number") then empty else "number" end),
    (if has("organizationUuid") then empty else "organizationUuid" end),
    (if has("usageStatus") then empty else "usageStatus" end),
    (if has("usage") then empty else "usage" end),
    (if has("usageAgeSeconds") then empty else "usageAgeSeconds" end),
    (if has("active") then empty else "active" end),
    (if has("loginExpiresAt") then empty else "loginExpiresAt" end) ] | .[]' 2>/dev/null | sort -u | tr '\n' ' ')
n=$(printf '%s' "$json" | jq -r '.accounts | length' 2>/dev/null)
if [ -z "$missing" ] && [ "${n:-0}" -gt 0 ]; then ok "every account ($n) has the fields read_cswap reads"
else bad "accounts missing fields: ${missing:-no accounts}"; fi
# A window that is not running reads 0% with no reset time.
bad_usage=$(printf '%s' "$json" | jq -r '.accounts[] | select(.usage != null) | .usage
    | [ (.fiveHour // {}), (.sevenDay // {}) ] | .[] | select(. != {}) | select((has("pct") and (has("resetsAt") or .pct == 0)) | not) | "x"' 2>/dev/null | wc -l | tr -d ' ')
[ "$bad_usage" = 0 ] && ok "usage windows carry pct and resetsAt" || bad "$bad_usage usage windows lack pct/resetsAt"
first=$(cswap status 2>/dev/null | head -1)
if [[ $first =~ ^Status:\ Account-[0-9]+ ]]; then ok "status first line names the active slot"
elif [[ $first == *"not managed"* ]]; then ok "status: the live login is not managed (add it with cswap add)"
else bad "status first line no longer reads 'Status: Account-N'"; fi
pkg=$(find "$HOME/.local/share/uv/tools/claude-swap" -type d -name claude_swap -path '*site-packages*' 2>/dev/null | head -1)
if [ -n "$pkg" ] && grep -rqF --include='*.py' 'live credential belongs to another account' "$pkg"; then ok "foreign-credential phrase unchanged (the REPAIR rule greps it)"
else bad "foreign-credential phrase not found in cswap: update foreign_credential() in rotate.sh"; fi
if [ -n "$pkg" ] && grep -rqE --include='*.py' 'previously identified as another account|does not match a managed account' "$pkg"; then ok "RISKY_SWITCH phrases still printed"
else echo "note  RISKY_SWITCH phrases not printed by this cswap (it refuses a foreign capture itself since 1.5.0)"; fi

d=$(mktemp -d "${TMPDIR:-/tmp}/cswap-verify.XXXXXX")
trap 'rm -rf "$d"' EXIT
cp "$ROTATE_HOME/state/no5.since" "$ROTATE_HOME/state/last_switch" "$d/" 2>/dev/null
out=$(ROTATE_CONF=$ROTATE_HOME/rotate.conf ROTATE_STATE=$d PACE_ROTATION=$d/rotation.json \
      /opt/homebrew/bin/bash "$ROT" dry 2>&1 | sed -E 's/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+/<email>/g')
if printf '%s\n' "$out" | grep -qE '^[0-9:]{8} status: on [0-9]+ ' \
   && printf '%s\n' "$out" | grep -qE '^[0-9:]{8} (WOULD SWITCH|HOLD|no switch:)'; then ok "dry pass decides on the live accounts"
else bad "dry pass made no decision"; fi
printf '%s\n' "$out" | grep -E '^[0-9:]{8} (WOULD SWITCH|HOLD|no switch:|WARN|ERROR)' | tail -2 | cut -c1-200 | sed 's/^/      /'
exit $fail
