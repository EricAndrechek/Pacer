#!/opt/homebrew/bin/bash
# Decision tests for rotate.sh: every scenario runs one `dry` pass against a
# FAKE cswap and checks the decision line (WOULD SWITCH → N [reason], HOLD …,
# no switch: …, or WARN …). Self-contained: the fake, the conf and the state
# dir live in a temp dir; Pacer is pointed at a dead port (switch point 93);
# the real cswap, rotate.conf and state/ are never read or touched.
#
#   tests.sh [path/to/rotate.sh]
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
ROT=${1:-$HERE/rotate.sh}
T=$(mktemp -d "${TMPDIR:-/tmp}/rot-tests.XXXXXX")
trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/pace-none"
# Pacer's pause records (pacer_paused): an empty folder, never ~/.claude/pace.
export PACE_DIR=$T/pace-none

# The fake. FAKE_ACT=<active slot>
# FAKE_ACCTS="slot:u5:r5:u7:status[:r7[:lexp]] …"
#   u5, u7  percent, or "null" for no reading
#   r5      5h reset, minutes from now ("-" = no running window; negative = past)
#   r7      7d reset, minutes from now (default 6 days; "-" = none)
#   lexp    loginExpiresAt, minutes from now (default 30 days; "-" = none)
cat >"$T/bin/cswap" <<'FAKE'
#!/bin/bash
iso() { date -u -r "$1" +%Y-%m-%dT%H:%M:%S.123456+00:00; }
case "$1" in
  status) echo "Status: Account-$FAKE_ACT (x@y [org])"
          [ -n "${FAKE_FOREIGN:-}" ] && echo "  live credential belongs to another account — a switch repairs it";;
  switch) echo "$2" >>"$FAKE_DIR/switched"; echo "Switched to Account-$2";;
  list)
    now=$(date -u +%s)
    printf '{"schemaVersion":1,"activeAccountNumber":%s,"accounts":[' "$FAKE_ACT"
    first=1
    for a in $FAKE_ACCTS; do
      IFS=: read -r s u5 r5 u7 st r7 lexp <<<"$a"
      r7=${r7:-8640}; lexp=${lexp:-43200}
      [ $first = 1 ] || printf ','; first=0
      act=false; [ "$s" = "$FAKE_ACT" ] && act=true
      if [ "$u5" = null ]; then fh=null
      elif [ "$r5" = - ]; then fh="{\"pct\":$u5}"
      else fh="{\"pct\":$u5,\"resetsAt\":\"$(iso $(( now + r5 * 60 )))\"}"; fi
      if [ "$u7" = null ]; then sd=null
      elif [ "$r7" = - ]; then sd="{\"pct\":$u7}"
      else sd="{\"pct\":$u7,\"resetsAt\":\"$(iso $(( now + r7 * 60 )))\"}"; fi
      le=null; [ "$lexp" != - ] && le="\"$(date -u -r $(( now + lexp * 60 )) +%Y-%m-%dT%H:%M:%SZ)\""
      printf '{"number":%s,"organizationUuid":"acc%sacc0000-aaaa","usageStatus":"%s","active":%s,"usage":{"fiveHour":%s,"sevenDay":%s},"usageAgeSeconds":60,"loginExpiresAt":%s}' \
        "$s" "$s" "$st" "$act" "$fh" "$sd" "$le"
    done
    echo ']}';;
  *) exit 1;;
esac
FAKE
chmod +x "$T/bin/cswap"

