#!/bin/sh
# What the released program tells its makers, with a stand-in for both of their servers, in
# containers whose network leads nowhere else:
#
#   core/install/test/reports.sh FOLDER [IMAGE…]
#
# FOLDER is for what is built and is kept: `release/pacer`, as a release is built but for
# the addresses, and `trial/pacer`, which can be made to go wrong besides. What is there is
# not built again. IMAGES are debian:13 and alpine:3.23 unless named. Takes four minutes.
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

export CORE_RELEASE_CARGO='--package pacer --bin pacer --features self-update'
export PACER_SENTRY_DSN='https://acmekey@sentry.test:8443/7'
export PACER_POSTHOG_TOKEN=phc_acme PACER_POSTHOG_HOST=https://posthog.test:8443
[ -x "$work/release/pacer" ] || "$here/../build.sh" $target "$work/release"
[ -x "$work/trial/pacer" ] || CORE_RELEASE_TRIAL=1 "$here/../build.sh" $target "$work/trial"

names='sentry.test posthog.test'
mkdir -p "$work/keys"
docker run --rm --network none -v "$work/keys:/keys" -e NAMES="$names" python:3.13-slim sh -euc '
  cd /keys
  new="openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes"
  $new -x509 -days 2 -subj "/CN=Pacer test" -keyout ca.key -out ca.crt 2>/dev/null
  $new -subj "/CN=stand-in" -keyout online.key -out online.csr 2>/dev/null
  echo "subjectAltName=DNS:$(echo $NAMES | sed "s/ /,DNS:/g")" >names
  openssl x509 -req -in online.csr -CA ca.crt -CAkey ca.key -extfile names -days 2 \
    -out online.crt 2>/dev/null'

run=pacer-reports-test-$$
trap 'docker ps -aq --filter "name=$run" | xargs docker rm -fv >/dev/null 2>&1
  docker network ls -q --filter "name=$run" | xargs docker network rm >/dev/null 2>&1' EXIT
nth=0
for image; do
  nth=$((nth + 1))
  how=$work/how-$nth
  rm -rf "$how" && mkdir -p "$how"
  # Internal: there is no way out of it.
  docker network create --internal "$run-$nth" >/dev/null
  docker run -d --name "$run-$nth-server" --network "$run-$nth" --network-alias sentry.test \
    --network-alias posthog.test -v "$how:/how" -v "$work/keys:/keys:ro" -v "$here:/test:ro" \
    python:3.13-slim python -I /test/reports-server.py >/dev/null
  until [ -e "$how/ready" ]; do sleep 0.2; done
  docker run -d --name "$run-$nth-machine" --network "$run-$nth" -v "$how:/how" \
    -v "$work/release/pacer:/release:ro" -v "$work/trial/pacer:/trial:ro" \
    -v "$work/keys:/keys:ro" -v "$here/..:/w:ro" --hostname acmemarker-host \
    -e HOME=/home/ACMEMARKER -e USER=ACMEMARKER-user -e ACME_SECRET=ACMEMARKER-secret \
    -w / "$image" sh /w/test/reports-machine.sh >/dev/null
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
