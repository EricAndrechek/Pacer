#!/bin/sh
# The daemon with two invented logins and a stand-in for the servers it asks, in
# containers whose network leads nowhere else:
#
#   core/install/test/online.sh FOLDER [IMAGE…]
#
# FOLDER is for what is built and is kept; a `pacer` in it is not built again. IMAGES are
# debian:13 and alpine:3.23 unless named. Takes seven minutes, all at the same time: the
# servers allow a question every five. With MACHINE=logins-machine.sh it is that story.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1"
work=$(cd "$1" && pwd)
shift
[ $# -gt 0 ] || set -- debian:13 alpine:3.23
case "$(uname -m)" in
  x86_64) target=linux-x86_64 ;;
  *) target=linux-aarch64 ;;
esac
[ -x "$work/pacer" ] || CORE_RELEASE_CARGO='--package pacer --bin pacer' "$here/../build.sh" $target "$work"

names='api.anthropic.com pacer.andrechek.com raw.githubusercontent.com'
mkdir -p "$work/keys"
docker run --rm --network none -v "$work/keys:/keys" -e NAMES="$names" python:3.13-slim sh -euc '
  cd /keys
  new="openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes"
  $new -x509 -days 2 -subj "/CN=Pacer test" -keyout ca.key -out ca.crt 2>/dev/null
  $new -subj "/CN=stand-in" -keyout online.key -out online.csr 2>/dev/null
  echo "subjectAltName=DNS:$(echo $NAMES | sed "s/ /,DNS:/g")" >names
  openssl x509 -req -in online.csr -CA ca.crt -CAkey ca.key -extfile names -days 2 \
    -out online.crt 2>/dev/null'

run=pacer-online-test-$$
trap 'docker ps -aq --filter "name=$run" | xargs docker rm -fv >/dev/null 2>&1
  docker network ls -q --filter "name=$run" | xargs docker network rm >/dev/null 2>&1' EXIT
nth=0
for image; do
  nth=$((nth + 1))
  how=$work/how-$nth
  rm -rf "$how" && mkdir -p "$how" && : >"$how/log"
  # Each has a server of its own, as the same token asks in all of them. Internal: there is
  # no way out of it.
  docker network create --internal "$run-$nth" >/dev/null
  aliases=$(for name in $names; do printf ' --network-alias %s' "$name"; done)
  # shellcheck disable=SC2086 # several words
  docker run -d --name "$run-$nth-server" --network "$run-$nth" $aliases -v "$how:/how" \
    -v "$work/keys:/keys:ro" -v "$here:/test:ro" -v "$here/../../../site/public:/site:ro" \
    python:3.13-slim sh -c 'exec python -I /test/online-server.py >>/how/log 2>&1' >/dev/null
  until grep -q ready "$how/log"; do sleep 0.2; done
  docker run -d --name "$run-$nth-machine" --network "$run-$nth" -v "$how:/how" \
    -v "$work/pacer:/pacer:ro" -v "$work/keys:/keys:ro" -v "$here/..:/w:ro" \
    -e HOME=/person -w / "$image" sh "/w/test/${MACHINE:-online-machine.sh}" >/dev/null
done
bad=0 nth=0
for image; do
  nth=$((nth + 1))
  [ "$(docker wait "$run-$nth-machine")" = 0 ] || bad=1
  echo "== $image"
  docker logs "$run-$nth-machine" 2>&1
done
[ $bad = 0 ] && echo 'all fine' || echo 'SOMETHING FAILED'
exit $bad
