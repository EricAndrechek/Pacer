#!/bin/sh
# What a daemon with two logins goes through, one in use and one that claude-swap keeps;
# online.sh runs it in a container of each Linux, whose only network is the stand-in
# server. /pacer is the program, /how tells the server how to answer.
# shellcheck disable=SC1091,SC2015,SC2154,SC2329
set -u

export SSL_CERT_FILE=/keys/ca.crt TZ=UTC
. /w/test/checks.sh

# Never anybody's real server: without this nothing else is done.
address=$(getent hosts api.anthropic.com | awk '{print $1; exit}')
case "$address" in
  10.* | 172.1[6-9].* | 172.2?.* | 172.3[01].* | 192.168.*) ;;
  *) echo "api.anthropic.com is $address here, which is no stand-in" && exit 1 ;;
esac

claude=$HOME/.claude swap=$HOME/.local/share/claude-swap data=$HOME/.local/share/pacer
mkdir -p "$claude/projects/acme" "$swap/credentials" "$swap/cache"
acme=sk-ant-oat01-MARKER-acme globex=sk-ant-oat01-MARKER-globex
seconds() { date -u +%s; }
login() { # TOKEN SUBSCRIPTION TIER
  printf '{"claudeAiOauth":{"accessToken":"%s","refreshToken":"%s-refresh","expiresAt":%s000,
    "scopes":["user:inference","user:profile"],"subscriptionType":"%s","rateLimitTier":"%s"}}' \
    "$1" "$1" "$(($(seconds) + 28000))" "$2" "$3"
}
roster() { # NUMBER
  printf '{"activeAccountNumber": %s, "sequence": [1, 2], "accounts": {
    "1": {"email": "one@acme.example", "organizationUuid": "acme", "organizationName": "Acme"},
    "2": {"email": "two@globex.example", "organizationUuid": "globex",
          "organizationName": "Globex"}}}' "$1" >"$swap/sequence.json"
}
request() { # ID
  at=$(date -u +%Y-%m-%dT%H:%M:%S)
  printf '{"type":"assistant","sessionId":"s1","requestId":"req_%s","timestamp":"%s.000Z",' "$1" "$at"
  printf '"cwd":"/work/acme","message":{"id":"msg_%s","model":"claude-opus-4-5-20251101",' "$1"
  printf '"stop_reason":"end_turn","usage":{"input_tokens":1000,"output_tokens":1000}}}\n'
} # one line each

login "$acme" max default_claude_max_20x >"$claude/.credentials.json"
login "$globex" team default_raven >/tmp/globex
base64 <"$claude/.credentials.json" | tr -d '\n' >"$swap/credentials/.creds-1-one@acme.example.enc"
base64 </tmp/globex | tr -d '\n' >"$swap/credentials/.creds-2-two@globex.example.enc"
roster 1
# Whose it was before the login was there is not known, and these times are in whole seconds.
sleep 1
request 1 >"$claude/projects/acme/s1.jsonl"

# Starts it, and asks until it answers.
start() {
  /pacer daemon 2>>/tmp/log &
  daemon=$!
  until /pacer usage all >/dev/null 2>&1 && [ -S "$data/pacer.sock" ]; do sleep 0.2; done
}
# How often the server was asked WHAT, which is in its log.
asked() { grep -c "$1" /how/log; }
# within SECONDS COMMAND…
within() {
  tries=$1
  shift
  while [ "$tries" -gt 0 ]; do
    "$@" >/dev/null 2>&1 && return
    tries=$((tries - 1))
    sleep 1
  done
  return 1
}
says() { # TEXT COMMAND…
  text=$1
  shift
  "$@" 2>&1 | tr '\n' ' ' | grep -q "$text"
}
cost() { /pacer usage all --json | tr -d ' \n' | sed 's/.*"total":{[^}]*"cost_usd":\([0-9.]*\).*/\1/'; }

echo 'two logins'
began=$(seconds)
start
within 20 says 'acme 200.* globex 200' cat /how/log &&
  ok 'both are asked about, the one in use first' || not_ok asked "$(cat /how/log /tmp/log)"
[ "$bad" = 0 ] || exit 1
within 5 says 'acme  *Ultra · active login.*globex  *Team' /pacer accounts &&
  ok 'their plans are known' || not_ok plans "$(/pacer accounts)"
