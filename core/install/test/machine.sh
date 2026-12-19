#!/bin/sh
# What one machine goes through; run.sh runs it in a container of each Linux, as root
# and as somebody else. /w is this folder's parent, /site what the server has, /keys the
# public keys.
# shellcheck disable=SC2012,SC2015,SC2154
set -u

site=https://updates.test
# curl and the updater look here; wget at the system's own list, which run.sh fills.
export CURL_CA_BUNDLE=/keys/ca.crt SSL_CERT_FILE=/keys/ca.crt
export PACER_TEST_KEYS=/keys/public PACER_TEST_FEEDS=
bin=$HOME/.local/bin
pacer=$bin/pacer
note=$HOME/.local/share/pacer/installed-by-script
. /w/test/checks.sh

# The program is this version and runs, and nothing lies beside it.
is() {
  [ "$("$pacer" --version 2>&1)" = "pacer $2" ] && [ "$(ls -A "$bin")" = pacer ] &&
    ok "$1" || not_ok "$1" "$("$pacer" --version 2>&1), $(ls -A "$bin" | tr '\n' ' ')"
}

script() { PACER_FEED=$site/$1 sh /w/install.sh; }

update() {
  feed=$1
  shift
  PACER_TEST_FEEDS="$site/$feed" "$pacer" update "$@"
}

start_at() {
  rm -rf "$HOME/.local"
  script "$1.feed" >/dev/null 2>&1
}

echo 'the install script'
size=$(wc -c </w/install.sh)
n=0
# The last byte is a line end, and without it nothing is missing.
while [ "$n" -lt "$((size - 1))" ]; do
  head -c "$n" /w/install.sh | PACER_FEED=$site/1.feed sh >/dev/null 2>&1
  [ -z "$(ls -A "$HOME")" ] || break
  n=$((n + 1))
done
[ "$n" = "$((size - 1))" ] && ok "cut after each of its $size bytes, it does nothing" ||
  not_ok 'cut script' "did something at byte $n"

# Whatever the download does, nothing is installed. In "wrong" the file is another one,
# in "broken" it is the right one and does not run.
nothing_at_all() { [ ! -e "$pacer" ] && [ ! -e "$note" ] && [ -z "$(ls -A "$bin" 2>/dev/null)" ]; }
for how in cut more endless wrong broken gone; do
  script "bad/$how.feed" >/dev/null 2>&1
  nothing_at_all && ok "build $how: nothing is installed" || not_ok "build $how" "$(ls -A "$bin")"
done
for feed in cut/1.feed moved/gone.feed bad/none.feed bad/json.feed; do
  script "$feed" >/dev/null 2>&1
  nothing_at_all && ok "feed $feed: nothing is installed" || not_ok "feed $feed" "$(ls -A "$bin")"
done

expect 'installs' "Pacer 0.1.0 is installed at $pacer" script 1.feed
is 'is there' 0.1.0
[ "$(find "$HOME" -type f | sort | tr '\n' ' ')" = "$pacer $note " ] &&
  ok 'two files and nothing else' || not_ok 'two files' "$(find "$HOME" -type f)"
mode_of_data=$(ls -ldn "$HOME/.local/share/pacer" | cut -c1-10)
[ "$mode_of_data" = drwx------ ] && ok 'its folder is for this person alone' ||
  not_ok 'folder mode' "$mode_of_data"
expect 'again: nothing to do' 'there is nothing newer' script 1.feed
# As an older script left it.
chmod 755 "$HOME/.local/share/pacer"
expect 'again later: updates' '0.2.0 is installed' script 2.feed
is 'is there' 0.2.0
mode_of_data=$(ls -ldn "$HOME/.local/share/pacer" | cut -c1-10)
[ "$mode_of_data" = drwx------ ] && ok 'a wider folder is narrowed' ||
  not_ok 'folder mode, again' "$mode_of_data"
