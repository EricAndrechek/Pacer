#!/bin/sh
# Whose work it is when one after another signs in and nobody can be asked about them, with
# the daemon and a stand-in for the server:
#
#   MACHINE=logins-machine.sh core/install/test/online.sh FOLDER [IMAGE…]
#
# online.sh runs it in a container of each Linux, whose only network is that server. Takes a
# minute. Every login is asked about once, as the server allows.
# shellcheck disable=SC1091,SC2015,SC2154
set -u

export SSL_CERT_FILE=/keys/ca.crt TZ=UTC
. /w/test/checks.sh

# Never anybody's real server: without this nothing else is done.
address=$(getent hosts api.anthropic.com | awk '{print $1; exit}')
case "$address" in
  10.* | 172.1[6-9].* | 172.2?.* | 172.3[01].* | 192.168.*) ;;
  *) echo "api.anthropic.com is $address here, which is no stand-in" && exit 1 ;;
esac

claude=$HOME/.claude data=$HOME/.local/share/pacer
mkdir -p "$claude/projects/work"
# Each sign-in has an end of its own, which stays when Claude Code renews its token.
sign_in() { # NAME NTH
  now=$(date -u +%s)
  printf '{"claudeAiOauth":{"accessToken":"sk-ant-oat01-MARKER-%s","refreshToken":"%s-refresh",
    "expiresAt":%s000,"refreshTokenExpiresAt":%s000,"scopes":["user:inference","user:profile"],
    "subscriptionType":"max","rateLimitTier":"default_claude_max_20x"}}' \
    "$1" "$1" "$((now + 28000))" "$((now + 2000000 + $2))" >"$claude/.new"
  mv "$claude/.new" "$claude/.credentials.json"
  sleep 1 # requests are dated in whole seconds
}
nth=0
request() {
  nth=$((nth + 1)) at=$(date -u +%Y-%m-%dT%H:%M:%S)
  {
    printf '{"type":"assistant","sessionId":"s1","requestId":"req_%s","timestamp":"%s.000Z",' $nth "$at"
    printf '"cwd":"/work","message":{"id":"msg_%s","model":"claude-opus-4-5-20251101",' $nth
    printf '"stop_reason":"end_turn","usage":{"input_tokens":1000,"output_tokens":1000}}}\n'
  } >>"$claude/projects/work/s1.jsonl"
}
start() {
  /pacer daemon 2>>/tmp/log &
  daemon=$!
  until /pacer usage all >/dev/null 2>&1 && [ -S "$data/pacer.sock" ]; do sleep 0.2; done
}
stop() {
  kill "$1"
  wait "$1" 2>/dev/null
}
by_account() { /pacer usage all --by account --json | tr -d ' \n'; }
of() { # ACCOUNT, as JSON
  its=$(by_account | grep -o "\"account\":$1[^}]*\"requests\":[0-9]*" | sed 's/.*://')
  echo "${its:-0}"
}
are() { [ "$(of null) $(of '"anthropic/acme"') $(of '"anthropic/globex"')" = "$1" ]; }
shares() { # WORDS NOBODY'S ACME'S GLOBEX'S
  tries=20
  until are "$2 $3 $4" || [ $tries = 0 ]; do tries=$((tries - 1)) && sleep 1; done
  are "$2 $3 $4" && ok "$1" || not_ok "$1" "$(/pacer usage all --by account)"
}
answered() {
  tries=20
  until grep -q "$1" /how/log || [ $tries = 0 ]; do tries=$((tries - 1)) && sleep 1; done
  grep -q "$1" /how/log || not_ok "$1" "$(cat /how/log /tmp/log)"
  # One that came at the very moment of a look counts from the next on, which was just now.
  sleep 1
}

echo 'a login that the server refuses, and then another'
echo 429 >/how/limits
sign_in initech 1
start
answered 'initech 429'
request
shares 'it is not known whose the first is' 1 0 0
stop "$daemon"
request
start
rm /how/limits
sign_in acme 2
answered 'acme 200'
request
shares 'who comes next has the next' 2 1 0

echo 'limits off, another login, and limits on'
sleep 7 # it looks every five
/pacer online limits off >/dev/null
sleep 7
request
sign_in globex 3
request
sleep 7
request
shares 'while nobody looks it is nobody' 5 1 0
! grep -q globex /how/log && ok 'and nobody is asked' || not_ok 'asked' "$(cat /how/log)"
/pacer online limits on >/dev/null
answered 'globex 200'
sleep 2
request
shares 'and then it is the new one, from when the login came' 3 1 3
/pacer accounts | tr '\n' ' ' | grep -q 'globex[^·]*· active login' && ok 'who is signed in' ||
  not_ok 'accounts' "$(/pacer accounts)"

# What the plugin passes on of an answer to another session, which names its login.
now=$(date -u +%s)
printf '{"v":1,"at":%s000,"session":"s2","client":"2.1.353","account":"globex","status":200,
  "model":"claude-opus-4-5-20251101","limits":{"unified-status":"allowed",
  "unified-5h-utilization":"0.71","unified-5h-reset":"%s"}}' "$now" "$((now + 7190))" >/tmp/told
mkdir -p "$data/inbox"
mv /tmp/told "$data/inbox/plugin-1-s2.json"
sleep 2

echo 'no daemon, and the first one again'
stop "$daemon"
request
sign_in acme 4
start
sleep 1
# Globex is at 71% and Acme at 39%, and a stop at 50 is easier had than a full limit.
gate() { # WHAT WORDS CAP NAME=VALUE…
  what=$1 words=$2 cap=$3
  shift 3
  expect "$what" "$words" env CLAUDE_CODE_SESSION_ID=s2 "$@" /pacer gate --model opus --cap "$cap"
}
began=PACE_BEGAN=$(date -u +%s)000
gate 'a session that went on waits for the one before' 'so it may still be on globex' 50
gate 'one that is resumed has the new one' 'pace: GO.' 50 "$began"
gate 'and waits when that is full' 'PAUSE — this login is at its limit' 30 "$began"
gate 'with a token of its own it is not known' 'used that login before it was resumed, globex' \
  50 "$began" PACE_OWN_LOGIN=1
request
# The last look is written down every five minutes. What was done since then is nobody's.
shares 'and from its last look on it is nobody' 5 2 2
[ "$(grep -c 'anthropic.com' /how/log)" = 3 ] && ok 'each was asked about once' ||
  not_ok 'asked' "$(cat /how/log)"
stop "$daemon"
! grep -rq MARKER "$data" /tmp/log /how/log && ok 'no token is in a file or the log' ||
  not_ok 'TOKEN' "$(grep -rl MARKER "$data" /tmp/log /how/log)"
sed 's/^/  log   /' /tmp/log | sort | uniq -c
exit "$bad"
