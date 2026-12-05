#!/usr/bin/env bash
#
# build-git-info.sh — the xcodebuild settings that tell a local build which
# commit it is, printed on one line:
#
#   PACER_GIT_DESCRIBE=v0.9.4-14-g9eb8c89 PACER_GIT_SHA=9eb8c89… PACER_GIT_DIRTY=0
#
# project.yml puts them in Info.plist (PacerGitDescribe, PacerGitSHA,
# PacerGitDirty), and the app labels itself from them: "0.9.4+14 · dev
# (9eb8c89)", with a `*` after the commit when dirty (AppVersionLabel). Used by
# bin/dev-install.sh, `make verify` and `make app`. Release builds do not call
# it: with the keys empty, a build shows its marketing version.
#
#   bin/build-git-info.sh [repo root]
#
# Values are empty without git, and the describe is empty with no version tag
# in reach (a shallow CI clone); the app still says "dev" then. Never fails:
# a build must not stop over its label.
set -uo pipefail

ROOT="${1:-$(cd "$(dirname "$0")/.." && pwd)}"
# Dirty means the code that ends up in the bundle differs from the commit, the
# same paths bin/dev-install.sh stamps (STAMP_PATHS), so an untracked
# screenshots/ folder does not count.
# shellcheck source=app-code-paths.sh
source "$(cd "$(dirname "$0")" && pwd)/app-code-paths.sh"
PATHS=("${APP_CODE_PATHS[@]}")

describe="" sha="" dirty=""
if sha="$(git -C "$ROOT" rev-parse HEAD 2>/dev/null)"; then
    describe="$(git -C "$ROOT" describe --tags --long --match 'v[0-9]*' 2>/dev/null || true)"
    if [ -n "$(git -C "$ROOT" status --porcelain -- "${PATHS[@]}" 2>/dev/null)" ]; then
        dirty=1
    else
        dirty=0
    fi
    # A build whose app code equals the nearest tag's IS that release, however
    # many docs/test/CI commits sit past it: say so ("0.9.13 · dev (sha)", not
    # "0.9.13+3"), so a Mac that installed right after a release does not read
    # as the release before it. Never for a dirty tree. The distance is zeroed,
    # which AppVersionLabel.parseDescribe already reads.
    if [ "$dirty" = 0 ] && [ -n "$describe" ]; then
        tag="${describe%-*-g*}"
        if [ "$tag" != "$describe" ] && git -C "$ROOT" diff --quiet "$tag" HEAD -- "${PATHS[@]}" 2>/dev/null; then
            describe="${tag}-0-g${describe##*-g}"
        fi
    fi
else
    sha=""
fi
# The nearest release tag is also the build's CFBundleShortVersionString.
# Without it a local build carries project.yml's placeholder (0.3.0), which is
# what Sparkle's "You're up to date … you are running version 0.3.0" and
# anything else reading the plist version showed. A release build is
# unaffected: release.yml writes the tag's version into project.yml itself.
marketing=""
last_tag="$(git -C "$ROOT" describe --tags --abbrev=0 --match 'v[0-9]*' 2>/dev/null || true)"
case "$last_tag" in v[0-9]*) marketing="MARKETING_VERSION=${last_tag#v}" ;; esac
printf 'PACER_GIT_DESCRIBE=%s PACER_GIT_SHA=%s PACER_GIT_DIRTY=%s %s\n' "$describe" "$sha" "$dirty" "$marketing"
