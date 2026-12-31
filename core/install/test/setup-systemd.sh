# Run by setup.sh inside a container where systemd is the first process, as root.
set -eu

fail() {
  echo "FAIL: $*"
  cat /tmp/out 2>/dev/null || :
  journalctl -n 40 --no-pager || :
  exit 1
}

# As `docker exec -u` or a tool without a login does it: no session, no bus.
person() { setpriv --reuid 1234 --regid 1234 --clear-groups env -i HOME=/person PATH=/usr/bin:/bin "$@"; }
# As after `ssh`: systemd knows of a session, and has its part for this person running.
logged_in() {
  systemd-run -q --uid=1234 --pipe --wait -p PAMName=login -E HOME=/person -E XDG_RUNTIME_DIR=/run/user/1234 "$@"
}
user() { setpriv --reuid 1234 --regid 1234 --clear-groups env XDG_RUNTIME_DIR=/run/user/1234 systemctl --user "$@"; }
says() { grep -qF -- "$1" /tmp/out || fail "never said: $1"; }
# wait_for COMMAND…: half a minute at most.
wait_for() {
  n=0
  until "$@" >/dev/null 2>&1; do
    n=$((n + 1))
    [ $n -lt 60 ] || fail "never true: $*"
    sleep 0.5
  done
}
doctor_is_content() {
  person /person/.local/bin/pacer doctor >/tmp/out 2>&1 && grep -q 'It answers, and has read everything' /tmp/out
}
settings_are() { [ "$(stat -c %a /person/.claude/settings.json)" = "$1" ] || fail "the mode of the settings is $(stat -c %a /person/.claude/settings.json) and not $1"; }
tells_of_requests() {
  person /person/.local/bin/pacer doctor >/tmp/out 2>&1
  grep -q 'Claude Code tells of each as it is made' /tmp/out
}
lingers() { [ -e /var/lib/systemd/linger/person ]; }

