#!/opt/homebrew/bin/bash
# Rotates this Mac's Claude Code login between the owner's cswap accounts so every
# session keeps running. See SKILL.md for the rules and why they are what they
# are.
#
#   rotate.sh start [why]  run the controller detached (survives the session that
#                          started it, including a Claude Code restart); logs why
#   rotate.sh stop         stop it
#   rotate.sh status       running? + the last status line + the active account
#   rotate.sh log [N]      the last N decision/status lines (default 20)
#   rotate.sh dry          one decision pass on live readings, printed; never switches
#   rotate.sh run          the loop itself, in the foreground (what start runs)
#
# Thresholds live in rotate.conf beside this script and are re-read every loop.
# Accounts are whatever `cswap list --json` reports, so adding a fifth login to
# cswap needs no edit here. ROTATE_CONF and ROTATE_STATE override the conf file
# and the state directory (tests.sh uses both).
#
# Needs bash 4+ (associative arrays): /opt/homebrew/bin/bash, not /bin/bash.
set -u
SELF=$(cd "$(dirname "$0")" && pwd)/$(basename "$0")
HERE=$(dirname "$SELF")
# State and config live outside the repo, so a branch switch, `git clean` or a
# removed worktree never touches a running controller's log, pid or settings.
ROTATE_HOME=${ROTATE_HOME:-$HOME/.local/state/pacer-account-rotation}
STATE_DIR=${ROTATE_STATE:-$ROTATE_HOME/state}
CONF=${ROTATE_CONF:-$ROTATE_HOME/rotate.conf}
mkdir -p "$STATE_DIR"
LOG=$STATE_DIR/rotate.log
PIDFILE=$STATE_DIR/rotate.pid
# The last switch (when, from which slot, that slot's 5h reset instant and use
# at the time, to which slot). Kept on disk so a stop/start does not forget
# the one-switch gap or the ping-pong guard.
LASTFILE=$STATE_DIR/last_switch
# When each account was first seen with a 7d reading and no 5h one, on disk so
# a restart does not make every Ultra account untrusted again (see NO5 below).
NO5FILE=$STATE_DIR/no5.since

is_running() {
  local pid
  [ -f "$PIDFILE" ] || return 1
  pid=$(cat "$PIDFILE" 2>/dev/null)
  # Any copy of this script (rotate.sh, rotate.new.sh, state/rotate.v4.sh), so
  # a renamed copy can never start a second controller beside a running one.
  [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null && ps -p "$pid" -o command= | grep -qE 'rotate[^/ ]*\.sh run'
}

DRY=0
case "${1:-status}" in
  start)
    if is_running; then echo "already running (pid $(cat "$PIDFILE"))"; exit 0; fi
    # Its own process session, so neither a closed terminal nor the Claude Code
    # process that launched it takes it down. macOS has no setsid(1).
    nohup python3 -c 'import os, sys; os.setsid(); os.execvp(sys.argv[1], sys.argv[1:])' \
      "$SELF" run "${2:-}" </dev/null >>"$STATE_DIR/rotate.out" 2>&1 &
    echo $! >"$PIDFILE"
    sleep 2
    if is_running; then echo "started (pid $(cat "$PIDFILE")); log: $LOG"; else echo "failed to start; see $STATE_DIR/rotate.out"; exit 1; fi
    exit 0;;
  stop)
    if is_running; then kill "$(cat "$PIDFILE")"; rm -f "$PIDFILE"; echo stopped; else echo "not running"; fi
    exit 0;;
  status)
    if is_running; then echo "running (pid $(cat "$PIDFILE"))"; else echo "NOT running"; fi
    grep -E 'status:|SWITCH|EXTERNAL|HOLD' "$LOG" 2>/dev/null | tail -2
    cswap status 2>/dev/null | head -1 | sed -E 's/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+/<email>/g'
    exit 0;;
  log)
    tail -n "${2:-20}" "$LOG" 2>/dev/null; exit 0;;
  dry) DRY=1;;
  run) ;;
  *) echo "usage: rotate.sh start [why]|stop|status|log [N]|dry|run" >&2; exit 2;;
esac
WHY=${2:-}

# ---- the controller ---------------------------------------------------------

