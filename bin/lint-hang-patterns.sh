#!/usr/bin/env bash
# lint-hang-patterns.sh — flag the code shapes behind Pacer's production hangs
# and the 0.9.0 crash, before they ship again.
#
# Every rule here is a pattern Sentry has already reported from a user's Mac:
#
#   un-sync               A synchronous UNUserNotificationCenter remove/get/set
#                         call outside an off-main wrapper. They wait on the
#                         notification daemon over XPC: 2 s+ on the main thread
#                         at launch (PACER-1G).
#   formatter-in-body     A formatter or regex built, or a date string parsed,
#                         inside a view body or another `some View`/
#                         `ChartContent` builder: once per mark, per body pass
#                         (PACER-1E, PACER-1D).
#   stderr-write          `FileHandle.standardError.write` and friends. A
#                         synchronous stderr write on the main thread hung
#                         (PACER-15); FileHandle's on a GCD worker overflowed its
#                         512 KB stack (the 0.9.0 crash). Use `Log.write`.
#   smappservice-status   `SMAppService.….status` (and `currentStatus()` outside
#                         its wrapper): a synchronous XPC call to smd, 2 s+ on
#                         main (PACER-N). Use `LoginItemController.statusOffMain`.
#   main-sync             `DispatchQueue.main.sync`: deadlocks when already on
#                         main, and blocks the caller on a busy main thread.
#   terminate-call        `NSApp.terminate`. Pacer answers `.terminateLater` and
#                         replies from a main-actor Task; called inside a
#                         main-queue block or a main-actor Task, terminate's
#                         nested run loop never services the main queue, so the
#                         reply never comes (the SIGTERM handler, found by the
#                         on-machine relauncher check). Every call says why its
#                         context is safe: an AppKit action, or a run-loop block.
#   main-queue-observer   `addObserver(… queue: .main …)` for a name not on the
#                         `main_posted` list below. Foundation's `post` waits
#                         until a main-queue observer has run, so a post from
#                         off main holds its thread until main is free, as
#                         every App Group defaults write did (#456). Observe with `queue: nil` and hop with
#                         `Task { @MainActor in … }`. A name goes on the list
#                         only once every post of it is on main.
#
# It is a grep, not a compiler: it reads the source line by line and knows
# nothing about actors. That is the point — it is fast enough for every push
# and has no false negatives for these exact shapes. A site that is fine for a
# reason the grep cannot see carries an allow marker, on the line or the line
# directly above it:
#
#     // lint:allow <rule> <why it is fine here>
#
# The reason is required; a marker without one is itself a finding. Code that
# another branch owns and is already fixing goes in the baseline
# (bin/lint-hang-patterns.baseline) instead, matched on its source text, so the
# entry stops matching — and is reported as stale — once the fix lands.
#
# Usage: bin/lint-hang-patterns.sh [file ...]   (default: App Widgets PacerCore/Sources)
#        bin/lint-hang-patterns.sh --self-test   (the rules against a fixture)
# Exit:  0 clean, 1 findings.

set -euo pipefail

cd "$(dirname "$0")/.."
BASELINE="bin/lint-hang-patterns.baseline"

# The rules against a fixture with a known answer, so a change to the awk
# cannot quietly stop a rule from firing.
if [[ "${1:-}" == "--self-test" ]]; then
    dir=$(mktemp -d)
    trap 'rm -rf "$dir"' EXIT
    cat > "$dir/Fixture.swift" <<'SWIFT'
