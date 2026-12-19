#!/bin/bash
# Build, sign, notarize, and install Pacer for daily-driver dev use.
#
# Single-binary architecture: the old separate `PacerDaemon` LaunchAgent
# was retired; data collection now runs inside the app process. This
# script builds + signs + notarizes the .app, replaces /Applications/
# Pacer.app, and (idempotently) cleans up any leftover legacy daemon
# launchctl registration from prior installs. Re-opens Pacer.app at the
# end if it was running before the install.
#
# Flags:
#   --restore-app   Force re-opening Pacer.app at the end even if no
#                   GUI was running when the script started. Used by
#                   `make reinstall` to preserve the user's running
#                   app across the uninstall→install boundary.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="Pacer.app"
INSTALL_DIR="/Applications"
INSTALLED_APP="${INSTALL_DIR}/${APP_NAME}"
# Resolved after the build — the product dir under -derivedDataPath
# varies by Xcode version (newer emits <ddp>/Products/Debug, CI/older
# emits <ddp>/Build/Products/Debug). See the resolver below.
BUILD_OUTPUT=""

# Legacy daemon labels — retired in favor of in-process collection,
# but old installs may still have these registered. We bootout and
# remove any leftover plist on every install so the migration is
# automatic.
LEGACY_DEV_LABEL="com.ericandrechek.pacer.daemon.dev"
LEGACY_SMAPP_LABEL="com.ericandrechek.pacer.daemon"
LEGACY_DEV_PLIST="$HOME/Library/LaunchAgents/${LEGACY_DEV_LABEL}.plist"
LOG_DIR="$HOME/Library/Logs/Pacer"

RESTORE_APP=0
if [ "${1:-}" = "--restore-app" ]; then
    RESTORE_APP=1
fi

echo "==> Pacer dev install"
echo "    repo:   ${REPO_ROOT}"
echo "    target: ${INSTALLED_APP}"
echo "    logs:   ${LOG_DIR}"

# ---------------------------------------------------------------------------
# Signing configuration. Override via env to build under your OWN Apple
# Developer account — see CONTRIBUTING "Building and running it yourself".
#
#   PACER_SIGN_IDENTITY   codesign identity. Default: the maintainer's
#                         Developer ID. Set to your own
#                         "Developer ID Application: <Name> (<TEAMID>)".
#   PACER_TEAM_ID         Team ID used to prefix the App Group in the
#                         entitlements. Auto-derived from the "(TEAMID)"
#                         suffix of PACER_SIGN_IDENTITY when unset.
#   PACER_NOTARY_PROFILE  notarytool keychain profile. Default
#                         "pacer-notarization". Notarization only silences
#                         the TCC App-Management prompt / lets the build run
#                         on other Macs — set PACER_DEV_SKIP_NOTARIZE=1 to
#                         skip it for a local-only build.
# ---------------------------------------------------------------------------
DEFAULT_TEAM_ID="YZXWMJ5VBY"
PACER_SIGN_IDENTITY="${PACER_SIGN_IDENTITY:-Developer ID Application: Eric Andrechek (${DEFAULT_TEAM_ID})}"
PACER_NOTARY_PROFILE="${PACER_NOTARY_PROFILE:-pacer-notarization}"
if [ -z "${PACER_TEAM_ID:-}" ]; then
    # Parse the 10-char Team ID out of "...(TEAMID)"; fall back to default.
    PACER_TEAM_ID="$(printf '%s' "${PACER_SIGN_IDENTITY}" | sed -nE 's/.*\(([A-Z0-9]{10})\)$/\1/p')"
    PACER_TEAM_ID="${PACER_TEAM_ID:-${DEFAULT_TEAM_ID}}"
fi
echo "    signing: ${PACER_SIGN_IDENTITY}"
echo "    team:    ${PACER_TEAM_ID}"

# Fail early with an actionable message if the identity isn't in the
# keychain — otherwise codesign fails deeper in the script with a terser one.
if ! security find-identity -v -p codesigning 2>/dev/null | grep -qF "${PACER_SIGN_IDENTITY}"; then
    echo
    echo "ERROR: signing identity not found in your keychain:"
    echo "    ${PACER_SIGN_IDENTITY}"
    echo
    echo "To build under your own Apple Developer account, run:"
    echo "    PACER_SIGN_IDENTITY=\"Developer ID Application: <Your Name> (<TEAMID>)\" make install"
    echo "  The Team ID in parentheses is auto-detected and used to prefix the"
    echo "  App Group, so the app + widget share a container under your account."
    echo
    echo "List your available identities with:"
    echo "    security find-identity -v -p codesigning"
    echo
    echo "See CONTRIBUTING.md -> \"Building and running it yourself\"."
    exit 1
