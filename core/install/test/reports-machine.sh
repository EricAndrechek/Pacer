#!/bin/sh
# What a service tells its makers, and what it does not; reports.sh runs it in a container
# of each Linux, whose only network is the stand-in server. /release is the program as it
# is released, /trial the same with a way to make it go wrong.
# shellcheck disable=SC1091,SC2015,SC2154
set -u

export SSL_CERT_FILE=/keys/ca.crt TZ=UTC
. /w/test/checks.sh

data=$HOME/.local/share/pacer reports=$HOME/.local/share/pacer/reports
project=$HOME/ACMEMARKER-work
mkdir -p "$project" "$HOME/.claude/projects/-home-ACMEMARKER-work"

# Somebody with a marker in all that they have.
day=$(date -u -d "@$(($(date -u +%s) - 86400))" +%Y-%m-%d)
request() { # ID MODEL
  printf '{"type":"assistant","sessionId":"s1","requestId":"req_%s","timestamp":"%sT12:00:00.000Z",' "$1" "$day"
  printf '"cwd":"%s","message":{"id":"msg_%s","model":"%s",' "$project" "$1" "$2"
  printf '"stop_reason":"end_turn","content":[{"type":"text","text":"ACMEMARKER"}],'
  printf '"usage":{"input_tokens":1000,"output_tokens":1000,"novel_tokens":4}}}\n'
} # one line each
{
  request 1 claude-opus-5-5
  request 2 ACMEMARKER-model
  printf '{"type":"user","sessionId":"s1","message":{"content":"ACMEMARKER"}}\n'
  printf '{"type":"custom-title","sessionId":"s1","customTitle":"ACMEMARKER"}\n'
} >"$HOME/.claude/projects/-home-ACMEMARKER-work/s1.jsonl"
printf '{"oauthAccount":{"accountUuid":"ACMEMARKER-uuid","emailAddress":"ACMEMARKER@acme.example",
  "organizationUuid":"ACMEMARKER-org","organizationName":"ACMEMARKER Inc"}}' >"$HOME/.claude.json"

start() { # PROGRAM
  "$1" daemon 2>>/tmp/log &
  daemon=$!
  until [ -S "$data/pacer.sock" ] || ! kill -0 $daemon 2>/dev/null; do sleep 0.1; done
}
stop() { # SIGNAL
  kill "-$1" $daemon
  wait $daemon 2>/dev/null
  rm -f "$data/pacer.sock"
}
within() { # SECONDS COMMAND…
  tries=$1
  shift
  while [ "$tries" -gt 0 ]; do
    "$@" >/dev/null 2>&1 && return
    tries=$((tries - 1))
    sleep 1
  done
  return 1
}
heard() { # TEXT: how often the servers were told it
  touch /how/bytes
  grep -c "$1" /how/bytes || true
}
has_heard() { [ "$(heard "$1")" -ge 1 ]; }
connections() { [ -e /how/connections ] && wc -l </how/connections || echo 0; }
forget() {
  [ ! -e /how/bytes ] || cat /how/bytes >>/tmp/all
  rm -rf /how/bytes /how/connections /how/answer "$reports"
}
is() { # WHAT FOUND EXPECTED
  [ "$2" = "$3" ] && ok "$1" || not_ok "$1" "$2 and not $3"
}
# As if it had been running for a while. It tells nothing of a day in its first minutes.
settled() { sed -i 's/"since":[0-9][0-9]*/"since":1/' "$reports/state.json"; }

echo 'the released program'
expect 'it says what is on' 'Usage data: on' /release telemetry
expect 'and where it goes' 'sentry.test' /release telemetry
start /release
grep -q 'tells Pacer.s makers' /tmp/log && ok 'its log says so' || not_ok 'its log' "$(cat /tmp/log)"
/release usage all >/dev/null
/release usage --project ACMEMARKER >/dev/null 2>&1
/release ACMEMARKER 2>/dev/null
/release gate --model ACMEMARKER >/dev/null 2>&1
within 100 has_heard novel_tokens && ok 'a name that is new is told' || not_ok problem "$(cat /tmp/log)"
is 'and nothing of a day yet' "$(heard core_daily)" 0
stop TERM
settled
start /release
within 100 has_heard core_daily && ok 'a day is told' || not_ok day "$(cat /tmp/log "$reports/state.json")"
for said in '"distribution":"' '"kind":"container"' '"libc":"' '"requests":2' '"model":"claude-opus-5-5"' \
  '"model":"other"' '"usage":{"0":'; do
  has_heard "$said" && ok "with $said" || not_ok "$said" "$(cat /how/bytes)"
