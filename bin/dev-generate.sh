#!/usr/bin/env bash
#
# dev-generate.sh — `xcodegen generate`, then install the tracked
# Package.resolved into the generated project, so xcodebuild resolves exactly
# the pinned versions (project.yml pins Sparkle and Sentry with exactVersion).
# The generated project is gitignored, so the file that used to be "committed"
# there never was; the root Package.resolved is the real one.
#
#   bin/dev-generate.sh            generate + install the tracked file
#   bin/dev-generate.sh --sync     after a build: if SwiftPM rewrote the
#                                  project's copy, copy it back and say so
#                                  (a changed pin is a diff to review, not drift)
set -euo pipefail
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"
TRACKED="Package.resolved"
INSIDE="Pacer.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved"

if [ "${1:-}" = "--sync" ]; then
  [ -f "$INSIDE" ] || exit 0
  if ! cmp -s "$TRACKED" "$INSIDE"; then
    cp "$INSIDE" "$TRACKED"
    echo "==> WARNING: the build changed the resolved packages; $TRACKED updated. Review and commit it with the project.yml change." >&2
  fi
  exit 0
fi

xcodegen generate "$@"
mkdir -p "$(dirname "$INSIDE")"
cp "$TRACKED" "$INSIDE"