fi

# 1. Regenerate the Xcode project from project.yml so any source
#    additions (new files in App/Views/, new PacerCore modules) get
#    picked up. Skipped if no project.yml change since the last
#    generate — xcodegen handles that internally.
echo
echo "==> Regenerating Pacer.xcodeproj"
cd "${REPO_ROOT}"
bin/dev-seed-packages.sh
bin/dev-generate.sh

# 2. Build unsigned. project.yml sets CODE_SIGNING_ALLOWED=NO globally
#    so xcodebuild produces unsigned bundles (no provisioning profile
#    round-trip, no Apple Development cert). We sign manually below.
#
#    CFBundleVersion (CURRENT_PROJECT_VERSION) is stamped with the build
#    time as a unix timestamp, exactly like the release workflow does.
#    Sparkle orders updates by CFBundleVersion (its sparkle:version), so
#    the in-repo default of "1" sits *below* every published release's
#    timestamp — which made Sparkle offer to "update" a freshly-built
#    dev app back to the public DMG (silently replacing your local
#    build). Stamping the build time makes a fresh local build always
#    >= the latest release, so a manual "Check for Updates…" correctly
#    reports up to date. (Debug builds also suppress *automatic* checks
#    entirely — see PacerUpdater.swift — so this covers the manual path.)
#    The override applies to both the app and the widget extension, which
#    macOS requires to share a version.
DEV_BUILD_VERSION="$(date -u +%s)"
# Debug by default, the inner loop's build. `PACER_BUILD_CONFIGURATION=Release`
# (or `make install CONFIGURATION=Release`) builds what users run: the
# on-device forecast models run 15-18x slower in Debug, so judging their
# background back-scoring on a Debug install judges the wrong program.
BUILD_CONFIGURATION="${PACER_BUILD_CONFIGURATION:-Debug}"
case "${BUILD_CONFIGURATION}" in
    Debug|Release) ;;
    *) echo "ERROR: PACER_BUILD_CONFIGURATION must be Debug or Release, not ${BUILD_CONFIGURATION}"; exit 1 ;;
esac
# Which code this build is, for `bin/ship.sh soak` (written to the install
# stamp below). Captured before building: building and notarizing take
# minutes, and a commit made meanwhile must not be recorded as what was
# built. The same paths as the soak compares, which are everything that
# ends up in the bundle.
# Tests are not in the app, so a test-only change must not count as "the
# installed build differs from HEAD" (it blocked 0.9.12 on 2026-12-03).
# shellcheck source=app-code-paths.sh
source "${REPO_ROOT}/bin/app-code-paths.sh"
STAMP_PATHS=("${APP_CODE_PATHS[@]}")
build_commit=""
build_tree=""
if git -C "${REPO_ROOT}" rev-parse HEAD >/dev/null 2>&1; then
    build_commit="$(git -C "${REPO_ROOT}" rev-parse HEAD)"
    if [ -n "$(git -C "${REPO_ROOT}" status --porcelain -- "${STAMP_PATHS[@]}" 2>/dev/null)" ]; then
        build_tree=dirty
    else
        build_tree=clean
    fi
fi

# The same git state goes into Info.plist (bin/build-git-info.sh), so the app
# labels itself "0.9.4+14 · dev (9eb8c89)" rather than project.yml's
# placeholder version (AppVersionLabel). Empty without git: plain "dev".
read -r -a GIT_BUILD_SETTINGS <<< "$("${REPO_ROOT}/bin/build-git-info.sh" "${REPO_ROOT}")"
# A local Release build reports as production (Sentry release
# `<CFBundleShortVersionString>+<build>`, PostHog app_version): with the tag's
# version it would pass for the last release. Keep the placeholder there; a
# Debug build is told apart by its `@dev` release and `debug` build config.
if [ "${BUILD_CONFIGURATION}" != Debug ]; then
    kept=(); for s in "${GIT_BUILD_SETTINGS[@]}"; do case "$s" in MARKETING_VERSION=*) ;; *) kept+=("$s") ;; esac; done
    GIT_BUILD_SETTINGS=("${kept[@]}")