expect 'never an older one' 'Pacer 0.2.0 is installed already' script 1.feed
expect 'a pulled one is passed over' 'Pacer 0.2.0 is installed already' script pulled.feed
expect 'through a pipe' 'nothing newer' sh -c "PACER_FEED=$site/2.feed sh < /w/install.sh"
expect 'uninstalls' "Removed $pacer" sh /w/install.sh --uninstall
[ -z "$(find "$HOME" -type f)" ] && ok 'nothing is left' || not_ok 'left' "$(find "$HOME" -type f)"
expect 'uninstalls twice' 'not installed' sh /w/install.sh --uninstall
# Another program of that name is not Pacer, whatever it says of its version.
mkdir -p "$bin"
printf '#!/bin/sh\necho "pacer 0.1.0"\n' >"$pacer"
chmod 755 "$pacer"
expect 'leaves what it did not install' 'not put there by this script' script 2.feed
expect 'and does not remove it' 'so it stays' sh /w/install.sh --uninstall
is 'is there' 0.1.0
# One of Pacer's own builds stays Pacer's when the folder with the note was deleted.
cp /site/pacer-0.1.0 "$pacer"
expect 'its own build, without the note, is updated' '0.2.0 is installed' script 2.feed
is 'is the new one' 0.2.0
has_its_note() { [ "$(cat "$note" 2>&1)" = "$pacer" ] && ok "$1" || not_ok 'note' "$(cat "$note" 2>&1)"; }
has_its_note 'and the note is made again'
rm -r "$HOME/.local/share/pacer"
expect 'also where there is nothing newer' 'is there again' script 2.feed
has_its_note 'the note is there'
expect 'and it can be uninstalled' "Removed $pacer" sh /w/install.sh --uninstall
rm -rf "$HOME/.local"

rm -rf "$HOME/.local"
n=0 there=0
while [ "$n" -lt 100 ]; do
  PACER_FEED=$site/1.feed sh /w/install.sh >/dev/null 2>&1 &
  it=$!
  sleep "0.$(printf %03d "$((n * 3))")"
  kill -9 "$it" 2>/dev/null
  wait "$it" 2>/dev/null
  if [ -e "$pacer" ]; then
    [ "$("$pacer" --version 2>&1)" = 'pacer 0.1.0' ] || break
    there=$((there + 1))
    sh /w/install.sh --uninstall >/dev/null 2>&1
  fi
  n=$((n + 1))
done
[ "$n" = 100 ] && ok "killed 100 times: $there installed, the others not at all" ||
  not_ok 'killed' "a broken program after kill $n"
sleep 1 # what it had started may still be writing
expect 'the next one works' 'Pacer 0.1.0 is installed at' script 1.feed
is 'and cleans up' 0.1.0

echo 'the updater'
cp /site/pacer-0.1.0 "$pacer"
rm -f "$note"
expect 'put there by hand: not by itself' 'automatic updates are off' update 2.feed --by-itself
PACER_TEST_AUTOMATIC=on
export PACER_TEST_AUTOMATIC
expect 'unless turned on' 'updated to 0.2.0' update 2.feed --by-itself
is 'is there' 0.2.0
unset PACER_TEST_AUTOMATIC

start_at 1
PACER_TEST_AUTOMATIC=off expect 'turned off' 'updates are off' update 2.feed --by-itself
expect 'looks' '0.2.0 is out' update 2.feed --check
for attack in \
  'bad/no-ed25519.feed did not come from Pacer' \
  'bad/no-ml-dsa.feed did not come from Pacer' \
  'bad/swapped.feed did not come from Pacer' \
  'bad/tampered.feed did not come from Pacer' \
  'bad/others.feed did not come from Pacer' \
  'bad/none.feed 0.1.0 is the newest' \
  'bad/beta.feed another channel' \
  'bad/expired.feed has expired' \
  'cut/2.feed the connection broke off' \
  'http/2.feed no secure connection' \
  'endless/2.feed the connection broke off' \
  'gone.feed HTTP 404' \
  'bad/wrong.feed not the signed one' \
  'bad/broken.feed 0.2.0 does not run' \
  'bad/cut.feed the connection broke off' \
  'bad/more.feed the connection broke off' \
  'bad/endless.feed the connection broke off' \
  'bad/http.feed no secure connection' \
  'bad/stall.feed too slow' \
  'bad/mislabelled.feed 0.9.0 does not run'; do
  rm -f "$HOME/.local/share/pacer/update-seen.json"
  expect "refuses ${attack%% *}" "${attack#* }" update "${attack%% *}"
  is '  and stays' 0.1.0