n=0; pass=0; fail=0
NOW=$(date +%s)
# t NAME DECISION_REGEX ACTIVE ACCOUNTS [CONF] [LAST_SWITCH_RECORD] [OUTPUT_REGEX]
# Prefix BURN=<%/h> to inject the active burn (BURN_OVERRIDE); without it,
# Pacer is unreachable and the burn is the assumed 40 %/h (bar 14 points).
# API=<url> points the script at a Pacer stand-in instead.
t() {
  local name=$1 want=$2 act=$3 accts=$4 conf=${5:-} last=${6:-} also=${7:-}
  local d out line ok=1
  # ONLY=<name prefix> runs just the scenarios whose name starts with it.
  [ -n "${ONLY:-}" ] && [[ $name != "$ONLY"* ]] && return
  n=$(( n + 1 )); d=$T/c$n; mkdir -p "$d/state"
  # The cap tests below assert a 90% ceiling; AUTO=1 leaves WEEK_MAX at its
  # default (auto) for the weekly-burn tests.
  # NO5_TRUST=0 unless NO5T is set: most scenarios describe an account already
  # known to have no 5h window. NO5SEED="<id> <first> <last> …" seeds the
  # on-disk record; NO5RAW writes it verbatim (printf %b).
  { [ -n "${AUTO:-}" ] || echo 'WEEK_MAX=90'; echo "NO5_TRUST=${NO5T:-0}"; printf '%s\n' "$conf"; } >"$d/conf"
  [ -n "$last" ] && printf '%s\n' "$last" >"$d/state/last_switch"
  [ -n "${NO5SEED:-}" ] && printf '%s %s %s\n' $NO5SEED >"$d/state/no5.since"
  [ -n "${NO5RAW:-}" ] && printf '%b' "$NO5RAW" >"$d/state/no5.since"
  # PAUSED="<slot>:<window>[:cap[:margin[:minutes old]]]" writes a session's
  # pause record, as `pacer gate` does, on that slot's account.
  local pace=$PACE_DIR
  if [ -n "${PAUSED:-}" ]; then
    local ps pw pc pm pa
    IFS=: read -r ps pw pc pm pa <<<"$PAUSED"
    pace=$d/pace; mkdir -p "$pace"
    [[ ${pc:-safe} =~ ^[0-9]+$ ]] || pc="\"${pc:-safe}\""
    printf '{"status":"paused","cap":%s,"margin":%s,"tripAccount":"acc%sacc0000-aaaa","tripWindow":"%s","updatedAt":"%s"}\n' \
      "$pc" "${pm:-0}" "$ps" "$pw" "$(date -u -r $(( NOW - ${pa:-0} * 60 )) +%Y-%m-%dT%H:%M:%SZ)" >"$pace/state-session-test.json"
  fi
  out=$(PACE_DIR=$pace PATH="$T/bin:$PATH" FAKE_DIR=$T FAKE_ACT=$act FAKE_ACCTS=$accts FAKE_FOREIGN=${FOREIGN:-} \
        ROTATE_CONF=$d/conf ROTATE_STATE=$d/state PACER_API=${API:-http://127.0.0.1:1} \
        BURN_OVERRIDE=${BURN:-} BURN7_OVERRIDE=${BURN7:-} "$ROT" dry 2>&1)
  line=$(printf '%s\n' "$out" | grep -E '^[0-9:]{8} (WOULD SWITCH|HOLD|no switch:|WARN)' | tail -1)
  printf '%s\n' "$line" | grep -qE -- "$want" || ok=0
  if [ -n "$also" ]; then printf '%s\n' "$out" | grep -qE -- "$also" || ok=0; fi
  if [ $ok = 1 ]; then
    pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "$name" "$(printf '%s' "$line" | cut -c10-170)"
  else
    fail=$(( fail + 1 )); printf 'FAIL  %-42s want /%s/%s\n' "$name" "$want" "${also:+ and /$also/}"
    printf '%s\n' "$out" | sed 's/^/        | /'
  fi
}

for f in "$ROT" "$0"; do
  if /opt/homebrew/bin/bash -n "$f"; then pass=$(( pass + 1 )); printf 'PASS  %-42s\n' "bash -n $(basename "$f")"
  else fail=$(( fail + 1 )); printf 'FAIL  %-42s\n' "bash -n $(basename "$f")"; fi
done

# Tonight's other two accounts: 5h room, spent weeks.
SPENT="2:0:-:99:ok 4:0:-:100:ok"

# --- the scenarios the owner asked for -------------------------------------------
BURN=45 t "1 tonight at 45%/h: HOLD (room 8 < 15)" '^[0-9:]{8} HOLD 1 at 94%.*15\+ points of room \(20 min at 45%/h, override\).*3: 85% room 8, resets (2h59m|3h00m), 7d 77% \[room < 15\]' \
  1 "1:94:26:63:ok 3:85:180:77:ok $SPENT"
BURN=45 t "1b 3 at 70 (room 23 >= 15): switch" 'WOULD SWITCH → 3 .*\[limit: 1 at 94%.*3 at 70% \(room 23 ≥ 15 for 20 min at 45%/h' \
  1 "1:94:26:63:ok 3:70:180:77:ok $SPENT"
BURN=12 t "1c low burn, floor 6 pts: bridge to 3 at 85" 'WOULD SWITCH → 3 .*\[bridge: 1 at 94%.*\(room 8 ≥ 6 ' \
  1 "1:94:26:63:ok 3:85:180:77:ok $SPENT"
BURN=45 t "2 tonight, 3 at 89 (room 4): HOLD" '^[0-9:]{8} HOLD 1 at 94%.*3: 89% room 4, resets (2h59m|3h00m), 7d 77% \[room < 15\]' \
  1 "1:94:26:63:ok 3:89:180:77:ok $SPENT"
t "U1 burn unknown = 40%/h: room 13 < 14 HOLD" '^[0-9:]{8} HOLD 1 .*\(20 min at 40%/h, assumed\).*\[room < 14\]' \
  1 "1:94:26:63:ok 3:80:180:77:ok $SPENT"
t "U2 burn unknown: room 14 bridges" 'WOULD SWITCH → 3 .*\[bridge:.*\(room 14 ≥ 14 for 20 min at 40%/h' \
  1 "1:94:26:63:ok 3:79:180:77:ok $SPENT"
t "3 1 has reset, 3 at 95: back to 1" 'WOULD SWITCH → 1 .*\[limit: 3 at 95%.*1 at 0% \(room 93 ≥ 14 .*, idle\)' \
  3 "1:94:-5:63:ok 3:95:150:80:ok $SPENT"
t "4 expiring: 1 at 70 resets 25m" 'WOULD SWITCH → 1 .*\[expiring: 1 has 23 points' \
  3 "1:70:25:40:ok 3:30:240:77:ok $SPENT"
t "5 expiring, 1 at 88 (room 5): no" '^[0-9:]{8} no switch: 3 at 30%' \
  3 "1:88:25:40:ok 3:30:240:77:ok $SPENT"
BURN=2 t "5e expiring, 42 pts in 44m at 2%/h: unspendable, no" '^[0-9:]{8} no switch: 3 at 30%.*best target 1 at 51%' \
  3 "1:51:44:40:ok 3:30:240:77:ok $SPENT"
BURN=30 t "5f expiring, 42 pts in 44m at 30%/h: go" 'WOULD SWITCH → 1 .*\[expiring: 1 has 42 points' \
  3 "1:51:44:40:ok 3:30:240:77:ok $SPENT"
BURN=12 t "5b expiring floor: room 7 < 8 pts: no" '^[0-9:]{8} no switch: 3 at 30%.*best target 1 at 86% \(room 7' \
  3 "1:86:25:40:ok 3:30:240:77:ok $SPENT"
BURN=60 t "5c expiring burn bar: room 18 < 20: no" '^[0-9:]{8} no switch: 3 at 30%.*best target none' \
  3 "1:75:25:40:ok 3:30:240:77:ok $SPENT"
BURN=60 t "5d expiring burn bar: room 23 >= 20: go" 'WOULD SWITCH → 1 .*\[expiring: 1 has 23 points' \
  3 "1:70:25:40:ok 3:30:240:77:ok $SPENT"
t "6 active expires first: no" "^[0-9:]{8} no switch: 3 at 30%.*3's own 63 points" \
  3 "1:70:30:40:ok 3:30:20:77:ok $SPENT"
t "6b own room expiring blocks stagger" "^[0-9:]{8} no switch: 3 at 30%.*3's own 63 points" \
  3 "1:94:-5:99:ok 2:0:-:10:ok 3:30:20:77:ok 4:0:-:100:ok"
t "6c own room small: stagger runs" 'WOULD SWITCH → 2 .*\[stagger: 2 is idle' \
  3 "1:94:-5:99:ok 2:0:-:10:ok 3:88:20:77:ok 4:0:-:100:ok"
t "7 ranking: 3 (resets 30m) over idle 2" 'WOULD SWITCH → 3 .*\[limit: 1 at 95%.*3 at 60% \(room 33 ≥ 14 .*, resets 0h' \
  1 "1:95:26:63:ok 2:0:-:10:ok 3:60:30:50:ok 4:0:-:100:ok"
t "7b ranking is not slot order" 'WOULD SWITCH → 2 .*\[limit:.*2 at 60%' \
  1 "1:95:26:63:ok 2:60:30:50:ok 3:0:-:10:ok 4:0:-:100:ok"
t "7c tie on 5h reset: sooner 7d reset" 'WOULD SWITCH → 3 ' \
  1 "1:95:26:63:ok 2:50:60:20:ok:3000 3:50:60:20:ok:600 4:0:-:100:ok"
t "7d tie on both resets: most room" 'WOULD SWITCH → 2 ' \
  1 "1:95:26:63:ok 2:40:60:20:ok:600 3:50:60:20:ok:600 4:0:-:100:ok"
t "8 stagger: idle 3 (7d resets 6h) over 2" 'WOULD SWITCH → 3 .*\[stagger: 3 is idle \(7d 50%, 7d resets in (5h59m|6h00m)\), 1 has (99|100)m left' \
  1 "1:40:100:30:ok 2:0:-:20:ok:2880 3:0:-:50:ok:360 4:0:-:100:ok"
t "9 weekly cap blocks 3 at 0/92" '^[0-9:]{8} HOLD 1 at 95%.*3: 0% room 93, idle, 7d 92% \[7d cap 90%' \
  1 "1:95:26:63:ok 3:0:-:92:ok $SPENT"

# --- the old behaviour, kept --------------------------------------------------
t "9b stagger skips 3 at 7d 89 (1 point of weekly room): picks 2" 'WOULD SWITCH → 2 .*\[stagger: 2 is idle' \
  1 "1:40:100:30:ok 2:0:-:0:ok:8640 3:0:-:89:ok:4320 4:0:-:100:ok"
t "9c 7-day avoids a target stagger would leave: picks idle 2" 'WOULD SWITCH → 2 .*\[7-day: 3 at 90%' \
  3 "1:12:144:87:ok:7200 2:0:-:0:ok:8640 3:4:297:90:ok:4320 4:0:-:100:ok"
# An idle account under its weekly cap by less than STAGGER of weekly burn is
# not started by a stagger: 2.3 %/h x 150 min = 6 points > 2 of room.
AUTO=1 BURN7=2.3 t "9e stagger skips idle 1 with 2 weekly points (bar 6)" '^[0-9:]{8} no switch: 2 at 40%' \
  2 "1:0:-:88:ok:6600 2:40:149:36:ok:9300 3:13:100:97:ok:3900 4:0:-:100:ok" 'WEEK_MAX_1=90'
AUTO=1 BURN7=0.3 t "9f stagger takes idle 1 when 2 points last 150 min" 'WOULD SWITCH → 1 .*\[stagger: 1 is idle' \
  2 "1:0:-:88:ok:6600 2:40:149:36:ok:9300 3:13:100:97:ok:3900 4:0:-:100:ok" 'WEEK_MAX_1=90'
# Expiring 5h room is only worth a switch if the week can pay for it until the
# reset: 2 weekly points at 2.5 %/h last 48 min, but 44 min of burn needs 2
# and the bar is strict (2026-10-22 22:25Z: 66 points of 5h room on an
# account 2 points under its weekly limit).
AUTO=1 BURN=20 BURN7=2.5 t "9g expiring skips 5h room the week cannot pay for" '^[0-9:]{8} no switch: 4 at 15%' \
  4 "1:0:-:90:ok 2:31:44:95:ok:7680 3:0:-:97:ok:2300 4:15:214:6:ok:9720" 'WEEK_MAX_1=90'
AUTO=1 BURN=20 BURN7=2.5 t "9h expiring takes it when the week has room" 'WOULD SWITCH → 2 .*\[expiring: 2 has' \
  4 "1:0:-:90:ok 2:31:44:90:ok:7680 3:0:-:97:ok:2300 4:15:214:6:ok:9720" 'WEEK_MAX_1=90'
# A window that resets before the burn could fill it rides out its reset
# instead of switching away a minute early: 96% + 24%/h x (1 + 5) min < 100.
BURN=24 t "L1 at the switch point, resets in 1m: rides it out" '^[0-9:]{8} no switch: 1 at 96% rides out its reset' \
  1 "1:96:1:30:ok 2:0:-:20:ok 3:0:-:100:ok 4:0:-:100:ok"
BURN=24 t "L2 at the switch point, resets in 30m: switches" 'WOULD SWITCH → 2 .*\[limit: 1 at 96%' \
  1 "1:96:30:30:ok 2:0:-:20:ok 3:0:-:100:ok 4:0:-:100:ok"
t "9d limit keeps a target expiring within 45m (stagger yields there)" 'WOULD SWITCH → 3 .*\[limit: 1 at 95%' \
  1 "1:95:200:30:ok 2:0:-:10:ok:8640 3:50:30:20:ok:600 4:0:-:100:ok"
t "10a no 5h reading, 7d present: no 5h limit, so full room" 'WOULD SWITCH → 2 .*\[limit: 1 at 95%' \
  1 "1:95:26:63:ok 2:null:-:10:ok 3:0:-:99:ok 4:0:-:100:ok" "" "" \
  ' 2: 5h none 7d 10%'
t "10a' missing 7d reading is not room" '^[0-9:]{8} HOLD 1 .*2: 0% room 93, idle, 7d -% \[no reading\]' \
  1 "1:95:26:63:ok 2:0:-:null:ok 3:0:-:99:ok 4:0:-:100:ok"
t "10b relogin_required is not a target" '^[0-9:]{8} HOLD 1 .*\[relogin_required\]' \
  1 "1:95:26:63:ok 2:0:-:10:relogin_required 3:0:-:99:ok 4:0:-:100:ok" "" "" \
  'ERROR slot 2 \(acc2acc0\) is relogin_required'
t "10c EXCLUDE" '^[0-9:]{8} HOLD 1 .*2: 0% room 93, idle, 7d 10% \[excluded\]' \
  1 "1:95:26:63:ok 2:0:-:10:ok 3:0:-:99:ok 4:0:-:100:ok" 'EXCLUDE="2"'
t "10d WEEK_MAX_2=50 blocks 2 at 7d 60" '^[0-9:]{8} HOLD 1 .*\[7d cap 50%' \
  1 "1:95:26:63:ok 2:0:-:60:ok 3:0:-:99:ok 4:0:-:100:ok" 'WEEK_MAX_2=50'
t "10d' WEEK_MAX_2=70 admits it" 'WOULD SWITCH → 2 .*\[limit:' \
  1 "1:95:26:63:ok 2:0:-:60:ok 3:0:-:99:ok 4:0:-:100:ok" 'WEEK_MAX_2=70'
t "10d'' WEEK_MAX_1=60 moves the active" 'WOULD SWITCH → 2 .*\[7-day: 1 at 63%' \
  1 "1:30:200:63:ok 2:0:-:10:ok 3:0:-:99:ok 4:0:-:100:ok" 'WEEK_MAX_1=60'
# A held-back cap is released for the last WEEK_RELEASE_<slot> hours before the
# slot's 7d reset, so the room it held is spent, not lost at the reset.
AUTO=1 t "10d''' WEEK_MAX_1=90, release 12 h, reset in 33 h: cap holds" 'WOULD SWITCH → 2 .*\[7-day: 1 at 92%' \
  1 "1:null:-:92:ok:2000 2:null:-:10:ok" 'WEEK_MAX_1=90 WEEK_RELEASE_1=12' "" \
  ' 1: 5h none 7d 92% \(lim 90\)'
AUTO=1 t "10d'''' same, reset in 10 h: the cap lifts to the normal limit" '^[0-9:]{8} no switch:' \
  1 "1:null:-:92:ok:600 2:null:-:10:ok" 'WEEK_MAX_1=90 WEEK_RELEASE_1=12' "" \
  ' 1: 5h none 7d 92% \(lim 97\)'
AUTO=1 t "10d''''' a bad WEEK_RELEASE_1 is ignored with a WARN" 'WOULD SWITCH → 2 .*\[7-day: 1 at 92%' \
  1 "1:null:-:92:ok:600 2:null:-:10:ok" 'WEEK_MAX_1=90 WEEK_RELEASE_1=soon' "" \
  'WARN rotate.conf: ignoring WEEK_RELEASE_1=soon'
t "10e reserve when nothing else has room" 'WOULD SWITCH → 3 .*\[reserve: 1 at 95%' \
  1 "1:95:26:63:ok 3:0:-:92:ok $SPENT" 'RESERVE_SLOT=3'
t "10f reserve past its cap: ERROR + HOLD" '^[0-9:]{8} HOLD 3 at 95%' \
  3 "1:94:26:63:ok 3:95:100:97:ok $SPENT" 'RESERVE_SLOT=3' "" \
  'ERROR reserve 3 at 5h 95%, 7d 97% \(caps 99% / 97%\)'
# --- the reserve as a bridge only (owner, 2026-12-09: a Team seat kept for other work) ---
RS="2:0:-:99:ok 4:0:-:100:ok"
t "R1 the reserve is never a normal target, even with the most room" 'WOULD SWITCH → 4 .*\[limit: 1 at 95%' \
  1 "1:95:26:63:ok 3:0:-:20:ok 4:30:200:50:ok 2:0:-:99:ok" 'RESERVE_SLOT=3'
t "R1' nothing else has room: the reserve bridges" 'WOULD SWITCH → 3 .*\[reserve: 1 at 95% \(7d 63%\)' \
  1 "1:95:26:63:ok 3:0:-:20:ok $RS" 'RESERVE_SLOT=3'
t "R2 a 7d limit with no 5h window also bridges" 'WOULD SWITCH → 3 .*\[reserve: 1 at 0% \(7d 91%\)' \
  1 "1:null:-:91:ok 3:0:-:20:ok $RS" 'RESERVE_SLOT=3'
t "R3 off the reserve as soon as a normal account has room" 'WOULD SWITCH → 4 .*\[off the reserve: 4 at 10%' \
  3 "3:30:200:40:ok 1:95:26:63:ok 4:10:250:40:ok 2:0:-:99:ok" 'RESERVE_SLOT=3'
t "R4 the reserve's 5h cap: 40 of 50 is too little room" '^[0-9:]{8} HOLD 1 at 95%' \
  1 "1:95:26:63:ok 3:40:200:20:ok $RS" $'RESERVE_SLOT=3\nRESERVE_5H_MAX=50' "" \
  '3: 5h 40% .*reserve to 5h 50 7d 97'
t "R4' the reserve's 5h cap: 30 of 50 bridges" 'WOULD SWITCH → 3 .*\[reserve: 1 at 95%.*3 at 30% of 50' \
  1 "1:95:26:63:ok 3:30:200:20:ok $RS" $'RESERVE_SLOT=3\nRESERVE_5H_MAX=50'
t "R5 on the reserve past its 5h cap, nowhere to go: ERROR" '^[0-9:]{8} no switch: 3 at 52%' \
  3 "3:52:200:20:ok 1:95:26:63:ok $RS" $'RESERVE_SLOT=3\nRESERVE_5H_MAX=50' "" \
  'ERROR reserve 3 at 5h 52%, 7d 20% \(caps 50% / 97%\)'
t "R6 the reserve's weekly cap: 60 of 50 is not a bridge" '^[0-9:]{8} HOLD 1 at 95%' \
  1 "1:95:26:63:ok 3:0:-:60:ok $RS" $'RESERVE_SLOT=3\nRESERVE_WEEK_MAX=50'
# --- spend first (owner, 2026-12-09: use up the Team seat's week before its reset) ---
QS="2:0:-:99:ok 4:0:-:100:ok"
QC="PREFER_SLOT=5
PREFER_UNTIL=$(( NOW + 86400 ))"
t "Q1 spend first: the slot with room takes the login" 'WOULD SWITCH → 5 .*\[spend first: 5 at 0%, 7d 40%, until ' \
  1 "1:null:-:20:ok 5:0:-:40:ok $QS" "$QC" "" ' 5: 5h 0% .*spend first until '
t "Q2 spend first ends at PREFER_UNTIL" '^[0-9:]{8} no switch: 1 at 0%' \
  1 "1:null:-:20:ok 5:0:-:40:ok $QS" "PREFER_SLOT=5
PREFER_UNTIL=$(( NOW - 60 ))"
t "Q3 spend first needs room on the slot" '^[0-9:]{8} no switch: 1 at 0%' \
  1 "1:null:-:20:ok 5:95:100:40:ok $QS" "$QC"
t "Q4 on the spend-first slot, no stagger to an idle account" '^[0-9:]{8} no switch: 5 at 50%' \
  5 "5:50:100:40:ok 1:0:-:20:ok $QS" "$QC"
t "Q4' without spend first, the same is a stagger" 'WOULD SWITCH → 1 .*\[stagger: 1 is idle' \
  5 "5:50:100:40:ok 1:0:-:20:ok $QS"
t "Q5 on the spend-first slot at its 5h limit: limit switch off it" 'WOULD SWITCH → 1 .*\[limit: 5 at 96%' \
  5 "5:96:100:40:ok 1:0:-:20:ok $QS" "$QC"
t "Q6 spend first waits for the slot's window to reset after leaving it" '^[0-9:]{8} no switch: 1 at 0%' \
  1 "1:null:-:20:ok 5:96:100:40:ok $QS" "$QC" "$(( NOW - 120 )) 5 - 96 1"
t "Q7 spend first outranks being the reserve while it lasts" 'WOULD SWITCH → 5 .*\[spend first: 5 at 0%' \
  1 "1:null:-:20:ok 5:0:-:40:ok $QS" "$QC
RESERVE_SLOT=5
RESERVE_5H_MAX=50
RESERVE_WEEK_MAX=50"
t "Q7' once it ends, the same slot is the reserve again" '^[0-9:]{8} no switch: 1 at 0%' \
  1 "1:null:-:20:ok 5:0:-:40:ok $QS" "PREFER_SLOT=5
PREFER_UNTIL=$(( NOW - 60 ))
RESERVE_SLOT=5
RESERVE_5H_MAX=50
RESERVE_WEEK_MAX=50" "" ' 5: 5h 0% .*reserve to 5h 50 7d 50'
t "Q8 on the spend-first slot that is also the reserve: no off-the-reserve" '^[0-9:]{8} no switch: 5 at 30%' \
  5 "5:30:200:40:ok 1:0:-:20:ok $QS" "$QC
RESERVE_SLOT=5"
# --- earliest weekly reset first (WEEK_EDF; owner, 2026-12-11) ---
WS="2:0:-:99:ok 4:0:-:100:ok"
t "EDF1 earliest reset: move to the week that resets first" 'WOULD SWITCH → 3 .*\[earliest reset: 3.s week resets in 1d00h \(7d 40%\)' \
  1 "1:null:-:50:ok:8640 3:null:-:40:ok:1440 $WS" 'WEEK_EDF=1'
t "EDF1' without WEEK_EDF: stays" '^[0-9:]{8} no switch: 1 at 0%' \
  1 "1:null:-:50:ok:8640 3:null:-:40:ok:1440 $WS"
AUTO=1 BURN7=1 t "EDF7 no early move onto a sliver of a week" '^[0-9:]{8} no switch: 2 at 0%' \
  2 "2:null:-:52:ok:8040 1:null:-:95:ok:5460" 'WEEK_EDF=1'
AUTO=1 BURN7=1 t "EDF8 past a sliver to the next soonest with room" 'WOULD SWITCH → 3 .*\[earliest reset: 3' \
  2 "2:null:-:52:ok:8040 1:null:-:95:ok:5460 3:null:-:20:ok:6900" 'WEEK_EDF=1'
t "EDF2 a reset under EDF_MARGIN sooner is no reason to move" '^[0-9:]{8} no switch: 1 at 0%' \
  1 "1:null:-:50:ok:1500 3:null:-:40:ok:1470 $WS" 'WEEK_EDF=1'
t "EDF3 no stagger onto an account that resets later" '^[0-9:]{8} no switch: 6 at 50%' \
  6 "6:50:100:40:ok:1440 1:null:-:20:ok:8640 $WS" 'WEEK_EDF=1'
t "EDF4 at a 7d limit EDF picks the soonest weekly reset" 'WOULD SWITCH → 3 .*\[7-day: 1 at 91%' \
  1 "1:null:-:91:ok:8640 6:30:30:20:ok:8000 3:null:-:40:ok:1440 $WS" 'WEEK_EDF=1'
t "EDF4' the same without EDF picks the running 5h window" 'WOULD SWITCH → 6 .*\[7-day: 1 at 91%' \
  1 "1:null:-:91:ok:8640 6:30:30:20:ok:8000 3:null:-:40:ok:1440 $WS"
t "EDF5 a reserve with zero caps never bridges" '^[0-9:]{8} HOLD 1 ' \
  1 "1:null:-:91:ok 5:0:-:0:ok $WS" $'RESERVE_SLOT=5\nRESERVE_5H_MAX=0\nRESERVE_WEEK_MAX=0'
t "EDF6 on a zero-cap reserve: off it as soon as another has room" 'WOULD SWITCH → 1 .*\[off the reserve' \
  5 "5:10:200:10:ok 1:null:-:20:ok $WS" $'RESERVE_SLOT=5\nRESERVE_5H_MAX=0\nRESERVE_WEEK_MAX=0\nWEEK_EDF=1'
# --- NEVER: a slot that is never the active login (owner, 2026-12-11: the Team seat) ---
NS="2:0:-:99:ok 4:0:-:100:ok"
t "N1 a NEVER slot with room is not a target: HOLD" '^[0-9:]{8} HOLD 1 at 0%' \
  1 "1:null:-:91:ok 5:0:-:0:ok $NS" 'NEVER=5' "" '5: 0% room 93, idle, 7d 0% \[never: not for Claude Code\]'
t "N2 on a NEVER slot: off it as soon as another has room" 'WOULD SWITCH → 1 .*\[off a NEVER slot: 1' \
  5 "5:10:200:10:ok 1:null:-:20:ok $NS" 'NEVER=5' "" ' 5: 5h 10% .*; never\)'
t "N3 a NEVER slot named as the reserve never bridges" '^[0-9:]{8} HOLD 1 at 0%' \
  1 "1:null:-:91:ok 5:0:-:0:ok $NS" $'NEVER=5\nRESERVE_SLOT=5'
t "N4 a NEVER slot named spend-first is ignored" '^[0-9:]{8} no switch: 1 at 0%' \
  1 "1:null:-:20:ok 5:0:-:0:ok $NS" "NEVER=5
PREFER_SLOT=5
PREFER_UNTIL=$(( NOW + 86400 ))"
FOREIGN=1 t "N5 repair never switches onto a NEVER slot: hold" \
  '^[0-9:]{8} WARN the live credential is not active account 1.s' \
  1 "1:null:-:79:ok 5:0:-:0:ok 4:null:-:0:ok" 'NEVER=5' "$(( NOW - 3600 )) 1 - - 5"
# --- a login about to end is not a target, and the Mac leaves it (LOGIN_LEAD) ---
LS="2:0:-:99:ok 4:0:-:100:ok"
t "RO1 weekly spent, 5h near its point and resetting: HOLD" '^[0-9:]{8} HOLD 1 ' 1 "1:92:5:100:ok 3:0:-:99:ok 4:0:-:100:ok"
t "RO2 the same with a target: the 7-day switch" 'WOULD SWITCH → 3 .*\[7-day: 1 at 100%' 1 "1:92:5:100:ok 3:0:-:10:ok 4:0:-:100:ok"
t "RO3 weekly fine, 5h near its point and resetting: rides out" 'no switch: 1 at 92% rides out its reset' 1 "1:92:5:40:ok 3:0:-:10:ok 4:0:-:100:ok"
t "LG1 a target whose login ends within LOGIN_LEAD is passed over: HOLD" '^[0-9:]{8} HOLD 1 ' \
  1 "1:null:-:91:ok 3:null:-:0:ok:8640:30 $LS" "" "" '3: 0% room 93, idle, 7d 0% \[login ends in 0h(29|30)m\]'
t "LG2 on an account whose login ends within LOGIN_LEAD: off it" 'WOULD SWITCH → 1 .*\[off an ending login: 3.s login ends in 0h(29|30)m' \
  3 "3:null:-:10:ok:8640:30 1:null:-:0:ok $LS"
t "LG5 the warning says how to renew, and that an ended login has ended" '^[0-9:]{8} no switch: 3 at 0%' \
  3 "3:null:-:10:ok:8640:-34 $LS" "" "" '^[0-9:]{8} ERROR login for slot 3 \(acc3acc0\) has ended: the owner renews it with .cswap login 3. in a terminal window'
t "LG3 a login ending in 2 h is still fine" '^[0-9:]{8} no switch: 3 at 0%' \
  3 "3:null:-:10:ok:8640:120 1:null:-:0:ok $LS"
t "LG4 an already-ended login is not a target either" '^[0-9:]{8} HOLD 1 ' \
  1 "1:null:-:91:ok 3:null:-:0:ok:8640:-10 $LS" "" "" '3: 0% room 93, idle, 7d 0% \[login ended\]'
t "10g 7-day rule" 'WOULD SWITCH → 2 .*\[7-day: 1 at 91% on its 7d' \
  1 "1:30:200:91:ok 2:50:120:10:ok 3:0:-:99:ok 4:0:-:100:ok"
t "10h a passed 7d reset counts as 0%" 'WOULD SWITCH → 2 .*\[limit:' \
  1 "1:95:26:63:ok 2:0:-:99:ok:-5 3:0:-:99:ok 4:0:-:100:ok"
t "10i no active reading at all (5h and 7d): WARN, hold" '^[0-9:]{8} WARN no reading for the active account 1' \
  1 "1:null:-:null:ok 2:0:-:10:ok"
# Ultra (ex-Max 20x) accounts have no 5h window since 2026-10-30: the API sends
# no five_hour at all. Decide on the 7d alone; keep the 5h path for any that report one.
t "10i' active with no 5h limit, 7d past its cap: 7-day switch" 'WOULD SWITCH → 2 .*\[7-day: 1 at 91% on its 7d' \
  1 "1:null:-:91:ok 2:null:-:10:ok 3:null:-:99:ok 4:null:-:100:ok" 'WEEK_MAX_1=90'
t "10i'' active with no 5h limit, 7d under its cap: no switch" '^[0-9:]{8} no switch: 1 at 0%' \
  1 "1:null:-:89:ok 2:null:-:10:ok 3:null:-:99:ok 4:null:-:100:ok" 'WEEK_MAX_1=90' "" \
  ' 1: 5h none 7d 89%'
t "10m a 5h account at its limit moves onto one with no 5h limit" 'WOULD SWITCH → 2 .*\[limit: 1 at 97%' \
  1 "1:97:100:40:ok 2:null:-:67:ok 3:null:-:99:ok 4:null:-:100:ok" 'EARLY=0'
t "10m' no 5h limit anywhere: no stagger, no expiring, no limit" '^[0-9:]{8} no switch: 1 at 0%' \
  1 "1:null:-:40:ok 2:null:-:10:ok 3:null:-:0:ok 4:null:-:14:ok"
t "10m'' a stale 5h reading with a passed reset is not shown as a live window" '^[0-9:]{8} no switch:' \
  1 "1:null:-:40:ok 2:93:-5:10:ok" "" "" \
  ' 2: 5h 0% \(sw [0-9]+\) left -'
# "No 5h window" is trusted only once it has lasted NO5_TRUST (default 15 min):
# a read that merely drops a 5h-spent account's five_hour must not make it a target.
NO5T=900 t "10n a no-5h target seen just now is not a target" '^[0-9:]{8} HOLD 1 at 97%' \
  1 "1:97:100:40:ok 3:null:-:67:ok $SPENT" 'EARLY=0' "" ' 3: 5h -% .* 7d 67%'
NO5T=900 NO5SEED="acc3acc0 $(( NOW - 1200 )) $(( NOW - 60 ))" t "10n' the same, no 5h for 20 min: a target" 'WOULD SWITCH → 3 .*\[limit: 1 at 97%' \
  1 "1:97:100:40:ok 3:null:-:67:ok $SPENT" 'EARLY=0' "" ' 3: 5h none 7d 67%'
NO5T=900 t "10n'' an active account seen with no 5h just now: hold, say why" \
  '^[0-9:]{8} WARN no 5h window reported for the active account 1 yet; holding until that has lasted 15 min' \
  1 "1:null:-:40:ok 2:0:-:10:ok"
NO5T=900 NO5SEED="acc1acc0 $(( NOW - 1200 )) $(( NOW - 60 ))" t "10n''' the active one with no 5h for 20 min: judged on 7d" '^[0-9:]{8} no switch: 1 at 0%' \
  1 "1:null:-:40:ok 2:0:-:10:ok" "" "" ' 1: 5h none 7d 40%'
# The run must be unbroken: a record last seen 20 min ago (a stopped controller,
# a cswap outage) is dropped, so the 5h-spent target of 10n stays untrusted.
NO5T=900 NO5SEED="acc3acc0 $(( NOW - 7200 )) $(( NOW - 1200 ))" t "10n'''' a stale record starts the run again: not a target" '^[0-9:]{8} HOLD 1 at 97%' \
  1 "1:97:100:40:ok 3:null:-:67:ok $SPENT" 'EARLY=0' "" ' 3: 5h -% .* 7d 67%'
NO5T=900 NO5RAW="garbage\nacc3acc0 notanumber $NOW\nacc3acc0 $(( NOW - 1200 )) $NOW extra\n\n" t "10n''''' a corrupt record is ignored: not a target" '^[0-9:]{8} HOLD 1 at 97%' \
  1 "1:97:100:40:ok 3:null:-:67:ok $SPENT" 'EARLY=0'
NO5T=900 NO5RAW="acc3acc0 $(( NOW - 1200 ))\n" t "10n'''''' the old two-field record is ignored" '^[0-9:]{8} HOLD 1 at 97%' \
  1 "1:97:100:40:ok 3:null:-:67:ok $SPENT" 'EARLY=0'
# A stale ~/.claude.json writer (a Claude desktop-app session starting) can move
# cswap's marker to another account while the live credential stays put; cswap
# then says "live credential belongs to another account". Repair, don't adopt.
# The last-switch record says the controller was on 2; the marker says 1 (79%).
FOREIGN=1 t "10p marker moved under a live credential: repair, decide on 2" '^[0-9:]{8} no switch: 2 at 0%' \
  1 "1:null:-:79:ok 2:null:-:40:ok 4:null:-:0:ok" "" "$(( NOW - 3600 )) 1 - - 2" \
  'WOULD REPAIR → 2: the marker says 1, but the live credential is not its'
FOREIGN=1 t "10p' the same with no record of the account it was on: hold" \
  '^[0-9:]{8} WARN the live credential is not active account 1.s and the account it belongs to is unknown; holding' \
  1 "1:null:-:79:ok 2:null:-:40:ok 4:null:-:0:ok"
FOREIGN=1 t "10p'' marker already on the recorded account, credential moved: hold" \
  '^[0-9:]{8} WARN the live credential is not active account 2.s' \
  2 "1:null:-:79:ok 2:null:-:40:ok 4:null:-:0:ok" "" "$(( NOW - 3600 )) 1 - - 2"
t "10p''' no foreign credential: the marker stands" '^[0-9:]{8} no switch: 1 at 0%' \
  1 "1:null:-:79:ok 2:null:-:40:ok 4:null:-:0:ok" "" "$(( NOW - 3600 )) 1 - - 2"
# A leading zero in a config number is decimal, not octal ("value too great for base").
AUTO=1 t "10o WEEK_RELEASE_1=08 / WEEK_MAX_1=09: read as 8 and 9" 'WOULD SWITCH → 2 .*\[7-day: 1 at 92%' \
  1 "1:null:-:92:ok:2000 2:null:-:10:ok" 'WEEK_MAX_1=09 WEEK_RELEASE_1=08' "" ' 1: 5h none 7d 92% \(lim 9\)'
AUTO=1 t "10o' WEEK_RELEASE_1=08 lifts the cap inside 8 h of the reset" '^[0-9:]{8} no switch: 1 at 0%' \
  1 "1:null:-:92:ok:420 2:null:-:10:ok" 'WEEK_MAX_1=90 WEEK_RELEASE_1=08'
t "10j login expiry ERROR (1 day) and WARN (3)" '^[0-9:]{8} no switch:' \
  1 "1:50:200:30:ok 2:0:-:99:ok:8640:600 4:0:-:100:ok:8640:2880" "" "" \
  'ERROR login for slot 2 .*expires in (9h59m|10h00m)'
t "10j' (the WARN line)" '^[0-9:]{8} no switch:' \
  1 "1:50:200:30:ok 2:0:-:99:ok:8640:600 4:0:-:100:ok:8640:2880" "" "" \
  'WARN login for slot 4 .*expires in (1d23h|2d00h)'
t "10k near the limit, no target: early HOLD" '^[0-9:]{8} HOLD 1 at 91% \(switch point 93%' \
  1 "1:91:26:63:ok 3:89:180:77:ok $SPENT"
t "10l nothing to do: no switch" '^[0-9:]{8} no switch: 1 at 50% < switch point 93%.*best target 3 at 20%' \
  1 "1:50:200:30:ok 3:20:250:40:ok $SPENT"

# --- the weekly limit from the weekly burn (WEEK_MAX=auto, the default) ----------
# Burn 5 %/h: safe7 = 100 - 1 = 99, limit 97; a target needs ceil(5*20/60) = 2.
AUTO=1 BURN7=5 t "W1 auto 5%/h: limit 97 in the status line" '^[0-9:]{8} no switch:' \
  1 "1:50:200:88:ok 3:20:250:40:ok $SPENT" "" "" '1: 5h 50% .* 7d 88% \(lim 97\)'
AUTO=1 BURN7=5 t "W2 auto 5%/h: target at 96 blocked (96 >= 97-2)" '^[0-9:]{8} HOLD 1 .*3: 0% room 93, idle, 7d 96% \[7d room 1 <= 2 \(20 min at 5%/h\)\]' \
  1 "1:95:26:63:ok 3:0:-:96:ok $SPENT"
AUTO=1 BURN7=5 t "W2b auto 5%/h: target at 94 allowed" 'WOULD SWITCH → 3 .*\[limit:' \
  1 "1:95:26:63:ok 3:0:-:94:ok $SPENT"
AUTO=1 BURN7=5 t "W3 auto: active at its limit moves (7-day rule)" 'WOULD SWITCH → 2 .*\[7-day: 1 at 97% on its 7d' \
  1 "1:30:200:97:ok 2:50:120:10:ok 4:0:-:100:ok"
AUTO=1 t "W4 auto, no Pacer: limit 99 - EARLY = 97" '^[0-9:]{8} no switch:' \
  1 "1:50:200:90:ok 3:20:250:40:ok $SPENT" "" "" '1: 5h 50% .* 7d 90% \(lim 97\)'
AUTO=1 t "W4b auto, no Pacer: target at 95 (need 1) allowed" 'WOULD SWITCH → 3 .*\[limit:' \
  1 "1:95:26:63:ok 3:0:-:95:ok $SPENT"
AUTO=1 t "W4c auto, no Pacer: target at 96 (96 >= 97-1) blocked" '^[0-9:]{8} HOLD 1 .*7d room 1 <= 1' \
  1 "1:95:26:63:ok 3:0:-:96:ok $SPENT"
# WEEK_MAX_1=90 with a 7d burn: need7 = ceil(9*20/60) = 3 blocks slot 1 at 88
# (90-88 = 2 <= 3); at 1 %/h need7 = 1 and it passes.
AUTO=1 BURN7=9 t "W5 WEEK_MAX_1=90, 9%/h: slot 1 at 88 blocked" '^[0-9:]{8} HOLD 3 .*1: 0% room 93, idle, 7d 88% \[7d room 2 <= 3 \(20 min at 9%/h\)\]' \
  3 "1:0:-:88:ok 3:95:100:50:ok $SPENT" 'WEEK_MAX_1=90'
AUTO=1 BURN7=1 t "W5b WEEK_MAX_1=90, 1%/h: slot 1 at 88 allowed" 'WOULD SWITCH → 1 .*\[limit:' \
  3 "1:0:-:88:ok 3:95:100:50:ok $SPENT" 'WEEK_MAX_1=90'
# --- Pacer's pause is a switch point (2026-12-24) ------------------------------
# The night of 12-23: Pacer held every session at the 7d's 98% (its pause
# holds at the limit it paused at), the weekly limit here rose to 99 once
# everyone had stopped, and account 2 sat at 0% for hours. The owner's
# EARLY=0 and a calm weekly burn: the limit is 99 and 98 is under it.
NIGHT="1:null:-:98:ok 2:null:-:0:ok 3:null:-:99:ok"
AUTO=1 BURN7=0.2 t "Z0 98 under the limit 99, nobody paused: stays" '^[0-9:]{8} no switch:' \
  1 "$NIGHT" 'EARLY=0' "" '1: 5h none 7d 98% \(lim 99\)'
AUTO=1 BURN7=0.2 PAUSED=1:7d t "Z1 Pacer paused 1 on its 7d: switch to 2" 'WOULD SWITCH → 2 .*\[Pacer paused: 1 on its 7d' \
  1 "$NIGHT" 'EARLY=0'
AUTO=1 BURN7=0.2 PAUSED=1:5h:95 t "Z2 a session's own cap of 95 moves nobody" '^[0-9:]{8} no switch:' \
  1 "$NIGHT" 'EARLY=0'
AUTO=1 BURN7=0.2 PAUSED=1:7d:safe:3 t "Z3 a margin of 3 moves nobody" '^[0-9:]{8} no switch:' \
  1 "$NIGHT" 'EARLY=0'
AUTO=1 BURN7=0.2 PAUSED=1:7d:safe:0:20 t "Z4 a pause nobody holds (20 min old)" '^[0-9:]{8} no switch:' \
  1 "$NIGHT" 'EARLY=0'
AUTO=1 BURN7=0.2 PAUSED=3:7d t "Z5 a pause on another account" '^[0-9:]{8} no switch:' \
  1 "$NIGHT" 'EARLY=0'
AUTO=1 BURN7=0.2 PAUSED=1:7d t "Z6 paused, but nowhere with room: HOLD" '^[0-9:]{8} HOLD 1 ' \
  1 "1:null:-:98:ok 2:null:-:99:ok 3:null:-:99:ok" 'EARLY=0'
# A conf value the arithmetic can't read falls back to its default with a
# WARN, instead of killing the loop.
AUTO=1 t "C1 unreadable conf values fall back to defaults" 'WOULD SWITCH → 1 .*\[limit:' \
  3 "1:0:-:88:ok 3:95:100:50:ok $SPENT" $'EARLY=2x\nWEEK_MAX=bogus\nWEEK_MAX_1=nine' \
  '' 'WARN rotate.conf: ignoring.*EARLY=2x.*WEEK_MAX=bogus.*WEEK_MAX_1=nine'
AUTO=1 t "W6 numeric WEEK_MAX in the conf is a fixed cap" '^[0-9:]{8} HOLD 1 .*\[7d cap 80%' \
  1 "1:95:26:63:ok 3:0:-:85:ok $SPENT" 'WEEK_MAX=80'

# --- the post-switch reading gap: WARN only after GAP_WARN_SECS (unit check of the helper;
# a dry pass holds no state, so the loop itself cannot be driven twice)
gw=$(bash -c 'DRY=0; '"$(sed -n '/^GAP_WARN_SECS=/p;/^gap_warn_due()/,/^}/p' "$ROT")"'
  r=""; gap_warn_due 1000 && r+=A; gap_warn_due 1200 && r+=B; gap_warn_due 1300 && r+=C
  missing_since=0; gap_warn_due 2000 && r+=D; echo "[$r]"')
if [ "$gw" = "[C]" ]; then pass=$(( pass + 1 )); printf 'PASS  %-42s\n' "G1 WARN only after 300 s missing"
else fail=$(( fail + 1 )); printf 'FAIL  %-42s got %s\n' "G1 WARN only after 300 s missing" "$gw"; fi

# --- ping-pong guard (state from the last switch) ----------------------------
PP="1:95:26:63:ok 3:50:120:50:ok $SPENT"
t "P1 just left 3 (60 s ago, no reset): HOLD" '^[0-9:]{8} HOLD 1 .*3: 50% room 43, resets (1h59m|2h00m), 7d 50% \[just left\]' \
  1 "$PP" "" "$(( NOW - 60 )) 3 $(( NOW + 7200 )) 50 1"
t "P2 left 3 400 s ago: allowed" 'WOULD SWITCH → 3 .*\[limit:' \
  1 "$PP" "" "$(( NOW - 400 )) 3 $(( NOW + 7200 )) 50 1"
t "P3 3's window reset since we left: allowed" 'WOULD SWITCH → 3 .*\[limit:' \
  1 "1:95:26:63:ok 3:0:-:50:ok $SPENT" "" "$(( NOW - 120 )) 3 $(( NOW - 30 )) 90 1"
t "P4 3's use dropped (no reset known): allowed" 'WOULD SWITCH → 3 .*\[limit:' \
  1 "1:95:26:63:ok 3:0:-:50:ok $SPENT" "" "$(( NOW - 60 )) 3 - 90 1"
t "P5 guard also covers the reserve" '^[0-9:]{8} HOLD 1 .*\[7d cap 90%' \
  1 "1:95:26:63:ok 3:0:-:92:ok $SPENT" 'RESERVE_SLOT=3' "$(( NOW - 60 )) 3 - 0 1"

# --- the burn as read from Pacer's /metrics (a file served on a local port) ---
# Account 1 burns 45 %/h, reading 0 s old: its safe limit is 96, switch point
# 94; the others have no burn (95, switch point 93); the bar is 15 points.
mkdir -p "$T/www"
cat >"$T/www/metrics" <<'EOF'
pacer_rate_limit_recent_burn_percent_per_hour{account="acc1acc0-0000",window="five_hour"} 45.2
pacer_rate_limit_sample_age_seconds{account="acc1acc0-0000",window="five_hour"} 0
pacer_rate_limit_burn_percent_per_hour{account="acc1acc0-0000",window="seven_day"} 3.5
pacer_rate_limit_recent_burn_percent_per_hour{account="acc1acc0-0000",window="seven_day"} 9.0
pacer_rate_limit_sample_age_seconds{account="acc1acc0-0000",window="seven_day"} 0
EOF
port=$(( 20000 + RANDOM % 20000 ))
python3 -I -m http.server "$port" --bind 127.0.0.1 --directory "$T/www" >/dev/null 2>&1 &
srv=$!
trap 'kill "$srv" 2>/dev/null; rm -rf "$T"' EXIT
for _ in $(seq 50); do curl -s -m 1 -o /dev/null "http://127.0.0.1:$port/metrics" && break; sleep 0.1; done
API=http://127.0.0.1:$port t "M1 Pacer burn 45: room 13 < 15 HOLD" '^[0-9:]{8} HOLD 1 at 94% \(switch point 94%.*\(20 min at 45%/h, pacer\).*\[room < 15\]' \
  1 "1:94:26:63:ok 3:80:180:77:ok $SPENT" "" "" 'burn 45%/h \(pacer\): a target needs 15 points'
API=http://127.0.0.1:$port t "M2 Pacer burn 45: room 15 bridges" 'WOULD SWITCH → 3 .*\[bridge:.*\(room 15 ≥ 15 for 20 min at 45%/h' \
  1 "1:94:26:63:ok 3:78:180:77:ok $SPENT"
# The 7d burn is read from the same file (recent preferred): 9 %/h, reading 0 s
# old: safe7 = 99, limit 97, need7 = 3.
AUTO=1 API=http://127.0.0.1:$port t "M3 Pacer 7d burn 9: limit 97, need 3" '^[0-9:]{8} no switch:' \
  1 "1:50:200:88:ok 3:20:250:40:ok $SPENT" "" "" '7d 88% \(lim 97\).*7d burn 9\.000%/h \(pacer\): a target needs 3 points of 7d room'
# --- stale login: a non-active slot keeps burning while the active one is quiet ---
cat >"$T/www/metrics" <<'EOF'
pacer_rate_limit_recent_burn_percent_per_hour{account="acc1acc0-0000",window="five_hour"} 2
pacer_rate_limit_recent_burn_percent_per_hour{account="acc3acc0-0000",window="five_hour"} 25
EOF
ST="1:30:200:40:ok 3:60:150:40:ok 4:10:250:40:ok"
# The detour is never the burning slot (3); minutes are a range because a slow
# machine can run this minutes after NOW was taken.
ACTIVE_SINCE_OVERRIDE=$(( $(date +%s) - 2400 )) API=http://127.0.0.1:$port t "S1 slot 3 burns 25, active 2, 40m: WARN" \
  '^[0-9:]{8} WARN slot 3 \(acc3acc0\) is still burning 25%/h while active 1 burns 2%/h for 4[0-9]m.*re-apply with: cswap switch 4; cswap switch 1$' 1 "$ST"
ACTIVE_SINCE_OVERRIDE=$(( $(date +%s) - 600 )) API=http://127.0.0.1:$port t "S2 same, active changed 10m ago: quiet" \
  '^[0-9:]{8} no switch:' 1 "$ST"
sed -i '' 's/ 25$/ 5/' "$T/www/metrics"
ACTIVE_SINCE_OVERRIDE=$(( NOW - 2400 )) API=http://127.0.0.1:$port t "S3 slot 3 burns only 5: quiet" \
  '^[0-9:]{8} no switch:' 1 "$ST"
# --- Pacer's live estimate (tokens since the last poll) may only raise a figure ---
# EARLY=0 and no burn: the 7d limit is 99, so a polled 98% has room and a live
# 99.1% has none.
cat >"$T/www/metrics" <<'EOF'
pacer_rate_limit_used_ratio{account="acc1acc0-0000",window="seven_day"} 0.98
pacer_rate_limit_live_used_ratio{account="acc1acc0-0000",window="seven_day"} 0.991
EOF
AUTO=1 API=http://127.0.0.1:$port t "V1 live 7d 99.1% over a polled 98%: 7-day switch" 'WOULD SWITCH → 3 .*\[7-day: 1 at 99%' \
  1 "1:20:200:98:ok 3:20:250:40:ok $SPENT" 'EARLY=0'
cat >"$T/www/metrics" <<'EOF'
pacer_rate_limit_live_used_ratio{account="acc1acc0-0000",window="seven_day"} 0.95
pacer_rate_limit_used_ratio{account="acc1acc0-0000",window="seven_day"} 0.98
EOF
AUTO=1 API=http://127.0.0.1:$port t "V2 a lower live estimate never lowers a reading" '^[0-9:]{8} no switch: 1 at 20%' \
  1 "1:20:200:98:ok 3:20:250:40:ok $SPENT" 'EARLY=0'
# A last line that raises nothing must not make the whole read count as failed.
cat >"$T/www/metrics" <<'EOF'
pacer_rate_limit_used_ratio{account="acc1acc0-0000",window="seven_day"} 0.991
pacer_rate_limit_live_used_ratio{account="acc1acc0-0000",window="seven_day"} 0.95
EOF
AUTO=1 API=http://127.0.0.1:$port t "V3 the last metrics line raises nothing: the read still counts" 'WOULD SWITCH → 3 .*\[7-day: 1 at 99%' \
  1 "1:20:200:98:ok 3:20:250:40:ok $SPENT" 'EARLY=0'
# --- cswap drops a 5h window: Pacer's reading stands in if under an hour old ---
cat >"$T/www/metrics" <<'EOF'
pacer_rate_limit_used_ratio{account="acc1acc0-0000",window="five_hour"} 0.97
pacer_rate_limit_reset_seconds{account="acc1acc0-0000",window="five_hour"} 5400
pacer_rate_limit_sample_age_seconds{account="acc1acc0-0000",window="five_hour"} 600
EOF
API=http://127.0.0.1:$port t "F1 cswap has no 5h, Pacer says 97% (10 min old): switch" 'WOULD SWITCH → 3 .*\[limit: 1 at 97%' \
  1 "1:null:-:40:ok 3:20:250:40:ok $SPENT"
sed -i '' 's/ 600$/ 7200/' "$T/www/metrics"
API=http://127.0.0.1:$port t "F2 Pacer's 5h is 2 h old: ignored, so no 5h limit" '^[0-9:]{8} no switch: 1 at 0%' \
  1 "1:null:-:40:ok 3:20:250:40:ok $SPENT" "" "" \
  ' 1: 5h none 7d 40%'
# --- the decimal 7d estimate (#318) once Pacer's ingest is fresh (#608) ---
# Active 1: reading 96%, 3 min old, 7d burn 24 %/h. Whole rule: limit
# 100 - ceil(24 × 480 s / 3600) = 96, and the live 96.5% rounds to 97: switch.
# Decimal rule: limit 100 - (1.0 + 24 × (30 + 90) s / 3600) = 98.2.
m7() {  # live estimate? ingest-lag-line [reading, default 0.96]
  cat >"$T/www/metrics" <<M
pacer_rate_limit_used_ratio{account="acc1acc0-0000",window="seven_day"} ${4:-0.96}
pacer_rate_limit_recent_burn_percent_per_hour{account="acc1acc0-0000",window="seven_day"} 24
pacer_rate_limit_sample_age_seconds{account="acc1acc0-0000",window="seven_day"} 180
pacer_rate_limit_live_used_ratio{account="acc1acc0-0000",window="seven_day"} $1
pacer_rate_limit_live_estimate{account="acc1acc0-0000",window="seven_day"} $2
pacer_rate_limit_live_age_seconds{account="acc1acc0-0000",window="seven_day"} 30
$3
M
}
DA="1:20:200:96:ok 3:20:250:40:ok $SPENT"
m7 0.965 1 'pacer_ingest_lag_seconds 0'
AUTO=1 API=http://127.0.0.1:$port t "D1 decimal 96.5 < limit 98.2: stays (whole rule: switch)" '^[0-9:]{8} no switch: 1 at 20%' \
  1 "$DA" 'EARLY=0' "" ' 1: 5h 20% .* 7d 97% \(live 96\.5%, lim 98\.2\)'
m7 0.983 1 'pacer_ingest_lag_seconds 0'
AUTO=1 API=http://127.0.0.1:$port t "D2 decimal 98.3 >= 98.2: 7-day switch" 'WOULD SWITCH → 3 .*\[7-day: 1 at 98\.3% \(live; limit 98\.2%\) on its 7d' \
  1 "$DA" 'EARLY=0'
m7 0.965 1 'pacer_ingest_lag_seconds 300'
AUTO=1 API=http://127.0.0.1:$port t "D3 ingest 5 min behind: whole rule" 'WOULD SWITCH → 3 .*\[7-day: 1 at 97% on its 7d' \
  1 "$DA" 'EARLY=0'
m7 0.96 0 'pacer_ingest_lag_seconds 0'
AUTO=1 API=http://127.0.0.1:$port t "D4 not an estimate (nothing counted): whole rule" 'WOULD SWITCH → 3 .*\[7-day: 1 at 96% on its 7d' \
  1 "$DA" 'EARLY=0'
m7 0.965 1 ''
AUTO=1 API=http://127.0.0.1:$port t "D5 no ingest gauge (Pacer before #608): whole rule" 'WOULD SWITCH → 3 .*\[7-day: 1 at 97% on its 7d' \
  1 "$DA" 'EARLY=0'
m7 0.965 1 'pacer_ingest_lag_seconds{scope="all"} 12'
AUTO=1 API=http://127.0.0.1:$port t "D6 a fresher whole cswap 99 beats the estimate" 'WOULD SWITCH → 3 .*\[7-day: 1 at 99\.0% \(live; limit 98\.2%\)' \
  1 "1:20:200:99:ok 3:20:250:40:ok $SPENT" 'EARLY=0'
m7 0.897 1 'pacer_ingest_lag_seconds 0' 0.89
AUTO=1 API=http://127.0.0.1:$port t "D7 the owner's slot cap 90 holds in tenths: 89.7 stays" '^[0-9:]{8} no switch: 1 at 20%' \
  1 "1:20:200:89:ok 3:20:250:40:ok $SPENT" $'EARLY=0\nWEEK_MAX_1=90' "" '\(live 89\.7%, lim 90\.0\)'
m7 0.901 1 'pacer_ingest_lag_seconds 0' 0.89
AUTO=1 API=http://127.0.0.1:$port t "D8 slot cap 90: 90.1 switches" 'WOULD SWITCH → 3 .*\[7-day: 1 at 90\.1% \(live; limit 90\.0%\)' \
  1 "1:20:200:89:ok 3:20:250:40:ok $SPENT" $'EARLY=0\nWEEK_MAX_1=90'
m7 0.983 1 'pacer_ingest_lag_seconds 0'
AUTO=1 API=http://127.0.0.1:$port t "D9 nowhere with room: HOLD with the decimal" '^[0-9:]{8} HOLD 1 at 20% .*7d 98\.3% \(live; limit 98\.2%\)' \
  1 "1:20:200:96:ok 3:20:250:99:ok $SPENT" 'EARLY=0'
m7 0.965 1 'pacer_ingest_lag_seconds 0'
API=http://127.0.0.1:$port t "D10 a fixed WEEK_MAX keeps whole points" 'WOULD SWITCH → 3 .*\[7-day: 1 at 97% on its 7d' \
  1 "$DA"
m7 0.965 1 'pacer_ingest_lag_seconds 0' 0.99
AUTO=1 API=http://127.0.0.1:$port t "D11 Pacer's whole reading above its estimate wins" 'WOULD SWITCH → 3 .*\[7-day: 1 at 99\.0% \(live; limit 98\.2%\)' \
  1 "$DA" 'EARLY=0'
kill "$srv" 2>/dev/null

# --- the heartbeat Pacer reads (Skills/pacer/reference.md, "Rotation") -------------
# hb NAME REGEX ACTIVE ACCOUNTS [LAST_SWITCH_RECORD]: one dry pass writing the
# heartbeat to a temp file. A last-switch record makes the pass honour
# MIN_SWITCH_GAP (DRY_HONOR_GAP), as the live loop does.
hb() {
  local d=$T/hb${1// /_} out
  mkdir -p "$d/state"; echo 'WEEK_MAX=90' >"$d/conf"
  [ -n "${5:-}" ] && printf '%s\n' "$5" >"$d/state/last_switch"
  PATH="$T/bin:$PATH" FAKE_DIR=$T FAKE_ACT=$3 FAKE_ACCTS=$4 ROTATE_CONF=$d/conf ROTATE_STATE=$d/state \
    PACER_API=http://127.0.0.1:1 BURN_OVERRIDE=45 PACE_ROTATION=$d/rotation.json \
    DRY_HONOR_GAP=${5:+1} "$ROT" dry >/dev/null 2>&1
  out=$(cat "$d/rotation.json" 2>/dev/null)
  if printf '%s\n' "$out" | grep -qE -- "$2"; then
    pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "heartbeat $1" "$out"
  else
    fail=$(( fail + 1 )); printf 'FAIL  %-42s want /%s/, got: %s\n' "heartbeat $1" "$2" "${out:-<none>}"
  fi
}
hb "names the target with room" '"active": "acc1acc0", "holding": false, "targets": \["acc3acc0"\]' \
  1 "1:94:26:63:ok 3:70:180:77:ok $SPENT"
hb "holding, no target" '"holding": true, "targets": \[\]' \
  1 "1:94:26:63:ok 3:89:180:77:ok $SPENT"
# Just switched 2 → 1: no pass inside MIN_SWITCH_GAP, so no targets, though 3
# qualifies by its numbers (the first case) and is not the slot just left.
hb "no targets right after a switch" '"active": "acc1acc0", "holding": false, "targets": \[\]' \
  1 "1:94:26:63:ok 3:70:180:77:ok $SPENT" "$(( NOW - 60 )) 2 - 0 1"
# The same record 10 minutes old: the pass runs again and names 3.
hb "targets again once the gap has passed" '"targets": \["acc3acc0"\]' \
  1 "1:94:26:63:ok 3:70:180:77:ok $SPENT" "$(( NOW - 600 )) 2 - 0 1"

# nr NAME MINUTES|null ACTIVE ACCOUNTS [CONF] [LAST_SWITCH_RECORD]: the
# heartbeat's nextRoomAt, within 5 minutes (a loaded machine runs late; the
# fixtures' resets are hours apart).
nr() {
  local d=$T/nr${1// /_} out at got
  mkdir -p "$d/state"; { echo 'WEEK_MAX=90'; echo "NO5_TRUST=${NO5T:-0}"; printf '%s\n' "${5:-}"; } >"$d/conf"
  [ -n "${6:-}" ] && printf '%s\n' "$6" >"$d/state/last_switch"
  PATH="$T/bin:$PATH" FAKE_DIR=$T FAKE_ACT=$3 FAKE_ACCTS=$4 ROTATE_CONF=$d/conf ROTATE_STATE=$d/state \
    PACER_API=http://127.0.0.1:1 BURN_OVERRIDE=45 PACE_ROTATION=$d/rotation.json \
    DRY_HONOR_GAP=${6:+1} "$ROT" dry >/dev/null 2>&1
  out=$(cat "$d/rotation.json" 2>/dev/null)
  at=$(printf '%s' "$out" | jq -r 'if has("nextRoomAt") then .nextRoomAt // "null" else "missing" end' 2>/dev/null)
  case $at in
    ????-??-??T??:??:??Z) got=$(( ($(date -u -j -f %Y-%m-%dT%H:%M:%SZ "$at" +%s) - $(date +%s)) / 60 ));;
    *) got=$at;;
  esac
  if [ "$got" = "$2" ] || { [[ $2 =~ ^[0-9]+$ ]] && [[ $got =~ ^-?[0-9]+$ ]] \
       && [ $(( got - $2 )) -ge -5 ] && [ $(( got - $2 )) -le 5 ]; }; then
    pass=$(( pass + 1 )); printf 'PASS  %-42s %s min\n' "nextRoomAt $1" "$got"
  else
    fail=$(( fail + 1 )); printf 'FAIL  %-42s want %s min, got %s: %s\n' "nextRoomAt $1" "$2" "$got" "${out:-<none>}"
  fi
}
NRW="1:null:-:100:ok:7200"
nr "the soonest week to reset" 1140 1 "$NRW 2:null:-:100:ok:1140 4:null:-:99:ok:3000 6:null:-:98:ok:4800"
nr "a 5h window that resets first" 180 1 "$NRW 2:null:-:100:ok:1140 3:89:180:40:ok"
nr "both windows: the later of the two" 1140 1 "$NRW 2:95:200:100:ok:1140"
nr "not an account whose login ends first" 4800 1 "$NRW 4:null:-:99:ok:3000:200 6:null:-:98:ok:4800"
nr "not one whose login ends just after" 4800 1 "$NRW 4:null:-:99:ok:3000:3030 6:null:-:98:ok:4800"
nr "not a NEVER slot" 4800 1 "$NRW 5:0:-:100:ok:600 6:null:-:98:ok:4800" 'NEVER="5"'
nr "not an account that needs a sign-in" 4800 1 "$NRW 3:null:-:null:relogin_required:600 6:null:-:98:ok:4800"
nr "null when no reset is known" null 1 "$NRW 2:null:-:100:ok:-"
nr "now, when a target has room" 0 1 "$NRW 3:null:-:10:ok"
nr "not inside the gap after a switch" 59 1 "$NRW 3:null:-:10:ok" 'MIN_SWITCH_GAP=3600' "$(( NOW - 60 )) 2 - 0 1"
# An account newly without a 5h window is held for NO5_TRUST; the heartbeat
# must stay fresh through it.
NO5T=900 nr "written while a missing 5h window is checked" 1140 1 "1:null:-:40:ok 2:0:-:100:ok:1140"

# --- a hold's start and end, and who to nudge after it ----------------------------
hd=$T/hold; mkdir -p "$hd/state"
hl=$(STATE_DIR=$hd/state bash -c "DRY=0; $(sed -n '/^note_hold()/,/^}/p' "$ROT")"'
  now=1000; note_hold end; now=2000; note_hold start; now=9000; note_hold end
  cat "$STATE_DIR/hold.last"; [ -e "$STATE_DIR/hold.since" ] && echo left; DRY=1; note_hold start; ls "$STATE_DIR"' | tr '\n' ' ')
if [ "$hl" = "2000 9000 hold.last " ]; then
  pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "hold: start and end recorded, never by dry" "$hl"
else
  fail=$(( fail + 1 )); printf 'FAIL  %-42s got: %s\n' "hold: start and end recorded, never by dry" "$hl"
fi
hs=$(( NOW - 36000 )); he=$(( NOW - 60 )); echo "$hs $he" >"$hd/state/hold.last"
mkdir -p "$hd/home/.claude/sessions" "$hd/home/.claude/projects/p"
# name, pid, seconds from the hold's start to its last write
while read -r nm pid off; do
  printf '{"sessionId":"s-%s","name":"%s","pid":%s}' "$nm" "$nm" "$pid" >"$hd/home/.claude/sessions/$nm.json"
  echo unreadable >"$hd/home/.claude/projects/p/s-$nm.jsonl"
  touch -t "$(date -r $(( hs + off )) +%Y%m%d%H%M.%S)" "$hd/home/.claude/projects/p/s-$nm.jsonl"
done <<EOF
quit $$ 30
timer $$ 20000
before $$ -60
idle $$ -90000
gone 999999 30
me $$ 30
EOF
echo '{broken' >"$hd/home/.claude/sessions/bad.json"
nu=$(HOME=$hd/home ROTATE_STATE=$hd/state CLAUDE_CODE_SESSION_ID=s-me python3 -I "$HERE/nudge.py" | awk 'NR > 1 { printf "%s:%s ", $1, $2 }')
if [ "$nu" = "stopped:before stopped:quit woke:timer " ]; then
  pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "nudge: who was working when the hold began" "$nu"
else
  fail=$(( fail + 1 )); printf 'FAIL  %-42s got: %s\n' "nudge: who was working when the hold began" "${nu:-<none>}"
fi

# The weekly burn from when a hold began stays the floor until it ends.
fl=$(sed -n '/^  if \[ "$hold_said" = 1 \] && \[ -n "$hold_burn7" \]/,/^  fi/p' "$ROT")
fb=$(for c in "1 36.3 2.1" "1 36.3 40" "0 36.3 2.1" "1 36.3 ''" "1 '' 2.1"; do
  bash -c "set -- $c; hold_said=\$1; hold_burn7=\$2; burn7=\$3; $fl
  printf '%s ' \"\${burn7:-none}\""; done)
if [ "$fb" = "36.3 40 2.1 36.3 2.1 " ]; then
  pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "hold: the weekly burn keeps its floor" "$fb"
else
  fail=$(( fail + 1 )); printf 'FAIL  %-42s got: %s\n' "hold: the weekly burn keeps its floor" "$fb"
fi

# With no weekly burn from Pacer, the last known one stands in for BURN7_KEEP.
kl=$(sed -n '/^  if \[ -n "$burn7" \]; then last_burn7=/,/^  fi/p' "$ROT")
kb=$(for c in "'' 29 6400" "'' 29 900" "4 29 900" "'' '' 0"; do
  bash -c "set -- $c; now=9000; BURN7_KEEP=7200; burn7=\$1; last_burn7=\$2; last_burn7_at=\$3; $kl
  printf '%s/%s ' \"\${burn7:-none}\" \"\${last_burn7:-none}\""; done)
if [ "$kb" = "29/29 none/29 4/4 none/none " ]; then
  pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "weekly burn: last known, for a while" "$kb"
else
  fail=$(( fail + 1 )); printf 'FAIL  %-42s got: %s\n' "weekly burn: last known, for a while" "$kb"
fi

# --- spare capacity for low-priority sessions (SPARE_ROOM) -------------------------
# sp NAME WANT ACTIVE ACCOUNTS [CONF]: "<spare> <minutes to nextSpareAt>".
sp() {
  local d=$T/sp${1// /_} at got want=$2
  mkdir -p "$d/state"; { echo 'WEEK_MAX=98'; echo NO5_TRUST=0; printf '%s\n' "${5-SPARE_ROOM=50}"; } >"$d/conf"
  PATH="$T/bin:$PATH" FAKE_DIR=$T FAKE_ACT=$3 FAKE_ACCTS=$4 ROTATE_CONF=$d/conf ROTATE_STATE=$d/state \
    PACER_API=http://127.0.0.1:1 BURN_OVERRIDE=45 PACE_ROTATION=$d/rotation.json "$ROT" dry >/dev/null 2>&1
  got=$(jq -r 'if has("spare") then "\(.spare) " + (if .nextSpareAt then ((((.nextSpareAt|fromdateiso8601) - now) / 60 + 2) / 5 | floor * 5 | tostring) else "null" end) else "absent" end' "$d/rotation.json" 2>/dev/null)
  got=${got/-0/0}
  if [ "$got" = "$want" ]; then pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "spare $1" "$got"
  else fail=$(( fail + 1 )); printf 'FAIL  %-42s want %s, got %s: %s\n' "spare $1" "$want" "$got" "$(cat "$d/rotation.json" 2>/dev/null)"; fi
}
SPA="1:null:-:74:ok:8000"
sp "off by default" absent 1 "$SPA 2:null:-:0:ok" ""
sp "no other account has a reserve" "false 2000" 1 "$SPA 2:null:-:97:ok:2000 4:null:-:99:ok:4000"
sp "another week has reset" "true 0" 1 "$SPA 2:null:-:0:ok:10000 4:null:-:99:ok:4000"
sp "a sliver elsewhere is no reserve" "false 4000" 1 "$SPA 2:null:-:60:ok:9000 4:null:-:99:ok:4000"
sp "the active is about full, one reserve" "false 4000" 1 "1:null:-:96:ok:8000 2:null:-:0:ok:10000 4:null:-:99:ok:4000"
sp "the active is about full, two reserves" "true 0" 1 "1:null:-:96:ok:8000 2:null:-:0:ok:10000 4:null:-:0:ok:10000"
sp "close under the limit, one reserve" "true 0" 1 "1:null:-:95:ok:8000 2:null:-:0:ok:10000 4:null:-:99:ok:4000"
sp "about full, but its own week resets first" "false 4000" 1 "1:null:-:98:ok:2000 2:null:-:99:ok:4000 4:null:-:99:ok:6000"
sp "a NEVER slot is no reserve" "false 4000" 1 "$SPA 5:0:-:0:ok:9000 4:null:-:99:ok:4000" $'SPARE_ROOM=50\nNEVER="5"'
sp "a login that ends first is no reserve" "false 6000" 1 "$SPA 4:null:-:99:ok:4000:3000 6:null:-:99:ok:6000"
sp "no reset is known" "false null" 1 "$SPA 2:null:-:97:ok:-"
# Once about full it stays false on that account, though the limit moves back up;
# another account, or a week that reset, starts afresh.
lt=$(sed -n '/^spare_read()/,/^}/p; /^spare_state()/,/^}/p' "$ROT")
lb=$("$BASH" -c 'SLOTS=(1 2); declare -A ID=([1]=a [2]=b) STAT=([a]=ok [b]=ok) LEXP=() SPARE_SEEN=(); SPARE_GAP=900; SPARE_ROOM=50; SPARE_STOP=2; need=14; LOGIN_LEAD=0; act=1; burn7=30; now=1000; spare_full=""; wk10=""; W=0; L=98
  eff5() { echo 0; }; eff7() { [ "$1" = a ] && echo "$W" || echo 0; }; left7() { echo -; }; left5() { echo -; }; switch_at() { echo 95; }; wkmax() { echo "$L"; }; never() { return 1; }; excluded() { return 1; }
  '"$lt"'
  for c in "95 98" "96 98" "96 99" "95 99" "2 99"; do read -r W L <<<"$c"; spare_state 1; printf "%s/%s " "$SPARE" "$SPARE_LEFT"; done; W=96 L=98 spare_state 1; W=95 L=99 act=2; spare_state 2; printf "%s %s" "$SPARE" "$SPARE_END"')
if [ "$lb" = "true/1 false/0 false/0 false/0 true/95 false " ]; then pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "spare: latched until the switch or a reset" "$lb"
else fail=$(( fail + 1 )); printf 'FAIL  %-42s got: %s\n' "spare: latched until the switch or a reset" "$lb"; fi
# Two reserves or more: on to the limit, and the points of all but the roomiest
# reserve count (50%: 46 + 58 points at 30%/h are 208 min). One: as above.
lb=$("$BASH" -c 'SLOTS=(1 2 3 4); declare -A ID=([1]=a [2]=b [3]=c [4]=d) STAT=([a]=ok [b]=ok [c]=ok [d]=ok) LEXP=() SPARE_SEEN=() WK=([c]=40 [d]=99); SPARE_ROOM=50; SPARE_STOP=2; need=14; LOGIN_LEAD=0; act=1; burn7=30; now=1000; spare_full=""; wk10=""
  eff5() { echo 0; }; eff7() { echo "${WK[$1]:-0}"; }; left7() { echo -; }; left5() { echo -; }; switch_at() { echo 95; }; wkmax() { echo 98; }; never() { return 1; }; excluded() { return 1; }
  '"$lt"'
  '"$(sed -n '/^spare_behind()/,/^}/p' "$ROT")"'
  for c in "50 40" "97 40" "97 60"; do read -r WK[a] WK[c] <<<"$c"; spare_state 1; b=; for s in 2 3; do spare_behind $s && b+=$s; done; printf "%s/%s/%s/%s " "$SPARE" "$SPARE_LEFT" "${SPARE_END:+$(( (SPARE_END - now) / 60 ))}" "$b"; done')
if [ "$lb" = "true/104/208/23 true/57/114/23 false/0//3 " ]; then pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "spare: through the switch with two reserves" "$lb"
else fail=$(( fail + 1 )); printf 'FAIL  %-42s got: %s\n' "spare: through the switch with two reserves" "$lb"; fi
# The only reserve cannot be read: still one for SPARE_GAP, by its last figures; then
# none. None at once when its login is gone, and a full account is none by a gap.
lb=$("$BASH" -c 'SLOTS=(1 2); declare -A ID=([1]=a [2]=b) STAT=([a]=ok [b]=ok) LEXP=() SPARE_SEEN=() WK=([a]=50 [b]=10) RS=([a]=- [b]=5000); SPARE_ROOM=50; SPARE_STOP=2; SPARE_GAP=900; need=14; LOGIN_LEAD=0; act=1; burn7=8; spare_full=""; wk10=""
  eff5() { [ "${STAT[$1]}" = ok ] && echo 0 || echo -; }; eff7() { [ "${STAT[$1]}" = ok ] && echo "${WK[$1]}" || echo -; }; left7() { [ "${STAT[$1]}" = ok ] && echo "${RS[$1]}" || echo -; }; left5() { echo -; }; switch_at() { echo 95; }; wkmax() { echo 98; }; never() { return 1; }; excluded() { return 1; }
  '"$lt"'
  p() { now=$1; STAT[b]=$2; spare_state 1; printf "%s/%s " "$SPARE" "$NEXT_SPARE"; }
  p 1000 unavailable; p 2000 ok; p 2060 unavailable; p 2900 token_expired; p 2901 unavailable; p 3000 ok; p 3060 relogin_required; WK[b]=99; p 4000 ok; p 4060 unavailable')
if [ "$lb" = "false/ true/2000 true/2060 true/2900 false/ true/3000 false/ false/9000 false/9000 " ]; then pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "spare: a reserve unread for a moment" "$lb"
else fail=$(( fail + 1 )); printf 'FAIL  %-42s got: %s\n' "spare: a reserve unread for a moment" "$lb"; fi
# The same for the active account, which is unreadable more often than the others.
lb=$("$BASH" -c 'SLOTS=(1 2); declare -A ID=([1]=a [2]=b) STAT=([a]=ok [b]=ok) LEXP=() SPARE_SEEN=() WK=([a]=50 [b]=10); SPARE_ROOM=50; SPARE_STOP=2; SPARE_GAP=900; need=14; LOGIN_LEAD=0; act=1; burn7=8; spare_full=""; wk10=""
  eff5() { [ "${STAT[$1]}" = ok ] && echo 0 || echo -; }; eff7() { [ "${STAT[$1]}" = ok ] && echo "${WK[$1]}" || echo -; }; left7() { [ "${STAT[$1]}" = ok ] && echo 90000 || echo -; }; left5() { echo -; }; switch_at() { echo 95; }; wkmax() { echo 98; }; never() { return 1; }; excluded() { return 1; }
  '"$lt"'
  p() { now=$1; STAT[a]=$2; spare_state 1; printf "%s/%s " "$SPARE" "$SPARE_LEFT"; }
  p 1000 unavailable; p 2000 ok; wk10=970; p 2060 token_expired; wk10=""; p 2901 unavailable; p 3000 ok; p 3060 relogin_required; WK[a]=96; p 4000 ok; p 4060 unavailable')
if [ "$lb" = "false/0 true/46 true/46 false/0 true/46 false/0 false/0 false/0 " ]; then pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "spare: the active account unread" "$lb"
else fail=$(( fail + 1 )); printf 'FAIL  %-42s got: %s\n' "spare: the active account unread" "$lb"; fi
# Low-priority sessions are told before the switch to the last reserve, never after.
if awk '/^switch_to\(\)/{f=1} f&&/write_heartbeat/{w=NR} f&&/out=\$\(cswap switch/{c=NR} f&&/^}/{exit} END{exit !(w && c && w<c)}' "$ROT"; then pass=$(( pass + 1 )); printf 'PASS  %-42s\n' "spare: false is written before the switch"
else fail=$(( fail + 1 )); printf 'FAIL  %-42s\n' "spare: false is written before the switch"; fi
# The switch to the last reserve writes that "no"; one with a reserve behind it does not.
lb=$("$BASH" -c 'declare -A ID=([1]=a [2]=b [3]=c) STALE_SAID=(); DRY=0; act=1
  say() { :; }; never() { return 1; }; note_left() { :; }; sleep() { :; }; active_slot() { echo 2; }
  cswap() { echo "switch " >&2; }; write_heartbeat() { printf "%s " "$SPARE"; }
  '"$(sed -n '/^switch_to()/,/^}/p;/^spare_behind()/,/^}/p' "$ROT")"'
  for r in "2" "2 3"; do SPARE=true; SPARE_RSV=$r; switch_to 2 why 2>/dev/null; printf "%s; " "$SPARE"; done')
if [ "$lb" = "false false; true; " ]; then pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "spare: only the last reserve stops it" "$lb"
else fail=$(( fail + 1 )); printf 'FAIL  %-42s got: %s\n' "spare: only the last reserve stops it" "$lb"; fi
# spare.sh: what those sessions run.
sg() { printf '%s' "$2" >"$T/sg.json"; local o; o=$(PACE_ROTATION=$T/sg.json "$HERE/spare.sh"); echo "$1:$? "; }
iso() { date -u -r "$1" +%Y-%m-%dT%H:%M:%SZ; }
sgr="$(sg go "{\"updatedAt\":\"$(iso "$(date +%s)")\",\"spare\":true,\"nextSpareAt\":null}")$(sg no "{\"updatedAt\":\"$(iso "$(date +%s)")\",\"spare\":false,\"nextSpareAt\":null}")$(sg old "{\"updatedAt\":\"$(iso $(( $(date +%s) - 900 )))\",\"spare\":true}")$(sg none "")$(sg field "{\"updatedAt\":\"$(iso "$(date +%s)")\"}")"
if [ "$(tr -d '\n' <<<"$sgr")" = "go:0 no:10 old:10 none:10 field:10 " ]; then pass=$(( pass + 1 )); printf 'PASS  %-42s\n' "spare.sh: only a fresh yes is a go"
else fail=$(( fail + 1 )); printf 'FAIL  %-42s got: %s\n' "spare.sh: only a fresh yes is a go" "$sgr"; fi

# The loop that switches: its targets were judged before the switch, so they
# can name the account now active. The heartbeat must leave it out.
hbw=$(PACE_ROTATION=$T/hbw.json bash -c 'DRY=0; hb_pass=1; hold_said=0; hb_targets="acc3acc0 acc1acc0"; '"$(sed -n '/^HEARTBEAT=/p;/^write_heartbeat()/,/^}/p' "$ROT")"'
  write_heartbeat acc3acc0; cat "$PACE_ROTATION"')
if printf '%s\n' "$hbw" | grep -qE '"active": "acc3acc0", "holding": false, "targets": \["acc1acc0"\]'; then
  pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "heartbeat never lists the active account" "$hbw"
else
  fail=$(( fail + 1 )); printf 'FAIL  %-42s got: %s\n' "heartbeat never lists the active account" "${hbw:-<none>}"
fi

# A repair switch that cswap could not attribute may restore an older token;
# its warning is an earlier line of the switch output, not the last one.
rs=$(bash -c "$(sed -n '/^RISKY_SWITCH=/p;/^risky_switch()/p' "$ROT")"'
  r=""
  risky_switch "$(printf "Backed up nothing\nThe live credential was previously identified as another account'"'"'s; it was kept in a safety copy.\nSwitched from account 1 to 2")" && r+=K
  risky_switch "$(printf "The live credential does not match a managed account; it was kept in a safety copy.\nSwitched from account 1 to 2")" && r+=A
  risky_switch "$(printf "Credential ownership mismatch detected. The live credential was preserved.\nSwitched from account 1 to 2")" && r+=M
  risky_switch "$(printf "Wrote target credentials\nSwitched from account 1 to 2")" && r+=N
  echo "[$r]"')
if [ "$rs" = "[KA]" ]; then
  pass=$(( pass + 1 )); printf 'PASS  %-42s %s\n' "repair: risky cswap switch output detected" "$rs"
else
  fail=$(( fail + 1 )); printf 'FAIL  %-42s want [KA], got: %s\n' "repair: risky cswap switch output detected" "${rs:-<none>}"
fi

if [ -e "$T/switched" ]; then
  fail=$(( fail + 1 )); echo "FAIL  dry mode called cswap switch: $(tr '\n' ' ' <"$T/switched")"
else
  pass=$(( pass + 1 )); printf 'PASS  %-42s\n' "dry mode never called cswap switch"
fi
echo "$pass passed, $fail failed"
[ "$fail" = 0 ]