done
stop KILL
start /release
sleep 70
is 'once, also when it is started again' "$(heard '"event":"core_daily"')" 1
stop TERM

echo 'what goes wrong'
PACER_TEST_PANIC='command' /trial usage ACMEMARKER 2>/tmp/said
is 'who typed it sees it' "$(grep -c 'panicked at' /tmp/said)" 1
start /trial
within 10 has_heard '"level":"fatal"' && ok 'and the service tells it' || not_ok crash "$(cat /tmp/log)"
for name in '"function":"pacer::main"' '"function":"pacer::reports::trial_panic"' \
  'a list ended before its index at crates/pacer/src/reports.rs:'; do
  has_heard "$name" && ok "with $name" || not_ok "$name" "$(grep fatal /how/bytes)"
done
stop TERM

echo 'killed after it told, before it knew'
forget
# From here on it looks at once whether there is something to tell.
export PACER_TEST_GLANCE_MS=100
start /trial
# All but the crash, or that would wait its turn.
within 10 has_heard novel_tokens && within 10 has_heard core_daily || not_ok first "$(cat /how/bytes)"
stop TERM
echo hold >/how/answer
PACER_TEST_PANIC='command' /trial usage 2>/dev/null
start /trial
within 10 has_heard '"level":"fatal"' || not_ok 'no crash' "$(cat /tmp/log)"
stop KILL
rm /how/answer
start /trial
sleep 3
is 'it is not told again at once' "$(heard '"level":"fatal"')" 1
stop KILL
# Five minutes later.
sed -i 's/"until":[0-9][0-9]*/"until":1/g' "$reports/state.json"
start /trial
sleep 3
is 'it is told twice' "$(heard '"level":"fatal"')" 2
is 'by one id' "$(grep -o '"event_id":"[0-9a-f]*","exception' /how/bytes | sort -u | wc -l | tr -d ' ')" 1
stop KILL
start /trial
sleep 3
is 'and not again' "$(heard '"level":"fatal"')" 2
stop TERM

echo 'a service that falls over again and again'
forget
for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do
  PACER_TEST_PANIC='main' /trial daemon 2>>/tmp/log
done
is 'ten of fifteen are told' "$(heard '"level":"fatal"')" 10
is 'and what is kept is small' "$(($(du -k "$reports" | tail -n 1 | cut -f 1) < 200))" 1

for off in PACER_TELEMETRY=off DO_NOT_TRACK=1 switches; do
  echo "turned off by $off"
  forget
  if [ $off = switches ]; then
    /release telemetry crashes off >/dev/null
    /release telemetry usage off >/dev/null
    expect 'it says so' 'Usage data: off' /release telemetry
  else
    export "${off?}"
    expect 'it says so' "${off%=*} is set here" /release telemetry
  fi
  PACER_TEST_PANIC='command' /trial usage 2>/dev/null
  start /trial
  PACER_TEST_PANIC='command' /trial usage 2>/dev/null
  /release usage >/dev/null
  sleep 5
  stop TERM
  is 'nobody connected' "$(connections)" 0
  [ ! -e "$reports/noted.jsonl" ] && ok 'and nothing is kept' || not_ok kept "$(cat "$reports/noted.jsonl")"
  [ $off = switches ] || unset "${off%=*}"
done

echo 'a server that is not there'
forget
export PACER_TEST_SENTRY_DSN=https://acmekey@nobody.test:1/7 PACER_TEST_POSTHOG_HOST=https://nobody.test:1
start /trial
PACER_TEST_PANIC='command' /trial usage 2>/dev/null
sleep 5
is 'everything else works' "$(/trial usage all --json | tr -d ' \n' | grep -c '"requests":2')" 1
stop TERM
unset PACER_TEST_SENTRY_DSN PACER_TEST_POSTHOG_HOST
# In the one file or the other: to find out that there is no such server can take a while.
grep -q '"crash"' "$reports"/*.json* && ok 'and the crash waits' || not_ok 'the crash' 'is gone'

echo 'what anybody heard, all in all'
forget
for secret in ACMEMARKER acmemarker acme.example "$(hostname)" "$HOME" /home/ /.claude s1.jsonl; do
  grep -q "$secret" /tmp/all && not_ok "$secret" "$(grep "$secret" /tmp/all | head -c 2000)" ||
    ok "no $secret"
done
exit "$bad"
