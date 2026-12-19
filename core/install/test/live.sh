#!/bin/sh
# What Pacer and its daemon go through on one machine; real.sh runs it in a container of
# each Linux. /w is this folder's parent, /site what the server has, /keys the public keys.
# 0.1.0 and 0.2.0 differ in how they count and in one price.
# shellcheck disable=SC2012,SC2015,SC2016,SC2154,SC2329
set -u
# `docker exec -u` leaves the umask at 0, and folders for everybody to change are no place for Pacer.
umask 022

export CURL_CA_BUNDLE=/keys/ca.crt SSL_CERT_FILE=/keys/ca.crt TZ=UTC
site=https://updates.test
person=$HOME
cp /etc/hosts /tmp/hosts
. /w/test/checks.sh

# begin NAME: a person of their own for each thing that is tried.
begin() {
  echo "$1"
  HOME=$(mktemp -d "$person/XXXXXX")
  bin=$HOME/.local/bin
  pacer=$bin/pacer
  data=$HOME/.local/share/pacer
  written=0
  live 1.feed
  mkdir -p "$HOME/.claude/projects/acme"
}

# live PATH: what the server says from now on when Pacer looks.
live() { curl -s "http://updates.test/live/$1"; }
script() { PACER_FEED=$site/$1 sh /w/install.sh; }
version() { "$pacer" --version 2>&1; }

# serve [PROGRAM]: as a service does it, started again whenever it ends.
serve() {
  rm -f "$HOME/over"
  serves=${1:-$pacer}
  (
    while [ ! -e "$HOME/over" ]; do
      "$serves" daemon 2>>"$HOME/log" &
      echo $! >"$HOME/pid"
      wait $! 2>/dev/null
      echo "it ended: $?" >>"$HOME/log"
      sleep 0.2
    done
  ) 2>/dev/null &
  service=$!
}

end() {
  touch "$HOME/over"
  kill "$(cat "$HOME/pid")" 2>/dev/null
  wait "$service" 2>/dev/null
}

says() { grep -cF "$1" "$HOME/log"; }

# until_it WHAT COMMAND…: half a minute at most.
until_it() {
  what=$1
  shift
  n=0
  until "$@" >/dev/null 2>&1; do
    n=$((n + 1))
    [ $n -lt 150 ] || {
      not_ok "$what" "$(version), $(tail -n 5 "$HOME/log")"
      return 1
    }
    sleep 0.2
  done
  ok "$what"
}
has_version() { [ "$(version)" = "pacer $1" ]; }
has_said() { [ "$(says "$1")" -ge 1 ]; }
# The daemon that runs and answers is this version.
answers() {
  curl -s --unix-socket "$data/pacer.sock" http://localhost/ | tr -d ' ' | grep -q "\"version\":\"$1\""
}

# lines FROM COUNT: answers of 10 tokens read, 20 written, 1000 read from the cache and 300
# written to it. One costs $0.003675 for 0.1.0, and $0.008175 for 0.2.0.
lines() {
  awk -v from="$1" -v count="$2" 'BEGIN {
    for (n = from; n < from + count; n++)
      printf "{\"type\":\"assistant\",\"timestamp\":\"2026-03-01T%02d:%02d:%02d.000Z\",\"requestId\":\"req-%d\",\"sessionId\":\"s1\",\"cwd\":\"/work/acme\",\"version\":\"2.1.330\",\"message\":{\"id\":\"msg-%d\",\"model\":\"claude-opus-4-5-20251101\",\"stop_reason\":\"end_turn\",\"usage\":{\"input_tokens\":10,\"output_tokens\":20,\"cache_read_input_tokens\":1000,\"cache_creation_input_tokens\":300,\"cache_creation\":{\"ephemeral_5m_input_tokens\":100,\"ephemeral_1h_input_tokens\":200}}}}\n", n / 3600 % 24, n / 60 % 60, n % 60, n, n
  }' >>"$HOME/.claude/projects/acme/s1.jsonl"
}
write() {
  lines "$written" "$1"
  written=$((written + $1))
}

