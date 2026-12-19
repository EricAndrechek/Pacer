#!/bin/sh
# The daemon under a real systemd. A release comes out while it runs: it takes it, ends,
# and is started again as the new one. Then one comes that does not run: it goes on.
#
#   core/install/test/service.sh FOLDER
#
# FOLDER is the one run.sh built in. The container may mount things (systemd makes its
# own groups of processes), inside its own namespaces, and nothing else more than usual.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
work=$(cd "$1" && pwd)
case "$(uname -m)" in
  x86_64) target=linux-x86_64 ;;
  *) target=linux-aarch64 ;;
esac
site=$work/site-$target

network=pacer-service-test-$$
trap 'docker rm -fv "$network-server" "$network-machine" >/dev/null 2>&1
  docker network rm "$network" >/dev/null' EXIT
docker network create "$network" >/dev/null
docker run -d --name "$network-server" --network "$network" --network-alias updates.test \
  -v "$site:/site" -v "$work/keys:/keys:ro" -v "$here:/test:ro" python:3.13-slim \
  python -I /test/server.py >/dev/null
docker exec "$network-server" cp /site/1.feed /site/live.feed

docker run -d --name "$network-machine" --network "$network" --cap-add SYS_ADMIN \
  --security-opt apparmor=unconfined --cgroupns private --tmpfs /run --tmpfs /tmp \
  -v "$work/keys:/keys:ro" -v "$here/..:/w:ro" debian:13 sh -euc '
    apt-get -qq update && apt-get -qq install -y systemd curl ca-certificates
    useradd --uid 1234 --home-dir /person --create-home person
    cat >/etc/systemd/system/pacer.service <<UNIT
[Service]
ExecStart=/person/.local/bin/pacer daemon
User=1234
Environment=HOME=/person SSL_CERT_FILE=/keys/ca.crt PACER_TEST_KEYS=/keys/public
Environment=PACER_TEST_FEEDS=https://updates.test/live.feed
Restart=always
RestartSec=1
UNIT
    mount -o remount,rw /sys/fs/cgroup
    exec /lib/systemd/systemd --unit=basic.target' >/dev/null

machine() { docker exec "$network-machine" "$@"; }
says() { machine journalctl -u pacer -o cat --no-pager; }
# wait_for TEXT: a minute at most.
wait_for() {
  n=0
  until says 2>/dev/null | grep -q "$1"; do
    n=$((n + 1))
    [ $n -lt 240 ] || { says; echo "FAIL: never said: $1"; exit 1; }
    sleep 0.5
  done
}

n=0
until machine systemctl is-active basic.target >/dev/null 2>&1; do
  n=$((n + 1))
  [ $n -lt 240 ] || { docker logs "$network-machine"; exit 1; }
  sleep 0.5
done
docker exec -u 1234 -e HOME=/person -e CURL_CA_BUNDLE=/keys/ca.crt \
  -e PACER_FEED=https://updates.test/live.feed "$network-machine" sh /w/install.sh
machine systemctl start pacer
wait_for 'daemon 0.1.0: 0.1.0 is the newest'
first=$(machine systemctl show pacer --property MainPID --value)
docker exec "$network-server" cp /site/2.feed /site/live.feed
wait_for 'daemon 0.2.0: 0.2.0 is the newest'
second=$(machine systemctl show pacer --property MainPID --value)
[ "$first" != "$second" ]

# A release that does not run: it stays, and goes on working.
docker exec "$network-server" cp /site/3.feed /site/live.feed
wait_for '0.3.0 does not run'
[ "$(machine systemctl show pacer --property MainPID --value)" = "$second" ]
says | uniq -c
machine systemctl show pacer --property ActiveState,NRestarts,Result
echo 'the service took the release and runs as the new one'
