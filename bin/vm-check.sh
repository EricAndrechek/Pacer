#!/usr/bin/env bash
# What macOS does with a built Pacer and its engine, tried in a virtual Mac that is thrown away.
#
#   bin/vm-check.sh                                        says what it would do
#   bin/vm-check.sh --go IMAGE Pacer.app [NEWER Pacer.app] does it, in 5 to 10 minutes
#
# IMAGE is one of Cirrus Labs' for `tart` (ghcr.io/cirruslabs/macos-sequoia-base:latest, -tahoe-,
# -golden-gate-): about 30 GB each, with their agent in it, which is how programs run in the session
# of the one who is logged in. The app has to be signed with the Developer ID (bin/sign-app.sh), or
# macOS refuses the login item. NEWER has to have a higher build number and another version of the
# core, so that /healthz tells them apart; it takes the place of the first as Sparkle puts it there.
# Sparkle itself is bin/update-e2e.sh.
#
# The machine has no window, sound or clipboard here, no way out to the internet, and one folder in
# common with this Mac, which holds the apps and the programs of the checks. Nothing real goes into
# it: its history is bin/dev-invented.py's. What each check is about and what macOS is known to do:
# docs/research/macos-background-agent.md.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
VM=pacer-vm-check
PICTURES=$ROOT/screenshots/vm
NEEDS_GB=80

plan() {
    sed -n '2,/^set /p' "$0" | sed '$d; s/^# \{0,1\}//'
    cat <<'EOF'
What it does:

   0  clones IMAGE, starts it (4 CPUs, 8 GB, low priority), closes its way out, turns telemetry off
      and writes an invented history into it
   1  copies the app there, opens it and answers "Set Up", without the command, for which macOS wants
      a password, and allows its notices: macOS says once that Pacer can run in the background, one
      row in Login Items, the engine runs as launchd's with a low priority and answers
   2  the widgets' file is written and macOS asks nothing
      a limit fills: "Open Pacer" on the notice brings the closed window to the front, and with "Mute
      until reset" nothing more is said of that limit
   3  quit with its window closed and with it open, Pacer opened by its icon is in front with it, and
      one opened by a script takes the front from nobody and opens no window that was closed
      after a restart the engine runs before anybody opens Pacer
   4  with "Keep counting in the background" off the app runs the engine itself, which ends within a
      second when the app quits and when it is killed
   5  NEWER in its place: the new engine answers, with the options of its own plist, without a new
      notice or row
   6  the app is thrown away: the engine ends within five seconds

It prints a line for each, leaves pictures in screenshots/vm/, and deletes the machine.
EOF
}

