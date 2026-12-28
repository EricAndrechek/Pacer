#!/usr/bin/env bash
#
# old-command-path.sh: has Contents/Helpers/PacerCLI.app/Contents/MacOS/pacer lead to the engine,
# Contents/MacOS/pacerd, which is the same program and does what `pacer` does in a terminal.
#
#   bin/old-command-path.sh <Pacer.app/Contents>           what project.yml runs in each build
#   bin/old-command-path.sh --check <Pacer.app/Contents>   whether it leads there
#
# Pacer 0.9 had the command at that path as an app of its own. Homebrew's cask links
# /opt/homebrew/bin/pacer to it, and so does whatever somebody made by hand, and Sparkle replaces
# the app without Homebrew knowing. With the path gone, `pacer` is gone from their terminals and
# scripts, and the cask no longer installs.
#
# Two links, as one is not enough: codesign takes a folder PacerCLI.app for an app, and refuses to
# sign Pacer where that has nothing but a link in it. So PacerCLI.app is a link itself, to a plain
# folder among the resources. Links that stay inside the app are sealed by its signature, and
# Sparkle's deltas have them (docs/releasing.md, "The command's old path").

set -euo pipefail

OLD=Helpers/PacerCLI.app/Contents/MacOS/pacer
if [ "${1:-}" = "--check" ]; then
  cd "${2:?usage: old-command-path.sh --check <Pacer.app/Contents>}"
  if [ -x "$OLD" ] && [ "$OLD" -ef MacOS/pacerd ]; then
    OLD_GATE="$(dirname "$OLD")/pacer-gate"
    if [ -x "$OLD_GATE" ] && [ "$OLD_GATE" -ef MacOS/pacer-gate ]; then exit 0; fi
    echo "old-command-path.sh: $OLD_GATE does not lead to MacOS/pacer-gate" >&2
    exit 1
  fi
  echo "old-command-path.sh: $OLD does not lead to MacOS/pacerd" >&2
  exit 1
fi

cd "${1:?usage: old-command-path.sh [--check] <Pacer.app/Contents>}"
mkdir -p Helpers Resources/command/Contents/MacOS
# A build folder can still have 0.9's app there, and a link would be made inside of it.
[ -L Helpers/PacerCLI.app ] || rm -rf Helpers/PacerCLI.app
ln -sfn ../../../../MacOS/pacerd Resources/command/Contents/MacOS/pacer
# What a Homebrew link to the command's folder finds beside `pacer`, as the plugin looks for it there.
ln -sfn ../../../../MacOS/pacer-gate Resources/command/Contents/MacOS/pacer-gate
ln -sfn ../Resources/command Helpers/PacerCLI.app