says '5h 39%.*5h 71%' /pacer accounts && ok 'and their limits' || not_ok limits "$(/pacer accounts)"
says '88%' /pacer report && ok 'and those of one model' || not_ok model "$(/pacer report)"

echo 'a switch in the middle of a session'
sleep 1
cp /tmp/globex "$claude/.new" && mv "$claude/.new" "$claude/.credentials.json"
roster 2
date -u '+%Y-%m-%d %H:%M:%S,000 - INFO - Switched from account 1 to 2' >>"$swap/claude-swap.log"
before=$(cat "$claude/.credentials.json" "$swap"/credentials/.creds-* "$swap/sequence.json" | cksum)
within 10 says 'globex  *Team · active login' /pacer accounts &&
  ok 'the other one is in use' || not_ok 'switch' "$(/pacer accounts)"
sleep 1
request 2 >>"$claude/projects/acme/s1.jsonl"
both='"account":"anthropic/acme"[^}]*"requests":1[,}].*"account":"anthropic/globex"[^}]*"requests":1[,}]'
other='"account":"anthropic/globex"[^}]*"requests":1[,}].*"account":"anthropic/acme"[^}]*"requests":1[,}]'
shares() { /pacer usage all --by account --json | tr -d ' \n' | grep -Eq "$both|$other"; }
within 10 shares && ok 'what it used before is of the first, and then of the second' ||
  not_ok 'shares' "$(/pacer usage all --by account)"

echo 'killed and started again'
for _ in 1 2 3 4 5; do
  kill -9 "$daemon"
  wait "$daemon" 2>/dev/null
  start
  sleep 6
done
[ "$(asked anthropic.com)" = 2 ] && ok 'nobody is asked again' || not_ok 'again' "$(cat /how/log)"

echo 'new prices'
old=$(cost)
# It is asked for a minute after a start.
within 90 test -f "$data/prices.json" && ok 'are fetched' || not_ok 'prices' "$(cat /how/log)"
doubled() { awk "BEGIN { exit !($(cost) == 2 * $old) }"; }
within 5 doubled && ok 'and count at once' || not_ok 'cost' "$old, then $(cost)"
[ "$(asked andrechek.com)" = 1 ] && ok 'asked for once' || not_ok 'once' "$(cat /how/log)"

echo 'five minutes later, and the server has enough'
echo 429 >/how/limits
while [ "$(($(seconds) - began))" -lt 325 ]; do sleep 1; done
[ "$(asked 'acme 429')" = 1 ] && [ "$(asked 'globex 429')" = 1 ] &&
  ok 'each is asked once more and then left alone' || not_ok 'later' "$(cat /how/log)"
says 'TOO SOON\|WRONG\|UNKNOWN' cat /how/log && not_ok 'the rule' "$(cat /how/log)" ||
  ok 'no token was used twice within five minutes'
says '5h 71%.*5h 39%' /pacer accounts && ok 'what was known stays' || not_ok limits "$(/pacer accounts)"

echo 'turned off'
expect 'says so' 'Limits: off.' /pacer online limits off
expect 'each by itself' 'Prices: on.' /pacer online
ticks=$(awk '{print $14 + $15}' "/proc/$daemon/stat")
printf '  note  %s0 ms of CPU and %s in about six minutes\n' "$ticks" \
  "$(awk '/VmHWM/ {print $2, $3}' "/proc/$daemon/status")"

echo 'what is left behind'
now=$(cat "$claude/.credentials.json" "$swap"/credentials/.creds-* "$swap/sequence.json" | cksum)
[ "$before" = "$now" ] && ok 'the logins are as they were' || not_ok 'logins' 'one was changed'
[ "$(ls -A "$claude")" = ".credentials.json
projects" ] && ok 'and nothing lies beside them' || not_ok 'beside' "$(ls -A "$claude")"
kill "$daemon"
wait "$daemon" 2>/dev/null
for words in online accounts report json status 'usage all --json --by account'; do
  # shellcheck disable=SC2086 # several words
  /pacer $words >>/tmp/said 2>&1
done
[ -s /tmp/said ] && ! grep -rq MARKER "$data" /tmp/log /tmp/said /how/log &&
  ok 'no token is in the store, a file, the log or an answer' ||
  not_ok 'TOKEN' "$(grep -rl MARKER "$data" /tmp/log /tmp/said /how/log)"
sed 's/^/  log   /' /tmp/log | sort | uniq -c
exit "$bad"
