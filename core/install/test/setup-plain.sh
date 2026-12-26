# Run by setup.sh inside a container without systemd, as root.
set -eu

fail() {
  echo "FAIL: $*"
  exit 1
}

# A home of a person's, with settings in it.
new_home() {
  rm -rf "$1"
  mkdir -p "$1/.claude"
  cat >"$1/.claude/settings.json"
  chown -R 1234:1234 "$1"
}

# as USER HOME COMMAND…: with nothing of root's, as `docker exec -u` does it.
as() {
  user=$1 home=$2
  shift 2
  if chroot --version >/dev/null 2>&1; then
    chroot --userspec="$user:$user" / env -i HOME="$home" PATH="$PATH" "$@"
  else # Alpine
    su -s /bin/sh "user$user" -c 'exec env -i "$@"' -- sh HOME="$home" PATH="$PATH" "$@"
  fi
}
command -v diff >/dev/null || dnf -q -y install diffutils >/dev/null 2>&1
for id in 1234 4321; do
  adduser -D -H -u $id user$id 2>/dev/null || useradd --uid $id user$id
done
person() { as 1234 /person "$@"; }

# exits CODE COMMAND…
exits() {
  code=$1
  shift
  got=0
  "$@" >/tmp/out 2>&1 || got=$?
  [ "$got" = "$code" ] || { cat /tmp/out; fail "$* ended with $got, not $code"; }
}
says() { grep -qF -- "$1" /tmp/out || { cat /tmp/out; fail "never said: $1"; }; }

settings='{
  "model": "opus",
  "statusLine": { "type": "command", "command": "input=$(cat); echo \"got ${#input}\"" }
}'

echo '  no terminal: it shows, and changes nothing'
echo "$settings" | new_home /person
cp -a /person /before
exits 2 person /pacer setup
says '`pacer setup --yes`'
diff -r /before /person

echo '  yes, again, and back'
exits 0 person /pacer setup --yes --statusline
grep -q service /tmp/out && { cat /tmp/out; fail 'a service without systemd'; }
exits 0 person /pacer setup --yes
says 'nothing had to be changed'
exits 0 person /pacer usage
exits 0 person /pacer doctor
says 'No background service, and none is needed'
says 'The step in front of it works.'
exits 0 person /pacer setup --remove --yes
rm -rf /person/.local
diff -r /before /person

echo '  somebody else'
exits 2 env HOME=/person /pacer setup --yes
says 'without sudo'
chmod 755 /person /person/.claude
exits 2 as 4321 /person /pacer setup --yes
diff -r /before /person
# Settings that belong to somebody else, in a folder of one's own.
chown 0:0 /person/.claude/settings.json
exits 2 person /pacer setup --yes
says 'stays as it is'
diff -r /before/.claude /person/.claude

echo '  a link into a store that nobody may write to, as on NixOS'
mkdir -p /nix/store/abc
echo "$settings" >/nix/store/abc/settings.json
chmod 444 /nix/store/abc/settings.json
chmod 555 /nix/store/abc
new_home /person </dev/null
ln -sf /nix/store/abc/settings.json /person/.claude/settings.json
exits 2 person /pacer setup --yes
says 'read-only'
says '"pacer-readings@pacer-local": true'
[ "$(readlink /person/.claude/settings.json)" = /nix/store/abc/settings.json ]
[ "$(cat /nix/store/abc/settings.json)" = "$settings" ]

is_whole() {
  # Either as it was or all of it: every brace it opened is closed.
  [ "$(tr -cd '{' <"$1" | wc -c)" = "$(tr -cd '}' <"$1" | wc -c)" ] && [ "$(tail -c 2 "$1")" = '}' ] ||
    { cat "$1"; fail "half a file is left: $2"; }
}

echo '  killed at any moment'
n=0
while [ $n -lt 60 ]; do
  echo "$settings" | new_home /person
  # From at once to when it is done.
  delay=$(awk "BEGIN { print $n * 0.0005 }")
  for word in --yes '--remove --yes'; do
    # shellcheck disable=SC2016 # for the shell inside
    person sh -c '/pacer setup $1 & sleep $2; kill -9 $!; wait $!' sh "$word" "$delay" >/dev/null 2>&1 || :
    is_whole /person/.claude/settings.json "$delay"
    exits 0 person /pacer setup --yes
  done
  exits 0 person /pacer setup --remove --yes
  diff -r /before/.claude /person/.claude || fail "killed after $delay"
  left=$(find /person/.claude -type f | wc -l)
  [ "$left" = 1 ] || { find /person; fail 'something is left beside the settings'; }
  n=$((n + 1))
done