done
rm -f "$HOME/.local/share/pacer/update-seen.json"
expect 'sees a newer feed' '0.2.0 is out' update 2.feed --check
expect 'refuses an older feed than it has seen' 'older than one seen before' update 1.feed

expect 'updates by itself' 'updated to 0.2.0' update 2.feed --by-itself
is 'is there' 0.2.0
expect 'is the newest' '0.2.0 is the newest' update 2.feed
start_at 1
expect 'the first address is down' 'updated to 0.2.0' \
  env PACER_TEST_FEEDS="$site/gone.feed $site/moved/2.feed" "$pacer" update
start_at 1
expect 'through a proxy' 'updated to 0.2.0' env HTTPS_PROXY=http://me:secret@updates.test:3128 \
  PACER_TEST_FEEDS=https://hidden.test/2.feed "$pacer" update
start_at 1
expect 'pulled' '0.1.0 is the newest' update pulled.feed
expect 'too old for the newest' '1.9.0 is out' update steps.feed --check

echo 'a link to the program'
ln -s "$pacer" "$HOME/link"
start_at 1
expect 'updates what it leads to' 'updated to 0.2.0' \
  env PACER_TEST_FEEDS="$site/2.feed" "$HOME/link" update --by-itself
is 'is there' 0.2.0
[ -L "$HOME/link" ] && ok 'and stays a link' || not_ok 'link' 'is gone'
rm "$HOME/link"

echo 'two at once'
start_at 1
update 2.feed >/tmp/one.$$ 2>&1 &
first=$!
update 2.feed >/tmp/two.$$ 2>&1
wait "$first"
is "one did it ($(cat /tmp/one.$$), $(cat /tmp/two.$$))" 0.2.0
rm -f /tmp/one.$$ /tmp/two.$$

echo 'killed at any point'
start_at 1
cp "$pacer" "$HOME/old"
old=0 new=0 leftovers=0 n=0
while [ "$n" -lt 150 ]; do
  cp "$HOME/old" "$HOME/.local/again" && mv "$HOME/.local/again" "$pacer"
  update 2.feed >/dev/null 2>&1 &
  it=$!
  sleep "0.$(printf %03d "$n")"
  kill -9 "$it" 2>/dev/null
  wait "$it" 2>/dev/null
  case "$("$pacer" --version 2>&1)" in
    'pacer 0.1.0') old=$((old + 1)) ;;
    'pacer 0.2.0') new=$((new + 1)) ;;
    *) break ;;
  esac
  [ "$(ls -A "$bin")" = pacer ] || leftovers=$((leftovers + 1))
  n=$((n + 1))
done
[ "$n" = 150 ] && ok "150 times: $old old, $new new, $leftovers left a hidden file" ||
  not_ok 'killed' "a broken program after kill $n"
cp "$HOME/old" "$HOME/.local/again" && mv "$HOME/.local/again" "$pacer"
expect 'the next one works' 'updated to 0.2.0' update 2.feed
is 'and cleans up' 0.2.0
rm "$HOME/old"

echo 'a disk that starts no programs'
HOME=/noexec expect 'nothing is installed' 'does not run on this machine' script 1.feed
[ -z "$(find /noexec -type f)" ] && ok 'nothing is left' || not_ok 'left' "$(find /noexec)"

echo 'a full disk'
# /small has room for one program and not for two.
HOME=/small
bin=$HOME/.local/bin
pacer=$bin/pacer
start_at 1
expect 'says so' 'writing the new version failed (the disk is full, code 28)' update 2.feed
is 'and stays' 0.1.0
script 2.feed >/dev/null 2>&1
is 'the script too' 0.1.0

if [ "$(id -u)" != 0 ]; then
  echo 'a folder that is not ours'
  chmod 500 "$bin"
  expect 'says so' "writing in the program's folder failed (not allowed, code 13)" update 2.feed
  script 2.feed >/dev/null 2>&1
  chmod 700 "$bin"
  is 'and stays' 0.1.0
fi
exit "$bad"