# A session that writes all the time, until stop_session.
start_session() {
  rm -f "$HOME/quiet"
  (
    n=$written
    while [ ! -e "$HOME/quiet" ]; do
      lines "$n" 3
      n=$((n + 3))
      sleep 0.02
    done
    echo "$n" >"$HOME/written"
  ) &
  session=$!
}
stop_session() {
  touch "$HOME/quiet"
  wait "$session"
  written=$(cat "$HOME/written")
}

# counts WHAT PROGRAM PRICE: every line once, at this version's price.
counts() {
  found=$("$2" usage all --json 2>&1 | tr -d ' \n' |
    sed 's/.*"total":{"requests":\([0-9]*\).*"cost_usd":\([0-9.]*\).*/\1 \2/')
  echo "$found" | awk -v requests="$written" -v price="$3" '
    { good = $1 == requests && $2 - requests * price < 0.000001 && requests * price - $2 < 0.000001 }
    END { exit !good }' && ok "$1 ($found)" || not_ok "$1" "$found for $written lines"
}
# of_store COLUMN
of_store() { sqlite3 "$data/store.sqlite" "SELECT $1 FROM meta"; }

begin 'the install script, and what it promises'
expect 'nobody looks without a daemon' \
  'Automatic updates are on. It updates itself once `pacer setup` has added its background service; until then, `pacer update` updates it.' \
  script 1.feed
[ "$(find "$HOME" -type f | sort | tr '\n' ' ')" = "$pacer $data/installed-by-script " ] &&
  ok 'it made two files' || not_ok 'two files' "$(find "$HOME" -type f)"
write 100
serve
until_it 'a daemon runs' answers 0.1.0
said=$(script 2.feed 2>&1)
case "$said" in
  *'(it was 0.1.0)'*'The daemon of Pacer 0.1.0 ends in a few seconds, and its service starts this version.'*'Automatic updates are on. The daemon looks every'*) ok 'it says what becomes of the daemon' ;;
  *) not_ok 'what becomes of the daemon' "$said" ;;
esac
echo "$said" | sed 's/^/        | /'
until_it 'and so it is' answers 0.2.0
[ "$(says 'Another version of Pacer was put in the place of this one')" = 1 ] &&
  [ "$(says 'it ended: 0')" = 1 ] && ok 'it ended by itself, once' || not_ok 'ended' "$(cat "$HOME/log")"
"$pacer" update --automatic off >/dev/null
expect 'turned off, the script does not promise it' 'Automatic updates are off.' "$pacer" update --finish
counts 'everything is counted' "$pacer" 0.008175
end

begin 'pacer update'
script 1.feed >/dev/null 2>&1
write 10
live 2.feed
expect 'looks' 'Pacer 0.2.0 is out, and this is 0.1.0. `pacer update` installs it.' "$pacer" update --check
expect 'installs' 'Pacer was updated from 0.1.0 to 0.2.0.' "$pacer" update
has_version 0.2.0 && ok 'is there' || not_ok 'is there' "$(version)"
expect 'is the newest' 'Pacer 0.2.0 is the newest version.' "$pacer" update
live 1.feed
expect 'refuses an older feed' 'pacer: Pacer was not updated: the update feed is older than one seen before; ignored.' "$pacer" update
live gone
expect 'no feed' 'pacer: Pacer was not updated: downloading the update feed failed: HTTP 404.' "$pacer" update
"$pacer" update >/dev/null 2>&1
[ $? = 2 ] && ok 'with exit code 2' || not_ok 'exit code' 'not 2'
counts 'and answers' "$pacer" 0.008175

