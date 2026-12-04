#!/usr/bin/env bash
#
# dev-seed-packages.sh — give a worktree with no resolved Swift packages a copy
# of another worktree's, before `make verify` builds. A no-op when this one
# already has them, and under CI.
#
# A fresh worktree's first xcodebuild resolves Sentry and Sparkle into
# Build/SourcePackages: 3.7 GB, 3.4 GB of it Sentry's prebuilt frameworks for
# every Apple platform, unzipped again for every worktree from SwiftPM's
# download cache, or downloaded first whenever a newer Sentry is out (the
# first resolve on a machine took 50 s). An APFS clone (`cp -c`) of a worktree
# that already has them is instant and shares that worktree's disk blocks, so
# the copy costs no space until one side changes.
#
# The versions are pinned (project.yml exactVersion, tracked Package.resolved
# at the repo root), so every worktree wants the same packages. A donor is
# only used when its resolved revisions equal the tracked file's: a donor
# resolved for an older pin (main's seed, after a Sentry bump) is skipped, and
# the first worktree that resolves the new pin becomes the donor for the rest.
# Each stale tree refreshes itself on its own next build (xcodebuild sees the
# new pin), once.
#
# The donor is the main checkout first, then any other worktree, and never one
# with an xcodebuild running against it: a clone taken mid-resolve could be
# half-written. The copy's workspace-state.json names each binary artifact by
# absolute path, inside the donor; those paths are rewritten to this worktree,
# or every build here would link the donor's copy and break when it goes.

set -euo pipefail
[ -n "${CI:-}" ] && exit 0
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

STATE="Build/SourcePackages/workspace-state.json"
RESOLVED="Pacer.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved"
# Resolved already, or a resolve of its own was started here: leave it be.
[ -e Build/SourcePackages ] && exit 0

busy() { # <worktree>: is an xcodebuild using its Build folder right now?
  pgrep -f -- "-derivedDataPath $1/Build" >/dev/null 2>&1
}

pins() { grep -E '"(identity|revision)"' "$1" | tr -d ' ' | sort; }

donor=""
while IFS= read -r line; do
  case "$line" in
    "worktree "*)
      wt="${line#worktree }"
      [ "$wt" = "$REPO_ROOT" ] && continue
      [ -f "$wt/$STATE" ] && [ -f "$wt/$RESOLVED" ] || continue
      [ "$(pins "$wt/$RESOLVED")" = "$(pins Package.resolved)" ] || continue
      busy "$wt" && continue
      donor="$wt"; break ;;   # `git worktree list` names the main checkout first
  esac
done < <(git worktree list --porcelain)

[ -n "$donor" ] || exit 0   # no donor on this pin: xcodebuild resolves here, and this tree becomes one

echo "==> cloning resolved Swift packages from $donor (APFS clone, no extra disk)"
rm -rf Build/SourcePackages.seeding
mkdir -p Build
if ! cp -cR "$donor/Build/SourcePackages" Build/SourcePackages.seeding 2>/dev/null; then
  rm -rf Build/SourcePackages.seeding
  exit 0                     # another volume, no clone: let xcodebuild download
fi
# The donor's artifact paths, rewritten to ours. (Worktrees live inside the
# main checkout, so check for the donor's Build folder, not its root.)
sed -i '' "s#\"$donor/Build/SourcePackages/#\"$REPO_ROOT/Build/SourcePackages/#g" \
  Build/SourcePackages.seeding/workspace-state.json
if grep -qF "\"$donor/Build/" Build/SourcePackages.seeding/workspace-state.json; then
  echo "==> the copy still names $donor; not using it"
  rm -rf Build/SourcePackages.seeding
  exit 0
fi
mv Build/SourcePackages.seeding Build/SourcePackages
