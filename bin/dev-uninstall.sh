#!/bin/bash
# Quit the GUI and remove Pacer.app from /Applications and its engine's login
# agent. What Pacer has stored and its logs stay.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ENGINE_LABEL="com.ericandrechek.pacer.engine"
INSTALLED_APP="/Applications/Pacer.app"

echo "==> Pacer dev uninstall"

# Quit the GUI first so the bundle isn't held open by a running
# process when we rm -rf it. Discard the "was running" stdout — we
# don't re-open after an uninstall.
echo "==> Quitting any running Pacer.app GUI"
"${REPO_ROOT}/bin/dev-quit-app.sh" >/dev/null

echo "==> Ending the engine"
if launchctl print "gui/$(id -u)/${ENGINE_LABEL}" >/dev/null 2>&1; then
    launchctl bootout "gui/$(id -u)/${ENGINE_LABEL}" 2>/dev/null || true
    echo "    bootout: ${ENGINE_LABEL}"
fi

if [ -d "${INSTALLED_APP}" ]; then
    echo "==> Removing ${INSTALLED_APP}"
    rm -rf "${INSTALLED_APP}"
fi

echo
echo "Uninstall complete."
echo "What Pacer has stored and its logs are still there."