begin 'what setup wrote follows the program'
uses() { sed -n 's|.*"source": "./\(pacer-readings-[^"]*\)".*|\1|p' "$data/plugins/.claude-plugin/marketplace.json"; }
set_up() {
  rm -rf "$HOME/.local"
  live 1.feed
  script 1.feed >/dev/null 2>&1
  "$pacer" setup --yes >/dev/null
  first=$(uses)
  settings=$(cat "$HOME/.claude/settings.json")
}
set_up
serve
live 2.feed
until_it 'the daemon took 0.2.0' answers 0.2.0
second=$(uses)
[ -n "$second" ] && [ "$second" != "$first" ] && grep -q 9.9.9 "$data/plugins/$second/.claude-plugin/plugin.json" &&
  ok 'the plugin is the new one' || not_ok 'the new plugin' "$first, $second"
[ -d "$data/plugins/$first" ] && ok 'sessions that run keep theirs' || not_ok 'the old plugin' 'is gone'
[ "$(cat "$HOME/.claude/settings.json")" = "$settings" ] && ok 'the settings stay' || not_ok 'settings' 'changed'
grep -qi 'setup\|plugin' "$HOME/log" && not_ok 'says' "$(cat "$HOME/log")" || ok 'and nothing is said of it'
end
set_up
live 2.feed
echo '// mine' >>"$data/plugins/$first/hooks/readings.js"
expect 'updated by hand' 'Pacer was updated from 0.1.0 to 0.2.0.' "$pacer" update
"$pacer" usage >/dev/null
[ "$(uses)" = "$first" ] && grep -q mine "$data/plugins/$first/hooks/readings.js" &&
  ok 'what somebody changed stays' || not_ok 'changed' "$(uses)"
expect 'doctor sees it' 'Its files are missing, changed or of another version.' \
  sh -c "'$pacer' doctor | tr -s '\n ' ' '"
"$pacer" setup --yes >/dev/null
[ "$(uses)" = "$second" ] && ok 'setup writes them again' || not_ok 'setup' "$(uses)"

begin 'a release comes while a session is written and the daemon is killed'
kills=0 round=0 halfway=0
while [ $round -lt 12 ]; do
  rm -rf "$HOME/.local"
  live 1.feed
  script 1.feed >/dev/null 2>&1
  start_session
  live 2.feed
  serve
  n=0
  until has_version 0.2.0 || [ $n = 40 ]; do
    # It looks a second after it starts, which is 0.2 s after it was killed. An update
    # takes a tenth of a second, so this is around that.
    sleep "$(awk -v seed="$((round * 100 + n))" -v n=$n 'BEGIN {
      srand(seed); rand(); printf "%.3f", 1 + (n > 0) * 0.2 + rand() * 0.12 }')"
    kill -9 "$(cat "$HOME/pid")" 2>/dev/null && kills=$((kills + 1))
    [ "$(ls -A "$bin")" = pacer ] || halfway=$((halfway + 1))
    case "$(version)" in 'pacer 0.1.0' | 'pacer 0.2.0') ;; *) break 2 ;; esac
    n=$((n + 1))
  done
  kill -9 "$(cat "$HOME/pid")" 2>/dev/null
  # It ends by itself only if it was not killed, so look twice.
  n=0
  until answers 0.2.0 || [ $n = 100 ]; do n=$((n + 1)) && sleep 0.1; done
  stop_session
  sleep 2 # a daemon has what was written within a second, and commands believe it
  found=$("$pacer" usage all --json | tr -d ' \n' | sed 's/.*"total":{"requests":\([0-9]*\).*/\1/')
  [ "$found" = "$written" ] && has_version 0.2.0 && answers 0.2.0 &&
    [ "$(sqlite3 "$data/store.sqlite" 'PRAGMA integrity_check')" = ok ] || break
  end
  round=$((round + 1))
done
[ $round = 12 ] &&
  ok "12 times: killed $kills times, $halfway of them in the middle of a download, and then 0.2.0 ran" ||
  not_ok "round $round" "$(version), $found of $written, $(tail -n 5 "$HOME/log")"