[ "${1:-}" = --go ] && [ $# -ge 3 ] || { plan; exit 0; }
IMAGE=$2 APP=$3 NEWER=${4:-}
for tool in tart xcrun; do command -v "$tool" >/dev/null || { echo "needs $tool"; exit 2; }; done
for app in "$APP" ${NEWER:+"$NEWER"}; do
    [ -x "$app/Contents/MacOS/pacerd" ] || { echo "no Pacer with an engine: $app"; exit 2; }
done
free=$(df -g /System/Volumes/Data | awk 'NR == 2 { print $4 }')
[ "$free" -ge "$NEEDS_GB" ] || { echo "only $free GB free, $NEEDS_GB wanted"; exit 2; }
if tart get "$VM" >/dev/null 2>&1; then echo "there is a machine $VM already: tart delete $VM"; exit 2; fi

WORK=$(mktemp -d)
SHARE=$WORK/pacer
RUN=
finish() {
    tart stop "$VM" --timeout 20 >/dev/null 2>&1 || true
    if [ -n "$RUN" ]; then wait "$RUN" 2>/dev/null || true; fi
    tart delete "$VM" 2>/dev/null || true
    rm -rf "$WORK"
}
trap finish EXIT
mkdir -p "$PICTURES" "$SHARE"

# ---- The machine

inside() { tart exec "$VM" /bin/bash -c "PATH=/usr/bin:/bin:/usr/sbin:/sbin; $1"; }
# With every start: what the checks need, no reports, and no way out. Its network is switched off and
# not only closed, as that lasts over the restart: what runs at login is there before this is.
settle='cp -R "/Volumes/My Shared Files/pacer/vm" /tmp/vm
networksetup -listallnetworkservices | sed "1d; s/^[*]//" | while read -r service; do
    sudo networksetup -setnetworkserviceenabled "$service" off; done
launchctl setenv PACER_TELEMETRY off
! curl -s -m 4 -o /dev/null https://1.1.1.1 || { echo "the machine still gets out"; exit 1; }'
start() {
    taskpolicy -c utility tart run --no-graphics --no-audio --no-clipboard --dir "pacer:$SHARE" "$VM" >"$WORK/run.log" 2>&1 &
    RUN=$!
    at_desktop
}
at_desktop() { # at_desktop [start before]: somebody is logged in, as the Dock is there
    for _ in $(seq 1 120); do
        kill -0 "$RUN" 2>/dev/null || { cat "$WORK/run.log"; exit 1; }
        if inside "pgrep -xq Dock && [ \"\$(sysctl -n kern.bootsessionuuid)\" != '${1:-}' ]" 2>/dev/null; then inside "$settle"; return; fi
        sleep 2
    done
    echo "the machine does not get to its desktop"; exit 1
}
# As a person restarts it. Where it is only switched off, and never was restarted properly before, macOS
# opens again whatever it noted last, also what was quit since.
restart() {
    local before; before=$(inside 'sysctl -n kern.bootsessionuuid')
    inside '(osascript -e "tell application \"loginwindow\" to «event aevtrrst»" &) >/dev/null 2>&1
        sleep 3; /tmp/vm/press UserNotificationCenter Allow; sleep 3; /tmp/vm/press loginwindow Restart' || true
    at_desktop "$before"
}
# macOS asks about the first one, so it comes after what looks for questions.
picture() {
    inside "screencapture -x '/Volumes/My Shared Files/pacer/$1.png'" && mv "$SHARE/$1.png" "$PICTURES/" || true
    inside 'sleep 2; /tmp/vm/press UserNotificationCenter Allow' || true
}
# until_true <seconds> <command in the machine>
until_true() {
    local end=$((SECONDS + $1))
    while [ "$SECONDS" -lt "$end" ]; do
        if inside "$2" >/dev/null 2>&1; then return 0; fi
        sleep 0.5
    done
    return 1
}

failed=0
say() { # say <number> <0 if good> <what>
    if [ "$2" = 0 ]; then printf 'ok    %s  %s\n' "$1" "$3"; else printf 'FAIL  %s  %s\n' "$1" "$3"; failed=1; fi
}
check() { # check <number> <what> <command in the machine>, which can say why not
    local why
    if why=$(inside "$3" 2>&1); then say "$1" 0 "$2"; else say "$1" 1 "$2${why:+: $why}"; fi
}

# What the checks below ask, as programs of the machine.
mkdir "$SHARE/vm"
cp "$ROOT/bin/dev-invented.py" "$SHARE/vm/"
# Packed: the links in the frameworks do not come through a shared folder.
pack() { tar -C "$(dirname "$1")" --no-mac-metadata -cf "$SHARE/$2.tar" "$(basename "$1")"; }
pack "$APP" first
[ -z "$NEWER" ] || pack "$NEWER" newer
cat >"$SHARE/vm/press.swift" <<'EOF'
// press <process> <label> [on|off|twice]: the button or menu item that is called so, through
// Accessibility, also one that a notice has or a window's AXCloseButton, or the switch, which ends with
// 0 once it is as wanted; or a double click on what has that label. For the virtual Mac only.
import AppKit
func value(_ e: AXUIElement, _ name: String) -> AnyObject? {
    var v: AnyObject?
    return AXUIElementCopyAttributeValue(e, name as CFString, &v) == .success ? v : nil
}
/// The buttons of a notice are actions of the whole notice, as "Name:Open Pacer\nTarget:…".
func action(of e: AXUIElement, _ label: String) -> String? {
    var names: CFArray?
    AXUIElementCopyActionNames(e, &names)
    return (names as? [String])?.first { $0.hasPrefix("Name:\(label)\n") }
}
func found(in e: AXUIElement, _ label: String, _ depth: Int = 0) -> (AXUIElement, String)? {
    let roles = twice ? ["AXImage", "AXTextField"] : ["AXButton", "AXMenuItem", "AXCheckBox", "AXSwitch"]
    let labels = [kAXTitleAttribute, kAXDescriptionAttribute, kAXSubroleAttribute, kAXValueAttribute, "AXFilename"]
    if let role = value(e, kAXRoleAttribute) as? String, roles.contains(role),
       labels.contains(where: { value(e, $0) as? String == label }) { return (e, kAXPressAction) }
    if let action = action(of: e, label) { return (e, action) }
    guard depth < 60 else { return nil }
    return (value(e, kAXChildrenAttribute) as? [AXUIElement] ?? []).lazy.compactMap { found(in: $0, label, depth + 1) }.first
}
let said = CommandLine.arguments
let twice = said.last == "twice"
let there = NSWorkspace.shared.runningApplications.filter { $0.executableURL?.lastPathComponent == said[1] }
guard let (it, action) = there.lazy.compactMap({ found(in: AXUIElementCreateApplication($0.processIdentifier), said[2]) }).first else { exit(1) }
if twice {
    var corner = CGPoint(), size = CGSize()
    guard let at = value(it, kAXPositionAttribute), let its = value(it, kAXSizeAttribute) else { exit(1) }
    AXValueGetValue(at as! AXValue, .cgPoint, &corner)
    AXValueGetValue(its as! AXValue, .cgSize, &size)
    let middle = CGPoint(x: corner.x + size.width / 2, y: corner.y + size.height / 2)
    for (times, kind) in [(0, CGEventType.mouseMoved), (1, .leftMouseDown), (1, .leftMouseUp), (2, .leftMouseDown), (2, .leftMouseUp)] {
        let event = CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: middle, mouseButton: .left)
        event?.setIntegerValueField(.mouseEventClickState, value: Int64(times))
        event?.post(tap: .cghidEventTap)
        usleep(50000)
    }
    exit(0)
}
guard said.count > 3 else { exit(AXUIElementPerformAction(it, action as CFString) == .success ? 0 : 1) }
let wanted = said[3] == "on" ? 1 : 0
func isAsWanted() -> Bool { value(it, kAXValueAttribute) as? Int == wanted }
if isAsWanted() { exit(0) }
AXUIElementPerformAction(it, action as CFString)
for _ in 0 ..< 20 where !isAsWanted() { usleep(100_000) }
exit(isAsWanted() ? 0 : 1)
EOF
cat >"$SHARE/vm/shown.swift" <<'EOF'
// shown [program]: which programs have something on the screen, of those by which macOS asks questions,
// or whether this one has a window. Ends with 0 if there is nothing.
import CoreGraphics
let one = CommandLine.arguments.dropFirst().first
let asking = ["UserNotificationCenter", "universalAccessAuthWarn", "SecurityAgent", "CoreServicesUIAgent"]
let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
let shown = windows.filter { one == nil || $0[kCGWindowLayer as String] as? Int == 0 }  // else in the menu bar
    .compactMap { $0[kCGWindowOwnerName as String] as? String }.filter((one.map { [$0] } ?? asking).contains)
