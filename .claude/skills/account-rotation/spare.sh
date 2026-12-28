#!/opt/homebrew/bin/bash
# May low-priority work run now? For sessions that only use capacity the live
# work does not need (SPARE_ROOM in rotate.conf). Reads the controller's
# heartbeat; costs nothing and calls no model.
#
#   spare.sh                prints why; exit 0 = go, 10 = pause
#   spare.sh wait           returns when it is go (run it in the background)
#   spare.sh ending [MIN]   returns MIN minutes (45) before it is expected to end,
#                           or when it has ended: time to save results and stop
#                           machines. Run it in the background after a go.
#
# No fresh heartbeat is a pause: without the controller nobody guards the
# reserve.
set -u
HB=${PACE_ROTATION:-$HOME/.claude/pace/rotation.json}
FRESH=${SPARE_FRESH:-180}; POLL=${SPARE_POLL:-30}
check() {
  local r
  r=$(jq -r --argjson fresh "$FRESH" '
    (now - (.updatedAt | fromdateiso8601)) as $age
    | (if .spareEndsAt then ((.spareEndsAt | fromdateiso8601) - now) / 60 | floor else 99999 end) as $min
    | if $age > $fresh then "10 0 the account controller has not reported for \($age / 60 | floor) min"
      elif .spare == true then "0 \($min) \(.spareLeft // "?") points of account \(.active) are free for low-priority work"
        + (if .spareEndsAt then ", until about \(.spareEndsAt) at the present pace" else "" end)
      elif .nextSpareAt then "10 0 no spare capacity until about \(.nextSpareAt)"
      else "10 0 no spare capacity, and none expected yet" end' "$HB" 2>/dev/null)
  read -r code min why <<<"${r:-10 0 the account controller is not reporting}"
  [ "$code" = 0 ]
}
case "${1:-}" in
  "") if check; then echo "spare: GO, $why"; exit 0; fi; echo "spare: PAUSE, $why"; exit 10;;
  wait) until check; do sleep "$POLL"; done; echo "spare: GO, $why"; exit 0;;
  ending)
    while check && [ "$min" -gt "${2:-45}" ]; do sleep "$POLL"; done
    if [ "$code" = 0 ]; then echo "spare: ENDING in about $min min, $why"; else echo "spare: PAUSE, $why"; fi
    exit 0;;
  *) sed -n '2,15p' "$0"; exit 1;;
esac
