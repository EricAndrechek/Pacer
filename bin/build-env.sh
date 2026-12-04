#!/usr/bin/env bash
#
# build-env.sh — keep local builds and tests from starving the owner's Mac
# (#532: agent builds drove the load average to 132). Prints what to put in
# front of / after a build command; prints nothing when it does not apply.
#
#   bin/build-env.sh prefix       "taskpolicy -b": run at background QoS, so the
#                                 build yields CPU and I/O to the owner's apps
#   bin/build-env.sh swift-jobs   "-j N" for swift build/test, only while the
#                                 1-minute load average exceeds the core count
#   bin/build-env.sh xcode-jobs   "-jobs N", the same for xcodebuild
#
# The priority is inherited by child processes, so wrapping a script wraps its
# builds. PACER_FOREGROUND=1 turns both off. Under CI (CI is set) nothing is
# printed: a runner has no owner to yield to. `make install` uses neither: it
# is the owner's own, wanted-now build.
set -uo pipefail

if [ -n "${CI:-}" ] || [ "${PACER_FOREGROUND:-}" = 1 ]; then
  exit 0
fi

jobs_cap() { # <flag>: "<flag> cores/2" when the machine is busy
  local cores load
  cores="$(sysctl -n hw.ncpu 2>/dev/null)" || return 0
  load="$(sysctl -n vm.loadavg 2>/dev/null | awk '{print int($2)}')" || return 0
  if [ -n "$cores" ] && [ -n "$load" ] && [ "$load" -gt "$cores" ]; then
    echo "$1 $(( cores / 2 > 0 ? cores / 2 : 1 ))"
  fi
}

case "${1:-}" in
  prefix)     command -v taskpolicy >/dev/null 2>&1 && echo "taskpolicy -b" ;;
  swift-jobs) jobs_cap -j ;;
  xcode-jobs) jobs_cap -jobs ;;
  *) echo "usage: build-env.sh prefix|swift-jobs|xcode-jobs" >&2; exit 2 ;;
esac
exit 0
