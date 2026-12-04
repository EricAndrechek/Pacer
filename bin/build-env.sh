#!/usr/bin/env bash
#
# build-env.sh — keep local builds and tests from starving the owner's Mac
# (#532), and keep them fast. Prints what to put in front of / after a build
# command; prints nothing when it does not apply.
#
#   bin/build-env.sh prefix       "taskpolicy -c utility": run below the
#                                 owner's apps, which then win every core
#   bin/build-env.sh swift-jobs   "-j N" for swift build/test, only while the
#                                 1-minute load average exceeds the core count
#   bin/build-env.sh xcode-jobs   "-jobs N", the same for xcodebuild
#   bin/build-env.sh xcode-cache <worktree>
#                                 build settings for a CLI verify build: Xcode's
#                                 compilation cache in one store every worktree
#                                 shares, and no index store
#   bin/build-env.sh cas-dir      where that store lives
#
# Why utility and not background (`taskpolicy -b`, #533's first cut): on Apple
# silicon a background-QoS thread runs on the efficiency cores only. On the
# owner's M4 Pro (10 performance + 4 efficiency cores) every agent's compile
# then queued for the same four slow cores while the performance cores sat
# idle: one `make verify` took 26 minutes, a single-threaded loop did 10 to 100
# times less work under `-b` than under utility, with the Mac at load 23. Utility
# still yields: the owner's apps run at default or higher QoS, and the
# scheduler serves those first, but a build may use any core nobody wants.
# PACER_BUILD_QOS=background brings back the efficiency-core-only behaviour.
#
# The priority is inherited by child processes, so wrapping a script wraps its
# builds. PACER_FOREGROUND=1 turns the priority and the job cap off. Under CI
# (CI is set) nothing is printed at all: a runner has no owner to yield to, and
# CI's builds stay exactly as they were. `make install` uses none of this: it is
# the owner's own, wanted-now build. PACER_BUILD_CACHE=0 turns the compilation
# cache off.
set -uo pipefail

ci() { [ -n "${CI:-}" ]; }
foreground() { [ "${PACER_FOREGROUND:-}" = 1 ]; }

jobs_cap() { # <flag>: "<flag> cores/2" when the machine is busy
  local cores load
  cores="$(sysctl -n hw.ncpu 2>/dev/null)" || return 0
  load="$(sysctl -n vm.loadavg 2>/dev/null | awk '{print int($2)}')" || return 0
  if [ -n "$cores" ] && [ -n "$load" ] && [ "$load" -gt "$cores" ]; then
    echo "$1 $(( cores / 2 > 0 ? cores / 2 : 1 ))"
  fi
}

# One compilation cache for every worktree of this checkout, outside all of
# them, so removing a worktree keeps it and a new one starts warm.
cas_dir() {
  echo "${PACER_BUILD_CACHE_DIR:-$HOME/Library/Caches/Pacer-dev-builds}/CompilationCache.noindex"
}

# Xcode's compilation cache: each compile's result is kept in a
# content-addressed store under a key made from every input's contents, and a
# compile whose key is already there is replayed instead of run. A changed
# input is a different key, so a hit is never a stale result. The worktree's
# own path is mapped to a placeholder (/^worktree; the SDK and toolchain to
# theirs), so the keys hold no worktree path and a fresh worktree replays what
# any other compiled: on an 8-core Mac, 64 of 64 compiles replayed and the
# build took 8.8 s instead of 25 s. Diagnostics still name the real files.
#
# Xcode 27 or later only, for the shared part. Swift 6.3 (Xcode 26) crashes
# compiling PacerCore with the worktree mapped (bad_optional_access in the type
# checker), so there the cache maps only the SDK and toolchain: a rebuild in
# the same worktree replays (a clean rebuild took 10.6 s instead of 30 s),
# another worktree does not. Before Xcode 26 there is no cache.
#
# No index store either way: a CLI verify build has no IDE to read it, and
# writing it cost about a tenth of the compile time and a few hundred
# megabytes of small files per worktree.
xcode_major() {
  xcodebuild -version 2>/dev/null | awk 'NR == 1 { split($2, v, "."); print v[1] + 0 }'
}

xcode_cache() { # <worktree>
  local root="${1:-}" major dir
  echo "COMPILER_INDEX_STORE_ENABLE=NO"
  [ "${PACER_BUILD_CACHE:-1}" = 0 ] && return
  major="$(xcode_major)"
  [ "${major:-0}" -ge 26 ] || return
  dir="$(cas_dir)"
  mkdir -p "$dir" 2>/dev/null || return
  echo "COMPILATION_CACHE_ENABLE_CACHING=YES COMPILATION_CACHE_CAS_PATH=$dir" \
       "COMPILATION_CACHE_LIMIT_SIZE=${PACER_BUILD_CACHE_LIMIT:-20G}" \
       "SWIFT_ENABLE_PREFIX_MAPPING=YES CLANG_ENABLE_PREFIX_MAPPING=YES"
  # The settings are passed as words, so a worktree path with a space in it
  # gets the same-worktree cache only.
  case "$root" in
    "" | *" "*) return ;;
  esac
  if [ "$major" -ge 27 ]; then
    echo "SWIFT_OTHER_PREFIX_MAPPINGS=$root=/^worktree CLANG_OTHER_PREFIX_MAPPINGS=$root=/^worktree"
  fi
}

case "${1:-}" in
  prefix)
    ci || foreground || {
      command -v taskpolicy >/dev/null 2>&1 || exit 0
      if [ "${PACER_BUILD_QOS:-utility}" = background ]; then echo "taskpolicy -b"
      else echo "taskpolicy -c utility"; fi
    } ;;
  swift-jobs) ci || foreground || jobs_cap -j ;;
  xcode-jobs) ci || foreground || jobs_cap -jobs ;;
  xcode-cache) ci || xcode_cache "${2:-}" ;;
  cas-dir) cas_dir ;;
  *) echo "usage: build-env.sh prefix|swift-jobs|xcode-jobs|xcode-cache <worktree>|cas-dir" >&2; exit 2 ;;
esac
exit 0
