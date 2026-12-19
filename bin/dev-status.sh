#!/bin/bash
# Print a one-screen summary of the dev install state — useful both
# when something feels off and as the first thing AI checks before
# diving into specific issues.
set -euo pipefail

INSTALLED_APP="/Applications/Pacer.app"
LOG_DIR="$HOME/Library/Logs/Pacer"
ENGINE_DIR="$HOME/Library/Application Support/pacer-core"
ENGINE_LABEL="com.ericandrechek.pacer.engine"

# Of the Swift daemon that Pacer had long ago.
LEGACY_DEV_LABEL="com.ericandrechek.pacer.daemon.dev"
LEGACY_SMAPP_LABEL="com.ericandrechek.pacer.daemon"

bold() { printf "\033[1m%s\033[0m\n" "$1"; }
ok()   { printf "  \033[32mok\033[0m  %s\n" "$1"; }
warn() { printf "  \033[33m??\033[0m  %s\n" "$1"; }
fail() { printf "  \033[31m!!\033[0m  %s\n" "$1"; }

bold "Pacer dev install status"

# Installed app
if [ -d "${INSTALLED_APP}" ]; then
    mtime=$(stat -f "%Sm" -t "%Y-%m-%d %H:%M" "${INSTALLED_APP}" 2>/dev/null || echo "?")
    ok "${INSTALLED_APP} exists (modified ${mtime})"
else
    fail "${INSTALLED_APP} not installed (run: make install)"
fi

# Running app process
echo
bold "App process"
if pid=$(pgrep -f '/Pacer\.app/Contents/MacOS/Pacer$' 2>/dev/null) && [ -n "${pid}" ]; then
    ok "Pacer.app running (pid $(echo "${pid}" | tr '\n' ' '))"
else
    warn "Pacer.app not running — open it (or 'make open')"
fi

# What counts, whether or not the app is open (docs/mac-app-design.md)
echo
bold "Engine"
if launchctl print "gui/$(id -u)/${ENGINE_LABEL}" >/dev/null 2>&1; then
    ok "macOS runs it (${ENGINE_LABEL})"
else
    warn "not registered with macOS: it runs while the app is open, or is another Pacer's"
fi
if version=$(curl -fsS --max-time 3 --unix-socket "${ENGINE_DIR}/pacer.sock" http://localhost/healthz 2>/dev/null); then
    ok "answers: ${version}"
else
    fail "no answer at ${ENGINE_DIR}/pacer.sock"
fi
if [ -d "${ENGINE_DIR}" ]; then
    ok "its data: $(du -sh "${ENGINE_DIR}" 2>/dev/null | cut -f1 | tr -d ' ') in ${ENGINE_DIR}"
fi

echo
bold "Migration check (legacy daemon should NOT be present)"
legacy_found=0
for label in "${LEGACY_DEV_LABEL}" "${LEGACY_SMAPP_LABEL}"; do
    if launchctl print "gui/$(id -u)/${label}" >/dev/null 2>&1; then
        fail "${label} is still registered — run 'make reinstall' to clean up"
        legacy_found=1
    fi
done
if [ ${legacy_found} -eq 0 ]; then
    ok "no legacy daemon registrations"
fi

# Logs
echo
bold "Logs"
if [ -d "${LOG_DIR}" ]; then
    for f in Pacer.err.log; do
        if [ -f "${LOG_DIR}/${f}" ]; then
            size=$(wc -c <"${LOG_DIR}/${f}" | tr -d ' ')
            mtime=$(stat -f "%Sm" -t "%Y-%m-%d %H:%M:%S" "${LOG_DIR}/${f}" 2>/dev/null || echo "?")
            ok "${LOG_DIR}/${f} (${size} bytes, modified ${mtime})"
        else
            warn "${LOG_DIR}/${f} not yet created"
        fi
    done
else
    warn "${LOG_DIR} does not exist (app hasn't started)"
fi

# Recent log lines (most useful for AI debugging)
echo
bold "Recent app log (last 10 lines)"
if [ -f "${LOG_DIR}/Pacer.err.log" ]; then
    tail -n 10 "${LOG_DIR}/Pacer.err.log" | sed 's/^/  /'
else
    echo "  (no log yet)"
fi