counts 'every line is counted once' "$pacer" 0.008175
[ "$(ls -A "$bin")" = pacer ] && ok 'nothing lies beside it' || not_ok 'leftovers' "$(ls -A "$bin")"

begin 'two versions at one store'
mkdir -p "$HOME/old" "$HOME/new"
cp /site/pacer-0.1.0 "$HOME/old/pacer" && cp /site/pacer-0.2.0 "$HOME/new/pacer"
old=$HOME/old/pacer new=$HOME/new/pacer pacer=$HOME/old/pacer
write 5000
serve "$old"
until_it 'a daemon of 0.1.0 runs' answers 0.1.0
counts 'it counts' "$old" 0.003675
counts '0.2.0 counts its own way' "$new" 0.008175
write 20
sleep 2
before=$(of_store changes)
counts '0.2.0 stores what is new' "$new" 0.008175
after=$(of_store changes)
n=0
while [ $n -lt 25 ]; do
  write 1
  sleep 0.2
  "$old" usage all >/dev/null 2>&1
  "$new" usage all >/dev/null 2>&1
  n=$((n + 1))
done
sleep 2
# A request is one change of the store, and so is counting everything again.
[ "$before" -lt "$after" ] && [ "$(of_store changes)" = $((after + 25)) ] &&
  [ "$(of_store counted_by)" = 2000 ] && ok 'nobody counts again' ||
  not_ok 'counted again' "$before, $after, $(of_store changes), by $(of_store counted_by)"
answers 0.1.0 && [ "$(says 'it ended')" = 0 ] &&
  [ "$(says 'Nothing new is stored at the moment: this Pacer is older than the one that keeps the history here, so update it.')" = 1 ] &&
  [ "$(says '')" = 2 ] && ok 'the old daemon stays and says so once' || not_ok 'old daemon' "$(cat "$HOME/log")"
write 1
expect 'and so does a command' 'so it is missing here: this Pacer is older than the one that keeps the history here, so update it.' \
  sh -c "'$old' usage all | tr '\n' ' '"
cp "$new" "$HOME/old/next" && mv "$HOME/old/next" "$old"
until_it 'replaced by somebody, 0.2.0 takes over' answers 0.2.0
counts 'and stores the rest' "$new" 0.008175
end

begin 'nobody answers for a long time'
script 1.feed >/dev/null 2>&1
serve
until_it 'a daemon runs' answers 0.1.0
live 2.feed
{ grep -v updates.test /tmp/hosts && echo '127.0.0.1 updates.test'; } >/etc/hosts
kill "$(cat "$HOME/pid")" # the next one has not looked yet
until_it 'it says so' has_said 'Pacer was not updated: downloading the update feed failed: no connection.'
sleep 15
write 10
[ "$(says 'no connection')" = 1 ] && has_version 0.1.0 && ok 'once, in 15 looks' ||
  not_ok 'once' "$(says 'no connection') times, $(version)"
sleep 2
counts 'and goes on with its work' "$pacer" 0.003675
cat /tmp/hosts >/etc/hosts
until_it 'once there is an answer, it updates' answers 0.2.0
end

begin 'a certificate from the future, as for a clock that is far behind'
script 1.feed >/dev/null 2>&1
live 2.feed
curl -s http://updates.test/certificate/future
serve
until_it 'it says so' has_said 'Pacer was not updated: downloading the update feed failed: no secure connection.'
expect 'to a person too' 'failed: no secure connection.' "$pacer" update
has_version 0.1.0 && ok 'and stays' || not_ok 'stays' "$(version)"
curl -s http://updates.test/certificate/server
until_it 'when the clock is right, it updates' answers 0.2.0
end

begin 'a feed that has expired, as for a clock that is far ahead'
script 1.feed >/dev/null 2>&1
live bad/expired.feed
serve
until_it 'it says so' has_said "Pacer was not updated: the update feed has expired, or this machine's clock is wrong."
sleep 9
[ "$(says 'has expired')" = 1 ] && has_version 0.1.0 && ok 'once, and stays' || not_ok 'once' "$(says 'has expired')"
live 2.feed
until_it 'with a new one, it updates' answers 0.2.0
end

