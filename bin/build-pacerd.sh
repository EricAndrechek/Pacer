#!/usr/bin/env bash
#
# build-pacerd.sh — the Rust program that goes into Pacer.app (docs/mac-app-design.md), from
# core/ into Vendor/pacerd/pacerd, where project.yml takes it from.
#
#   bin/build-pacerd.sh          for this Mac, which is what every local build needs
#   bin/build-pacerd.sh both     for Apple silicon and Intel, which a release needs
#   bin/build-pacerd.sh both release   the one of a release, the only one that tells its makers of
#                                crashes and its use, for which it needs some variables
#                                (core/install/build-mac.sh)
#
# `make vendor` runs it, so every build of the app has the core of its own checkout. Cargo
# knows what is up to date: 4 to 5 minutes of one core for any change, a second without one.
# Never from another worktree, as that one's core may be another.
#
# PACER_ENGINE_QUICK=1, which `make verify` sets, leaves out what makes the program small and a
# little faster and takes most of that time. It answers the same. `make app` and `make install`
# never set it: what somebody runs or measures is built as a release is.

set -euo pipefail
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="$REPO_ROOT/Vendor/pacerd"

case "${1:-native}" in
  native | both) ;;
  *) echo "usage: build-pacerd.sh [native|both] [release]" >&2; exit 2 ;;
esac

# On a runner of GitHub's it comes out of the cache (.github/actions/prepare-build), without what
# cargo would need to know that it is up to date.
if [ -n "${CI:-}" ] && [ -x "$DEST/pacerd" ]; then exit 0; fi

# As much of the Mac as Xcode gets (bin/build-env.sh): all cores, or half of them while the
# Mac is busy.
read -r _ jobs <<<"$("$REPO_ROOT/bin/build-env.sh" xcode-jobs)" || true
[ -z "${jobs:-}" ] || export CARGO_BUILD_JOBS="$jobs"

# Which of two engines of one version is the newer one, for an app that finds another one at its
# socket (`OlderEngine`): when core/ was last changed, in seconds since 1970. What is not committed
# does not count, and a folder without git says nothing.
PACER_BUILD="$(git -C "$REPO_ROOT" log -1 --format=%ct -- core 2>/dev/null || true)"
export PACER_BUILD
[ -n "$PACER_BUILD" ] || unset PACER_BUILD

if [ "${PACER_ENGINE_QUICK:-}" = 1 ]; then
  export CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
fi

"$REPO_ROOT/core/install/build-mac.sh" "$DEST" "${1:-native}" "${2:-}"
# Only when it is another one, or Xcode would copy it and sign it anew each time.
# pacer-gate stays as build-mac.sh wrote it (built from the gate profile): the rename is only
# pacer -> pacerd. PACER_GATE_PROGRAM is never set for the Mac build: the gate finds pacerd beside it.
if cmp -s "$DEST/pacer" "$DEST/pacerd"; then rm "$DEST/pacer"; else mv "$DEST/pacer" "$DEST/pacerd"; fi
