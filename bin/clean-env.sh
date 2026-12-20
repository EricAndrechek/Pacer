#!/usr/bin/env bash
# clean-env.sh <command> [arguments] — runs it with what an app has that was opened from the Dock, and
# with nothing of the shell that this runs in.
#
#   bin/clean-env.sh open -g /Applications/Pacer.app
#
# Launch Services gives an app the environment of whoever opens it (check-launch-environment.sh shows
# that). So a Pacer that was opened by an agent's `make install` had the variables of that Claude Code
# session: it took the session's CLAUDE_CODE_ENABLE_TELEMETRY for telemetry that the person had set up,
# and left its own out. Every script of ours that opens the person's Pacer goes through here
# (LaunchModeEnvironmentTests checks it).
set -euo pipefail

kept=()
for name in HOME USER LOGNAME SHELL TMPDIR SSH_AUTH_SOCK __CF_USER_TEXT_ENCODING; do
    [ -z "${!name:-}" ] || kept+=("${name}=${!name}")
done
exec /usr/bin/env -i ${kept[@]+"${kept[@]}"} PATH=/usr/bin:/bin:/usr/sbin:/sbin "$@"