import SwiftUI
struct A: View {
    var body: some View {
        let f = DateFormatter()
        Text(f.string(from: .now))
        // lint:allow formatter-in-body the fixture says so
        let g = NumberFormatter()
        let d = ISO8601DateFormatter().date(from: "x")
    }
    private static let fine = DateFormatter()
    private var chip: some View {
        Text("\(Self.parse.date(from: key))")
    }
}
func f() {
    center.removeDeliveredNotifications(withIdentifiers: ids)
    OffMainQueue.notifications.run { center.setNotificationCategories(c) }
    center.getDeliveredNotifications { delivered in
        center.removeDeliveredNotifications(withIdentifiers: stale)
    }
    Task.detached {
        center.removePendingNotificationRequests(withIdentifiers: ids)
    }
    await center.deliveredNotifications()
    DispatchQueue.main.sync { }
    let s = SMAppService.mainApp.status
    FileHandle.standardError.write(Data("x".utf8)) // lint:allow stderr-write
    let msg = "FileHandle.standardError.write is only a string"
    /// SMAppService.mainApp.status in a doc comment
    NSApp.terminate(nil)
    // lint:allow terminate-call an NSMenu action, called from event handling
    NSApplication.shared.terminate(self)
}
func obs() {
    center.addObserver(forName: NSWindow.didMoveNotification, object: nil, queue: .main) { _ in }
    center.addObserver(forName: Elsewhere.didHappen, object: nil, queue: .main) { _ in }
    center.addObserver(
        forName: UserDefaults.didChangeNotification, object: store,
        queue: .main
    ) { _ in }
    center.addObserver(forName: UserDefaults.didChangeNotification, object: store, queue: nil) { _ in }
    // lint:allow main-queue-observer posted by another process, never waits on this one
    DistributedNotificationCenter.default().addObserver(forName: x, object: nil, queue: .main) { _ in }
    monitor.start(queue: .main)
}
func reach() {
    // lint:allow main-queue-observer covers the next call only
    center.addObserver(forName: X.a, object: nil, queue: .main) { _ in }
    center.addObserver(forName: X.b, object: nil, queue: .main) { _ in }
    center.addObserver(forName: X.c, object: nil, queue: nil) { _ in }
    monitor.start(queue: .main)
    center.addObserver(forName: X.d, object: nil, queue: nil, using: make(queue: .main))
    center.addObserver(
        // what is observed
        forName: X.e,
        // whose posts
        object: nil,
        // and where the block runs
        queue: .main
    ) { _ in }
}
SWIFT
    expected=$'4 formatter-in-body\n8 formatter-in-body\n12 formatter-in-body\n16 un-sync\n18 un-sync\n25 main-sync\n26 smappservice-status\n27 allow-without-reason\n27 stderr-write\n30 terminate-call\n36 main-queue-observer\n39 main-queue-observer\n49 main-queue-observer\n59 main-queue-observer'
    actual=$(bin/lint-hang-patterns.sh "$dir/Fixture.swift" 2>/dev/null \
        | sed -nE 's/^[^:]+:([0-9]+): \[([a-z-]+)\].*/\1 \2/p' || true)
    if [[ "$actual" == "$expected" ]]; then
        echo "lint-hang-patterns self-test: ok"; exit 0
    fi
    echo "lint-hang-patterns self-test FAILED"
    diff <(echo "$expected") <(echo "$actual") || true
    exit 1
fi

