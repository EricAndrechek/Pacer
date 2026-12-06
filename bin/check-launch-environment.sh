#!/usr/bin/env bash
#
# check-launch-environment.sh — which way of starting an app from a diagnostic
# run gives the app a clean environment (#570).
#
#   bin/check-launch-environment.sh
#
# A diagnostic run (`LaunchMode`: a render, a probe, an archive mode) that
# starts the user's Pacer must not hand it its own launch-mode variables, or
# the "real" Pacer starts as another render: no window, no instance lock,
# nothing in Pacer.err.log. That happened on the owner's on-machine check of
# the hand-off, 2026-12-05. Launch Services gives an app it launches the
# CALLER's environment, so this checks the three candidates against a
# throwaway app that writes its environment to a file and exits:
#
#   a. NSWorkspace.openApplication (createsNewApplicationInstance), the call
#      the hand-off used: inherits.
#   b. The same, with OpenConfiguration.environment set to the scrubbed
#      environment: still inherits, because Launch Services merges that over
#      the caller's environment instead of replacing it.
#   c. /usr/bin/open -n -g -a, run with the scrubbed environment (what
#      `DiagnosticLaunchHandoff.launchNew` does now): clean.
#
# It runs from a process carrying PACER_RENDER_LIVE and PACER_SCREENSHOT_MODE,
# as a render does. It never starts Pacer and shows nothing: the throwaway app
# is background-only (LSBackgroundOnly), every launch asks for no activation,
# and it exits as soon as it has written the file. Exit 0 when (a) and (b)
# inherit and (c) does not; the temporary bundle is deleted either way.
set -euo pipefail

WORK=$(mktemp -d "${TMPDIR:-/tmp}/pacer-launch-env.XXXXXX")
trap 'rm -rf "$WORK"' EXIT
APP="$WORK/PacerLaunchEnvProbe.app"
mkdir -p "$APP/Contents/MacOS"

# The app reads where to write from a file beside the bundle, so nothing it
# needs travels in the environment under test.
cat > "$WORK/probe.c" <<'EOF'
#include <stdio.h>
#include <string.h>
extern char **environ;
int main(int argc, char **argv) {
    char path[4096];
    snprintf(path, sizeof path, "%s", argv[0]);
    char *cut = strstr(path, ".app/Contents/MacOS/");
    if (!cut) return 1;
    strcpy(cut, ".app/../outpath.txt");
    FILE *f = fopen(path, "r");
    if (!f) return 1;
    char out[4096] = {0};
    if (!fgets(out, sizeof out, f)) return 1;
    fclose(f);
    out[strcspn(out, "\n")] = 0;
    FILE *o = fopen(out, "w");
    if (!o) return 1;
    for (char **e = environ; *e; e++) fprintf(o, "%s\n", *e);
    fclose(o);
    return 0;
}
EOF
clang -O1 -o "$APP/Contents/MacOS/PacerLaunchEnvProbe" "$WORK/probe.c"
cat > "$APP/Contents/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.ericandrechek.pacer.launch-env-probe</string>
<key>CFBundleExecutable</key><string>PacerLaunchEnvProbe</string>
<key>CFBundleName</key><string>PacerLaunchEnvProbe</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>LSBackgroundOnly</key><true/>
</dict></plist>
EOF
codesign -s - -f "$APP" 2>/dev/null

cat > "$WORK/driver.swift" <<'EOF'
import AppKit

let work = URL(fileURLWithPath: CommandLine.arguments[1])
let app = work.appendingPathComponent("PacerLaunchEnvProbe.app")

/// LaunchMode.isLaunchModeVariable: the rule the hand-off applies.
func isLaunchModeVariable(_ key: String) -> Bool {
    key.hasPrefix("PACER_") || key.hasPrefix("DYLD_") || key == "TZ" || key == "CLAUDE_CONFIG_DIR"
}
let scrubbed = ProcessInfo.processInfo.environment.filter { !isLaunchModeVariable($0.key) }

func expectOutput(_ name: String) -> URL {
    let out = work.appendingPathComponent(name)
    try? FileManager.default.removeItem(at: out)
    try! (out.path + "\n").write(to: work.appendingPathComponent("outpath.txt"), atomically: true, encoding: .utf8)
    return out
}

func launchedEnvironment(_ out: URL) -> [String]? {
    for _ in 0..<100 {
        if let text = try? String(contentsOf: out, encoding: .utf8), text.hasSuffix("\n") {
            usleep(100_000)
            return (try? String(contentsOf: out, encoding: .utf8))?.split(separator: "\n").map(String.init)
        }
        usleep(100_000)
    }
    return nil
}

/// The launch-mode variables the launched app saw, or nil when it never wrote.
func launchModeVariables(_ out: URL) -> [String]? {
    launchedEnvironment(out).map { $0.filter { isLaunchModeVariable(String($0.prefix { $0 != "=" })) } }
}

var failures = 0
func verdict(_ label: String, _ seen: [String]?, expectInherited: Bool) {
    guard let seen else {
        print("FAIL \(label): the probe app never wrote its environment")
        failures += 1
        return
    }
    let inherited = seen.contains("PACER_RENDER_LIVE=x") && seen.contains("PACER_SCREENSHOT_MODE=1")
    let ok = inherited == expectInherited
    if !ok { failures += 1 }
    print("\(ok ? "ok  " : "FAIL") \(label): " + (seen.isEmpty ? "no launch-mode variables" : "inherited \(seen.sorted())"))
}

func workspaceConfiguration() -> NSWorkspace.OpenConfiguration {
    let configuration = NSWorkspace.OpenConfiguration()
    configuration.createsNewApplicationInstance = true
    configuration.activates = false
    configuration.addsToRecentItems = false
    return configuration
}

do {
    let out = expectOutput("a.txt")
    _ = try await NSWorkspace.shared.openApplication(at: app, configuration: workspaceConfiguration())
    verdict("a. NSWorkspace.openApplication", launchModeVariables(out), expectInherited: true)
}
do {
    let out = expectOutput("b.txt")
    let configuration = workspaceConfiguration()
    configuration.environment = scrubbed
    _ = try await NSWorkspace.shared.openApplication(at: app, configuration: configuration)
    verdict("b. NSWorkspace, OpenConfiguration.environment = scrubbed", launchModeVariables(out), expectInherited: true)
}
do {
    let out = expectOutput("c.txt")
    let open = Process()
    open.executableURL = URL(fileURLWithPath: "/usr/bin/open")
    open.arguments = ["-n", "-g", "-a", app.path]
    open.environment = scrubbed
    try open.run()
    open.waitUntilExit()
    verdict("c. /usr/bin/open -n -g, run with the scrubbed environment", launchModeVariables(out), expectInherited: false)
}
print(failures == 0 ? "PASS: only (c) gives the launched app a clean environment" : "FAIL: \(failures) unexpected")
exit(failures == 0 ? 0 : 1)
EOF

cd "$WORK"
PACER_RENDER_LIVE=x PACER_SCREENSHOT_MODE=1 xcrun swift -suppress-warnings "$WORK/driver.swift" "$WORK" \
    && status=0 || status=$?
# Forget the throwaway bundle again.
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister \
    -u "$APP" 2>/dev/null || true
exit $status