fi

echo
echo "==> Building Pacer.app (${BUILD_CONFIGURATION}, unsigned, build ${DEV_BUILD_VERSION})"
xcodebuild \
    -project Pacer.xcodeproj \
    -scheme Pacer \
    -configuration "${BUILD_CONFIGURATION}" \
    -destination 'platform=macOS' \
    -derivedDataPath "${REPO_ROOT}/Build" \
    CURRENT_PROJECT_VERSION="${DEV_BUILD_VERSION}" \
    COMPILER_INDEX_STORE_ENABLE=NO \
    "${GIT_BUILD_SETTINGS[@]}" \
    build \
    | (grep -E '(error:|warning:|FAILED|SUCCEEDED)' || true)
bin/dev-generate.sh --sync

# Locate the built bundle by its stable suffix. Both Xcode product-dir
# layouts end in Products/Debug/Pacer.app, so resolving by suffix is
# version-proof — a hardcoded path breaks whenever the maintainer's and
# CI's toolchains disagree on the <derivedDataPath>/[Build/]Products nesting.
BUILD_OUTPUT="$(find "${REPO_ROOT}/Build" -type d -name "${APP_NAME}" -path "*/Products/${BUILD_CONFIGURATION}/*" | head -1)"
if [ -z "${BUILD_OUTPUT}" ] || [ ! -d "${BUILD_OUTPUT}" ]; then
    echo "ERROR: build did not produce ${APP_NAME} under ${REPO_ROOT}/Build"
    find "${REPO_ROOT}/Build" -name "${APP_NAME}" -type d 2>/dev/null | head -5
    exit 1
fi
echo "    built: ${BUILD_OUTPUT}"

# 2b. Sign every program in it with Developer ID Application, as releases are.
#     Apple Development-signed ones don't get a csreq blob written into TCC.db;
#     Developer ID writes one, and the grant persists across launches.
echo
echo "==> Signing with ${PACER_SIGN_IDENTITY}"
PACER_TEAM_ID="${PACER_TEAM_ID}" "${REPO_ROOT}/bin/sign-app.sh" "${BUILD_OUTPUT}" "${PACER_SIGN_IDENTITY}"
echo "    signed."

# 2c. Notarize. Apple's notary service issues a ticket the system
#     stapler then attaches to the bundle. Without notarization the
#     "would like to access data from other apps" prompt fires on
#     every launch even with Developer ID signing.
#
# `PACER_DEV_SKIP_NOTARIZE=1` skips this whole step. Use only for
# rapid local-only perf iteration — the resulting bundle works on
# this machine for the running user (Developer ID + Gatekeeper grant
# is enough) but will trip TCC's "App Management" prompt on every
# launch and won't open on other machines. The NEXT non-skip install
# re-notarizes and clears the prompt.
NOTARY_PROFILE="${PACER_NOTARY_PROFILE}"
NOTARY_ZIP="$(mktemp -d)/Pacer.zip"

if [ "${PACER_DEV_SKIP_NOTARIZE:-0}" = "1" ]; then
    echo
    echo "==> Skipping notarization (PACER_DEV_SKIP_NOTARIZE=1)"
    echo "    note: TCC App-Management prompt may fire on launch"
else

# Notarize straight from the App Store Connect API key in keys/ when it is
# there, the way CI does with its NOTARY_* secrets. The keychain profile is a
# login-Keychain item readable only while the Mac is unlocked: an install
# from a session while the screen was locked failed with "No Keychain
# password item found", which reads exactly like a deleted profile. The key
# needs no keychain. keys/ lives only in the main checkout (worktrees never
# get a copy, see .worktreeinclude), so it is looked for there too. KEY_ID
# and ISSUER_ID are read out of keys/.env rather than sourcing it, so the
# file's other secrets (CERTIFICATE_PASSWORD) never enter this environment.
MAIN_ROOT="$(cd "$(git -C "${REPO_ROOT}" rev-parse --path-format=absolute --git-common-dir)/.." && pwd)"
NOTARY_AUTH=()
for KEYS_DIR in "${REPO_ROOT}/keys" "${MAIN_ROOT}/keys"; do
    # `|| true`: with no match `ls` fails, and under `set -euo pipefail` that
    # would end the install with no message.
    KEYS_P8="$(ls "${KEYS_DIR}"/AuthKey_*.p8 2>/dev/null | head -1 || true)"
    [ -f "${KEYS_DIR}/.env" ] && [ -n "${KEYS_P8}" ] || continue
    KEY_ID="$(sed -n 's/^KEY_ID=//p' "${KEYS_DIR}/.env" | head -1 | tr -d "\"'")"
    ISSUER_ID="$(sed -n 's/^ISSUER_ID=//p' "${KEYS_DIR}/.env" | head -1 | tr -d "\"'")"
    if [ -n "${KEY_ID}" ] && [ -n "${ISSUER_ID}" ]; then
        NOTARY_AUTH=(--key "${KEYS_P8}" --key-id "${KEY_ID}" --issuer "${ISSUER_ID}")
        NOTARY_VIA="the API key in ${KEYS_DIR/#${HOME}/~}"
        break
    fi
done
if [ ${#NOTARY_AUTH[@]} -eq 0 ]; then
    NOTARY_AUTH=(--keychain-profile "${NOTARY_PROFILE}")
    NOTARY_VIA="keychain profile ${NOTARY_PROFILE}"
fi

echo
echo "==> Notarizing with Apple (${NOTARY_VIA})"

# Keep what notarytool says. A 403 "required agreement is missing or has
# expired" (Apple wants a new developer agreement accepted) used to be
# swallowed here and then reported, if at all, as "profile not found".
if ! NOTARY_CHECK="$(xcrun notarytool history "${NOTARY_AUTH[@]}" 2>&1)"; then
    if printf '%s' "${NOTARY_CHECK}" | grep -q "403"; then
        echo "ERROR: Apple refused notarization (HTTP 403):"
        printf '%s\n' "${NOTARY_CHECK}" | grep -m1 -iE 'error' | sed 's/^/    /'
        echo "If it mentions an agreement, the team's Account Holder must accept it at"
        echo "developer.apple.com → Account → Agreements. Until then, PACER_DEV_SKIP_NOTARIZE=1"
        echo "installs locally (with the App Management prompt on launch)."
        exit 1
    fi
    echo "ERROR: notarization credentials not usable ($(printf '%s\n' "${NOTARY_CHECK}" | grep -m1 -iE 'error|status' || echo 'credential check failed'))."
    if [ "${NOTARY_AUTH[0]}" = "--keychain-profile" ]; then
        echo "No keys/.env + keys/AuthKey_*.p8 here or in the main checkout, so the"
        echo "keychain profile '${NOTARY_PROFILE}' was used. It is readable only while"
        echo "the Mac is unlocked; if it is, set it up once with:"
        echo "  xcrun notarytool store-credentials ${NOTARY_PROFILE} \\"
        echo "      --key /path/to/AuthKey_<KEY_ID>.p8 \\"
        echo "      --key-id <KEY_ID> --issuer <ISSUER_UUID>"
        echo "Get the .p8 + Key ID + Issuer ID from App Store Connect →"
        echo "Users and Access → Integrations → Team Keys."
    else
        echo "Check KEY_ID, ISSUER_ID and the .p8 in keys/ against App Store Connect →"
        echo "Users and Access → Integrations → Team Keys."
    fi
    echo
    echo "For rapid local-only iteration without notarization:"
    echo "  PACER_DEV_SKIP_NOTARIZE=1 make install"
    exit 1
fi

ditto -c -k --keepParent "${BUILD_OUTPUT}" "${NOTARY_ZIP}"

NOTARY_OUTPUT="$(xcrun notarytool submit "${NOTARY_ZIP}" \
    "${NOTARY_AUTH[@]}" \
    --wait 2>&1)"
NOTARY_EXIT=$?

echo "${NOTARY_OUTPUT}" | grep -E '(id:|status:|message:)' | head -10
rm -f "${NOTARY_ZIP}"

if [ ${NOTARY_EXIT} -ne 0 ] || ! echo "${NOTARY_OUTPUT}" | grep -q 'status: Accepted'; then
    SUBMISSION_ID="$(echo "${NOTARY_OUTPUT}" | awk '/^  id:/ {print $2; exit}')"
    echo "ERROR: notarization did not succeed."
    if [ -n "${SUBMISSION_ID}" ]; then
        echo "Fetch the rejection log with:"
        echo "  xcrun notarytool log ${SUBMISSION_ID} --keychain-profile ${NOTARY_PROFILE}"
    fi
    exit 1
fi

xcrun stapler staple "${BUILD_OUTPUT}" 2>&1 | tail -3
xcrun stapler validate "${BUILD_OUTPUT}" 2>&1 | tail -1
fi  # PACER_DEV_SKIP_NOTARIZE

# 3a. Quit Pacer.app if running, capturing whether it was so we can
#     re-open at the end. Its crash relauncher (#412) is stopped first, so
#     a quit that ends in SIGKILL is never relaunched mid-install; the
#     `open -g` at the end starts the new build, which starts a new one.
echo
echo "==> Quitting any running Pacer.app GUI"
APP_WAS_RUNNING="$("${REPO_ROOT}/bin/dev-quit-app.sh")"

# 3a'. Migrate SwiftData store + UserDefaults plist from the legacy
#      `group.com.ericandrechek.pacer` container to the new TeamID-
#      prefixed `YZXWMJ5VBY.com.ericandrechek.pacer` container.
#
#      Why we do this in shell at this point in the install:
#        - The OLD app/widget processes are guaranteed quit (step 3a).
#        - The NEW app bundle isn't yet copied to /Applications, so its
#          widget extension cannot launch and pre-create an empty new
#          container that would then race a shell `cp`.
#        - Idempotent: skipped if the new container already has data, so
#          re-running `make install` after a successful migration is a
#          no-op.
#
#      The legacy `group.X` prefix triggers the macOS Sequoia App
#      Management TCC prompt on every launch; the new TeamID-prefixed
#      identifier does not. See docs/research/tcc-app-management.md.
LEGACY_CONTAINER="$HOME/Library/Group Containers/group.com.ericandrechek.pacer"
NEW_CONTAINER="$HOME/Library/Group Containers/YZXWMJ5VBY.com.ericandrechek.pacer"

if [ -f "${LEGACY_CONTAINER}/pacer.sqlite" ] && [ ! -f "${NEW_CONTAINER}/pacer.sqlite" ]; then
    echo
    echo "==> Migrating SwiftData store from legacy container"
    mkdir -p "${NEW_CONTAINER}"
    # Copy the live SQLite plus the WAL/SHM sidecars so SwiftData picks
    # up uncheckpointed writes too. Use cp -p to preserve mtimes — the
    # daemon's `JSONLFileCursor` uses sample timestamps, not file mtimes,
    # so this is cosmetic, but keeps audit logs sensible.
    cp -p "${LEGACY_CONTAINER}/pacer.sqlite" "${NEW_CONTAINER}/"
    [ -f "${LEGACY_CONTAINER}/pacer.sqlite-wal" ] && \
        cp -p "${LEGACY_CONTAINER}/pacer.sqlite-wal" "${NEW_CONTAINER}/"
    [ -f "${LEGACY_CONTAINER}/pacer.sqlite-shm" ] && \
        cp -p "${LEGACY_CONTAINER}/pacer.sqlite-shm" "${NEW_CONTAINER}/"
    size=$(wc -c <"${NEW_CONTAINER}/pacer.sqlite" | tr -d ' ')
    echo "    copied pacer.sqlite (${size} bytes)"
fi

# UserDefaults plist for an App Group lives at
#   <container>/Library/Preferences/<group-id>.plist
# Filename mirrors the suite identifier, so we copy *and* rename. The
# new app's UserDefaults(suiteName: PacerStore.appGroupIdentifier) reads
# this on first launch.
LEGACY_PREFS="${LEGACY_CONTAINER}/Library/Preferences/group.com.ericandrechek.pacer.plist"
NEW_PREFS="${NEW_CONTAINER}/Library/Preferences/YZXWMJ5VBY.com.ericandrechek.pacer.plist"
if [ -f "${LEGACY_PREFS}" ] && [ ! -f "${NEW_PREFS}" ]; then
    echo "==> Migrating UserDefaults plist"
    mkdir -p "$(dirname "${NEW_PREFS}")"
    cp -p "${LEGACY_PREFS}" "${NEW_PREFS}"
    echo "    copied $(basename "${LEGACY_PREFS}") -> $(basename "${NEW_PREFS}")"
fi

# 3b. Migrate away from any leftover legacy daemon. Old installs had
#     a `com.ericandrechek.pacer.daemon.dev` LaunchAgent that's no
#     longer part of this architecture; bootout the label and remove
#     the plist so we don't have a zombie daemon racing the new
#     in-process collection.
echo
echo "==> Cleaning up legacy daemon registration (if present)"
bootout_label() {
    local label="$1"
    if launchctl print "gui/$(id -u)/${label}" >/dev/null 2>&1; then
        launchctl bootout "gui/$(id -u)/${label}" 2>/dev/null || true
        echo "    bootout: ${label}"
    fi
}
bootout_label "${LEGACY_DEV_LABEL}"
bootout_label "${LEGACY_SMAPP_LABEL}"

if [ -f "${LEGACY_DEV_PLIST}" ]; then
    rm -f "${LEGACY_DEV_PLIST}"
    echo "    removed: ${LEGACY_DEV_PLIST}"
fi

# Kill any orphan daemon process that bootout couldn't reach (e.g. one
# launched directly via the old `make daemon-fg` flow before this
# refactor).
DAEMON_PATH_REGEX='/Pacer\.app/Contents/Library/LaunchServices/PacerDaemon$'
if pids="$(pgrep -f "${DAEMON_PATH_REGEX}" 2>/dev/null)" && [ -n "${pids}" ]; then
    # shellcheck disable=SC2086 -- intentional word-split on PID list
    kill -TERM ${pids} 2>/dev/null || true
    sleep 2
    if pids="$(pgrep -f "${DAEMON_PATH_REGEX}" 2>/dev/null)" && [ -n "${pids}" ]; then
        # shellcheck disable=SC2086
        kill -KILL ${pids} 2>/dev/null || true
    fi
    echo "    killed orphan daemon process(es)"
fi

# 4. Replace the installed app. /Applications is user-owned on macOS
#    for non-system apps, and this script explicitly targets just the
#    Pacer.app inside it.
echo
echo "==> Installing to ${INSTALLED_APP}"
# Whole and at once, as Sparkle does it: macOS starts the engine again by itself as soon as it
# has seen its file replaced, and must never find half a file there.
INCOMING="${INSTALL_DIR}/.Pacer.incoming"
rm -rf "${INCOMING}"
cp -R "${BUILD_OUTPUT}" "${INCOMING}"
rm -rf "${INSTALLED_APP}"
mv "${INCOMING}" "${INSTALLED_APP}"

# 5. Ensure log directory exists. The app process writes its own
#    timestamped log lines into PacerDaemon.err.log here (the file
#    name is kept for backwards compat with `make logs`).
echo
echo "==> Preparing log directory at ${LOG_DIR}"
mkdir -p "${LOG_DIR}"

# Record which code this install is, for `bin/ship.sh soak`: it checks that
# the code being tagged is the code that soaked. That's a content check,
# because a squash merge restamps every commit with the merge time, so
# comparing times always looked newer than the install. Outside the bundle:
# writing into the signed app would break its signature.
# The commit and tree state were captured before the build (above). Without
# git there is nothing to record, and the previous install's stamp would
# describe a build that is no longer here, so it goes.
INSTALL_STAMP="${LOG_DIR}/installed-commit"
if [ -n "${build_commit}" ]; then
    printf '%s %s %s\n' "${build_commit}" "${build_tree}" "$(date +%s)" > "${INSTALL_STAMP}"
else
    rm -f "${INSTALL_STAMP}"
fi

if [ "${APP_WAS_RUNNING}" = "1" ] || [ "${RESTORE_APP}" = "1" ]; then
    echo
    echo "==> Re-opening Pacer.app in the background (was running before install)"
    # -g: do NOT bring Pacer to the front. A dev install can run many times
    # an hour while the maintainer is working in another app, and each
    # foreground relaunch pulls focus off whatever they were doing and drags
    # the window onto the active Space. Pacer is a background agent
    # (LSUIElement) whose window is meant to sit where it was left, so
    # activating it on relaunch was never right — it was just the default.
    open -g "${INSTALLED_APP}"
fi

echo
echo "Done. Open the dashboard with: make open"
echo "Tail logs with:                make logs"
echo "Status check:                  make status"
