import Foundation
import SwiftData
import Synchronization
import Testing
@testable import PacerCore
import PacerTestSandbox

/// A machine that records what the holder asks of it: a clock that moves only
/// when told, sweeps that run only when told, and a nap that is whatever the
/// test says.
private final class FakeMachine: Sendable {
    struct State {
        var now: TimeInterval = 1_000
        var begun = 0
        var ended = 0
        var scheduled: [(delay: TimeInterval, work: @Sendable () -> Void)] = []
        var logs: [String] = []
        var counts: [String: Int] = [:]
        var onMain = false
        var napped: Bool? = false
    }

    let state = Mutex(State())

    var system: DataPathActivity.System {
        DataPathActivity.System(
            begin: { [self] _ in
                state.withLock { $0.begun += 1 }
                return DataPathActivity.Token()
            },
            end: { [self] _ in state.withLock { $0.ended += 1 } },
            uptime: { [self] in state.withLock { $0.now } },
            isMainThread: { [self] in state.withLock { $0.onMain } },
            schedule: { [self] delay, work in state.withLock { $0.scheduled.append((delay, work)) } },
            isNapped: { [self] in state.withLock { $0.napped } },
            log: { [self] line in state.withLock { $0.logs.append(line) } },
            count: { [self] key in state.withLock { $0.counts[key, default: 0] += 1 } })
    }

    var begun: Int { state.withLock { $0.begun } }
    var ended: Int { state.withLock { $0.ended } }
    var logs: [String] { state.withLock { $0.logs } }
    var scheduledDelays: [TimeInterval] { state.withLock { $0.scheduled.map(\.delay) } }
    func count(_ key: String) -> Int { state.withLock { $0.counts[key, default: 0] } }
    func advance(_ seconds: TimeInterval) { state.withLock { $0.now += seconds } }

    /// Run the oldest scheduled sweep, as its timer would.
    func fireNext() {
        let work = state.withLock { $0.scheduled.isEmpty ? nil : $0.scheduled.removeFirst().work }
        work?()
    }
}

@Suite("Data-path activity holder (#598)")
struct DataPathActivityTests {
    private func make(enabled: Bool = true, cap: TimeInterval = 300) -> (DataPathActivity, FakeMachine) {
        let machine = FakeMachine()
        return (DataPathActivity(system: machine.system, cap: cap, enabled: enabled), machine)
    }

    @Test("nested work is one activity, ended with the outermost")
    func nesting() {
        let (activity, machine) = make()
        let outer = activity.begin(.poll)
        let inner = activity.begin(.poll)
        #expect(machine.begun == 1)
        #expect(activity.outstanding == 2)
        activity.end(inner)
        #expect(machine.ended == 0)
        #expect(activity.isHeld == true)
        activity.end(outer)
        #expect(machine.ended == 1)
        #expect(activity.isHeld == false)
        #expect(activity.word == "idle")
    }

    @Test("overlapping work is one activity, ended with whichever finishes last")
    func overlap() {
        let (activity, machine) = make()
        let scan = activity.begin(.scan)
        let poll = activity.begin(.poll)
        activity.end(scan)
        #expect(machine.begun == 1); #expect(machine.ended == 0)
        activity.end(poll)
        #expect(machine.begun == 1); #expect(machine.ended == 1)
        // Work that starts after it ended begins a new one.
        let build = activity.begin(.snapshot)
        #expect(machine.begun == 2)
        activity.end(build)
        #expect(machine.ended == 2)
    }

    @Test("ending a hold twice does nothing the second time")
    func doubleEnd() {
        let (activity, machine) = make()
        let a = activity.begin(.scan)
        let b = activity.begin(.poll)
        activity.end(a)
        activity.end(a)
        #expect(machine.ended == 0)
        #expect(activity.outstanding == 1)
        activity.end(b)
        #expect(machine.ended == 1)
    }

    @Test("off: work is counted, the system is asked nothing")
    func disabled() {
        let (activity, machine) = make(enabled: false)
        let hold = activity.begin(.scan)
        #expect(machine.begun == 0)
        #expect(activity.outstanding == 1)
        #expect(activity.begins(of: .scan) == 1)
        #expect(activity.isHeld == nil)
        #expect(activity.word == "off")
        #expect(machine.scheduledDelays.isEmpty)
        activity.end(hold)
        #expect(machine.ended == 0)
    }

