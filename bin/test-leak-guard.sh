#!/bin/bash
# Test leak guard. `before <file>` records what a test run could leave behind;
# `after <file>` compares and fails (exit 1) naming anything new.
#
# Tests write into a private per-process root (`pacer-tests-<pid>-*`, see
# PacerCore/Sources/PacerTestSandboxC) that is removed at exit, so a run should
# add NOTHING to the user temp dir or to ~/Library/Preferences. This is the half
# that notices when a test goes around the sandbox. Plain `ls`, no deep walks.
#
# Only the shapes the leaks actually had are checked, not every new entry:
# other programs legitimately create files in $TMPDIR while a test run goes on.
set -u
mode="${1:-}"; file="${2:-}"
[ -n "$mode" ] && [ -n "$file" ] || { echo "usage: $0 before|after <snapshot-file>" >&2; exit 2; }
tmp="${TMPDIR:-/tmp}"
prefs="$HOME/Library/Preferences"

snapshot() {
  { ls -A "$tmp" 2>/dev/null | sed 's|^|tmp/|'
    ls -A "$prefs" 2>/dev/null | sed 's|^|prefs/|'; } | LC_ALL=C sort
}

# A leak-shaped name: pacer-*, *Tests-<UUID>, <UUID>[.ext], and a defaults plist
# made by a test. What is named after a process that still runs is another run's,
# not a leak: a Swift test root, or a folder of the core's tests (`pacer-cli-<pid>-0`).
suspect() {
  local where="${1%%/*}" name="${1#*/}"
  case "$where" in
    tmp)
      case "$name" in
        pacer-*)
          local part
          for part in ${name//-/ }; do
            case "$part" in *[!0-9]*|?|??) ;; *) kill -0 "$part" 2>/dev/null && return 1 ;; esac
          done
          return 0 ;;
        *Tests-[0-9A-F]*-*-*-*-*) return 0 ;;
      esac
      [[ "$name" =~ ^[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}(\..*)?$ ]] ;;
    prefs)
      [[ "$name" =~ [0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}\.plist$ ]] \
        || [[ "$name" == pacer.test*.plist ]] ;;
  esac
}

case "$mode" in
  before) snapshot > "$file" ;;
  after)
    new=$(snapshot | LC_ALL=C comm -13 "$file" - | while IFS= read -r e; do suspect "$e" && echo "$e"; done)
    if [ -n "$new" ]; then
      echo "TEST LEAK: this run left files on the machine (tests must use TestSandbox, not the shared temp dir):" >&2
      echo "$new" | sed -e 's|^tmp/|  '"$tmp"'/|' -e 's|^prefs/|  '"$prefs"'/|' >&2
      exit 1
    fi
    echo "leak guard: nothing left behind" ;;
  *) echo "unknown mode $mode" >&2; exit 2 ;;
esac