echo '  a full disk'
room=0
while [ $room -le 160 ]; do
  rm -rf /full/*
  echo "$settings" | new_home /full/home
  # Everything but $room kB.
  dd if=/dev/zero of=/full/taken bs=1k 2>/dev/null || :
  dd if=/dev/null of=/full/taken bs=1k seek=$((1000 - room)) 2>/dev/null || :
  got=0
  as 1234 /full/home /pacer setup --yes >/tmp/out 2>&1 || got=$?
  is_whole /full/home/.claude/settings.json "$room kB"
  if [ $got != 0 ]; then
    cmp -s /before/.claude/settings.json /full/home/.claude/settings.json || fail "$room kB: changed, and said not"
    grep -qE 'No space left|no storage space' /tmp/out || fail "$room kB: not said why"
  fi
  rm /full/taken
  exits 0 as 1234 /full/home /pacer setup --yes
  exits 0 as 1234 /full/home /pacer setup --remove --yes
  cmp /before/.claude/settings.json /full/home/.claude/settings.json
  room=$((room + 8))
done
[ $got = 0 ] || fail 'never enough room'

echo '  every statusline shows what it showed'
for command in \
  'echo hi' \
  '/bin/cat' \
  'cat' \
  'input=$(cat); echo "$input" | tr a-z A-Z' \
  'FOO=bar; cat; echo $FOO' \
  "sh -c 'cat; exit 3'" \
  '{ date -u +%Y; cat; }' \
  '/bin/cat | /bin/cat && false' \
  '# only a comment' \
  'printf "%s\\n" "a b" '"'it'\\\\''s'" \
  '/bin/cat # with one behind it' \
  ''; do
  text=$(printf '%s' "$command" | sed 's/\\/\\\\/g; s/"/\\"/g')
  # The line alone on the second one, where `sed` can find it again.
  printf '%s\n' '{"statusLine":{"type":"command","command":' "\"$text\"" '}}' | new_home /person
  exits 0 person /pacer setup --yes --statusline
  line=$(sed -n '2s/^"\(.*\)"$/\1/p' /person/.claude/settings.json | sed 's/\\"/"/g; s/\\\\/\\/g')
  case "$line" in *pacer-statusline*) ;; *) cat /person/.claude/settings.json && fail "not added: $command" ;; esac
  before=0 after=0 gone=0
  echo '{"a":"b"}' | person sh -c "$command" >/tmp/before 2>&1 || before=$?
  echo '{"a":"b"}' | person sh -c "$line" >/tmp/after 2>&1 || after=$?
  # Where nothing of theirs runs, the step alone may end as it likes.
  case "$command" in '' | '#'*) after=$before ;; esac
  [ $before = $after ] || fail "ends with $after, not $before: $command"
  cmp /tmp/before /tmp/after || fail "$command"
  # The step deleted by hand: as before too.
  rm -rf /person/.local
  echo '{"a":"b"}' | person sh -c "$line" >/tmp/after 2>&1 || gone=$?
  case "$command" in '' | '#'*) gone=$before ;; esac
  [ $before = $gone ] || fail "without the step it ends with $gone, not $before: $command"
  cmp /tmp/before /tmp/after || fail "without the step: $command"
done

echo "  places that are not the person's own"
echo "$settings" | new_home /person
# From wherever it is run, a folder would be another in each repository.
exits 1 person env PACER_DATA_DIR=.pacer /pacer usage
says 'PACER_DATA_DIR is not a whole path'
# Root in the home of somebody else, by sudo or in a container that has it from outside:
# whatever would write says no.
for command in usage doctor daemon 'update --automatic on'; do
  # shellcheck disable=SC2086 # words
  exits 2 env HOME=/person /pacer $command
  says 'Pacer runs as root here, and what root writes in /person its owner could not change.'
done
exits 2 env HOME=/person /pacer setup --yes
says 'Run this without sudo: what root writes in /person its owner could not change.'
# Nothing to read, which for a gate is no answer: the work goes on.
exits 2 env HOME=/person /pacer gate
says 'Run it without sudo, or set PACER_DATA_DIR'
[ -z "$(find /person -user 0 -not -path /person/.claude/settings.json)" ] ||
  { find /person -user 0; fail 'root made something in the home of somebody else'; }
# Who names a folder means it, and where root has one already there is nothing to break.
exits 0 env HOME=/person PACER_DATA_DIR=/root/acme /pacer usage
exits 2 env HOME=/person PACER_DATA_DIR=/root/acme /pacer setup --yes
[ -z "$(find /person -user 0)" ] || { find /person -user 0; fail 'root made something there'; }
mkdir -p /person/.local/share/pacer
exits 0 env HOME=/person /pacer usage
rm -rf /person/.local /root/acme
# A folder that others look into is narrowed; one that they may write in is refused.
mkdir -p /person/.local/share/pacer
chmod 755 /person/.local/share/pacer
chown -R 1234:1234 /person
exits 0 person /pacer setup --yes
[ "$(ls -ld /person/.local/share/pacer | cut -c1-10)" = drwx------ ] || fail 'the folder was not narrowed'
chmod 777 /person/.local/share/pacer
exits 2 person /pacer setup --yes
says 'chmod 700'
exits 1 person /pacer doctor
says 'Others on this computer may write in'
says 'chmod 700'
chmod 700 /person/.local/share/pacer
exits 0 person /pacer setup --remove --yes
# A pipe where the settings should be is not waited for.
echo "$settings" | new_home /person
rm /person/.claude/settings.json
mkfifo /person/.claude/settings.json
chown 1234:1234 /person/.claude/settings.json
exits 2 person timeout 20 /pacer setup --yes
says 'it is not a file'

echo '  the install script takes all of it away'
echo "$settings" | new_home /person
cp -a /person /before2
person sh -c 'mkdir -p ~/.local/bin ~/.local/share/pacer && cp /pacer ~/.local/bin/pacer &&
  echo ~/.local/bin/pacer >~/.local/share/pacer/installed-by-script'
exits 0 person /person/.local/bin/pacer setup --yes --statusline --agents
# Beside the program, which it runs where there is no daemon to ask.
[ -x /person/.local/bin/pacer-gate ] || { ls -l /person/.local/bin; fail 'no pacer-gate beside pacer'; }
exits 0 person /person/.local/bin/pacer-gate --version
[ "$(cat /tmp/out)" = "$(person /pacer --version)" ] || { cat /tmp/out; fail 'pacer-gate runs another'; }
exits 0 person sh /w/install.sh --uninstall
says 'Removed /person/.local/bin/pacer.'
[ -z "$(find /person/.local -type f)" ] || { find /person/.local; fail 'something is left'; }
diff -r /before2/.claude /person/.claude
echo '  fine'