    @Test("turning it off while held ends the activity; back on while work runs begins it")
    func toggled() {
        let (activity, machine) = make()
        let hold = activity.begin(.engine)
        activity.setEnabled(false)
        #expect(machine.begun == 1); #expect(machine.ended == 1)
        activity.setEnabled(true)
        #expect(machine.begun == 2)
        activity.end(hold)
        #expect(machine.ended == 2)
    }

    @Test("the cap drops a piece of work that never ends, says so, and its late end is a no-op")
    func capDropsStuckWork() {
        let (activity, machine) = make(cap: 300)
        let stuck = activity.begin(.scan)
        #expect(machine.scheduledDelays == [300])
        machine.advance(300)
        machine.fireNext()
        #expect(machine.begun == 1); #expect(machine.ended == 1)
        #expect(activity.outstanding == 0)
        #expect(machine.logs == ["scan still running after 300 s: no longer holding the activity for it"])
        #expect(machine.count("data_path.hold_expired.scan") == 1)
        // The work finishes at last: nothing to end.
        activity.end(stuck)
        #expect(machine.ended == 1)
        // And the next piece of work is held as usual, with a fresh cap.
        let next = activity.begin(.poll)
        #expect(machine.begun == 2)
        #expect(machine.scheduledDelays == [300])
        activity.end(next)
        #expect(machine.ended == 2)
    }

    @Test("the cap is per piece of work: fresh work keeps the activity, and is checked when it comes due")
    func capIsPerHold() {
        let (activity, machine) = make(cap: 300)
        _ = activity.begin(.apiRequest)
        machine.advance(290)
        let fresh = activity.begin(.scan)
        // Armed once, by the first claim.
        #expect(machine.scheduledDelays == [300])
        machine.advance(10)
        machine.fireNext()
        #expect(machine.ended == 0)
        #expect(activity.outstanding == 1)
        #expect(machine.count("data_path.hold_expired.api_request") == 1)
        // The next sweep is when the fresh one would reach the cap.
        #expect(machine.scheduledDelays == [290])
        activity.end(fresh)
        #expect(machine.ended == 1)
        // That sweep finds nothing and schedules nothing more.
        machine.advance(290)
        machine.fireNext()
        #expect(machine.scheduledDelays.isEmpty)
        #expect(machine.logs.count == 1)
    }

    @Test("ordinary work never meets the cap: a sweep with nothing old drops nothing")
    func capLeavesShortWorkAlone() {
        let (activity, machine) = make(cap: 300)
        for _ in 0..<50 {
            let hold = activity.begin(.scan)
            machine.advance(0.2)
            activity.end(hold)
            machine.advance(5)
        }
        // One sweep scheduled for the whole stretch, not one per cycle.
        #expect(machine.scheduledDelays == [300])
        machine.fireNext()
        #expect(machine.logs.isEmpty)
        #expect(machine.begun == 50); #expect(machine.ended == 50)
    }

    @Test("on the main thread the system call is handed to a queue, never made inline")
    func mainThreadDefers() {
        let (activity, machine) = make()
        machine.state.withLock { $0.onMain = true }
        let hold = activity.begin(.engine)
        activity.flushForTesting()
        #expect(machine.begun == 1)
        activity.end(hold)
        activity.flushForTesting()
        #expect(machine.ended == 1)
    }

    @Test("begins and ends crossing between the main thread and others still settle right")
    func mixedThreadsSettle() {
        let (activity, machine) = make()
        machine.state.withLock { $0.onMain = true }
        let fromMain = activity.begin(.engine)      // queued
        machine.state.withLock { $0.onMain = false }
        activity.end(fromMain)                      // inline, before or after the queued one
        activity.flushForTesting()
        #expect(machine.begun == machine.ended)
        #expect(activity.outstanding == 0)
    }

