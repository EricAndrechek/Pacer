#!/usr/bin/env bash
#
# sign-app.sh — sign a built Pacer.app, for bin/dev-install.sh and .github/workflows/release.yml.
# One script, so that what is installed here and what is released are signed alike.
#
#   bin/sign-app.sh <Pacer.app> <identity>
#   PACER_TEAM_ID=<team>   prefix of the App Group, for a build under another developer account
#
# The identity `-` signs for nobody: enough to check the seal of a build without a certificate.
# macOS gives such a build no App Group, so it is not one to run.
#
# Inside-out, the deepest first, so that each bundle's seal covers what is in it. Not `--deep`:
# it writes over the signatures inside, and Apple's documentation calls it deprecated.

set -euo pipefail
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="${1:?usage: sign-app.sh <Pacer.app> <identity>}"
IDENTITY="${2:?usage: sign-app.sh <Pacer.app> <identity>}"
DEFAULT_TEAM_ID="YZXWMJ5VBY"
TEAM_ID="${PACER_TEAM_ID:-$DEFAULT_TEAM_ID}"

# The App Group in the entitlements carries the Team ID in front: macOS resolves the group's
# folder only when that is the team of the certificate. `AppGroup` derives the same name from
# the signed entitlement, so no source edits are needed for another team, only other copies of
# these files. The tracked ones stay as they are.
ENTITLEMENTS="$(mktemp -d)"
trap 'rm -rf "$ENTITLEMENTS"' EXIT
for file in App/Pacer.entitlements Widgets/PacerWidgets.entitlements Engine/pacerd.entitlements; do
  sed "s/${DEFAULT_TEAM_ID}\.com\.ericandrechek\.pacer/${TEAM_ID}.com.ericandrechek.pacer/g" \
    "$REPO_ROOT/$file" > "$ENTITLEMENTS/$(basename "$file")"
done

# The same folder, where the engine writes what the widgets are drawn from.
if [ "$TEAM_ID" != "$DEFAULT_TEAM_ID" ]; then
  sed -i '' "s/${DEFAULT_TEAM_ID}\.com\.ericandrechek\.pacer/${TEAM_ID}.com.ericandrechek.pacer/g" \
    "$APP/Contents/Library/LaunchAgents/com.ericandrechek.pacer.engine.plist"
fi

# sign <path> [name of an entitlements file [identifier]]
sign() {
  # The hardened runtime and Apple's timestamp are what notarization asks for.
  local args=(--force --options runtime --sign "$IDENTITY")
  if [ "$IDENTITY" = "-" ]; then args+=(--timestamp=none); else args+=(--timestamp); fi
  [ -z "${2:-}" ] || args+=(--entitlements "$ENTITLEMENTS/$2")
  [ -z "${3:-}" ] || args+=(--identifier "$3")
  codesign "${args[@]}" "$1"
}

# Dylibs: Debug builds have some (Pacer.debug.dylib, PacerWidgets.debug.dylib,
# __preview.dylib), which dyld loads only with the Team ID of the program.
while IFS= read -r dylib; do
  sign "$dylib"
done < <(find "$APP" -name "*.dylib" -type f)

# Sparkle.framework has services and programs in it (Downloader.xpc, Installer.xpc, Autoupdate,
# Updater.app), which it starts only when they have the app's Team ID. Its README gives this
# order.
SPARKLE="$APP/Contents/Frameworks/Sparkle.framework"
if [ -d "$SPARKLE" ]; then
  while IFS= read -r xpc; do
    program="$xpc/Contents/MacOS/$(basename "$xpc" .xpc)"
    [ ! -e "$program" ] || sign "$program"
    sign "$xpc"
  done < <(find "$SPARKLE" -name "*.xpc" -type d)
  for helper in "$SPARKLE/Versions/Current/Autoupdate" "$SPARKLE/Versions/Current/Updater.app"; do
    [ ! -e "$helper" ] || sign "$helper"
  done
  sign "$SPARKLE"
fi

# Every other framework (Sentry): nothing nested, one signature each. One without fails
# notarization, so a new package that embeds one is covered here without anyone's doing.
while IFS= read -r framework; do
  [ "$(basename "$framework")" = "Sparkle.framework" ] || sign "$framework"
done < <(find "$APP/Contents/Frameworks" -maxdepth 1 -name "*.framework" -type d)

# PacerCore's resources, in the app and the widgets.
WIDGETS="$APP/Contents/PlugIns/PacerWidgets.appex"
for contents in "$APP/Contents" "$WIDGETS/Contents"; do
  bundle="$contents/Resources/PacerCore_PacerCore.bundle"
  [ ! -e "$bundle" ] || sign "$bundle"
done

sign "$WIDGETS/Contents/MacOS/PacerWidgets" PacerWidgets.entitlements
sign "$WIDGETS" PacerWidgets.entitlements

# The engine, by the app's own identifier: macOS then takes its notifications and its login item
# for the app's, where by another one it refuses them (docs/research/macos-background-agent.md).
APP_ID="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$APP/Contents/Info.plist")"
sign "$APP/Contents/MacOS/pacerd" pacerd.entitlements "$APP_ID"

# The gate, which agents start for a gate and a status: no entitlements, and its own identifier.
sign "$APP/Contents/MacOS/pacer-gate"

# The app last, so that its signature covers everything above.
sign "$APP" Pacer.entitlements

# Without it an update takes `pacer` away from everybody whom Homebrew gave it.
"$REPO_ROOT/bin/old-command-path.sh" --check "$APP/Contents"
codesign --verify --deep --strict --verbose=2 "$APP"
# By name too: --deep says nothing of one that is missing.
codesign --verify --strict --verbose=2 "$APP/Contents/MacOS/pacerd"
codesign --verify --strict --verbose=2 "$APP/Contents/MacOS/pacer-gate"