if (($#)); then
    files=("$@")
else
    files=()
    while IFS= read -r -d '' f; do files+=("$f"); done \
        < <(find App Widgets PacerCore/Sources -name '*.swift' -print0 | sort -z)
fi

baseline_file="$BASELINE"
[[ -f "$baseline_file" ]] || baseline_file=/dev/null

awk -v baseline="$baseline_file" '
function trim(s) { sub(/^[ \t]+/, "", s); sub(/[ \t]+$/, "", s); return s }

# Source text with string literals blanked and any trailing // comment cut,
# so neither a doc comment nor a log message can trip a rule.
function code_of(line,    c) {
    c = line
    gsub(/\\\\/, "", c)
    gsub(/\\"/, "", c)
    gsub(/"[^"]*"/, "\"\"", c)
    sub(/\/\/.*$/, "", c)
    return c
}

# Source text with only a trailing // comment cut. Strings are kept, so a
# formatter built inside an interpolation ("\\(DateFormatter()…)") is seen.
# A "//" with no space before it (a URL) is not a comment.
function code_keep_strings(line,    c) {
    c = line
    sub(/(^|[ \t])\/\/.*$/, "", c)
    return c
}

function count(s, ch,    n, i) {
    n = 0
    for (i = 1; i <= length(s); i++) if (substr(s, i, 1) == ch) n++
    return n
}

# An allow marker for `rule` on this line or the one above.
function allowed(rule, line, prev) {
    return (line ~ ("lint:allow " rule "[ \t]+[^ \t]")) || (prev ~ ("lint:allow " rule "[ \t]+[^ \t]"))
}

function report(rule, msg) { report_at(rule, msg, FNR, trim($0)) }

# A finding on an earlier line of the file: a call that spans lines is
# judged where it closes and reported where its offending argument is.
function report_at(rule, msg, ln, text,    key) {
    key = rule "\t" FILENAME "\t" text
    if (key in base) { base_hit[key] = 1; suppressed++; return }
    printf "%s:%d: [%s] %s\n    %s\n", FILENAME, ln, rule, msg, text
    findings++
}

BEGIN {
    findings = 0; suppressed = 0
    while ((getline b < baseline) > 0) {
        if (b ~ /^[ \t]*(#|$)/) continue
        base[b] = 1; base_order[++nbase] = b
    }
    un_sync = "\\.(removePendingNotificationRequests|removeDeliveredNotifications|removeAllPendingNotificationRequests|removeAllDeliveredNotifications|getDeliveredNotifications|getPendingNotificationRequests|getNotificationSettings|getNotificationCategories|setNotificationCategories)[ \t]*[({]"
    off_main = "OffMainQueue\\.[A-Za-z]+\\.run|Task\\.detached|DispatchQueue\\.global|\\.async[ \t]*[({]|get(Delivered|Pending)[A-Za-z]*[ \t]*[({]"
    formatter = "(DateFormatter|ISO8601DateFormatter|NumberFormatter|RelativeDateTimeFormatter|DateComponentsFormatter|DateIntervalFormatter|ByteCountFormatter|MeasurementFormatter|ListFormatter|PersonNameComponentsFormatter)[ \t]*\\([ \t]*\\)|NSRegularExpression[ \t]*\\(|try!?[ \t]+Regex[ \t]*\\(|\\.date\\(from:"
    builder_open = "(var|func)[^=]*some[ \t]+(View|ChartContent|AxisContent|ToolbarContent|Scene|Commands)[^=]*\\{[ \t]*$"
    # Names every post of which is on the main thread, so a `queue: .main`
    # observer of them never makes a poster wait (#456). Checked by hand:
    # AppKit\047s window, view, app and workspace notifications and the
    # calendar day change come from main.
    # Add a name only after checking every post of it.
    obs_marker = "lint:allow main-queue-observer[ \t]+[^ \t]"
    main_posted = "^(\\.NSCalendarDayChanged|NS(Workspace|Window|Application|View)\\.[A-Za-z]+Notification)$"
}

FNR == 1 {
    in_block = 0; in_multi = 0; depth = 0; builder_depth = -1; nwrap = 0; prev = ""
    obs_open = 0
    is_login_wrapper = (FILENAME ~ /LoginItemController\.swift$/)
}

{
    raw = $0
    # Multi-line string literals: skip what is inside them.
    if (in_multi) {
        if (count(raw, "\"") >= 3 && raw ~ /"""/) in_multi = 0
        prev = raw; next
    }
    # Block comments.
    if (in_block) {
        if (raw ~ /\*\//) in_block = 0
        prev = raw; next
    }
    if (raw ~ /^[ \t]*\/\*/ && raw !~ /\*\//) { in_block = 1; prev = raw; next }
    # Whole-line comments carry markers, never code.
    if (raw ~ /^[ \t]*\/\//) {
        if (obs_open && raw ~ obs_marker) obs_allowed = 1
        if (raw ~ /lint:allow [a-z-]+[ \t]*$/) report("allow-without-reason", "a lint:allow marker needs a reason after the rule")
        prev = raw; next
    }

    c = code_of(raw)
    # A line that opens a multi-line string literal: check what precedes it, then skip the body.
    n3 = gsub(/"""/, "\"\"\"", raw)
    if (n3 % 2 == 1) in_multi = 1

    if (raw ~ /lint:allow [a-z-]+[ \t]*$/) report("allow-without-reason", "a lint:allow marker needs a reason after the rule")

    opens = count(c, "{"); closes = count(c, "}")

    # un-sync. Wrapped when the call sits inside the braces of an off-main
    # opener (OffMainQueue.….run, Task.detached, a global/own queue .async,
    # a get…Notifications completion), or follows one on its own line.
    if (c ~ un_sync && c !~ /await/) {
        match(c, un_sync)
        before = substr(c, 1, RSTART - 1)
        wrapped = (before ~ off_main && before !~ /main\.async/) || nwrap > 0
        if (!wrapped && !allowed("un-sync", raw, prev))
            report("un-sync", "synchronous UNUserNotificationCenter call; it waits on the notification daemon over XPC. Run it off the main thread (OffMainQueue.notifications.run) or use the async API")
    }
    # An opener whose brace stays open: everything until it closes is off main.
    if (c ~ off_main && c !~ /main\.async/ && opens > closes) wrap_depth[++nwrap] = depth

    # View-builder scope, by brace depth.
    if (builder_depth < 0 && c ~ builder_open) builder_depth = depth
    in_builder = (builder_depth >= 0)
    if (in_builder) {
        if (code_keep_strings(raw) ~ formatter && !allowed("formatter-in-body", raw, prev))
            report("formatter-in-body", "formatter, regex or date parse built inside a view builder runs on every body pass (and per mark in a chart). Hoist it to a static, or compute it once per data change")
    }
    depth += opens - closes
    if (builder_depth >= 0 && depth <= builder_depth) builder_depth = -1
    while (nwrap > 0 && depth <= wrap_depth[nwrap]) nwrap--

    # stderr-write
    if (c ~ /FileHandle\.standard(Error|Output)\.write|fputs[ \t]*\(.*std(err|out)|fwrite[ \t]*\(.*std(err|out)/ && !allowed("stderr-write", raw, prev))
        report("stderr-write", "synchronous stdio write: hung on main (PACER-15) and overflowed a GCD worker stack (0.9.0 crash). Use Log.write")

    # smappservice-status
    if ((c ~ /SMAppService[A-Za-z.()]*\.status([^A-Za-z]|$)/ || (!is_login_wrapper && c ~ /LoginItemController\.currentStatus[ \t]*\(/)) && !allowed("smappservice-status", raw, prev))
        report("smappservice-status", "SMAppService status is a synchronous XPC call to smd (PACER-N). Use LoginItemController.statusOffMain()")

    # main-sync
    if (c ~ /DispatchQueue\.main\.sync[ \t]*[({]/ && !allowed("main-sync", raw, prev))
        report("main-sync", "DispatchQueue.main.sync deadlocks on main and blocks on a busy main thread. Hop with await MainActor.run or main.async")

    # terminate-call
    if (c ~ /(NSApp|NSApplication\.shared)\.terminate[ \t]*\(/ && !allowed("terminate-call", raw, prev))
        report("terminate-call", "NSApp.terminate inside a main-queue block or main-actor Task never gets its .terminateLater reply. Call it from an AppKit action or CFRunLoopPerformBlock, and say which")

    # main-queue-observer. Followed from `addObserver(` to its closing
    # parenthesis, across lines (comment lines are skipped above), reading
    # only the arguments of the call itself: a `queue: .main` given to anything else,
    # or inside a nested call, belongs to something else. Judged when the call
    # closes, reported on the `queue:` line. Allowed by a marker on the line
    # directly above the call or on one of its own lines, nowhere else.
    from = 1; closed_now = 0
    if (!obs_open && match(c, /addObserver[ \t]*\(/)) {
        obs_open = 1; obs_depth = 0; obs_args = ""; obs_qline = 0; obs_qtext = ""
        obs_allowed = (prev ~ obs_marker)
        from = RSTART
    }
    if (obs_open) {
        if (raw ~ obs_marker) obs_allowed = 1
        seg = ""
        for (i = from; i <= length(c); i++) {
            ch = substr(c, i, 1)
            if (ch == "(") { obs_depth++; if (obs_depth == 1) continue }
            else if (ch == ")") { obs_depth--; if (obs_depth == 0) { closed_now = 1; break } }
            if (obs_depth == 1) seg = seg ch
        }
        obs_args = obs_args seg " "
        if (!obs_qline && seg ~ /queue:[ \t]*(OperationQueue)?\.main([^A-Za-z]|$)/) { obs_qline = FNR; obs_qtext = trim($0) }
        if (closed_now) {
            obs_open = 0
            name = ""; rest = obs_args
            while (match(rest, /forName:[ \t]*[A-Za-z_.][A-Za-z0-9_.]*/)) {
                name = substr(rest, RSTART, RLENGTH); rest = substr(rest, RSTART + RLENGTH)
            }
            sub(/^forName:[ \t]*/, "", name)
            if (obs_qline && name !~ main_posted && !obs_allowed)
                report_at("main-queue-observer", "observer queued on .main: a post from off the main thread waits until main has run it (#456). Observe with queue: nil and hop with Task { @MainActor in … }, or put the name on main_posted once every post of it is on main", obs_qline, obs_qtext)
        }
    }

    prev = raw
}

END {
    stale = 0
    for (i = 1; i <= nbase; i++) {
        k = base_order[i]
        if (!(k in base_hit)) {
            split(k, parts, "\t")
            printf "warning: stale baseline entry (no longer matches; delete it from %s): [%s] %s: %s\n", baseline, parts[1], parts[2], parts[3]
            stale++
        }
    }
    printf "lint-hang-patterns: %d finding(s), %d baselined, %d stale baseline entr%s\n", findings, suppressed, stale, (stale == 1 ? "y" : "ies") > "/dev/stderr"
    exit (findings > 0 ? 1 : 0)
}
' "${files[@]}"
