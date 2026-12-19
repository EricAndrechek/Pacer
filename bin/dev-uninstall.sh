#!/bin/bash
# Quit the GUI and remove Pacer.app from /Applications, its engine's login
# agent, and what is left of the Swift daemon that Pacer had long ago. What
# Pacer has stored and its logs stay.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ENGINE_LABEL="com.ericandrechek.pacer.engine"
LEGACY_DEV_LABEL="com.ericandrechek.pacer.daemon.dev"
LEGACY_SMAPP_LABEL="com.ericandrechek.pacer.daemon"
LEGACY_DEV_PLIST="$HOME/Library/LaunchAgents/${LEGACY_DEV_LABEL}.plist"
INSTALLED_APP="/Applications/Pacer.app"

echo "==> Pacer dev uninstall"

# Quit the GUI first so the bundle isn't held open by a running
# process when we rm -rf it. Discard the "was running" stdout — we
# don't re-open after an uninstall.
echo "==> Quitting any running Pacer.app GUI"
"${REPO_ROOT}/bin/dev-quit-app.sh" >/dev/null

echo "==> Ending the engine, and a legacy daemon (if present)"
for label in "${ENGINE_LABEL}" "${LEGACY_DEV_LABEL}" "${LEGACY_SMAPP_LABEL}"; do
    if launchctl print "gui/$(id -u)/${label}" >/dev/null 2>&1; then
        launchctl bootout "gui/$(id -u)/${label}" 2>/dev/null || true
        echo "    bootout: ${label}"
    fi
done

if [ -f "${LEGACY_DEV_PLIST}" ]; then
    echo "    removed: ${LEGACY_DEV_PLIST}"
    rm "${LEGACY_DEV_PLIST}"
fi

if [ -d "${INSTALLED_APP}" ]; then
    echo "==> Removing ${INSTALLED_APP}"
    rm -rf "${INSTALLED_APP}"
fi

echo
echo "Uninstall complete."
echo "What Pacer has stored and its logs are still there."