begin 'a release that does not run'
script 2.feed >/dev/null 2>&1
live 3.feed
serve
until_it 'it says so' has_said 'Pacer was not updated: 0.3.0 does not run on this machine; thrown away.'
sleep 9
[ "$(says '0.3.0')" = 1 ] && [ "$(says 'it ended')" = 0 ] && answers 0.2.0 &&
  [ "$(ls -A "$bin")" = pacer ] && ok 'once, and goes on as it is' || not_ok 'goes on' "$(cat "$HOME/log")"
end

begin 'turned off'
script 1.feed >/dev/null 2>&1
"$pacer" update --automatic off >/dev/null
live 2.feed
serve
sleep 6
answers 0.1.0 && has_version 0.1.0 && [ ! -e "$data/update-looked" ] && [ ! -e "$data/update-seen.json" ] &&
  ok 'it does not look' || not_ok 'it looked' "$(version), $(ls -A "$data")"
"$pacer" update --automatic on >/dev/null
until_it 'turned on again, it updates' answers 0.2.0
end

begin 'from Homebrew'
cellar=$HOME/Cellar/pacer
mkdir -p "$cellar/0.1.0/bin" "$cellar/0.2.0/bin" "$HOME/opt" "$bin"
cp /site/pacer-0.1.0 "$cellar/0.1.0/bin/pacer"
ln -s "$cellar/0.1.0" "$HOME/opt/pacer"
ln -s "$HOME/opt/pacer/bin/pacer" "$pacer"
write 10
live 2.feed
for how in '' --check '--automatic on'; do
  # shellcheck disable=SC2086 # two words, or none
  expect "update $how" 'pacer: This Pacer does not update itself. Run `brew upgrade pacer`.' "$pacer" update $how
done
expect 'update --automatic' 'This Pacer does not update itself. Run `brew upgrade pacer`.' "$pacer" update --automatic
serve "$HOME/opt/pacer/bin/pacer"
sleep 6
answers 0.1.0 && has_version 0.1.0 && [ ! -e "$data/update-seen.json" ] && ok 'the daemon does not look' ||
  not_ok 'looked' "$(version)"
cp /site/pacer-0.2.0 "$cellar/0.2.0/bin/pacer"
ln -s "$cellar/0.2.0" "$HOME/opt/new" && mv -T "$HOME/opt/new" "$HOME/opt/pacer"
until_it 'after an upgrade the new one runs' answers 0.2.0
rm -rf "$cellar/0.1.0"
sleep 2
[ "$(says 'it ended')" = 1 ] && ok 'and stays when the old folder goes' || not_ok 'ended' "$(cat "$HOME/log")"
counts 'and counts' "$pacer" 0.008175
end

# place WHAT PROGRAM WHY: it is there, and the daemon may not replace it.
place() {
  begin "$1"
  mkdir -p "$data"
  echo "$2" >"$data/installed-by-script"
  pacer=$2
  live 2.feed
  expect 'a person is told' "pacer: Pacer was not updated: writing in the program's folder failed ($3)." "$pacer" update
  serve
  until_it 'the daemon says so' has_said "Pacer was not updated: writing in the program's folder failed ($3)."
  write 10
  sleep 9
  [ "$(says 'was not updated')" = 1 ] && [ "$(says 'it ended')" = 0 ] && has_version 0.1.0 &&
    ok 'once, and goes on as it is' || not_ok 'goes on' "$(cat "$HOME/log")"
  counts 'and does its work' "$pacer" 0.003675
  end
}
place 'a program that belongs to root' /foreign/.local/bin/pacer 'not allowed, code 13'
place 'a disk that can only be read' /readonly/pacer 'it can only be read, code 30'

exit "$bad"
