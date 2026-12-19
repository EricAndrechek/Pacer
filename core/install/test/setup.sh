#!/bin/sh
# `pacer setup` and `pacer doctor` on real systems: without systemd, and with it as the
# first process, as on a server that nobody is logged in to.
#
#   core/install/test/setup.sh PROGRAM [IMAGE…]
#
# PROGRAM is a `pacer` for this machine, as it is released:
#
#   CORE_RELEASE_CARGO='--package pacer --bin pacer --features self-update' \
#     core/install/build.sh linux-aarch64 FOLDER
#
# IMAGES are debian:13,
# ubuntu:24.04, fedora:43 and alpine:3.23 unless named. The containers with systemd may
# mount things inside their own namespaces, and nothing else more than usual.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
program=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
shift
[ $# -gt 0 ] || set -- debian:13 ubuntu:24.04 fedora:43 alpine:3.23

machine=pacer-setup-test-$$
# The program is the real one. None of the servers that it would ask can be reached.
nobody=
for host in pacer.andrechek.com raw.githubusercontent.com github.com api.github.com \
  objects.githubusercontent.com release-assets.githubusercontent.com api.anthropic.com; do
  nobody="$nobody --add-host $host:127.0.0.1"
done
trap 'docker rm -fv "$machine" >/dev/null 2>&1' EXIT

with_systemd() {
  case "$1" in
    debian* | ubuntu*)
      prepare='apt-get -qq update && apt-get -qq install -y systemd systemd-sysv dbus-user-session libpam-systemd polkitd git >/dev/null 2>&1'
      ;;
    fedora*) prepare='dnf -q -y install systemd dbus-broker polkit git-core diffutils >/dev/null 2>&1' ;;
    *) return 0 ;;
  esac
  # shellcheck disable=SC2086 # several words
  docker run -d --name "$machine" $nobody --cap-add SYS_ADMIN --security-opt apparmor=unconfined \
    --security-opt seccomp=unconfined --cgroupns private --tmpfs /run --tmpfs /tmp \
    -v "$program:/pacer:ro" -v "$here:/test:ro" -v "$here/..:/w:ro" "$1" sh -euc "
      [ -e /ready ] || { $prepare; useradd --uid 1234 --home-dir /person --create-home person; touch /ready; }
      mount -o remount,rw /sys/fs/cgroup
      exec /lib/systemd/systemd --unit=multi-user.target" >/dev/null
  is_up
  echo "== $1, with systemd"
  docker exec "$machine" sh /test/setup-systemd.sh first
  docker restart -t 5 "$machine" >/dev/null
  is_up
  docker exec "$machine" sh /test/setup-systemd.sh after_a_restart
  docker exec "$machine" sh /test/setup-systemd.sh uninstall
  docker rm -fv "$machine" >/dev/null
}

is_up() {
  n=0
  until docker exec "$machine" systemctl is-active multi-user.target >/dev/null 2>&1; do
    n=$((n + 1))
    [ $n -lt 360 ] || { docker logs "$machine"; echo 'FAIL: systemd does not start'; exit 1; }
    sleep 0.5
  done
}

for image; do
  echo "== $image, without systemd"
  # /full has room for little, and that is taken away bit by bit.
  # shellcheck disable=SC2086 # several words
  docker run --rm --name "$machine" $nobody --tmpfs /full:size=1m,mode=1777 \
    -v "$program:/pacer:ro" -v "$here:/test:ro" -v "$here/..:/w:ro" "$image" \
    sh /test/setup-plain.sh
  with_systemd "$image"
done
echo 'setup and doctor work everywhere'