    @Test("an hour's cost: seconds held, activities, holds; drained once")
    func hourTally() {
        let (activity, machine) = make()
        let a = activity.begin(.scan)
        let b = activity.begin(.poll)
        machine.advance(4)
        activity.end(a)
        activity.end(b)
        let hour = activity.drainHour()
        #expect(hour == DataPathActivity.HourTally(enabled: true, seconds: 4, activities: 1, holds: 2, expired: 0))
        #expect(hour?.logFragment == " · data path held 4 s in 1 activity (2 holds)")
        #expect(hour?.band == "lt10s")
        #expect(activity.drainHour() == DataPathActivity.HourTally(enabled: true, seconds: 0, activities: 0,
                                                                   holds: 0, expired: 0))
    }

    @Test("an activity still held at the hour is counted up to it, and the rest next hour")
    func hourTallyAcrossTheHour() {
        let (activity, machine) = make()
        let hold = activity.begin(.engine)
        machine.advance(3)
        #expect(activity.drainHour()?.seconds == 3)
        machine.advance(2)
        activity.end(hold)
        let next = activity.drainHour()
        #expect(next?.seconds == 2)
        // Begun last hour, so no new activity this hour.
        #expect(next?.activities == 0)
    }

    @Test("bands, and what the line says when it is off or was never set up")
    func bandsAndOff() {
        func band(_ seconds: TimeInterval) -> String {
            DataPathActivity.HourTally(enabled: true, seconds: seconds, activities: 1, holds: 1, expired: 0).band
        }
        #expect(band(0) == "lt10s")
        #expect(band(9.9) == "lt10s")
        #expect(band(10) == "10_60s")
        #expect(band(60) == "1_5m")
        #expect(band(300) == "5_15m")
        #expect(band(900) == "gt15m")
        let dropped = DataPathActivity.HourTally(enabled: true, seconds: 312, activities: 2, holds: 9, expired: 1)
        #expect(dropped.logFragment == " · data path held 312 s in 2 activities (9 holds), 1 dropped at the cap")
        let (off, _) = make(enabled: false)
        off.setEnabled(false)
        #expect(off.drainHour()?.logFragment == " · data path activity off")
        // A holder nothing ever turned on or off has nothing to report.
        let (untouched, _) = make(enabled: false)
        #expect(untouched.drainHour() == nil)
    }

    @Test("held for seconds and still napped: counted every time, logged at most once a minute")
    func stillNapped() {
        let (activity, machine) = make()
        machine.state.withLock { $0.napped = true }
        // Too short to have taken effect: says nothing.
        var hold = activity.begin(.scan)
        machine.advance(1)
        activity.end(hold)
        #expect(machine.count("data_path.held_but_napped") == 0)
        hold = activity.begin(.scan)
        machine.advance(3)
        activity.end(hold)
        #expect(machine.count("data_path.held_but_napped") == 1)
        #expect(machine.logs == ["held 3.0 s and still napped: the activity did not lift App Nap"])
        machine.advance(10)
        hold = activity.begin(.scan)
        machine.advance(3)
        activity.end(hold)
        #expect(machine.count("data_path.held_but_napped") == 2)
        #expect(machine.logs.count == 1)
        // Not napped: nothing.
        machine.state.withLock { $0.napped = false }
        hold = activity.begin(.scan)
        machine.advance(3)
        activity.end(hold)
        #expect(machine.count("data_path.held_but_napped") == 2)
    }

    @Test("hold(_:) ends when its body returns, and when it throws")
    func holdBody() throws {
        struct Failed: Error {}
        let (activity, machine) = make()
        let seven = activity.hold(.snapshot) { 7 }
        #expect(seven == 7)
        #expect(machine.begun == 1); #expect(machine.ended == 1)
        #expect(throws: Failed.self) { try activity.hold(.snapshot) { () throws -> Void in throw Failed() } }
        #expect(machine.begun == 2); #expect(machine.ended == 2)
        #expect(activity.outstanding == 0)
    }

    @Test("the process's own holder asks the system nothing until the app turns it on")
    func sharedIsInert() {
        // A test process never calls `enableForApp`.
        #expect(DataPathActivity.shared.isHeld == nil)
        #expect(DataPathActivity.disabledKey == "dataPathActivity.disabled")
    }
}

// MARK: - The entry points take it and give it back

@Suite("Data-path entry points hold the activity (#598)")
struct DataPathEntryPointTests {

