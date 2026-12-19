#!/bin/sh
# Installs, updates and attacks Pacer in containers, with keys and certificates made on
# the spot and a server that can misbehave:
#
#   core/install/test/run.sh FOLDER [IMAGE…]
#
# FOLDER is for what is built and is kept. IMAGES are debian:13, alpine:3.23, fedora:43
# and ubuntu:24.04 unless named. PACER_TEST_TARGET=linux-x86_64 tests that one, emulated
# where the machine is another.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1"
work=$(cd "$1" && pwd)
shift
[ $# -gt 0 ] || set -- debian:13 alpine:3.23 fedora:43 ubuntu:24.04

case "${PACER_TEST_TARGET:-$(uname -m)}" in
  linux-x86_64 | x86_64) target=linux-x86_64 platform=linux/amd64 ;;
  *) target=linux-aarch64 platform=linux/arm64 ;;
esac
export CORE_RELEASE_CACHE="$work/cache-$target"
site=$work/site-$target
mkdir -p "$site" "$work/keys"
rm -rf "${site:?}"/* "${work:?}/keys"/*
for version in 0.1.0 0.2.0; do
  built=$work/built-$target-$version
  [ -x "$built/pacer" ] || PACER_VERSION=$version "$here/../build.sh" $target "$built"
  cp "$built/pacer" "$site/pacer-$version"
done
tools=$work/tools-$target
[ -x "$tools/pacer" ] ||
  CORE_RELEASE_CARGO='--package pacer-sign' "$here/../build.sh" $target "$tools"

docker run --rm --platform $platform -e TARGET=$target -v "$tools:/tools:ro" -v "$site:/site" \
  -v "$work/keys:/keys" -v "$here:/test:ro" alpine:3.23 sh /test/make-site.sh

network=pacer-update-test-$$
server=$network-server
docker network create "$network" >/dev/null
trap 'docker rm -fv "$server" "$network-machine" >/dev/null 2>&1; docker network rm "$network" >/dev/null' EXIT
docker run -d --name "$server" --network "$network" --network-alias updates.test \
  -v "$site:/site:ro" -v "$work/keys:/keys:ro" -v "$here:/test:ro" python:3.13-slim \
  python -I /test/server.py >/dev/null
until docker logs "$server" 2>&1 | grep -q ready; do sleep 0.2; done

bad=0
for image; do
  # With curl here and with wget there.
  case "$image" in
    debian*) prepare='apt-get -qq update && apt-get -qq install -y wget ca-certificates' ;;
    ubuntu*) prepare='apt-get -qq update && apt-get -qq install -y curl ca-certificates' ;;
    *) prepare=: ;;
  esac
  # /small has room for one program and not for two; nothing can be started in /noexec.
  docker run -d --rm --name "$network-machine" --platform $platform --network "$network" \
    --tmpfs /small:size=5m,mode=1777,exec --tmpfs /noexec:mode=1777 \
    -v "$site:/site:ro" -v "$work/keys:/keys:ro" -v "$here/..:/w:ro" "$image" sleep 7200 >/dev/null
  docker exec "$network-machine" sh -ec "
    $prepare >/dev/null 2>&1
    # wget knows no variable for this.
    list=/etc/ssl/certs/ca-certificates.crt
    [ ! -f \$list ] || cat /keys/ca.crt >>\$list
    mkdir /root-person /person && chown 1234 /person"
  for who in 0:/root-person 1234:/person; do
    echo "== $image, user ${who%%:*}"
    docker exec -u "${who%%:*}" -e HOME="${who#*:}" "$network-machine" sh /w/test/machine.sh || bad=1
    docker exec "$network-machine" sh -c 'rm -rf /small/.local /noexec/.local'
  done
  docker rm -fv "$network-machine" >/dev/null
done

echo '== what the server was asked'
docker logs "$server" 2>&1 | grep -v ready |
  sed 's/^\([0-9]*\) GET [^ ]* \(.*\)/\1 \2/;s/ CONNECT.*/ CONNECT/' | sort | uniq -c
if docker logs "$server" 2>&1 | grep "^80 .*Pacer/"; then
  bad=1
fi
[ $bad = 0 ] && echo 'all fine' || echo 'SOMETHING FAILED'
exit $bad