first() {
  install -d -o 1234 -g 1234 /person/.local /person/.local/bin /person/.local/share /person/.config /person/.claude
  install -o 1234 -g 1234 -m 755 /pacer /person/.local/bin/pacer
  echo '{ "model": "opus" }' >/person/.claude/settings.json
  chown 1234:1234 /person/.claude/settings.json
  chmod 644 /person/.claude/settings.json
  cp -a /person /before
  pacer=/person/.local/bin/pacer

  echo '  nobody logged in, and lingering is for root to allow: it is said'
  person $pacer setup >/tmp/out 2>&1 && fail 'without a terminal it did something'
  says 'enable-linger'
  grep -q 'updates' /tmp/out && fail 'it promises updates to a program that was put there by hand'
  diff -r /before /person || fail 'it changed something'
  person sh -c 'mkdir -m 700 ~/.local/share/pacer && echo ~/.local/bin/pacer >~/.local/share/pacer/installed-by-script'
  person $pacer setup >/tmp/out 2>&1 || :
  says 'Automatic updates are on. The daemon looks every 6 hours.'
  rm -r /person/.local/share/pacer

  echo '  after ssh: the service runs, and goes on when the session ends'
  logged_in $pacer setup --yes >/tmp/out 2>&1 || {
    # Where polkit does not let a person do it, setup says what root has to do.
    says 'sudo loginctl enable-linger'
    echo '  (root has to allow lingering here)'
    loginctl enable-linger person
  }
  cp /tmp/out /tmp/first
  lingers || fail 'no lingering'
  wait_for user is-active pacer
  wait_for doctor_is_content
  person $pacer setup --yes >/tmp/out 2>&1 || fail 'a second time'
  says 'nothing had to be changed'

  echo '  Claude Code tells the service of its requests, until somebody says no'
  wait_for tells_of_requests
  settings_are 644
  headers=/person/.local/share/pacer/pacer-headers.json
  [ "$(stat -c %a $headers)" = 600 ] || fail 'others can read the token'
  token=$(sed -n 's/.*"x-pacer-token":"\(pacer-[0-9a-f]*\)".*/\1/p' $headers)
  [ ${#token} = 70 ] || fail 'no token'
  if grep -q "$token" /tmp/first; then fail 'the token was shown'; fi
  if grep -q "$token" /person/.claude/settings.json; then fail 'the token is in the settings'; fi
  person $pacer setup --yes --no-background-requests >/tmp/out 2>&1 || fail 'no to requests'
  settings_are 644
  grep -qi otel /person/.claude/settings.json && fail 'something stayed in the settings'
  port_is_closed() { ! ss -tln | grep -q 127.0.0.1:7258; }
  command -v ss >/dev/null && wait_for port_is_closed
  person $pacer setup --yes --background-requests >/tmp/out 2>&1 || fail 'yes to requests'
  wait_for tells_of_requests

  echo '  what it has in memory, as a token, goes into no file and to no other program'
  pid=$(user show pacer --property MainPID --value)
  grep -q '^Max core file size  *0  *0 ' "/proc/$pid/limits" || fail 'it can leave a core file'
  # So the kernel says it: what is in /proc of a process that nobody may look into is root's.
  [ "$(stat -c %u "/proc/$pid/environ")" = 0 ] || fail 'other programs can read its memory'

  echo '  it makes way for what the person works with'
  # Field 19 of stat, after a name without a space in it.
  [ "$(awk '{ print $19 }' "/proc/$pid/stat")" = 5 ] || fail 'the daemon is as nice as everything else'
  [ "$(user show pacer --property CPUWeight --value)" = 50 ] || fail 'systemd does not know its share of the processors'
  [ "$(user show pacer --property IOWeight --value)" = 50 ] || fail 'systemd does not know its share of the disk'

  echo '  killed, it is started again'
  before=$(user show pacer --property MainPID --value)
  user kill --signal=KILL pacer
  is_another() { now=$(user show pacer --property MainPID --value) && [ "$now" != 0 ] && [ "$now" != "$before" ]; }
  wait_for is_another
  wait_for doctor_is_content

  echo '  again and again: systemd gives up, doctor says so, and all else works'
  quick=/person/.config/systemd/user/pacer.service.d
  person mkdir $quick
  printf '[Service]\nRestartSec=100ms\n' >$quick/quick.conf
  user daemon-reload
  state() { user show pacer --property ActiveState --value; }
  n=0
  until [ "$(state)" = failed ]; do
    n=$((n + 1))
    [ $n -lt 60 ] || fail 'it is started for ever'
    user kill --signal=KILL pacer 2>/dev/null || :
    sleep 0.2
  done
  person $pacer usage >/tmp/out 2>&1 || fail 'usage without the service'
  person $pacer doctor >/tmp/out 2>&1 && fail 'doctor is content with a service that systemd has given up'
  tr -s ' \n' ' ' </tmp/out >/tmp/words && mv /tmp/words /tmp/out
  says 'It ended more than 10 times within 10 minutes, so systemd does not start it any more (something killed it).'
  says '> systemctl --user reset-failed pacer > systemctl --user restart pacer'
  rm -r $quick
  user daemon-reload
  user reset-failed pacer
  # Doctor goes on telling for a day of those that got as far as to say that they run, five or
  # more of them: as a day later.
  person rm -f /person/.local/share/pacer/daemon.running
  user restart pacer
  wait_for doctor_is_content

  echo '  one that ends at once: setup does not say that it is done'
  user stop pacer
  # Not through `person`, so that this is the number of the daemon.
  setpriv --reuid 1234 --regid 1234 --clear-groups env -i HOME=/person $pacer daemon 2>/dev/null &
  by_hand=$!
  wait_for person test -S /person/.local/share/pacer/pacer.sock
  got=0
  person $pacer setup --yes >/tmp/out 2>&1 || got=$?
  [ $got = 1 ] || fail "setup ended with $got"
  says 'The background service ended: A daemon runs already for ~/.local/share/pacer.'
  says 'journalctl --user -u pacer'
  grep -q '^Done' /tmp/out && fail 'it says that it is done'
  kill $by_hand
  wait $by_hand || :
  person $pacer setup --yes >/tmp/out 2>&1 || fail 'once the other one is gone'
  says 'Done.'
  wait_for doctor_is_content

  echo '  another one is put in its place: the service starts that'
  before=$(user show pacer --property MainPID --value)
  install -o 1234 -g 1234 -m 755 /pacer /person/.local/bin/next
  mv /person/.local/bin/next $pacer
  wait_for is_another
  wait_for doctor_is_content

  echo '  stopped: doctor says what to type, and that works'
  user stop pacer
  person $pacer doctor >/tmp/out 2>&1 && fail 'doctor is content with a stopped service'
  says '> systemctl --user restart pacer'
  user restart pacer
  wait_for doctor_is_content

  echo '  in a home that systemd does not look in: no other service is ended with it'
  before=$(user show pacer --property MainPID --value)
  second() { person env HOME=/person/second $pacer setup "$@" >/tmp/out 2>&1; }
  person mkdir -m 755 /person/second /person/second/.claude
  second --yes --no-service || fail 'setup in a second home'
  person mkdir -p -m 755 /person/second/.config/systemd/user
  person cp /person/.config/systemd/user/pacer.service /person/second/.config/systemd/user
  second --remove --yes || fail 'remove in a second home'
  says 'Everything is as it was'
  [ ! -e /person/second/.config/systemd/user/pacer.service ] || fail 'the file is left'
  [ "$(user show pacer --property MainPID --value)" = "$before" ] || fail 'it ended the service of the first home'
  [ "$(user is-enabled pacer)" = enabled ] || fail 'it disabled the service of the first home'
  rm -r /person/second

  echo '  moved to another place: setup renews the service'
  install -d -o 1234 -g 1234 /person/bin
  mv $pacer /person/bin/pacer
  person /person/bin/pacer setup --yes >/tmp/out 2>&1 || fail 'after a move'
  says 'Renew the background service'
  grep -q 'ExecStart="\?/person/bin/pacer' /person/.config/systemd/user/pacer.service || fail 'the old path'
  # And pacer-gate with it.
  [ -x /person/bin/pacer-gate ] && [ ! -e "${pacer%/*}/pacer-gate" ] || fail 'pacer-gate stayed'
  mv /person/bin/pacer $pacer
  person $pacer setup --yes >/tmp/out 2>&1 || fail 'moved back'
  rmdir /person/bin
  wait_for doctor_is_content
}

after_a_restart() {
  pacer=/person/.local/bin/pacer
  echo '  the computer was started again, and nobody logged in'
  wait_for user is-active pacer
  wait_for doctor_is_content

  echo '  taken back'
  person $pacer setup --remove --yes >/tmp/out 2>&1 || fail 'remove'
  user is-active pacer >/dev/null 2>&1 && fail 'the service still runs'
  ls -l /proc/[0-9]*/exe 2>/dev/null | grep -q /pacer && fail 'the daemon still runs'
  says 'Everything is as it was'
  settings_are 644
  find /person/.local/share/pacer -type f | sort >/tmp/left
  rm -rf /person/.local/share/pacer
  # systemd keeps folders of its own there.
  find /person/.config -type d -empty -delete
  # As it was before, and not root's: what comes next writes there.
  install -d -o 1234 -g 1234 /person/.config
  diff -r /before /person || fail 'not as it was'
  [ "$(systemctl is-system-running)" = running ] || systemctl --failed --no-pager
}

# Nothing of ours is in Claude Code's settings, there is no service, and so nothing that
# calls a program which is gone.
nothing_is_left() {
  for settings in /person/.claude/settings.json /person/acme-claude/settings.json; do
    grep -qE 'pacer|OTEL_' "$settings" && fail "something is left in $settings"
  done
  [ ! -e /person/.config/systemd/user/pacer.service ] || fail 'the service is left'
  user is-active pacer >/dev/null 2>&1 && fail 'the service still runs'
  [ "$(user show pacer --property LoadState --value)" = not-found ] || fail 'systemd still knows the service'
}
uninstall() {
  pacer=/person/.local/bin/pacer
  put_there() {
    person sh -c 'mkdir -p ~/.local/bin ~/.local/share && mkdir -p -m 700 ~/.local/share/pacer ~/.claude ~/acme-claude &&
      cp /pacer ~/.local/bin/pacer && echo ~/.local/bin/pacer >~/.local/share/pacer/installed-by-script
      echo "{}" | tee ~/.claude/settings.json >~/acme-claude/settings.json'
  }
  uninstalls() { person sh /w/install.sh --uninstall >/tmp/out 2>&1; }
  set_up() { logged_in env PACER_DATA_DIR=/person/acme CLAUDE_CONFIG_DIR=/person/acme-claude "$1" setup --yes >/tmp/out 2>&1; }

  echo '  the install script takes back what was set up in folders that its shell does not name'
  put_there
  set_up $pacer || fail 'setup in another folder'
  wait_for user is-active pacer
  grep -q OTEL_ /person/acme-claude/settings.json || fail 'the test sets up nothing'
  uninstalls || fail 'uninstall'
  nothing_is_left
  [ ! -e $pacer ] || fail 'the program is left'
  says 'Your history is still in /person/acme.'
  uninstalls || fail 'a second time'
  says 'Pacer is not installed.'

  echo '  what cannot be taken back keeps the program, and all of it goes on working'
  put_there
  set_up $pacer || fail 'setup in another folder'
  chown 0:0 /person/acme-claude/settings.json
  uninstalls && fail 'it says that all went well'
  says 'Pacer stays'
  says "PACER_DATA_DIR='/person/acme' $pacer setup --remove"
  [ -x $pacer ] || fail 'the program is gone'
  chown 1234:1234 /person/acme-claude/settings.json
  uninstalls || fail 'once it can be changed'
  nothing_is_left
  [ ! -e $pacer ] || fail 'the program is left'

  echo '  another Pacer that the service runs keeps what it set up'
  put_there
  person mkdir -p /person/brew/opt /person/brew/Cellar/pacer/1/bin
  person cp /pacer /person/brew/Cellar/pacer/1/bin/pacer
  person ln -s ../Cellar/pacer/1 /person/brew/opt/pacer
  brew=/person/brew/opt/pacer/bin/pacer
  set_up $brew || fail 'setup of another program'
  grep -q "ExecStart=\"$brew\"" /person/.config/systemd/user/pacer.service || fail 'another program in the service'
  wait_for user is-active pacer
  uninstalls || fail 'uninstall beside another program'
  says "$brew is another Pacer"
  [ ! -e $pacer ] || fail 'the program is left'
  user is-active pacer >/dev/null || fail 'the service of the other one was ended'
  uninstalls && fail 'a second time, with another Pacer there'
  says "$brew setup --remove"

  echo '  a program that somebody deleted by hand: it is said how to go on'
  rm -r /person/brew
  uninstalls && fail 'it says that all went well'
  says 'Install it again with this script'
  put_there_again() { put_there && cp /tmp/kept /person/acme-claude/settings.json; }
  cp /person/acme-claude/settings.json /tmp/kept
  put_there_again
  uninstalls || fail 'after it was installed again'
  nothing_is_left
  rm -r /person/acme /person/acme-claude
}

"$1"
echo '  fine'