API=${PACER_API:-http://127.0.0.1:7223}
# No fixed budget (owner, 2026-10-07): the active account is used up to its
# safe limit, the same one `pacer gate` pauses at by default: 100% minus how
# far usage can climb before a fresher reading (burn × (reading age + 5 min),
# at least 1 point). The switch happens EARLY points before it, so it lands
# before any session's gate trips.
#
# Room (owner, 2026-10-20): the old "real room" margin (10 below the target's
# switch point, and 10 below the active) dates from when a Claude session did
# the switching and a session on a spent login could not switch back. This
# controller is a bash script that needs no quota, so it can always switch
# back. What a switch still costs is one cache rewrite per busy session
# (≈3 points of a 5h window with ~6 busy, ≈0 idle).
#
# The room a target needs is burn-aware (2026-10-20, 22:03Z and 22:08Z): a
# bridge onto a few points released every waiting session at once and the
# target was full within minutes. A target needs BRIDGE_MIN_MINUTES of the
# active account's current burn below its own switch point, and never less
# than BRIDGE_MIN_PTS; the expiring rule's bar is the same with EXPIRE_MIN_PTS.
load_conf() {
  local -A def=([EARLY]=2 [STAGGER]=9000 [MIN_SWITCH_GAP]=300 [BRIDGE_MIN_PTS]=6
    [BRIDGE_MIN_MINUTES]=20 [BURN_UNKNOWN]=40 [EXPIRE_WINDOW]=2700 [EXPIRE_MIN_PTS]=8
    [WEEK_ROOM_MIN]=1 [RESERVE_WEEK_MAX]=97 [STALE_AFTER]=2100 [STALE_BURN]=8 [NO5_TRUST]=900
    [NO5_STALE]=600 [LIVE_ERR]=10 [LIVE_LAG]=90 [LIVE_FRESH]=60 [LIVE_TOP]=990 [RESERVE_5H_MAX]=99
    [PREFER_UNTIL]=0 [WEEK_EDF]=0 [EDF_MARGIN]=3600 [EDF_MIN_ROOM]=10 [BURN7_KEEP]=7200 [SPARE_ROOM]=0 [SPARE_STOP]=2 [SPARE_GAP]=900 [LOGIN_LEAD]=3600)
  local k bad=""
  for k in "${!def[@]}"; do printf -v "$k" %s "${def[$k]}"; done
  WEEK_MAX=auto; EXCLUDE=""; NEVER=""; RESERVE_SLOT=""; PREFER_SLOT=""
  # A WEEK_MAX_<slot> deleted from the conf must stop applying, not linger
  # from an earlier read.
  unset "${!WEEK_MAX_@}" "${!WEEK_RELEASE_@}"
  # shellcheck disable=SC1090
  [ -f "$CONF" ] && . "$CONF"
  # The conf is re-read every loop, so a value the arithmetic can't read (a
  # typo, or a mode an older running copy doesn't know) killed the loop under
  # set -u: WEEK_MAX=auto stopped the previous version (2026-10-21 15:21Z).
  # Fall back to the default and say so once per change.
  for k in "${!def[@]}"; do
    [[ ${!k:-} =~ ^[0-9]+$ ]] || { bad+=" $k=${!k:-}"; printf -v "$k" %s "${def[$k]}"; }
  done
  [[ ${WEEK_MAX:-} =~ ^([0-9]+|auto)$ ]] || { bad+=" WEEK_MAX=${WEEK_MAX:-}"; WEEK_MAX=auto; }
  for k in "${!WEEK_MAX_@}" "${!WEEK_RELEASE_@}"; do [[ ${!k} =~ ^[0-9]+$ ]] || { bad+=" $k=${!k}"; unset "$k"; }; done
  # Read every number as decimal: bash arithmetic takes a leading 0 for octal,
  # so WEEK_RELEASE_1=08 passed the check above and then killed the loop with
  # "value too great for base" (PR #488 review).
  for k in "${!def[@]}" "${!WEEK_MAX_@}" "${!WEEK_RELEASE_@}"; do printf -v "$k" %d "$(( 10#${!k} ))"; done
  [[ $WEEK_MAX =~ ^[0-9]+$ ]] && WEEK_MAX=$(( 10#$WEEK_MAX ))
  if [ "$bad" != "${conf_bad:-}" ]; then
    [ -n "$bad" ] && say "WARN rotate.conf: ignoring$bad (defaults used)"
    conf_bad=$bad
  fi
}
# The 7d limit for a slot: its own WEEK_MAX_<slot> if set, else a numeric
# WEEK_MAX, else (auto, the default) the weekly safe limit minus EARLY, from the
# weekly burn like the 5h switch point. No fixed ceiling is right for everyone.
#
# A slot's own cap can hold room back for use outside the rotation (another
# device), and room held back past the reset is simply lost. WEEK_RELEASE_<slot>
# (hours) lifts that cap to the slot's normal limit for the last that-many hours
# before its 7d reset, so the held-back room gets spent instead of wasted.
wkmax() {
  local base
  if [[ ${WEEK_MAX:-auto} =~ ^[0-9]+$ ]]; then base=$WEEK_MAX
  else base=$(( $(safe7 "${ID[$1]:-}") - EARLY )); fi
  echo $(( $(cap10 "$1" $(( base * 10 ))) / 10 ))
}
# A slot's own cap applied to a base limit, both in tenths of a point.
cap10() {  # slot base10
  local v="WEEK_MAX_$1" r="WEEK_RELEASE_$1" l
  if [ -n "${!v:-}" ]; then
    if [ -n "${!r:-}" ] && [ "$2" -gt $(( ${!v} * 10 )) ]; then
      l=$(left7 "${ID[$1]:-}")
      if [ "$l" != - ] && [ "$l" -le $(( ${!r} * 3600 )) ]; then echo "$2"; return; fi
    fi
    echo $(( ${!v} * 10 ))
  else echo "$2"; fi
}
# The active account's 7d limit in tenths of a point, from Pacer's decimal
# estimate; fails when that estimate can't be trusted, and the whole-point rule
# (wkmax) decides. The whole rule's margin is burn × (reading age + 5 min) on a
# whole reading up to 5 min old: 3-4 points at 20-30 %/h, so accounts left the
# login at 96-97% (owner, 2026-12-09: "closer to 99% without hitting the
# limit"). The estimate is the reading plus the usage counted since, to a
# tenth, so the margin is only its own error (LIVE_ERR tenths; 2026-11-25 to
# 12-09 near the top, p99 0.7 and at most 0.9 points under the next reading)
# plus the burn over its age and LIVE_LAG (one loop plus the switch). It is
# trusted only as an estimate (live_estimate 1), with Pacer's ingest under
# LIVE_FRESH seconds behind: under load the scan fell 10+ min behind, counted
# nothing since each reading, and the estimate sat 1-2 points low (2026-12-09,
# Pacer #608). Never past LIVE_TOP. A fixed WEEK_MAX keeps whole points.
live7_lim() {  # slot
  local id=${ID[$1]:-} base
  [ -n "$id" ] && [ "${LE7[$id]:-0}" = 1 ] && [ -n "${L7T[$id]:-}" ] || return 1
  [ -n "$ING_LAG" ] && [ "$ING_LAG" -le "$LIVE_FRESH" ] || return 1
  [ -n "${burn7:-}" ] && [ "$(left7 "$id")" != - ] || return 1
  [ "${WEEK_MAX:-auto}" = auto ] || return 1
  base=$(awk -v b="$burn7" -v a="${LA7[$id]:-60}" -v lag="$LIVE_LAG" -v e="$LIVE_ERR" \
    -v top="$LIVE_TOP" -v early="$EARLY" 'BEGIN { if (b < 0) b = 0; m = e + b * (a + lag) / 360
    m = (m == int(m)) ? m : int(m) + 1; l = 1000 - m - early * 10; if (l > top) l = top; print l }')
  cap10 "$1" "$base"
}
tenths() { printf '%d.%d' $(( $1 / 10 )) $(( $1 % 10 )); }
# Weekly room a target needs: BRIDGE_MIN_MINUTES at the active's 7d burn,
# rounded up, at least WEEK_ROOM_MIN.
need7() {  # [minutes, default BRIDGE_MIN_MINUTES]
  awk -v b="${burn7:-0}" -v m="${1:-$BRIDGE_MIN_MINUTES}" -v lo="$WEEK_ROOM_MIN" 'BEGIN {
    if (b < 0) b = 0; n = b * m / 60; n = (n == int(n)) ? n : int(n) + 1; if (n < lo) n = lo; print n }'
}
# Pacer's own pause is a switch point (2026-12-24). A waiting `pacer gate`
# holds its pause at the limit it paused at (Pacer's gate rule T2: a limit
# that rises because everyone stopped is not room), while the limit here is
# worked out from the burn of now, which falls once everyone has stopped. On
# 12-24 Pacer paused every session at account 1's 7d 98% from 03:26Z, the
# limit here rose to 99, and account 2 sat at 0% until Eric spent a free reset
# at 07:50Z. A session paused at Pacer's default safe limit has stopped work
# on the account, so switching then gives up nothing: the late switch point
# (EARLY=0) still decides whenever work runs. Only the default gate counts
# (cap safe, no margin): a session with a stricter cap of its own (the
# chtypes sessions' 5h at 95%) must not move every other session early. A
# waiting gate rewrites its record at each look, so one older than
# PAUSE_FRESH is a pause nobody holds any more.
PACE_DIR=${PACE_DIR:-$HOME/.claude/pace}
PAUSE_FRESH=600
pacer_paused() {  # account id (prefix) -> prints the window of a held pause on it
  local f now w; now=$(date +%s)
  for f in "$PACE_DIR"/state-*.json; do
    [ -f "$f" ] || continue
    w=$(jq -r --arg id "$1" --argjson now "$now" --argjson fresh "$PAUSE_FRESH" '
      [., (.verdicts // {} | .[])] | .[]
      | select(.status == "paused" and .cap == "safe" and ((.margin // 0) == 0))
      | select(((.tripAccount // "") | if . == "" then null else . end) // (.account // "") | startswith($id))
      | select(((.updatedAt // "") | sub("\\.[0-9]+Z$"; "Z") | (try fromdateiso8601 catch 0)) >= ($now - $fresh))
      | (.tripWindow // "") | if . == "" then "limit" else . end' "$f" 2>/dev/null | head -1)
    [ -n "$w" ] && { echo "$w"; return 0; }
  done
  return 1
}
# Points of room needed: BRIDGE_MIN_MINUTES at burn $2 %/h, rounded up, at
# least $1.
bar() { local n=$(( ($2 * BRIDGE_MIN_MINUTES + 59) / 60 )); [ "$n" -lt "$1" ] && n=$1; echo "$n"; }
excluded() { case " $EXCLUDE " in *" $1 "*) return 0;; esac; return 1; }
# NEVER: slots that must never be the active login, by any path: no rule, no
# reserve, no spend-first, no repair switches onto one, and switch_to refuses
# it. If the login lands on one anyway (a /login), the controller leaves it as
# soon as another account qualifies. Owner, 2026-12-11: the Team seat "will be
# for non-claude code usage entirely". EXCLUDE only keeps a slot from being
# chosen as a target.
never() { case " $NEVER " in *" $1 "*) return 0;; esac; return 1; }
# A slot whose stored login ends within LOGIN_LEAD (or has ended): not a
# target, and the login leaves it while another account qualifies. A login has
# a fixed lifetime and only a fresh sign-in renews it; the warnings 3 days and
# 1 day ahead cannot stop a switch landing on it, or the Mac sitting on it,
# when it lapses (2026-12-14: account 3 became the active account 12 h before
# its login ended).
login_ending() { local le=${LEXP[$1]:-}; [ -n "$le" ] && [ "$le" != - ] && [ "$le" -le "$LOGIN_LEAD" ]; }
login_desc() { local le=${LEXP[$1]:-0}; if [ "$le" -le 0 ]; then echo "login ended"; else echo "login ends in $(fmt_left "$le")"; fi; }

ts() { date -u +%H:%M:%S; }
say() { if [ "$DRY" = 1 ]; then echo "$(ts) $*"; else echo "$(ts) $*" >>"$LOG"; fi; }

declare -A U5=() R5=() U7=() R7=() RESET_AT=() RESET7_AT=() B5=() A5=() B7=() A7=() ID=() STAT=() AGE=() LEXP=()
declare -A CU5=() CR5=() CU7=() CR7=()
# Pacer's decimal 7d estimate (#318), in tenths of a point, whether it is an
# estimate (1) or just the reading (0), its age, Pacer's own whole 7d reading
# (RU7: U7 also takes the rounded estimate), and its ingest lag (#608).
declare -A L7T=() LE7=() LA7=() RU7=(); ING_LAG=""
SLOTS=(); CACT=""
read_metrics() {
  local body
  body=$(curl -s -m 8 "$API/metrics") || return 1
  [ -n "$body" ] || return 1
  U5=(); R5=(); U7=(); B5=(); A5=(); B7=(); A7=(); L7T=(); LE7=(); LA7=(); RU7=(); ING_LAG=""
  while read -r kind acct win val; do
    case "$kind:$win" in
      # The live estimate counts tokens since the last poll; whole-percent
      # polls lag it by up to a point (2026-10-28 15:08Z: polled 98%, live
      # 99.1% at a 99% limit, and the controller saw room that wasn't there).
      # Either may only raise the figure.
      used:five_hour|live:five_hour)
        if [ -z "${U5[$acct]:-}" ] || [ "$val" -gt "${U5[$acct]}" ]; then U5[$acct]=$val; fi;;
      reset:five_hour) R5[$acct]=$val;;
      used:seven_day|live:seven_day)
        [ "$kind" = used ] && RU7[$acct]=$val
        if [ -z "${U7[$acct]:-}" ] || [ "$val" -gt "${U7[$acct]}" ]; then U7[$acct]=$val; fi;;
      recent:five_hour) B5[$acct]=$val;;
      model:five_hour) [ -n "${B5[$acct]:-}" ] || B5[$acct]=$val;;
      age:five_hour)   A5[$acct]=$val;;
      recent:seven_day) B7[$acct]=$val;;
      model:seven_day) [ -n "${B7[$acct]:-}" ] || B7[$acct]=$val;;
      age:seven_day)   A7[$acct]=$val;;
      live10:seven_day) L7T[$acct]=$val;;
      est:seven_day)   LE7[$acct]=$val;;
      lage:seven_day)  LA7[$acct]=$val;;
      lag:-)           ING_LAG=$val;;
    esac
  done < <(printf '%s\n' "$body" | awk -F'"' '
    /^pacer_rate_limit_used_ratio\{account="[^"]+",window="(five_hour|seven_day)"\}/ {
      split($0, v, " "); printf "used %s %s %d\n", substr($2,1,8), $4, v[2]*100 + 0.5 }
    /^pacer_rate_limit_live_used_ratio\{account="[^"]+",window="(five_hour|seven_day)"\}/ {
      split($0, v, " "); printf "live %s %s %d\n", substr($2,1,8), $4, v[2]*100 + 0.5 }
    /^pacer_rate_limit_reset_seconds\{account="[^"]+",window="five_hour"\}/ {
      split($0, v, " "); printf "reset %s %s %d\n", substr($2,1,8), $4, v[2] }
    /^pacer_rate_limit_recent_burn_percent_per_hour\{account="[^"]+",window="five_hour"\}/ {
      split($0, v, " "); printf "recent %s %s %d\n", substr($2,1,8), $4, v[2] }
    /^pacer_rate_limit_burn_percent_per_hour\{account="[^"]+",window="five_hour"\}/ {
      split($0, v, " "); printf "model %s %s %d\n", substr($2,1,8), $4, v[2] }
    /^pacer_rate_limit_sample_age_seconds\{account="[^"]+",window="five_hour"\}/ {
      split($0, v, " "); printf "age %s %s %d\n", substr($2,1,8), $4, v[2] }
    /^pacer_rate_limit_recent_burn_percent_per_hour\{account="[^"]+",window="seven_day"\}/ {
      split($0, v, " "); printf "recent %s %s %.3f\n", substr($2,1,8), $4, v[2] }
    /^pacer_rate_limit_burn_percent_per_hour\{account="[^"]+",window="seven_day"\}/ {
      split($0, v, " "); printf "model %s %s %.3f\n", substr($2,1,8), $4, v[2] }
    /^pacer_rate_limit_sample_age_seconds\{account="[^"]+",window="seven_day"\}/ {
      split($0, v, " "); printf "age %s %s %d\n", substr($2,1,8), $4, v[2] }
    /^pacer_rate_limit_live_used_ratio\{account="[^"]+",window="seven_day"\}/ {
      split($0, v, " "); printf "live10 %s %s %d\n", substr($2,1,8), $4, v[2]*1000 + 0.5 }
    /^pacer_rate_limit_live_estimate\{account="[^"]+",window="seven_day"\}/ {
      split($0, v, " "); printf "est %s %s %d\n", substr($2,1,8), $4, v[2] }
    /^pacer_rate_limit_live_age_seconds\{account="[^"]+",window="seven_day"\}/ {
      split($0, v, " "); printf "lage %s %s %d\n", substr($2,1,8), $4, v[2] }
    /^pacer_ingest_lag_seconds[ {]/ { n = split($0, v, " "); printf "lag - - %d\n", v[n] }')
  # The loop's status is its last command's: a reading that raised nothing used
  # to end it on a false test, the caller took that as "Pacer unreachable", and
  # every Pacer figure was dropped (2026-10-28 to 10-31, unseen by the tests,
  # whose last line always raised). Reaching here means the read worked.
  return 0
}
# Every account's 5h/7d from cswap's own cache, kept fresh by its menu bar app.
# The primary source: under memory pressure Pacer's API stopped answering at all
# (2026-10-07, Pacer #191), and `cswap list` answers in a quarter of a second.
# A missing figure stays missing ("-"): it must never read as 0% and room.
read_cswap() {
  local out slot id st u5 r5 u7 r7 age act lexp
  out=$(cswap list --json 2>/dev/null) || return 1
  [ -n "$out" ] || return 1
  SLOTS=(); CU5=(); CR5=(); CU7=(); CR7=(); CACT=""
  while IFS=$'\t' read -r slot id st u5 r5 u7 r7 age act lexp; do
    [ -n "$slot" ] || continue
    SLOTS+=("$slot"); ID[$slot]=$id; STAT[$id]=$st; AGE[$id]=$age
    [ "$u5" != "-" ] && CU5[$id]=$u5
    [ "$r5" != "-" ] && CR5[$id]=$r5
    [ "$u7" != "-" ] && CU7[$id]=$u7
    [ "$r7" != "-" ] && CR7[$id]=$r7
    [ "$act" = 1 ] && CACT=$slot
    LEXP[$slot]=$lexp
  done < <(printf '%s' "$out" | jq -r --argjson now "$(date +%s)" '
    def secs: if . == null or . == "" then "-"
      else (sub("\\.[0-9]+"; "") | sub("\\+00:00$"; "Z") | fromdateiso8601 - $now | floor | tostring) end;
    def pct: if . == null then "-" else (round | tostring) end;
    .accounts[] | [ (.number | tostring), .organizationUuid[0:8], (.usageStatus // "?"),
      (.usage.fiveHour.pct | pct), (.usage.fiveHour.resetsAt | secs),
      (.usage.sevenDay.pct | pct), (.usage.sevenDay.resetsAt | secs),
      ((.usageAgeSeconds // 0) | floor | tostring), (if .active then "1" else "0" end),
      (.loginExpiresAt | secs) ] | @tsv' 2>/dev/null)
  [ ${#SLOTS[@]} -gt 0 ]
}

# Effective use: 0 once its reset has passed, since the stored reading
# describes the window that ended. cswap's cache still said "93%, resets in 0m"
# a minute after a reset. Unknown prints "-".
eff5() { local r=${R5[$1]:-}; if [ -n "$r" ] && [ "$r" -le 0 ]; then echo 0; else echo "${U5[$1]:--}"; fi; }
eff7() { local r=${R7[$1]:-}; if [ -n "$r" ] && [ "$r" -le 0 ]; then echo 0; else echo "${U7[$1]:--}"; fi; }
# Seconds until a RUNNING window resets; "-" when no window is running (idle,
# or its reset has passed) or the reset is unknown.
left5() { local r=${R5[$1]:-}; if [ -n "$r" ] && [ "$r" -gt 0 ]; then echo "$r"; else echo -; fi; }
left7() { local r=${R7[$1]:-}; if [ -n "$r" ] && [ "$r" -gt 0 ]; then echo "$r"; else echo -; fi; }
# pace's safe limit for one account's 5h window. Unknown burn (Pacer not
# answering): 95, since this decides switches rather than gates.
safe5() {
  local b=${B5[$1]:-} age=${A5[$1]:-300}
  [ -n "$b" ] || { echo 95; return; }
  awk -v b="$b" -v age="$age" 'BEGIN { if (b < 0) b = 0; m = b * (age + 300) / 3600
    if (m < 1) m = 1; m = (m == int(m)) ? m : int(m) + 1; print 100 - m }'
}
# The same for the 7-day window, from the 7d burn of the ACTIVE account
# ($burn7: the workload follows the login, so a target is judged by the burn it
# would carry). No burn known: 99.
safe7() {
  local age=${A7[$1]:-300}
  [ -n "${burn7:-}" ] || { echo 99; return; }
  awk -v b="$burn7" -v age="$age" 'BEGIN { if (b < 0) b = 0; m = b * (age + 300) / 3600
    if (m < 1) m = 1; m = (m == int(m)) ? m : int(m) + 1; print 100 - m }'
}
switch_at() { echo $(( $(safe5 "$1") - EARLY )); }
# The reserve's 5h ceiling as a bridge: its switch point, or RESERVE_5H_MAX if
# lower, so the work it is kept for still has its window.
rsv_at() { local a; a=$(switch_at "$1"); [ "$RESERVE_5H_MAX" -lt "$a" ] && a=$RESERVE_5H_MAX; echo "$a"; }
active_slot() { cswap status 2>/dev/null | awk 'NR == 1 { if (match($0, /Account-[0-9]+/)) print substr($0, RSTART + 8, RLENGTH - 8) }'; }
fmt_left() {
  local s=$1; [ "$s" = - ] && { echo -; return; }
  if [ "$s" -ge 86400 ]; then printf '%dd%02dh' $(( s / 86400 )) $(( s % 86400 / 3600 ))
  else printf '%dh%02dm' $(( s / 3600 )) $(( s % 3600 / 60 )); fi
}
# "resets 0h26m" for a running window, "idle" for none.
win_desc() {
  local l; l=$(left5 "$1")
  if [ "$l" != - ]; then echo "resets $(fmt_left "$l")"
  elif [ "$(eff5 "$1")" = 0 ]; then echo idle
  else echo "reset unknown"; fi
}

# "Expiring first" (owner, 2026-10-20): when several accounts could take the
# login, spend the room that will be lost soonest. A running 5h window's room
# expires at its reset; an idle account's does not expire (using it starts a
# fresh 5 h window), so it ranks as now + 5 h. Ties go to the sooner 7d reset,
# then to the most 5h room. Lower key = better; the parts are fixed-width so
# one integer compares all three.
#
# WEEK_EDF=1 ranks by the 7d reset first, the 5h window second: with mostly
# accounts that have no 5h window (Ultra), the room that is lost soonest is the
# week's (owner, 2026-12-11: "prioritized for when they reset").
rank_key() {  # id room
  local l5 l7; l5=$(left5 "$1"); l7=$(left7 "$1")
  [ "$l5" = - ] && l5=18000; [ "$l5" -gt 18000 ] && l5=18000
  [ "$l7" = - ] && l7=604800; [ "$l7" -gt 604800 ] && l7=604800
  if [ "${WEEK_EDF:-0}" = 1 ]; then echo $(( l7 * 1000000000 + l5 * 10000 + 1000 - $2 )); return; fi
  echo $(( l5 * 100000000000 + l7 * 10000 + 1000 - $2 ))
}
# Under WEEK_EDF, does a move to slot $1 agree with it: its week resets no later
# than the active's (within EDF_MARGIN)? The stagger and 5h-expiring rules use
# it, or each would hand the login to an account resetting later, and the
# earliest-reset rule would take it back five minutes on.
edf_ok() {
  [ "${WEEK_EDF:-0}" = 1 ] || return 0
  local l; l=$(left7 "${ID[$1]:-}"); [ "$l" = - ] && l=604800
  [ "$l" -le $(( myl7 + EDF_MARGIN )) ]
}
# The stagger rule's idle pick: soonest 7d reset, then lowest 7d, then room.
idle_key() {  # id room
  local l7 w; l7=$(left7 "$1"); w=$(eff7 "$1")
  [ "$l7" = - ] && l7=604800; [ "$l7" -gt 604800 ] && l7=604800
  echo $(( l7 * 10000000 + w * 10000 + 1000 - $2 ))
}

# Ping-pong guard: never go back to the slot we just left within
# MIN_SWITCH_GAP, unless its 5h window has reset since (fresh room is a reason
# to go back; anything else is churn).
left_slot=""; left_at=0; left_reset=-; left_u5=-
if [ -f "$LASTFILE" ]; then read -r left_at left_slot left_reset left_u5 left_to _ <"$LASTFILE" 2>/dev/null || true; fi
[[ $left_at =~ ^[0-9]+$ ]] || { left_at=0; left_slot=""; }
[[ ${left_to:-} =~ ^[0-9]+$ ]] || left_to=""
[[ $left_reset =~ ^[0-9]+$ ]] || left_reset=-
[[ $left_u5 =~ ^[0-9]+$ ]] || left_u5=-
just_left() {  # slot
  local v
  [ -n "$left_slot" ] && [ "$1" = "$left_slot" ] || return 1
  [ $(( now - left_at )) -lt "$MIN_SWITCH_GAP" ] || return 1
  [ "$left_reset" != - ] && [ "$now" -ge "$left_reset" ] && return 1
  v=$(eff5 "${ID[$1]}")
  [ "$v" != - ] && [ "$left_u5" != - ] && [ "$v" -lt "$left_u5" ] && return 1
  return 0
}
# Record leaving slot $1 for $2, in memory and on disk.
note_left() {
  local fid=${ID[$1]:-} t; t=$(date +%s)
  left_slot=$1; left_at=$t; left_reset=-; left_u5=-; left_to=$2
  if [ -n "$fid" ]; then
    [ "$(left5 "$fid")" != - ] && [ -n "${RESET_AT[$fid]:-}" ] && left_reset=${RESET_AT[$fid]}
    left_u5=$(eff5 "$fid")
  fi
  [ "$DRY" = 1 ] || printf '%s %s %s %s %s\n' "$left_at" "$left_slot" "$left_reset" "$left_u5" "$2" >"$LASTFILE"
}

last_switch=$left_at; last_set=""
switch_to() {
  local slot=$1 why=$2 out
  if never "$slot"; then say "ERROR refusing to switch onto slot $slot (NEVER): $why"; return; fi
  if [ "$DRY" = 1 ]; then say "WOULD SWITCH → $slot (${ID[$slot]}) [$why]"; return; fi
  # Low-priority sessions hear "no spare" before the last reserve becomes the
  # active account: any gap after the switch is a window in which they start on
  # it. With another reserve behind it they just go on.
  if [ "${SPARE:-}" = true ] && ! spare_behind "$slot"; then
    SPARE=false; NEXT_SPARE=""; SPARE_LEFT=0; SPARE_END=""
    write_heartbeat "${ID[$act]:-}"
  fi
  out=$(cswap switch "$slot" 2>&1 | tail -1 | sed -E 's/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+/<email>/g')
  sleep 3
  if [ "$(active_slot)" = "$slot" ]; then
    say "SWITCH → $slot (${ID[$slot]}) [$why] $out"
    note_left "$act" "$slot"
    last_switch=$(date +%s); last_set=$slot
    active_since=$last_switch; STALE_SAID=()
  else
    say "ERROR switch to $slot failed [$why]: $out"
  fi
}

load_conf
if [ "$DRY" = 0 ]; then
  echo $$ >"$PIDFILE"
  say "start${WHY:+ ($WHY)}: switch at the safe limit - ${EARLY}; a target needs ${BRIDGE_MIN_MINUTES} min of the active burn (at least ${BRIDGE_MIN_PTS} points) below its own switch point; expiring room first (EXPIRE_WINDOW=${EXPIRE_WINDOW}s, at least ${EXPIRE_MIN_PTS} points); 7d limit ${WEEK_MAX} (auto: the 7d safe limit - ${EARLY} from the active 7d burn; a target needs ${BRIDGE_MIN_MINUTES} min of it, at least ${WEEK_ROOM_MIN} points) STAGGER=${STAGGER}s, accounts from cswap, exclude [${EXCLUDE}], reserve [${RESERVE_SLOT:-none}]"
fi
# A missing reading for the active account is normal for a loop or two after a
# switch (cswap reads the new login); only a gap of GAP_WARN_SECS is worth a WARN.
GAP_WARN_SECS=300; missing_since=0; gap_said=0
# gap_warn_due NOW: track the first-missing time; true once it has lasted long
# enough, then again every 10 min. An idle login with no 5h window open reads
# "no 5h" from cswap for hours, and a WARN every minute woke the supervisor
# every minute (2026-10-31) for a hold that cost nothing.
gap_warn_due() {
  [ "$missing_since" = 0 ] && { missing_since=$1; gap_said=0; }
  [ "$DRY" = 1 ] && return 0
  [ $(( $1 - missing_since )) -ge "$GAP_WARN_SECS" ] && [ $(( $1 - gap_said )) -ge 600 ] || return 1
  gap_said=$1
}
last_status=0; hold_since=0; hold_said=0; hold_burn=0; hold_burn7=""; last_burn7=""; last_burn7_at=0; SPARE=""; spare_full=""; spare_said=""; rsv_err=0; repair_at=0; foreign_said=0; repair_check=""
declare -A REPAIR_STOPPED=()
# cswap's own word for a live credential that is not the marked account's.
foreign_credential() { cswap status 2>/dev/null | grep -q 'live credential belongs to another account'; }
# cswap's words for a switch that could not tell whose the live credential was
# (switcher.py: "known-foreign" and "alien"); see REPAIR below.
RISKY_SWITCH='previously identified as another account|does not match a managed account'
risky_switch() { printf '%s\n' "$1" | grep -qE "$RISKY_SWITCH"; }
# Accounts with no 5h limit at all (see below), from the last fresh cswap read.
cswap_fresh=0
declare -A NO5=() NO5_SINCE=() NO5_SEEN=() PREV_STAT=() LEXP_SAID=() BAD_SINCE=() BAD_SAID=() STALE_SAID=() SPARE_SEEN=()
# no5.since: "<account> <first seen> <last seen>" per line. A run of no-5h reads
# counts only while it is unbroken: an entry whose last sighting is more than
# NO5_STALE old (the controller stopped, cswap silent, a read with neither
# figure) is dropped, or a 5h window that came back and was spent in the gap
# would look trusted on the first read that drops it again (#488 review).
# Anything malformed, or the older two-field form, is ignored.
if [ -f "$NO5FILE" ]; then
  t0=$(date +%s)
  while read -r k v w rest; do
    [ -n "$k" ] && [ -z "$rest" ] && [[ $v =~ ^[0-9]+$ ]] && [[ ${w:-} =~ ^[0-9]+$ ]] || continue
    [ $(( t0 - 10#$w )) -le "$NO5_STALE" ] && [ "$(( 10#$v ))" -le "$(( 10#$w ))" ] || continue
    NO5_SINCE[$k]=$(( 10#$v )); NO5_SEEN[$k]=$(( 10#$w ))
  done <"$NO5FILE"
fi
save_no5() {
  [ "$DRY" = 1 ] && return 0
  local k
  for k in "${!NO5_SINCE[@]}"; do printf '%s %s %s\n' "$k" "${NO5_SINCE[$k]}" "${NO5_SEEN[$k]:-${NO5_SINCE[$k]}}"; done \
    >"$NO5FILE.tmp.$$" && mv -f "$NO5FILE.tmp.$$" "$NO5FILE"
}
# The accounts this loop's decision pass would switch to, for the heartbeat
# below; empty when the pass did not run.
hb_targets=""
# Pacer's heartbeat contract (Skills/pacer/reference.md, "Rotation"): every loop,
# the active account, whether we hold, and the targets with room, so a paused
# session's `pacer gate`/`wait` knows a switch is coming instead of treating a
# weekly limit on this login as days without room. PACE_ROTATION overrides the
# path; a dry run writes it only to an explicit PACE_ROTATION (tests.sh), never
# to the live one.
HEARTBEAT=${PACE_ROTATION:-$HOME/.claude/pace/rotation.json}
# When the controller next expects somewhere to go, for the heartbeat's
# nextRoomAt: the earliest time another account passes the target bar, once
# its blocking week or 5h window resets. `pacer wait` stays armed until then;
# without it a hold past --max-wait ended every wait (exit 20), named only the
# active login's reset, and nothing woke those sessions when another account
# came back (2026-12-15 10:08Z to 12-16 05:02Z). An account whose login ends
# before that time does not count: it will not be a target. Sets NEXT_ROOM to
# an epoch, or empty when no reset is known.
next_room() {  # active slot
  local s sid v w l t le cap
  NEXT_ROOM=""
  for s in "${SLOTS[@]}"; do
    [ "$s" = "$1" ] && continue
    sid=${ID[$s]}; v=$(eff5 "$sid"); w=$(eff7 "$sid")
    never "$s" || excluded "$s" || [ "$s" = "${RSV:-}" ] && continue
    [ "${STAT[$sid]:-?}" = ok ] && [ "$v" != - ] && [ "$w" != - ] || continue
    t=$now; cap=$(wkmax "$s")
    if [ $(( cap - w )) -le "$n7" ]; then
      l=$(left7 "$sid"); [ "$l" = - ] && continue
      t=$(( now + l ))
    fi
    if [ $(( $(switch_at "$sid") - v )) -lt "$need" ]; then
      l=$(left5 "$sid"); [ "$l" = - ] && continue
      [ $(( now + l )) -gt "$t" ] && t=$(( now + l ))
    fi
    just_left "$s" && [ $(( left_at + MIN_SWITCH_GAP )) -gt "$t" ] && t=$(( left_at + MIN_SWITCH_GAP ))
    le=${LEXP[$s]:-}
    if [ -n "$le" ] && [ "$le" != - ] && [ $(( now + le - t )) -le "$LOGIN_LEAD" ]; then continue; fi
    if [ -z "$NEXT_ROOM" ] || [ "$t" -lt "$NEXT_ROOM" ]; then NEXT_ROOM=$t; fi
  done
  # No switch can come inside the gap after the last one.
  if [ -n "$NEXT_ROOM" ] && [ $(( last_switch + MIN_SWITCH_GAP )) -gt "$NEXT_ROOM" ]; then
    NEXT_ROOM=$(( last_switch + MIN_SWITCH_GAP ))
  fi
}
# Spare capacity, for sessions that must never use the last of it (SPARE_ROOM;
# owner, 2026-12-28: live work comes first, research runs on what is left over).
# SPARE is true while another account holds a reserve of SPARE_ROOM points of
# its week: low-priority work may then fill the active account. It turns false
# SPARE_STOP points before the active one's limit, so that what is still winding
# down ends there and not on the reserve, and stays false on that account (a
# falling burn raises the limit again) until the switch. After it the reserve is
# the active account, and SPARE waits for another week to reset.
# With two reserves or more none of that is needed: the switch still leaves one,
# so SPARE stays true up to the limit and through the switch. (2027-01-01: a
# quiet night's live work needed hours for the last two points, and would have
# kept everything else waiting beside two untouched weeks.)
# An account that cswap cannot read for a moment counts by its last figures for
# SPARE_GAP seconds, the active one and a reserve alike. (2027-01-02 03:07Z: one
# pass without the only reserve's reading stopped six sessions.) A login that is
# gone counts for nothing at once.
#   NEXT_SPARE   when it is next expected to be true, or empty
#   SPARE_LEFT   points low-priority work may use: of the active account's week,
#                and of every reserve but the one with the most room
#   SPARE_END    when they run out at the present burn, or empty
#   SPARE_RSV    the slots that are a reserve now
spare_behind() {  # slot: is there a reserve besides it?
  local s
  for s in ${SPARE_RSV:-}; do [ "$s" = "$1" ] || return 0; done
  return 1
}
spare_read() {  # slot: sets the caller's v, w, r7 and r5 (its resets, as epochs)
  local id=${ID[$1]:-} at=""
  [ -n "$id" ] || return 1
  v=$(eff5 "$id"); w=$(eff7 "$id")
  if [ "${STAT[$id]:-?}" = ok ] && [ "$v" != - ] && [ "$w" != - ]; then
    r7=$(left7 "$id"); [ "$r7" = - ] || r7=$(( now + r7 ))
    r5=$(left5 "$id"); [ "$r5" = - ] || r5=$(( now + r5 ))
    SPARE_SEEN[$id]="$now $v $w $r7 $r5"
    return 0
  fi
  SPARE_UNREAD+=" $1:${STAT[$id]:-?}"
  case ${STAT[$id]:-?} in ok|unavailable|token_expired) ;; *) return 1;; esac
  read -r at v w r7 r5 <<<"${SPARE_SEEN[$id]:-}"
  [ -n "$at" ] && [ $(( now - at )) -le "$SPARE_GAP" ] || return 1
  if [ "$r7" != - ] && [ "$r7" -le "$now" ]; then w=0; r7=-; fi
  if [ "$r5" != - ] && [ "$r5" -le "$now" ]; then v=0; r5=-; fi
}
spare_state() {  # active slot
  local s sid v w l t le a10 end10 left10 r7 r5 times="" n=0 more=0 max=0
  SPARE=""; NEXT_SPARE=""; SPARE_LEFT=0; SPARE_END=""; SPARE_RSV=""; SPARE_UNREAD=""
  [ "$SPARE_ROOM" -gt 0 ] || return 0
  for s in "${SLOTS[@]}"; do
    [ "$s" = "$1" ] && continue
    never "$s" || excluded "$s" || [ "$s" = "${RSV:-}" ] && continue
    spare_read "$s" || continue
    sid=${ID[$s]}
    t=$now
    # Against 100 and not the limit, which moves with the burn.
    if [ $(( 100 - w )) -lt "$SPARE_ROOM" ]; then
      [ "$r7" = - ] && continue
      t=$r7
    elif [ $(( $(switch_at "$sid") - v )) -lt "$need" ]; then
      [ "$r5" = - ] && continue
      t=$r5
    fi
    le=${LEXP[$s]:-}
    if [ -n "$le" ] && [ "$le" != - ] && [ $(( now + le - t )) -le "$LOGIN_LEAD" ]; then continue; fi
    times+="$t"$'\n'
    if [ "$t" -le "$now" ]; then
      SPARE_RSV+=" $s"; n=$(( n + 1 ))
      l=$(( $(wkmax "$s") - w )); more=$(( more + l )); [ "$l" -gt "$max" ] && max=$l
    fi
  done
  more=$(( more - max ))
  times=$(printf '%s' "$times" | sort -n)
  SPARE=false
  [ "$spare_full" = "$1" ] || spare_full=""
  sid=${ID[$1]:-}
  if spare_read "$1"; then
    a10=$(( w * 10 ))
    [ "$1" = "$act" ] && [ -n "${wk10:-}" ] && [ "${STAT[$sid]:-?}" = ok ] && a10=$wk10
    end10=$(( ($(wkmax "$1") - SPARE_STOP) * 10 ))
    if [ "$a10" -ge "$end10" ] || [ "$v" -ge "$(switch_at "$sid")" ]; then spare_full=$1
    elif [ "$a10" -lt $(( end10 - 50 )) ]; then spare_full=""; fi
    if [ -n "$spare_full" ] && [ "$n" -lt 2 ]; then
      # The first reserve becomes the active account, so spare capacity needs
      # the one after it; unless the active one's own week resets before that.
      t=$(head -1 <<<"$times")
      if [ "$r7" = - ] || [ -z "$t" ] || [ "$r7" -gt "$t" ]; then times=$(sed 1d <<<"$times"); fi
    elif [ "$n" -gt 0 ]; then
      left10=$(( end10 - a10 + more * 10 ))
      SPARE=true; SPARE_LEFT=$(( left10 / 10 ))
      if [ -n "${burn7:-}" ]; then
        SPARE_END=$(awk -v n="$now" -v p="$left10" -v b="$burn7" 'BEGIN { if (b >= 0.5) printf "%d", n + p / 10 / b * 3600 }')
      fi
    fi
  fi
  NEXT_SPARE=$(head -1 <<<"$times")
}
spare_say() {  # active slot: a line in the log whenever SPARE changes, and why
  [ "$DRY" = 0 ] && [ "$SPARE" != "$spare_said" ] || return 0
  spare_said=$SPARE
  say "spare: ${SPARE:-off} on $1, $SPARE_LEFT points; reserves:${SPARE_RSV:- none}${SPARE_UNREAD:+; unread:$SPARE_UNREAD}"
}
# The last hold's start and end (epochs), for nudge.py.
note_hold() {  # start|end
  [ "$DRY" = 1 ] && return 0
  if [ "$1" = start ]; then echo "$now" >"$STATE_DIR/hold.since"
  elif [ -s "$STATE_DIR/hold.since" ]; then
    echo "$(cat "$STATE_DIR/hold.since") $now" >"$STATE_DIR/hold.last"; rm -f "$STATE_DIR/hold.since"
  fi
}
write_heartbeat() {
  [ "$DRY" = 1 ] && [ -z "${PACE_ROTATION:-}" ] && return 0
  local t list="" holding=false next=null spare=""
  # No pass this loop (inside MIN_SWITCH_GAP, right after a switch): no
  # targets. The last pass's list was judged from the login just left and may
  # name the one now active, so repeating it let a paused `pacer wait` hold
  # its grace for a switch that was not coming.
  if [ "$hb_pass" = 1 ]; then
    for t in $hb_targets; do
      # Never the account now active: on the loop that switches, the list was
      # judged before the switch and names the account just switched to.
      [ "$t" = "$1" ] && continue
      list+="${list:+, }\"$t\""
    done
  fi
  [ "$hold_said" = 1 ] && holding=true
  [ -n "${NEXT_ROOM:-}" ] && next="\"$(date -u -r "$NEXT_ROOM" +%Y-%m-%dT%H:%M:%SZ)\""
  if [ -n "${SPARE:-}" ]; then
    local at=null end=null
    [ -n "$NEXT_SPARE" ] && at="\"$(date -u -r "$NEXT_SPARE" +%Y-%m-%dT%H:%M:%SZ)\""
    [ -n "$SPARE_END" ] && end="\"$(date -u -r "$SPARE_END" +%Y-%m-%dT%H:%M:%SZ)\""
    spare=", \"spare\": $SPARE, \"nextSpareAt\": $at, \"spareLeft\": $SPARE_LEFT, \"spareEndsAt\": $end"
  fi
  mkdir -p "$(dirname "$HEARTBEAT")" 2>/dev/null || return 0
  printf '{"v": 1, "updatedAt": "%s", "active": "%s", "holding": %s, "targets": [%s], "nextRoomAt": %s%s}\n' \
    "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$1" "$holding" "$list" "$next" "$spare" >"$HEARTBEAT.tmp.$$" \
    && mv -f "$HEARTBEAT.tmp.$$" "$HEARTBEAT"
}
# When the active slot last changed (our switch, an adopted external one, or
# this start), for the stale-login check below. ACTIVE_SINCE_OVERRIDE (dry
# mode only) is for tests.
active_since=$(date +%s)
if [ "$DRY" = 1 ] && [[ ${ACTIVE_SINCE_OVERRIDE:-} =~ ^[0-9]+$ ]]; then active_since=$ACTIVE_SINCE_OVERRIDE; fi
while :; do
  load_conf
  now=$(date +%s)
  # Readings: cswap first; Pacer may only raise a figure, and only when both
  # describe the same window (resets within 15 min of each other). If neither
  # answers, the reset instants from the last good read still let a reset count.
  pacer_ok=0; read_metrics && pacer_ok=1
  if read_cswap; then
    declare -A P5=() PR5=() P7=()
    if [ $pacer_ok = 1 ]; then
      for k in "${!U5[@]}"; do P5[$k]=${U5[$k]}; done
      for k in "${!R5[@]}"; do PR5[$k]=${R5[$k]}; done
      for k in "${!U7[@]}"; do P7[$k]=${U7[$k]}; done
    fi
    U5=(); R5=(); U7=(); R7=()
    for k in "${!CU5[@]}"; do U5[$k]=${CU5[$k]}; done
    for k in "${!CR5[@]}"; do R5[$k]=${CR5[$k]}; done
    for k in "${!CU7[@]}"; do U7[$k]=${CU7[$k]}; done
    for k in "${!CR7[@]}"; do R7[$k]=${CR7[$k]}; done
    for k in "${!P5[@]}"; do
      pr=${PR5[$k]:-}; cr=${R5[$k]:-}
      # cswap can drop an account's 5h window altogether while its 7d stays
      # fresh (2026-10-31: the active account at 3% with 3h to go read "no
      # 5h" and the controller held blind). Pacer polls on its own; take its
      # figure then, but only a reading at most 15 min old: an older one says
      # nothing about now, and on a fast burner even 30 min can hide 20 points
      # (with none, the account may count as having no 5h limit; see NO5 below).
      if [ -z "${U5[$k]:-}" ] && [ -n "${A5[$k]:-}" ] && [ "${A5[$k]}" -le 900 ]; then
        U5[$k]=${P5[$k]}; [ -n "$pr" ] && [ -z "$cr" ] && R5[$k]=$pr
        continue
      fi
      if [ -n "$pr" ] && [ -n "$cr" ] && [ "$pr" -gt 0 ] && [ "$cr" -gt 0 ] \
         && [ $(( pr > cr ? pr - cr : cr - pr )) -le 900 ] && [ "${P5[$k]}" -gt "${U5[$k]:-0}" ]; then
        U5[$k]=${P5[$k]}
      fi
    done
    for k in "${!P7[@]}"; do
      [ -n "${U7[$k]:-}" ] && [ "${P7[$k]}" -gt "${U7[$k]}" ] && U7[$k]=${P7[$k]}
    done
    for k in "${!R5[@]}"; do RESET_AT[$k]=$(( now + R5[$k] )); done
    for k in "${!R7[@]}"; do RESET7_AT[$k]=$(( now + R7[$k] )); done
    cswap_fresh=1
  elif [ ${#RESET_AT[@]} -gt 0 ] && [ ${#SLOTS[@]} -gt 0 ]; then
    # cswap silent: keep its last figures, let cached resets count.
    for k in "${!RESET_AT[@]}"; do R5[$k]=$(( RESET_AT[$k] - now )); done
    for k in "${!RESET7_AT[@]}"; do R7[$k]=$(( RESET7_AT[$k] - now )); done
    [ $(( now % 600 )) -lt 60 ] && say "WARN no fresh cswap readings; using cached figures and reset times"
  else
    say "WARN no readings and nothing cached; holding"; [ "$DRY" = 1 ] && exit 1; sleep 60; continue
  fi
  act=$(active_slot)
  [ -n "$act" ] || act=$CACT
  [ -n "$act" ] && [ -n "${ID[$act]:-}" ] || { say "WARN active account unreadable; holding"; [ "$DRY" = 1 ] && exit 1; sleep 60; continue; }
  # cswap names the active account from ~/.claude.json, and a process holding a
  # stale copy of that file can write it back: a Claude desktop-app session
  # did, each time one started (2026-12-03 23:48Z, 12-04 11:21Z, 11:32Z). The
  # live credential, which is what bills, never moved, and cswap says so. That
  # is no switch to adopt: repair it with a switch back to the account this
  # controller was on, at most every 5 min, and decide on that account
  # meanwhile. Not knowing which account that was, hold.
  #
  # The switch is cswap's own remedy for this state (its #489): when it can
  # tell the live credential is the known account's, it never writes it into
  # the marked account's backup, and if the live token is newer (Claude Code
  # rotated it meanwhile) it advances the known account's backup to it before
  # restoring. When it cannot tell ("previously identified as another
  # account", "does not match a managed account") it keeps the live token only
  # in a safety copy and restores the known account's backup, which may be the
  # consumed predecessor: the next refresh can then fail. So after such a
  # switch, stop repairing that account, say so as an ERROR, and check its
  # login on the next read.
  foreign_now=0
  if [ -n "$repair_check" ]; then
    rst=${STAT[${ID[$repair_check]:-}]:-?}
    if [ "$rst" = ok ]; then say "REPAIR check: slot $repair_check's login still reads ok"
    else say "ERROR REPAIR check: slot $repair_check's login reads $rst after a switch that may have restored an older token; cswap kept the newer one in a safety copy"; fi
    repair_check=""
  fi
  if foreign_credential; then
    foreign_now=1; known=${last_set:-$left_to}
    if [ -n "$known" ] && [ "$known" != "$act" ] && [ -n "${ID[$known]:-}" ] && ! never "$known"; then
      if [ "$DRY" = 1 ]; then
        say "WOULD REPAIR → $known: the marker says $act, but the live credential is not its"
      elif [ -z "${REPAIR_STOPPED[$known]:-}" ] && [ $(( now - repair_at )) -ge 300 ]; then
        full=$(cswap switch "$known" 2>&1 | grep -v 'newer version' | sed -E 's/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+/<email>/g')
        repair_at=$now
        if risky_switch "$full"; then
          REPAIR_STOPPED[$known]=1; repair_check=$known
          say "ERROR REPAIR → $known: cswap could not tell whose the live credential was, so it may have restored an older token for slot $known (newer one in its safety copy); no more repairs for slot $known. cswap: $(printf '%s' "$full" | grep -m1 -E "$RISKY_SWITCH" | cut -c1-160)"
        else
          say "REPAIR → $known: the marker said $act, but the live credential is not its (a stale ~/.claude.json writer, such as a Claude desktop-app session) $(printf '%s\n' "$full" | tail -1)"
        fi
      fi
      act=$known
    else
      # Unknown, or the marker already names the account this controller was
      # on: then it is the credential that moved, to an account nothing names.
      [ $(( now - foreign_said )) -ge 600 ] && { foreign_said=$now; say "WARN the live credential is not active account $act's and the account it belongs to is unknown; holding (cswap switch <slot> repairs it)"; }
      [ "$DRY" = 1 ] && exit 1; sleep 60; continue
    fi
  fi
  actid=${ID[$act]}
  # An account with a 7d reading and no 5h one, from cswap or a Pacer reading
  # under an hour old, has no 5h limit: Anthropic dropped the 5h window for
  # verified Ultra (ex-Max 20x) accounts on 2026-10-30, and from 10-31 every
  # account here stopped reporting one. Reading that as "no reading" held the
  # controller for two days and ruled out every target. Such an account has
  # unlimited 5h room (0% used, no window running), so no 5h rule ever fires
  # for it, and it is judged on its 7d and its login alone. Any 5h figure that
  # does come back (an unverified account keeps a temporary 5h cap) puts it on
  # the 5h path again. Decided on fresh cswap reads only; a silent cswap keeps
  # the last answer.
  #
  # A cswap read that merely drops a 5h-spent account's five_hour looks the
  # same, and "no 5h limit" makes that account a target: the one path onto a
  # 5h-spent login (PR #488 review). So trust "no 5h window" only once it has
  # lasted NO5_TRUST seconds (NO5_SINCE, kept on disk); until then the account
  # has no 5h reading: never a target, and a hold if it is the active one. Any
  # 5h figure clears it; a read with neither figure says nothing either way.
  if [ "$cswap_fresh" = 1 ]; then
    NO5=(); no5_dirty=0
    for s in "${SLOTS[@]}"; do
      sid=${ID[$s]}
      if [ -z "${U5[$sid]:-}" ] && [ -n "${U7[$sid]:-}" ]; then
        # A run broken for more than NO5_STALE starts again from now.
        if [ -z "${NO5_SINCE[$sid]:-}" ] || [ $(( now - ${NO5_SEEN[$sid]:-0} )) -gt "$NO5_STALE" ]; then
          NO5_SINCE[$sid]=$now
        fi
        NO5_SEEN[$sid]=$now; no5_dirty=1
        [ $(( now - NO5_SINCE[$sid] )) -ge "$NO5_TRUST" ] && NO5[$sid]=1
      elif [ -n "${NO5_SINCE[$sid]:-}" ]; then
        # A 5h figure ends the run; a read with neither figure ends it once
        # the last sighting is stale.
        if [ -n "${U5[$sid]:-}" ] || [ $(( now - ${NO5_SEEN[$sid]:-0} )) -gt "$NO5_STALE" ]; then
          unset 'NO5_SINCE[$sid]' 'NO5_SEEN[$sid]'; no5_dirty=1
        fi
      fi
    done
    [ "$no5_dirty" = 1 ] && save_no5
  fi
  for k in "${!NO5[@]}"; do U5[$k]=0; unset 'R5[$k]'; done
  cswap_fresh=0
  # A login cswap can no longer refresh drops out of rotation silently (it is
  # never a target). Say so once, loudly, because only the owner can fix it.
  for s in "${SLOTS[@]}"; do
    st=${STAT[${ID[$s]}]:-?}
    # Only a dead login needs the owner. cswap's other non-ok states clear on their
    # own: token_expired on the active slot is a deferred refresh it retries
    # (Claude Code renews the live token itself), keychain_unavailable is a
    # lock, unavailable is a failed fetch. 2026-10-19 06:16Z: slot 3 read
    # token_expired for under a minute and the first version of this check
    # told the owner to re-log. Those get a WARN only if they last 15 min.
    if [ "$st" = ok ]; then
      [ -n "${BAD_SAID[$s]:-}" ] && say "recovered: slot $s (${ID[$s]}) is ok again"
      BAD_SINCE[$s]=""; BAD_SAID[$s]=""
    else
      [ -n "${BAD_SINCE[$s]:-}" ] || BAD_SINCE[$s]=$now
      case "$st" in
        relogin_required|no_credentials)
          if [ "${BAD_SAID[$s]:-}" != ERROR ]; then
            say "ERROR slot $s (${ID[$s]}) is $st: out of rotation until the owner renews it: \`cswap login $s\` in a terminal window"
            BAD_SAID[$s]=ERROR
          fi;;
        *)
          if [ -z "${BAD_SAID[$s]:-}" ] && [ $(( now - BAD_SINCE[$s] )) -ge 900 ]; then
            say "WARN slot $s (${ID[$s]}) has been $st for $(( (now - BAD_SINCE[$s]) / 60 ))m (cswap normally clears this itself)"
            BAD_SAID[$s]=WARN
          fi;;
      esac
    fi
    PREV_STAT[$s]=$st
    # A login has a fixed lifetime (Claude Code's refreshTokenExpiresAt); only a
    # fresh sign-in renews it. Warn 3 days and 1 day ahead so the owner re-logs at a
    # time that suits him, not when a 2 a.m. switch finds the slot dead
    # (account 3, 2026-10-19: lapsed 15:50Z, found dead at 21:43Z).
    le=${LEXP[$s]:-}
    if [ -n "$le" ] && [ "$le" != - ] && [ "$st" = ok ]; then
      lvl=""; [ "$le" -le 259200 ] && lvl=WARN; [ "$le" -le 86400 ] && lvl=ERROR
      if [ -n "$lvl" ] && [ "${LEXP_SAID[$s]:-}" != "$lvl" ]; then
        say "$lvl login for slot $s (${ID[$s]}) $([ "$le" -gt 0 ] && echo "expires in $(fmt_left "$le")" || echo "has ended"): the owner renews it with \`cswap login $s\` in a terminal window"
        LEXP_SAID[$s]=$lvl
      fi
    fi
  done
  # A switch made by someone else (the owner by hand, cswap's own auto mode) is
  # adopted, not fought: log it and give it the same grace as our own,
  # including the ping-pong guard on the slot it left.
  if [ -n "$last_set" ] && [ "$act" != "$last_set" ]; then
    say "EXTERNAL: active $last_set → $act (adopted)"
    note_left "$last_set" "$act"
    last_switch=$now
    active_since=$now; STALE_SAID=()
  fi
  last_set=$act

  # The burn every target is measured against: the active account's recent
  # 5h burn from Pacer, since every session follows the login. BURN_OVERRIDE
  # (dry mode only) is for tests. During a hold the sessions are paused, so the
  # recent burn falls toward 0 while the demand waiting behind the hold does
  # not: the burn from when the hold began stays the floor until it ends, or
  # the bar would sink to BRIDGE_MIN_PTS and bridge onto a sliver again.
  burn=${B5[$actid]:-}; burn_src=pacer
  [ -n "$burn" ] || { burn=$BURN_UNKNOWN; burn_src=assumed; }
  if [ "$DRY" = 1 ] && [ -n "${BURN_OVERRIDE:-}" ]; then burn=${BURN_OVERRIDE%%.*}; burn_src=override; fi
  if [ "$hold_said" = 1 ] && [ "$hold_burn" -gt "$burn" ]; then burn=$hold_burn; burn_src="since the hold began"; fi
  burn7=${B7[$actid]:-}; burn7_src=pacer
  if [ "$DRY" = 1 ] && [ -n "${BURN7_OVERRIDE:-}" ]; then burn7=$BURN7_OVERRIDE; burn7_src=override; fi
  # The same floor for the weekly burn: it too falls while a hold pauses the
  # sessions, and n7 with it, until a sliver of a week passes as room
  # (2026-12-24 14:42Z: onto 97% of a week, 13 minutes into a hold at 36%/h).
  if [ "$hold_said" = 1 ] && [ -n "$hold_burn7" ] \
     && awk -v h="$hold_burn7" -v b="${burn7:-0}" 'BEGIN { exit !(h > b) }'; then
    burn7=$hold_burn7; burn7_src="since the hold began"
  fi
  # Pacer has no weekly burn for a while after a login's week resets. Every
  # session follows the login, so the pace just before it still holds; reading
  # unknown as 0 made 97% of a week look like room (2026-12-25 20:06Z).
  if [ -n "$burn7" ]; then last_burn7=$burn7; last_burn7_at=$now
  elif [ -n "$last_burn7" ] && [ $(( now - last_burn7_at )) -le "$BURN7_KEEP" ]; then
    burn7=$last_burn7; burn7_src="last known"
  fi
  [ -n "$burn7" ] || burn7_src=unknown
  # The active's 7d in tenths against its decimal limit, when Pacer's estimate
  # is usable (live7_lim); a whole reading above it (cswap's can be fresher)
  # wins. Empty: the whole-point rule.
  wk10=""; wklim10=""
  if wklim10=$(live7_lim "$act"); then
    wk10=${L7T[$actid]}
    for wr in "${CU7[$actid]:-}" "${RU7[$actid]:-}"; do
      [ -n "$wr" ] && [ $(( wr * 10 )) -gt "$wk10" ] && wk10=$(( wr * 10 ))
    done
  else wklim10=""; fi
  n7=$(need7)
  # An idle account is started to carry the next window (the stagger rule, and
  # the churn guard's preference for an idle target), so it needs weekly room
  # for STAGGER at the weekly burn, not a bridge's 20 minutes. 2026-10-21
  # 19:10Z: stagger chose an account 2 points under its weekly cap, good for
  # well under an hour and then a second switch, two cache rewrites for nothing.
  n7s=$(need7 $(( STAGGER / 60 )))
  need=$(bar "$BRIDGE_MIN_PTS" "$burn"); xneed=$(bar "$EXPIRE_MIN_PTS" "$burn")
  # The reserve in effect. While a spend-first window (PREFER_SLOT until
  # PREFER_UNTIL) is live for the same slot, that slot is not the reserve: its
  # room is to be used up first. It becomes the reserve again by itself when
  # the window ends, with no conf edit at the reset.
  RSV=$RESERVE_SLOT
  if [ -n "$PREFER_SLOT" ] && [ "$now" -lt "$PREFER_UNTIL" ] && [ "$PREFER_SLOT" = "$RESERVE_SLOT" ]; then RSV=""; fi
  [ -n "$RSV" ] && never "$RSV" && RSV=""

  if [ "$DRY" = 1 ] || [ $(( now - last_status )) -ge 600 ]; then
    line="status: on $act"
    for s in "${SLOTS[@]}"; do
      sid=${ID[$s]}
      if [ -n "${NO5[$sid]:-}" ]; then h5="5h none"
      else h5="5h $(eff5 "$sid")% (sw $(switch_at "$sid")) left $(fmt_left "$(left5 "$sid")")"; fi
      if [ "$s" = "$act" ] && [ -n "$wk10" ]; then lim7="live $(tenths "$wk10")%, lim $(tenths "$wklim10")"
      else lim7="lim $(wkmax "$s")"; fi
      [ "$s" = "${RSV:-}" ] && lim7+="; reserve to 5h ${RESERVE_5H_MAX} 7d ${RESERVE_WEEK_MAX}"
      never "$s" && lim7+="; never"
      [ "$s" = "${PREFER_SLOT:-}" ] && [ "$now" -lt "$PREFER_UNTIL" ] && lim7+="; spend first until $(date -u -r "$PREFER_UNTIL" '+%a %H:%MZ')"
      line+=" | $s: $h5 7d $(eff7 "$sid")% ($lim7) left $(fmt_left "$(left7 "$sid")") [${STAT[$sid]} $(( ${AGE[$sid]:-0} / 60 ))m]"
    done
    line+=" | burn ${burn}%/h ($burn_src): a target needs ${need} points, expiring ${xneed}; 7d burn ${burn7:-?}%/h ($burn7_src): a target needs ${n7} points of 7d room"
    say "$line"
    last_status=$now
  fi

  mine=$(eff5 "$actid"); mywk=$(eff7 "$actid"); myleft=$(left5 "$actid"); at=$(switch_at "$actid")
  # The active's 7d at its limit, or within $1 points of it (the hold band):
  # in tenths when the decimal estimate is usable, else whole points.
  week_due() {  # [points below the limit, default 0]
    local p=${1:-0}
    if [ -n "$wk10" ]; then [ "$wk10" -ge $(( wklim10 - p * 10 )) ]
    else [ "$mywk" -ge $(( $(wkmax "$act") - p )) ]; fi
  }
  mywk_show="${mywk}%"; [ -n "$wk10" ] && mywk_show="$(tenths "$wk10")% (live; limit $(tenths "$wklim10")%)"
  if [ "$mine" = - ] || [ "$mywk" = - ]; then
    if [ "$mywk" != - ] && [ -n "${NO5_SINCE[$actid]:-}" ]; then
      gap_warn_due "$now" && say "WARN no 5h window reported for the active account $act yet; holding until that has lasted $(( NO5_TRUST / 60 )) min"
      # The controller is running and its weekly figures are good: keep the
      # heartbeat fresh, with no targets, or Pacer counts it as stopped.
      hb_pass=0; next_room "$act"; spare_state "$act"; spare_say "$act"; write_heartbeat "$actid"
    else
      gap_warn_due "$now" && say "WARN no reading for the active account $act; holding"
    fi
    [ "$DRY" = 1 ] && exit 1; sleep 60; continue
  fi
  missing_since=0
  # The active's own room is about to be lost at its reset: spending it beats
  # moving away (blocks the expiring and stagger rules, not the limit ones).
  myexp=0
  [ "$myleft" != - ] && [ "$myleft" -le "$EXPIRE_WINDOW" ] && [ $(( at - mine )) -ge "$xneed" ] && myexp=1
  # DRY_HONOR_GAP (dry mode only) is for tests: a dry pass otherwise always
  # decides, which is the point of `dry`.
  hb_pass=0
  if { [ "$DRY" = 1 ] && [ -z "${DRY_HONOR_GAP:-}" ]; } || [ $(( now - last_switch )) -ge "$MIN_SWITCH_GAP" ]; then
    hb_pass=1
    # Every target choice goes through one filter (EXCLUDE, status ok, both
    # readings present, 7d below its ceiling, `need` points of 5h room, not
    # the slot just left) and one ranking (rank_key).
    edf=""; edfkey=""
    best=""; bestkey=""; idle=""; idlekey=""; exp=""; expkey=""; others=""; qual=""
    myl7=$(left7 "$actid"); [ "$myl7" = - ] && myl7=604800
    for s in "${SLOTS[@]}"; do
      [ "$s" = "$act" ] && continue
      sid=${ID[$s]}; v=$(eff5 "$sid"); w=$(eff7 "$sid"); l5=$(left5 "$sid")
      room=-; [ "$v" != - ] && room=$(( $(switch_at "$sid") - v ))
      why=""
      if never "$s"; then why="never: not for Claude Code"
      elif login_ending "$s"; then why=$(login_desc "$s")
      elif excluded "$s"; then why=excluded
      # The reserve is a bridge, never a normal target: an account kept for
      # other work (2026-12-09: a Team seat with a quarter of an Ultra's
      # allowance) had full room and would otherwise be picked first.
      elif [ "$s" = "${RSV:-}" ]; then why="reserve: a bridge only"
      elif [ "${STAT[$sid]:-?}" != ok ]; then why=${STAT[$sid]:-?}
      # A missing figure is never 0% and room.
      elif [ "$v" = - ] || [ "$w" = - ]; then why="no reading"
      elif [ "$w" -ge "$(wkmax "$s")" ]; then why="7d cap $(wkmax "$s")%, 7d resets in $(fmt_left "$(left7 "$sid")")"
      # A point or two of weekly room is minutes of work, then a second switch
      # off it (2026-10-21 10:40Z: stagger chose an account at 7d 89% of 90).
      elif [ $(( $(wkmax "$s") - w )) -le "$n7" ]; then why="7d room $(( $(wkmax "$s") - w )) <= ${n7} (${BRIDGE_MIN_MINUTES} min at ${burn7:-?}%/h)"
      elif [ "$room" -lt "$need" ]; then why="room < $need"
      elif just_left "$s"; then why="just left"
      fi
      thin=""
      if [ -z "$why" ] && [ "$v" = 0 ] && [ "$l5" = - ] && [ $(( $(wkmax "$s") - w )) -le "$n7s" ]; then
        thin="no stagger: 7d room $(( $(wkmax "$s") - w )) <= ${n7s} ($(( STAGGER / 60 )) min at ${burn7:-?}%/h)"
      fi
      others+="$s: ${v}% room ${room}, $(win_desc "$sid"), 7d ${w}%${why:+ [$why]}${thin:+ [$thin]} | "
      [ -n "$why" ] && continue
      qual+="$sid "
      k=$(rank_key "$sid" "$room")
      if [ -z "$best" ] || [ "$k" -lt "$bestkey" ]; then best=$s; bestkey=$k; bestv=$v; bestroom=$room; fi
      # Moving early (nobody is at a limit) costs every session its prompt
      # cache, so the week must have EDF_MIN_ROOM points left to be worth it.
      if [ $(( $(wkmax "$s") - w )) -ge "$EDF_MIN_ROOM" ] && { [ -z "$edf" ] || [ "$k" -lt "$edfkey" ]; }; then
        edf=$s; edfkey=$k
      fi
      if [ "$v" = 0 ] && [ "$l5" = - ] && [ -z "$thin" ]; then
        k2=$(idle_key "$sid" "$room")
        if [ -z "$idle" ] || [ "$k2" -lt "$idlekey" ]; then idle=$s; idlekey=$k2; fi
      fi
      # Use it or lose it: a running window resetting soon, with room worth a
      # switch, resetting before the active's own.
      if [ "$l5" != - ] && [ "$l5" -le "$EXPIRE_WINDOW" ] && [ "$room" -ge "$xneed" ] \
         && [ $(( burn * l5 )) -ge $(( EXPIRE_MIN_PTS * 3600 )) ] \
         && [ $(( $(wkmax "$s") - w )) -gt "$(need7 $(( l5 / 60 )))" ] \
         && { [ "$myleft" = - ] || [ "$l5" -lt "$myleft" ]; }; then
        if [ -z "$exp" ] || [ "$k" -lt "$expkey" ]; then exp=$s; expkey=$k; expv=$v; exproom=$room; expleft=$l5; fi
      fi
    done
    others=${others% | }
    hb_targets=$qual
    # The reserve: only when the active account is at its 5h or 7d limit and
    # no normal account has room, and only up to its own caps: RESERVE_5H_MAX
    # (or its switch point, if lower) and RESERVE_WEEK_MAX. Never chosen by the
    # stagger or expiring rules, and left as soon as a normal account has room.
    rsv=""
    if [ -n "$RSV" ] && [ -n "${ID[$RSV]:-}" ] && [ -z "$best" ] && [ "$RSV" != "$act" ]; then
      rsid=${ID[$RSV]}; rv=$(eff5 "$rsid"); rw=$(eff7 "$rsid")
      if [ "$rv" != - ] && [ "$rw" != - ] && [ "${STAT[$rsid]}" = ok ] \
         && [ $(( $(rsv_at "$rsid") - rv )) -ge "$need" ] && [ "$rw" -lt "$RESERVE_WEEK_MAX" ] \
         && ! just_left "$RSV"; then
        rsv=$RSV
      fi
    fi
    # On the reserve past a cap with nowhere to go: the owner decides, loudly, once.
    if [ -n "$RSV" ] && [ "$act" = "$RSV" ] && [ -z "$best" ] \
       && { [ "$mywk" -ge "$RESERVE_WEEK_MAX" ] || [ "$mine" -ge "$RESERVE_5H_MAX" ]; }; then
      [ "$rsv_err" = 0 ] && say "ERROR reserve $act at 5h ${mine}%, 7d ${mywk}% (caps ${RESERVE_5H_MAX}% / ${RESERVE_WEEK_MAX}%) and nowhere with room — the owner's call"
      rsv_err=1
    else
      rsv_err=0
    fi
    # Don't pick a target the stagger rule would leave at once. A running window
    # with more than EXPIRE_WINDOW but at most STAGGER left, while an idle
    # account qualifies, means two switches (and two cache rewrites in every busy
    # session) for one move (2026-10-21: 10:45Z to it, 10:51Z off it). Inside
    # EXPIRE_WINDOW the stagger rule yields to its expiring room, so keep it.
    pick=$best; pickv=${bestv:-}; pickroom=${bestroom:-}
    # Not under WEEK_EDF: the idle account resets later, and the earliest-reset
    # rule would move straight back.
    if [ "${WEEK_EDF:-0}" != 1 ] && [ -n "$best" ] && [ -n "$idle" ] && [ "$idle" != "$best" ]; then
      bl=$(left5 "${ID[$best]}")
      if [ "$bl" != - ] && [ "$bl" -gt "$EXPIRE_WINDOW" ] && [ "$bl" -le "$STAGGER" ]; then
        pick=$idle; pickv=$(eff5 "${ID[$idle]}"); pickroom=$(( $(switch_at "${ID[$idle]}") - pickv ))
      fi
    fi
    held=0
    # The switch point guards the next few minutes of burn, but a window that
    # resets before that burn could fill it has nothing to switch away from:
    # 2026-10-26 19:18Z a limit switch came one minute before the active's
    # reset (96% at 24%/h), costing every session a cache rewrite for nothing.
    # Same margin as the safe limit: the burn until the reset plus one poll.
    b0=$(( burn < 0 ? 0 : burn )); outlasts=0
    if [ "$myleft" != - ] && [ $(( mine * 3600 + b0 * (myleft + 300) )) -lt 360000 ]; then outlasts=1; fi
    # Spend first (owner, 2026-12-09: "finish out using quota on the team
    # account ... as the team account resets friday"): PREFER_SLOT gets the
    # login whenever it qualifies as a target, until the epoch PREFER_UNTIL
    # (its reset). While on it, only its limits move the login away. Stagger
    # and expiring would hand an idle account the login, and this rule would
    # take it straight back.
    pref_live=0; on_pref=0
    if [ -n "$PREFER_SLOT" ] && [ "$now" -lt "$PREFER_UNTIL" ] && [ -n "${ID[$PREFER_SLOT]:-}" ] && ! never "$PREFER_SLOT"; then
      pref_live=1; [ "$act" = "$PREFER_SLOT" ] && on_pref=1
    fi
    # Off the reserve as soon as a normal account has room, whatever the
    # reserve's own figures: it is kept for other work (owner, 2026-12-09).
    if [ -n "$RSV" ] && [ "$act" = "$RSV" ] && [ -n "$best" ]; then
      switch_to "$pick" "off the reserve: $pick at ${pickv}% (room ${pickroom}, $(win_desc "${ID[$pick]}")); reserve $act at ${mine}%, 7d ${mywk}%"
    elif login_ending "$act" && [ -n "$best" ]; then
      switch_to "$pick" "off an ending login: $act's $(login_desc "$act"); $pick at ${pickv}% (room ${pickroom}, $(win_desc "${ID[$pick]}"))"
    elif never "$act" && [ -n "$best" ]; then
      switch_to "$pick" "off a NEVER slot: $pick at ${pickv}% (room ${pickroom}, $(win_desc "${ID[$pick]}")); $act is not for Claude Code"
    elif [ "$pref_live" = 1 ] && [ "$on_pref" = 0 ] && [[ " $qual " == *" ${ID[$PREFER_SLOT]} "* ]]; then
      switch_to "$PREFER_SLOT" "spend first: $PREFER_SLOT at $(eff5 "${ID[$PREFER_SLOT]}")%, 7d $(eff7 "${ID[$PREFER_SLOT]}")%, until $(date -u -r "$PREFER_UNTIL" '+%a %H:%MZ'); $act at ${mine}%, 7d ${mywk}%"
    # Not when the week is spent: a 5h reset brings back nothing then. This
    # branch came first and ended a weekly hold (the heartbeat said
    # holding:false for the rest of the 5h window, so `pacer wait` gave up),
    # and it blocked the 7-day switch to an account with room (Pacer review,
    # 2026-12-16).
    elif [ "$outlasts" = 1 ] && [ "$mine" -ge $(( at - 3 )) ] && ! week_due; then
      [ "$DRY" = 1 ] && say "no switch: $act at ${mine}% rides out its reset in $(fmt_left "$myleft") (at ${burn}%/h it cannot reach 100% first)"
    # Limit: no "GAP below the active" test any more. Any target with room
    # for BRIDGE_MIN_MINUTES of burn beats pausing every session; a nearly full
    # one bridges, and this rule (or stagger) brings the login back later.
    elif [ "$mine" -ge "$at" ] && [ -n "$best" ]; then
      kind=limit; [ "$pickroom" -lt 20 ] && kind=bridge
      switch_to "$pick" "$kind: $act at ${mine}% (switch point ${at}%, 7d ${mywk}%, 5h resets in $(fmt_left "$myleft")), $pick at ${pickv}% (room ${pickroom} ≥ ${need} for ${BRIDGE_MIN_MINUTES} min at ${burn}%/h, $(win_desc "${ID[$pick]}"))"
    elif { [ "$mine" -ge "$at" ] || week_due; } && [ -n "$rsv" ]; then
      switch_to "$rsv" "reserve: $act at ${mine}% (7d ${mywk_show}) and nothing else has room; $rsv at $(eff5 "${ID[$rsv]}")% of ${RESERVE_5H_MAX} (7d $(eff7 "${ID[$rsv]}")% of ${RESERVE_WEEK_MAX})"
    # The 7-day gets its own test: sharing the 5h rule's "GAP points lower"
    # blocked it whenever the active 5h was low, so a 7d could run out unseen.
    elif week_due && [ -n "$best" ]; then
      switch_to "$pick" "7-day: $act at ${mywk_show} on its 7d, $pick at ${pickv}% (room ${pickroom}, $(win_desc "${ID[$pick]}"))"
    # Pacer has paused work on the active account (see pacer_paused): no
    # session uses what is left of it, so the switch costs nothing.
    elif [ -n "$best" ] && pw=$(pacer_paused "$actid"); then
      switch_to "$pick" "Pacer paused: $act on its ${pw} (5h ${mine}%, 7d ${mywk_show}; switch point ${at}%), $pick at ${pickv}% (room ${pickroom}, $(win_desc "${ID[$pick]}"))"
    # Earliest weekly reset first (WEEK_EDF, owner 2026-12-11): the week whose
    # room is lost soonest is used first, so every account's week is spent
    # before its reset rather than one sitting idle. Under WEEK_EDF the best
    # target is the qualifying account with the soonest 7d reset; move to it
    # when its week resets more than EDF_MARGIN before the active's. That is at
    # most one switch per reset: once on the earliest, nothing ranks ahead of
    # it until it resets or fills.
    elif [ "${WEEK_EDF:-0}" = 1 ] && [ -n "$edf" ] && [ "$(left7 "${ID[$edf]}")" != - ] \
         && [ $(( $(left7 "${ID[$edf]}") + EDF_MARGIN )) -lt "$myl7" ]; then
      switch_to "$edf" "earliest reset: $edf's week resets in $(fmt_left "$(left7 "${ID[$edf]}")") (7d $(eff7 "${ID[$edf]}")%), $act's in $(fmt_left "$myl7") (7d ${mywk}%)"
    elif [ -n "$exp" ] && [ "$myexp" = 0 ] && [ "$on_pref" = 0 ] && edf_ok "$exp"; then
      switch_to "$exp" "expiring: $exp has ${exproom} points of room (at ${expv}%) that reset in $(fmt_left "$expleft"); $act at ${mine}% resets in $(fmt_left "$myleft")"
    elif [ -n "$idle" ] && [ "$myleft" != - ] && [ "$myleft" -le "$STAGGER" ] && [ "$myexp" = 0 ] && [ "$on_pref" = 0 ] && edf_ok "$idle"; then
      switch_to "$idle" "stagger: $idle is idle (7d $(eff7 "${ID[$idle]}")%, 7d resets in $(fmt_left "$(left7 "${ID[$idle]}")")), $act has $(( myleft / 60 ))m left"
    # A hold starts within 3 points of the switch point and ends only well below
    # it (8), on a switch or a reset: the switch point moves with the burn, and
    # without the band one wobble logged HOLD and "hold over" a minute apart
    # (2026-10-21 15:05Z/15:06Z), each one a wake for the supervisor. The 7d
    # test gets the same band: the weekly limit moves with the weekly burn, and
    # an account at 97-98% flipped HOLD/"hold over" every few minutes
    # (2026-11-07 23:43Z-23:55Z) as that limit wobbled a point either side.
    # A Pacer pause with nowhere to go is a hold too: the heartbeat then says
    # holding, with the next room, so a paused `pacer wait` waits for it
    # instead of giving up.
    elif [ -z "$best" ] && { [ "$mine" -ge $(( at - 3 )) ] || week_due \
         || { [ "$hold_said" = 1 ] && { [ "$mine" -ge $(( at - 8 )) ] || week_due 8; }; } \
         || pacer_paused "$actid" >/dev/null; }; then
      held=1
      # One HOLD per episode (the watcher relays it), then a quiet reminder
      # every 30 min so a long hold is still visible in the log.
      if [ "$hold_said" = 0 ]; then
        say "HOLD $act at ${mine}% (switch point ${at}%, 7d ${mywk_show}, 5h resets in $(fmt_left "$myleft")); nowhere with ${need}+ points of room (${BRIDGE_MIN_MINUTES} min at ${burn}%/h, $burn_src) ($others)"
        hold_said=1; hold_since=$now; hold_burn=$burn; hold_burn7=$burn7; note_hold start
      elif [ $(( now - hold_since )) -ge 1800 ]; then
        say "holding: $act at ${mine}%, 7d ${mywk_show}, resets in $(fmt_left "$myleft") ($others)"
        hold_since=$now
      fi
    elif [ "$DRY" = 1 ]; then
      note=""
      [ "$myexp" = 1 ] && note="; $act's own $(( at - mine )) points of room are lost at its reset first, so it stays"
      say "no switch: $act at ${mine}% < switch point ${at}% (5h resets in $(fmt_left "$myleft"), 7d ${mywk}%), best target ${best:-none}${best:+ at ${bestv}% (room ${bestroom}, $(win_desc "${ID[$best]}"))}$note"
    fi
    if [ "$held" = 0 ] && [ "$hold_said" = 1 ]; then say "hold over: on $(active_slot)"; hold_said=0; hold_burn=0; hold_burn7=""; note_hold end; fi
  fi
  # Stale login (2026-10-26): after a /login the default login moved to another
  # account, but running sessions kept the token they started with and went on
  # billing the old one, while Pacer (which follows the default login)
  # credited the new one and every gate said GO toward the wrong limit. The
  # tell: a slot that is NOT active keeps burning while the active one barely
  # does. Pacer's recent burn looks back 30 min, so a just-left account still
  # shows burn until STALE_AFTER has passed. A switch away and back moves the
  # sessions within ~30 s. Negative burns (Pacer #339) count as 0.
  ab=${B5[$actid]:-}
  if [ -n "$ab" ] && [ $(( now - active_since )) -ge "$STALE_AFTER" ]; then
    [ "$ab" -lt 0 ] && ab=0
    for s in "${SLOTS[@]}"; do
      [ "$s" = "$act" ] && continue
      sid=${ID[$s]}; sb=${B5[$sid]:-}
      [ -n "$sb" ] || continue
      [ "$sb" -lt 0 ] && sb=0
      if [ "$sb" -lt $(( STALE_BURN / 2 )) ]; then STALE_SAID[$s]=""; continue; fi
      [ "${STAT[$sid]:-?}" = ok ] && [ "$sb" -ge "$STALE_BURN" ] && [ $(( ab * 3 )) -le "$sb" ] || continue
      [ -z "${STALE_SAID[$s]:-}" ] || continue
      away=""
      for o in "${SLOTS[@]}"; do
        # Not the burning slot either: if the switch back failed, sessions
        # would be left on the account that is filling up.
        [ "$o" = "$act" ] || [ "$o" = "$s" ] && continue
        oid=${ID[$o]}; ov=$(eff5 "$oid"); ow=$(eff7 "$oid")
        [ "${STAT[$oid]:-?}" = ok ] && [ "$ov" != - ] && [ "$ow" != - ] || continue
        excluded "$o" && continue
        [ $(( $(switch_at "$oid") - ov )) -ge 6 ] && [ $(( $(wkmax "$o") - ow )) -ge 1 ] || continue
        away=$o; break
      done
      if [ -n "$away" ]; then hint="cswap switch $away; cswap switch $act"
      else hint="(no other slot has room right now) cswap switch <a slot with room>; cswap switch $act"; fi
      say "WARN slot $s (${ID[$s]}) is still burning ${sb}%/h while active $act burns ${ab}%/h for $(( (now - active_since) / 60 ))m: running sessions may hold slot $s's old login, or something off this Mac uses it; re-apply with: $hint"
      STALE_SAID[$s]=1
    done
  fi
  # The marker can be wrong (see REPAIR above): then the account this loop
  # decided on is the active one.
  if [ "$foreign_now" = 1 ]; then hb_act=${last_set:-$act}; else hb_act=$(active_slot); fi
  next_room "${hb_act:-$act}"; spare_state "${hb_act:-$act}"; spare_say "${hb_act:-$act}"
  write_heartbeat "${ID[${hb_act:-$act}]:-$actid}"
  [ "$DRY" = 1 ] && exit 0
  sleep 60
done