    @ScanActor
    @Test("a scan cycle holds it for the cycle, and lets go")
    func scanCycle() async throws {
        let root = URL(fileURLWithPath: TestSandbox.path)
            .appendingPathComponent("pacer-datapath-\(UUID().uuidString)")
        let projects = root.appendingPathComponent("projects/-tmp-fixture")
        try FileManager.default.createDirectory(at: projects, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let line = #"{"type":"assistant","timestamp":"2026-04-30T12:00:00.000Z","requestId":"r1","costUSD":0.1,"#
            + #""message":{"model":"claude-opus-4-7","id":"m1","usage":{"input_tokens":10,"output_tokens":5,"#
            + #""cache_read_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":0}}}}"#
        try (line + "\n").write(to: projects.appendingPathComponent("s.jsonl"), atomically: true, encoding: .utf8)

        let machine = FakeMachine()
        let activity = DataPathActivity(system: machine.system, enabled: true)
        let container = try ModelContainer(
            for: Schema(PacerStore.allModelTypes),
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let coordinator = ScanCoordinator(
            container: container,
            configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false,
                                 dataPathActivity: activity),
            resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path]))
        let report = try await coordinator.runOnce()
        #expect(report.persisterStats.inserted == 1)
        #expect(activity.begins(of: .scan) == 1)
        #expect(activity.outstanding == 0)
        #expect(machine.begun == 1); #expect(machine.ended == 1)

        // Each cycle its own hold.
        _ = try await coordinator.runOnce()
        #expect(activity.begins(of: .scan) == 2)
        #expect(machine.begun == 2); #expect(machine.ended == 2)
    }

    private static func poller(_ activity: DataPathActivity) throws -> OAuthPoller {
        let container = try ModelContainer(
            for: Schema(PacerStore.allModelTypes),
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let blob = try JSONSerialization.data(withJSONObject: ["claudeAiOauth": [
            "accessToken": "tok",
            "expiresAt": Int64(Date().addingTimeInterval(3600).timeIntervalSince1970) * 1000,
        ]])
        let transport: OAuthClient.Transport = { _ in
            try HTTPOutcome.success(jsonBody: #"{"seven_day":{"utilization":10}}"#,
                                    headers: ["anthropic-organization-id": "orgA"]).materialize()
        }
        let client = OAuthClient(keychain: KeychainOAuth(rawReader: { .success(blob) }),
                                 transport: transport, desktopEnabled: { false })
        return OAuthPoller(client: client, container: container, clock: TestClock(),
                           dataPathActivity: activity)
    }

    @Test("a poll holds it for the request and its write, and lets go")
    func poll() async throws {
        let machine = FakeMachine()
        let activity = DataPathActivity(system: machine.system, enabled: true)
        let poller = try Self.poller(activity)
        _ = await poller.runOnce()
        #expect(activity.begins(of: .poll) == 1)
        #expect(activity.outstanding == 0)
        #expect(machine.begun == 1); #expect(machine.ended == 1)
    }

    @Test("the poller's loop holds it across a stretch of work as one activity, and not while it waits")
    func pollerLoopStretch() async throws {
        let machine = FakeMachine()
        let activity = DataPathActivity(system: machine.system, enabled: true)
        let poller = try Self.poller(activity)
        let wait = await poller.workUntilNothingIsDue()
        // It polled (a nested hold) and then found nothing due: one activity
        // for the stretch, ended before the wait it returns.
        #expect(wait > 0)
        #expect(activity.begins(of: .poll) >= 2)
        #expect(activity.outstanding == 0)
        #expect(machine.begun == 1); #expect(machine.ended == 1)
    }
}

// MARK: - Only the data path takes it

/// The activity is for recording and answering, never for anything drawn. These
/// read the sources, so a view that reached for it, or an entry point that lost
/// it, fails here and not on a locked Mac nobody is watching.
@Suite("Only the data path holds the activity (#598)")
struct DataPathScopeTests {

    /// The repository root, from this file (PacerCore/Tests/PacerCoreTests/).
    static let repo = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()

