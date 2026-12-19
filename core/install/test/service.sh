#!/bin/sh
# The daemon under a real systemd. A release comes out while it runs: it takes it, ends,
# and is started again as the new one. The same when the install script puts one there,
# and when it is killed all the time. Then comes a release that does not run: it goes on.
#
#   core/install/test/service.sh FOLDER
#
# FOLDER is the one real.sh built in. The container may mount things (systemd makes its
# own groups of processes), inside its own namespaces, and nothing else more than usual.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
work=$(cd "$1" && pwd)

network=pacer-service-test-$$
trap 'docker rm -fv "$network-server" "$network-machine" >/dev/null 2>&1
  docker network rm "$network" >/dev/null' EXIT
docker network create "$network" >/dev/null
docker run -d --name "$network-server" --network "$network" --network-alias updates.test \
  -v "$work/site:/site:ro" -v "$work/keys:/keys:ro" -v "$here:/test:ro" python:3.13-slim \
  python -I /test/server.py >/dev/null

docker run -d --name "$network-machine" --network "$network" --cap-add SYS_ADMIN \
  --security-opt apparmor=unconfined --cgroupns private --tmpfs /run --tmpfs /tmp \
  -v "$work/keys:/keys:ro" -v "$here/..:/w:ro" debian:13 sh -euc '
    apt-get -qq update && apt-get -qq install -y systemd curl ca-certificates
    useradd --uid 1234 --home-dir /person --create-home person
    # Without a limit, as it is killed more often than systemd puts up with.
    cat >/etc/systemd/system/pacer.service <<UNIT
[Unit]
StartLimitIntervalSec=0
[Service]
ExecStart=/person/.local/bin/pacer daemon
User=1234
Environment=HOME=/person SSL_CERT_FILE=/keys/ca.crt
Restart=always
RestartSec=1
UNIT
    mount -o remount,rw /sys/fs/cgroup
    exec /lib/systemd/systemd --unit=basic.target' >/dev/null

machine() { docker exec "$network-machine" "$@"; }
person() { docker exec -u 1234 -e HOME=/person -e CURL_CA_BUNDLE=/keys/ca.crt "$network-machine" "$@"; }
live() { machine curl -s "http://updates.test/live/$1"; }
script() { person env PACER_FEED="https://updates.test/$1" sh /w/install.sh; }
of_service() { machine systemctl show pacer --property "$1" --value; }
says() { machine journalctl -u pacer -o cat --no-pager; }
# until_it WHAT COMMAND…: a minute at most.
until_it() {
  what=$1
  shift
  n=0
  until "$@" >/dev/null 2>&1; do
    n=$((n + 1))
    [ $n -lt 240 ] || { says; echo "  FAIL  $what"; exit 1; }
    sleep 0.25
  done
  echo "  ok    $what"
}
# it_is WHAT COMMAND…: now.
it_is() {
  what=$1
  shift
  if "$@"; then echo "  ok    $what"; else says; echo "  FAIL  $what"; exit 1; fi
}
answers() {
  person curl -s --unix-socket /person/.local/share/pacer/pacer.sock http://localhost/ |
    tr -d ' ' | grep -q "\"version\":\"$1\""
}
has_said() { says | grep -qF "$1"; }

until_it 'systemd runs' machine systemctl is-active basic.target
live 1.feed
script 1.feed
machine systemctl start pacer
until_it 'a daemon of 0.1.0 runs' answers 0.1.0
first=$(of_service MainPID)
live 2.feed
until_it 'a release comes, and 0.2.0 runs' answers 0.2.0
once() {
  [ "$(of_service MainPID)" != "$first" ] && [ "$(of_service NRestarts)" = 1 ] &&
    [ "$(of_service Result)" = success ]
}
it_is 'started again once, after a good end' once

machine systemctl stop pacer
machine rm -rf /person/.local
live 1.feed
script 1.feed >/dev/null
machine systemctl start pacer
until_it 'a daemon of 0.1.0 runs again' answers 0.1.0
script 2.feed
until_it 'the script puts 0.2.0 there, and it runs' answers 0.2.0

machine systemctl stop pacer
machine rm -rf /person/.local
live 1.feed
script 1.feed >/dev/null
machine systemctl start pacer
live 2.feed
n=0
while [ $n -lt 20 ]; do
  machine systemctl kill --signal=KILL pacer 2>/dev/null || :
  sleep "1.$n"
  n=$((n + 1))
done
until_it 'killed 20 times, 0.2.0 runs' answers 0.2.0

# A release that does not run: it stays, and goes on working.
second=$(of_service MainPID)
live 3.feed
until_it 'a release that does not run is said' has_said '0.3.0 does not run'
sleep 5
same() { [ "$(of_service MainPID)" = "$second" ]; }
it_is 'and it goes on' same
says | sort | uniq -c