print(Set(shown).sorted().joined(separator: ", "))
exit(shown.isEmpty ? 0 : 1)
EOF
for tool in press shown; do
    xcrun swiftc -O -target arm64-apple-macos15.0 "$SHARE/vm/$tool.swift" -o "$SHARE/vm/$tool"
done
cat >"$SHARE/vm/history.py" <<'EOF'
# Writes an invented history. history.py <percent>: so much of the first account's five hours is used
# now, as the plugin in Claude Code would say it.
import importlib.util, shutil, sys, time
from pathlib import Path
here = Path(__file__).parent
spec = importlib.util.spec_from_file_location("invented", here / "dev-invented.py")
invented = importlib.util.module_from_spec(spec); sys.modules["invented"] = invented
spec.loader.exec_module(invented)
history = invented.History(here / "invented", time.time())
history.home = Path.home()
if len(sys.argv) == 1:
    history.write(45)
else:
    history.data = history.home / "Library/Application Support/pacer-core"
    account, window = next(iter(history.windows.items()))
    window.add(history.now, 0, False)
    window.used[0] = window.caps[0] * int(sys.argv[1]) / 100
    history.reading(history.now, history.session(900, account), invented.OPUS)
EOF
cat >"$SHARE/vm/lib.sh" <<'EOF'
# What the checks ask. Read in by each.
ENGINE=com.ericandrechek.pacer.engine
SOCKET="$HOME/Library/Application Support/pacer-core/pacer.sock"
SHARED="$HOME/Library/Group Containers/YZXWMJ5VBY.com.ericandrechek.pacer"
healthz() { curl -s -m 5 --unix-socket "$SOCKET" http://localhost/healthz; }
launchd() { launchctl print "gui/$(id -u)/$ENGINE" 2>/dev/null | sed -n "s/^	$1 = //p" | head -1; }
engines() { pgrep -f '/Contents/MacOS/pacerd daemon'; }
notice() { # when macOS last said that Pacer can run in the background
    local db="$HOME/Library/Group Containers/group.com.apple.usernoted/db2/db"
    [ -f "$db" ] || db="$(getconf DARWIN_USER_DIR)com.apple.notificationcenter/db2/db"
    sqlite3 "$db" "select max(r.delivered_date) from record r join app a on a.app_id = r.app_id
        where (a.identifier like '%btm%' or a.identifier like '%backgroundtask%')
        and (hex(r.data) like '%5061636572%' or hex(r.data) like '%00500061006300650072%')"
}
# The engine in macOS's own list of what runs in the background, under the app that brought it.
rows() { sudo sfltool dumpbtm | grep -cE '^ *Identifier: [0-9]+\.com\.ericandrechek\.pacer\.engine$'; }
muted() { curl -s -m 5 --unix-socket "$SOCKET" http://localhost/v1/settings | grep -q '"alerts.muted_until"'; }
knows() { # knows <percent>: the engine has that reading
    curl -s -m 5 --unix-socket "$SOCKET" http://localhost/v1/limits | grep -qE "\"usedPercent\" ?: ?$1(\.0)?,?"; }
often() { # a notice at each of three percentages, of which the checks need one after the other
    curl -s -m 5 --unix-socket "$SOCKET" -X PUT -d '{"at":[75,85,95],"on":true}' \
        http://localhost/v1/settings/alert.limit/claude-code/five_hour | grep -q '"on"'; }
in_front() { lsappinfo info "$(lsappinfo front)" | head -1 | grep -q "^\"$1\""; }
quit() { osascript -e 'quit app id "com.ericandrechek.pacer"'; while pgrep -xq Pacer; do sleep 0.2; done; }
gone_within() { # gone_within <hundredths of a second> <pid>
    for _ in $(seq 1 "$1"); do kill -0 "$2" 2>/dev/null || return 0; sleep 0.01; done; return 1
}
EOF

echo "cloning $IMAGE"
tart clone "$IMAGE" "$VM"
tart set "$VM" --cpu 4 --memory 8192 --display 1440x900
start
inside 'sw_vers | tr "\n" " "'; echo
L='. /tmp/vm/lib.sh;'
inside 'python3 /tmp/vm/history.py'

# ---- The checks

inside 'tar -C /Applications -xf "/Volumes/My Shared Files/pacer/first.tar" && open -a /Applications/Pacer.app'
# Without the command: macOS asks a person for the password.
until_true 30 '/tmp/vm/press Pacer "Add the pacer command" off' || say 1 1 "its first launch asks to be set up"
inside '/tmp/vm/press Pacer "Set Up"' || true
until_true 30 '/tmp/vm/press NotificationCenter Allow' || say 1 1 "macOS asks whether Pacer may send notices"
until_true 40 "$L [ \"\$(launchd state)\" = running ] && healthz | grep -q ^ok" || true
was=$(inside "$L healthz" || true)
check 1 "launchd runs the engine, which answers: $was" "$L [ \"\$(launchd state)\" = running ] && healthz | grep -q ^ok"
check 1 "it is the only one, and launchd's own" "$L [ \"\$(engines)\" = \"\$(launchd pid)\" ]"
check 1 "its priority is low" "$L [ \"\$(ps -o pri= -p \"\$(launchd pid)\")\" -le 20 ]"
if until_true 30 "$L [ -n \"\$(notice)\" ]"; then say 1 0 "macOS says that Pacer can run in the background"
else say 1 1 "macOS says that Pacer can run in the background"; fi
noticed=$(inside "$L notice") rows=$(inside "$L rows" || true)
say 1 "$((rows == 1 ? 0 : 1))" "Login Items has it once ($rows)"

if until_true 90 "$L [ -s \"\$SHARED/widgets.json\" ]"; then say 2 0 "the widgets' file is there"
else say 2 1 "the widgets' file is there"; fi
check 2 "macOS asks nothing" /tmp/vm/shown
picture 2-set-up

# The dashboard closed and the Finder's window in front, then a limit that fills.
until_true 10 '/tmp/vm/press Pacer "Open Pacer"' || true
until_true 10 '/tmp/vm/press Pacer AXCloseButton' || true
inside "$L often; open /System/Applications/Utilities; python3 /tmp/vm/history.py 40"
# Of the first reading that it ever sees of a limit the engine says nothing, so it has to have seen it.
until_true 60 "$L knows 40" || say 2 1 "the engine takes what the plugin says"
inside 'sleep 5; python3 /tmp/vm/history.py 80'
if until_true 30 '/tmp/vm/press NotificationCenter "Open Pacer"' && until_true 10 "$L in_front Pacer"; then
    say 2 0 "a notice near the limit, and what it opens is in front"
else say 2 1 "a notice near the limit, and what it opens is in front"; fi
inside 'sleep 2'
picture 2-opened-by-a-notice
inside 'python3 /tmp/vm/history.py 90'
until_true 30 '/tmp/vm/press NotificationCenter "Mute until reset"' || true
if until_true 5 "$L muted"; then say 2 0 "\"Mute until reset\" mutes the limit"; else say 2 1 "\"Mute until reset\" mutes the limit"; fi
# The notice that was pressed takes half a second to go.
inside 'sleep 2; python3 /tmp/vm/history.py 97'
if until_true 10 '/tmp/vm/press NotificationCenter "Mute until reset"'; then say 2 1 "and nothing more is said of it"
else say 2 0 "and nothing more is said of it"; fi

for was in open closed; do
    inside "$L open pacer://notice; sleep 3; [ $was = open ] || /tmp/vm/press Pacer AXCloseButton; sleep 1; quit
        open /System/Applications/Utilities; open -g /Applications/Pacer.app; sleep 5" || true
    check 3 "opened by a script it takes no front, and its window is $was as before" \
        "$L ! in_front Pacer && [ \"\$(/tmp/vm/shown Pacer >/dev/null && echo closed || echo open)\" = $was ]"
    inside "$L quit; open -R /Applications/Pacer.app; sleep 2; /tmp/vm/press Finder Pacer twice; sleep 5" || true
    check 3 "opened by its icon it is in front with its window, which was $was" "$L in_front Pacer && ! /tmp/vm/shown Pacer"
    picture "3-opened-by-its-icon-$was"
done
inside "$L /tmp/vm/press Pacer AXCloseButton; sleep 1; quit" || true
restart
until_true 60 "$L healthz | grep -q ^ok" || true
check 3 "after a restart the engine runs, and Pacer is closed" "$L healthz | grep ^ok && ! pgrep -xl Pacer"

settings='/tmp/vm/press Pacer "Settings…"'
keep='/tmp/vm/press Pacer "Keep counting in the background"'
inside 'open -a /Applications/Pacer.app'
until_true 20 "$settings" || true
until_true 10 "$keep off" || say 4 1 "the switch is in Settings"
for how in quit kill; do
    until_true 20 "$L a=\$(pgrep -x Pacer) && [ \"\$(ps -o ppid= -p \"\$(engines)\" | tr -d ' ')\" = \"\$a\" ]" || say 4 1 "the app runs it itself"
    end='osascript -e "quit app id \"com.ericandrechek.pacer\""'
    [ "$how" = quit ] || end='kill -9 "$(pgrep -x Pacer)"'
    check 4 "the app's own engine ends with it ($how)" "$L e=\$(engines); a=\$(pgrep -x Pacer); $end; gone_within 3000 \$a && gone_within 100 \$e"
    inside 'open -a /Applications/Pacer.app'
done
until_true 20 "$settings" || true
until_true 10 "$keep on" || true
until_true 30 "$L [ \"\$(launchd state)\" = running ] && healthz | grep -q ^ok" || true
check 4 "switched on again, it is launchd's" "$L [ \"\$(engines)\" = \"\$(launchd pid)\" ]"

if [ -n "$NEWER" ]; then
    was=$(inside "$L healthz" || true)
    inside 'mkdir /tmp/newer; tar -C /tmp/newer -xf "/Volumes/My Shared Files/pacer/newer.tar"
        mv /Applications/Pacer.app /tmp/older.app && mv /tmp/newer/Pacer.app /Applications/ && rm -rf /tmp/older.app
        osascript -e "quit app id \"com.ericandrechek.pacer\""; while pgrep -xq Pacer; do sleep 0.2; done; open -a /Applications/Pacer.app'
    until_true 30 "$L n=\$(healthz); [ -n \"\$n\" ] && [ \"\$n\" != '$was' ]" || true
    now=$(inside "$L healthz" || true)
    say 5 "$([ -n "$now" ] && [ "$now" != "$was" ] && echo 0 || echo 1)" "the engine is the new one: $was, then $now"
    sleep 5
    check 5 "with the options that its plist has" "$L for o in \$(plutil -extract ProgramArguments json -o - /Applications/Pacer.app/Contents/Library/LaunchAgents/\$ENGINE.plist | grep -oE '\"--[a-z-]+\"' | tr -d '\"' | grep -v -e --in-background); do ps -o args= -p \"\$(launchd pid)\" | grep -qe \"\$o\" || exit 1; done"
    check 5 "without another notice or row" "$L [ \"\$(notice)\" = '$noticed' ] && [ \"\$(rows)\" = '$rows' ]"
    check 5 "macOS asks nothing" /tmp/vm/shown
    picture 5-updated
fi

check 6 "thrown away, its engine ends" "$L osascript -e 'quit app id \"com.ericandrechek.pacer\"'; e=\$(engines); mv /Applications/Pacer.app ~/.Trash/ && gone_within 500 \$e"
inside 'cat ~/Library/Logs/Pacer/Pacer.err.log' 2>/dev/null | grep -E '\[Hang\]|[Ff]atal|Assertion' || true
echo "pictures in $PICTURES"
exit "$failed"