    /// Who may name the holder: the entry points, the launch that turns it
    /// on, and the lines that report it.
    static let allowed: Set<String> = [
        "PacerCore/Sources/PacerCore/Util/DataPathActivity.swift",
        "PacerCore/Sources/PacerCore/Util/MainThreadScheduling.swift",
        "PacerCore/Sources/PacerCore/Util/MemoryHygiene.swift",
        "PacerCore/Sources/PacerCore/Coordination/ScanCoordinator.swift",
        "PacerCore/Sources/PacerCore/RateLimit/OAuthPoller.swift",
        "App/Background/PacerHTTPServer.swift",
        "App/Background/PacerAPISnapshotRefresher.swift",
        "App/Background/AppBackgroundService.swift",
        "App/Background/PacerAppDelegate.swift",
        "App/Background/MainThreadStallWatchdog.swift",
        "App/Telemetry/HangReporter.swift",
    ]

    static func swiftFiles(under roots: [String]) throws -> [(path: String, text: String)] {
        var out: [(String, String)] = []
        for root in roots {
            let base = repo.appendingPathComponent(root)
            guard let walker = FileManager.default.enumerator(at: base, includingPropertiesForKeys: nil) else { continue }
            while let url = walker.nextObject() as? URL {
                guard url.pathExtension == "swift", !url.path.contains("/.build/") else { continue }
                let relative = String(url.path.dropFirst(repo.path.count + 1))
                out.append((relative, try String(contentsOf: url, encoding: .utf8)))
            }
        }
        return out
    }

    static func source(_ path: String) throws -> String {
        try String(contentsOf: repo.appendingPathComponent(path), encoding: .utf8)
    }

    @Test("nothing outside the data path names the holder: no view, no widget, no UI package")
    func onlyTheDataPath() throws {
        let files = try Self.swiftFiles(under: ["App", "Widgets", "CLI", "Relauncher", "PacerCore/Sources"])
        #expect(files.count > 200)
        let naming = Set(files.filter { $0.text.contains("DataPathActivity") }.map(\.path))
        #expect(naming.subtracting(Self.allowed).isEmpty,
                "DataPathActivity is for the data path only; found in \(naming.subtracting(Self.allowed).sorted())")
        for path in naming {
            #expect(!path.hasPrefix("App/Views/"), "\(path) is a view")
            #expect(!path.hasPrefix("PacerCore/Sources/PacerUI/"), "\(path) is in the UI package")
            #expect(!path.hasPrefix("Widgets/"), "\(path) is the widget extension")
        }
    }

    @Test("each entry point claims it, and gives back every claim it makes")
    func everyEntryPointClaimsAndReleases() throws {
        let expected: [(path: String, work: String, claims: Int)] = [
            ("PacerCore/Sources/PacerCore/Coordination/ScanCoordinator.swift", ".scan", 1),
            ("PacerCore/Sources/PacerCore/RateLimit/OAuthPoller.swift", ".poll", 2),
            ("App/Background/PacerHTTPServer.swift", ".apiRequest", 2),
            ("App/Background/PacerAPISnapshotRefresher.swift", ".snapshot", 1),
            ("App/Background/AppBackgroundService.swift", ".engine", 1),
        ]
        for entry in expected {
            let text = try Self.source(entry.path)
            let claims = text.components(separatedBy: ".begin(\(entry.work))").count - 1
            #expect(claims == entry.claims, "\(entry.path): \(claims) claim(s) of \(entry.work)")
            let allClaims = text.components(separatedBy: ".begin(.").count - 1
            let releases = text.components(separatedBy: ".end(hold)").count - 1
            #expect(allClaims == releases, "\(entry.path): \(allClaims) claim(s), \(releases) release(s)")
            // Every release is in a `defer`, so no early return can skip it.
            let deferred = text.components(separatedBy: "\n")
                .filter { $0.contains("defer {") && $0.contains(".end(hold) }") }.count
            #expect(deferred == releases, "\(entry.path): \(deferred) of \(releases) release(s) deferred")
        }
    }

    @Test("the timers that start data work are strict, so a nap cannot put them off")
    func dataPathTimersAreStrict() throws {
        // The scan's backstop and coalesce window.
        let watcher = try Self.source("PacerCore/Sources/PacerCore/Watchers/JSONLWatcher.swift")
        #expect(!watcher.contains("Task.sleep("))
        #expect(watcher.components(separatedBy: "StrictTimer.sleep(").count - 1 == 2)
        // The wait between polls.
        let poller = try Self.source("PacerCore/Sources/PacerCore/RateLimit/OAuthPoller.swift")
        #expect(!poller.contains("Task.sleep("))
        #expect(poller.contains("try await StrictTimer.sleep(seconds: seconds)"))
        // The snapshot's 15 s tick and the waits between builds.
        let refresher = try Self.source("App/Background/PacerAPISnapshotRefresher.swift")
        #expect(!refresher.contains("asyncAfter("))
        #expect(refresher.contains("makeTimerSource(flags: .strict, queue: buildQueue)"))
        #expect(refresher.components(separatedBy: "StrictTimer.after(").count - 1 == 2)
    }
}

