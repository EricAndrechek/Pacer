#!/bin/sh
# Pacer itself and its daemon, through updates, in containers (run.sh attacks the updater
# alone, with a stand-in that can be told whom to trust):
#
#   core/install/test/real.sh FOLDER [IMAGE…]
#
# Pacer trusts the keys and the addresses it was built with and no others. So this builds
# two versions from a copy of the source, changed in what a test needs: the keys, the
# addresses and how long everything waits. The newer one also counts in another way and has
# other prices, and another plugin for Claude Code. FOLDER is for what is built and is kept; empty it when the source changed.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
mkdir -p "$1"
work=$(cd "$1" && pwd)
shift
[ $# -gt 0 ] || set -- debian:13 alpine:3.23
case "$(uname -m)" in
  x86_64) target=linux-x86_64 ;;
  *) target=linux-aarch64 ;;
esac
export CORE_RELEASE_CACHE="$work/cache"
mkdir -p "$work/keys" "$work/site" "$work/kept"
in_alpine() {
  docker run --rm -e TARGET=$target -v "$work/kept/tools:/tools:ro" -v "$work/site:/site" \
    -v "$work/keys:/keys" -v "$here:/test:ro" alpine:3.23 sh "$@"
}
[ -f "$work/keys/public/ml-dsa-65.pub" ] || in_alpine /test/make-keys.sh

# change FILE SCRIPT: a change that changes nothing would test something else.
change() {
  sed "$2" "$copy/core/$1" >"$copy/changed"
  ! cmp -s "$copy/changed" "$copy/core/$1" || {
    echo "real.sh: nothing to change in $1 by $2" >&2
    exit 1
  }
  mv "$copy/changed" "$copy/core/$1"
}

# build VERSION
build() {
  copy=$work/source
  rm -rf "$copy"
  mkdir -p "$copy/site/public"
  # -m: the time of now, as cargo compares times and has built another version before.
  (cd "$repo" && git ls-files -z -co --exclude-standard core | tar --null -T - -cf -) |
    tar -xmf - -C "$copy"
  cp "$repo/site/public/price-history.json" "$copy/site/public"
  cp "$work/keys/public/"*.pub "$copy/core/crates/update/trusted/"

  sed "s/^version = \"[0-9.]*\"\$/version = \"$1\"/" "$copy/core/Cargo.toml" >"$copy/changed"
  mv "$copy/changed" "$copy/core/Cargo.toml"
  awk -v version="$1" '
    /^name = "(pacer.*|xtask)"$/ { ours = 1 }
    ours && /^version = / { $0 = "version = \"" version "\""; ours = 0 }
    { print }' "$copy/core/Cargo.lock" >"$copy/changed"
  mv "$copy/changed" "$copy/core/Cargo.lock"

  change crates/update/src/lib.rs 's|"https://pacer.andrechek.com"|"https://updates.test"|'
  change crates/update/src/lib.rs 's|"https://raw.githubusercontent.com[^"]*"|"https://updates.test/second"|'
  change crates/update/src/lib.rs 's|from_secs(6 \* 60 \* 60)|from_secs(4)|'
  change crates/daemon/src/errands.rs 's|GLANCE: Duration = Duration::from_secs(5)|GLANCE: Duration = Duration::from_secs(1)|'
  change crates/daemon/src/errands.rs 's|SETTLED: i64 = MINUTE|SETTLED: i64 = 1000|'
  change crates/daemon/src/errands.rs 's|AGAIN: i64 = 60 \* MINUTE|AGAIN: i64 = 1000|'
  change crates/daemon/src/errands.rs 's|NOT_NOW: i64 = 10 \* MINUTE|NOT_NOW: i64 = 1000|'
  if [ "$1" != 0.1.0 ]; then
    change crates/store-sqlite/src/counting.rs 's|COUNTING: i64 = [0-9]*;|COUNTING: i64 = 1000;|'
    change plugins/claude-readings/.claude-plugin/plugin.json 's|"version": "[0-9.]*"|"version": "9.9.9"|'
    change ../site/public/price-history.json 's|"output": 25,|"output": 250,|'
  fi
  CORE_RELEASE_CARGO='--package pacer --bin pacer --features self-update' \
    "$copy/core/install/build.sh" $target "$work/kept/$1"
  rm -rf "$copy"
}

[ -x "$work/kept/tools/pacer" ] ||
  CORE_RELEASE_CARGO='--package pacer-sign' "$here/../build.sh" $target "$work/kept/tools"
rm -rf "${work:?}/site"/*
for version in 0.1.0 0.2.0; do
  [ -x "$work/kept/$version/pacer" ] || build $version
  cp "$work/kept/$version/pacer" "$work/site/pacer-$version"
done
in_alpine /test/make-site.sh

network=pacer-real-test-$$
server=$network-server
machine=$network-machine
trap 'docker rm -fv "$server" "$machine" >/dev/null 2>&1; docker network rm "$network" >/dev/null' EXIT
docker network create "$network" >/dev/null
docker run -d --name "$server" --network "$network" --network-alias updates.test \
  -v "$work/site:/site:ro" -v "$work/keys:/keys:ro" -v "$here:/test:ro" python:3.13-slim \
  python -I /test/server.py >/dev/null
until docker logs "$server" 2>&1 | grep -q ready; do sleep 0.2; done

bad=0
for image; do
  case "$image" in
    debian* | ubuntu*) prepare='apt-get -qq update && apt-get -qq install -y curl ca-certificates sqlite3' ;;
    fedora*) prepare='dnf -q install -y sqlite' ;;
    *) prepare='apk add --quiet curl sqlite' ;;
  esac
  docker run -d --rm --name "$machine" --network "$network" \
    -v "$work/site:/site:ro" -v "$work/keys:/keys:ro" -v "$here/..:/w:ro" \
    -v "$work/kept/0.1.0:/readonly:ro" "$image" sleep 7200 >/dev/null
  # Anybody may break the way to the server. /foreign has a program that is root's.
  docker exec "$machine" sh -ec "
    { $prepare; } >/dev/null 2>&1
    umask 022
    chmod 666 /etc/hosts
    mkdir -p /person /foreign/.local/bin
    cp /site/pacer-0.1.0 /foreign/.local/bin/pacer
    chown 1234 /person /foreign /foreign/.local"
  echo "== $image"
  docker exec -u 1234 -e HOME=/person "$machine" sh /w/test/live.sh || bad=1
  docker rm -fv "$machine" >/dev/null
done
[ $bad = 0 ] && echo 'all fine' || echo 'SOMETHING FAILED'
exit $bad