// MARK: - Strict timers

@Suite("Strict timers (#598)")
struct StrictTimerTests {
    private final class Ran: Sendable {
        let items = Mutex<[String]>([])
    }

    // No upper bound on any wall time here. A full `make test` saturates the
    // test process: in one run a test with no wait at all was reported 571 s
    // after it started, and a 0.05 s sleep resumed after 1,034 s, waiting for
    // a thread of the cooperative pool, not for the timer. What is checked is
    // what the timer decides: not early, and ended by a cancellation rather
    // than by its own deadline.

    @Test("the timer's queue follows the caller's priority")
    func queueFollowsPriority() {
        #expect(StrictTimer.queueQoS(for: .high) == .userInitiated)
        #expect(StrictTimer.queueQoS(for: .userInitiated) == .userInitiated)
        #expect(StrictTimer.queueQoS(for: .medium) == .default)
        #expect(StrictTimer.queueQoS(for: .low) == .utility)
        #expect(StrictTimer.queueQoS(for: .utility) == .utility)
        #expect(StrictTimer.queueQoS(for: .background) == .background)
    }

    @Test("a sleep never ends early, and returns")
    func sleeps() async throws {
        let start = ContinuousClock.now
        try await StrictTimer.sleep(seconds: 0.05)
        #expect(start.duration(to: .now) >= .milliseconds(45))
    }

    @Test("zero or less returns without waiting on a timer")
    func zero() async throws {
        try await StrictTimer.sleep(seconds: 0)
        try await StrictTimer.sleep(seconds: -3)
    }

    @Test("cancelling the task ends the sleep with CancellationError, not at its deadline")
    func cancellation() async {
        // An hour: had it run to its deadline it would return, not throw.
        let task = Task { try await StrictTimer.sleep(seconds: 3600) }
        try? await StrictTimer.sleep(seconds: 0.05)
        task.cancel()
        let result = await task.result
        #expect(throws: CancellationError.self) { try result.get() }
    }

    @Test("a task cancelled before it sleeps does not sleep")
    func cancelledBeforehand() async {
        let task = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            try await StrictTimer.sleep(seconds: 3600)
        }
        let result = await task.result
        #expect(throws: CancellationError.self) { try result.get() }
    }

    @Test("after: the item runs on the queue, and a cancelled one does not")
    func after() async {
        let queue = DispatchQueue(label: "strict-timer-test")
        let ran = Ran()
        let cancelled = DispatchWorkItem { ran.items.withLock { $0.append("cancelled") } }
        StrictTimer.after(0.05, on: queue, execute: cancelled)
        cancelled.cancel()
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            // Later than the cancelled one on the same serial queue: when
            // this runs, that one has had its turn.
            StrictTimer.after(0.2, on: queue, execute: DispatchWorkItem {
                ran.items.withLock { $0.append("kept") }
                done.resume()
            })
        }
        let items = ran.items.withLock { $0 }
        #expect(items == ["kept"])
        // No delay: straight onto the queue.
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            StrictTimer.after(0, on: queue, execute: DispatchWorkItem { done.resume() })
        }
    }

    @Test("the default leeway is a tenth of the wait, between 50 ms and 5 s")
    func leeway() {
        #expect(StrictTimer.defaultLeeway(for: 0.1) == .milliseconds(50))
        #expect(StrictTimer.defaultLeeway(for: 2) == .milliseconds(200))
        #expect(StrictTimer.defaultLeeway(for: 300) == .milliseconds(5000))
    }
}
