import Foundation
import SwiftData
import Synchronization
import Testing
@testable import PacerCore
import PacerTestSandbox

/// Which scan cycles run at which priority (#608), and the `lag=` the scan
/// line reports. Incremental cycles run at default so ingest keeps up on a
/// loaded Mac; everything that rebuilds history stays at utility (#326).
@Suite struct ScanCyclePriorityTests {

    // MARK: - Kind → priority

    /// The two priorities themselves. Flattening them into one is the
    /// regression this guards: one starves ingest, the other lets an
    /// upgrade's minutes of CPU compete with the user.
    @Test func theTwoPrioritiesAreUtilityAndDefault() {
        #expect(ScanCoordinator.loopPriority == .utility)
        #expect(ScanCoordinator.incrementalPriority == .medium)
        #expect(ScanCoordinator.incrementalPriority > ScanCoordinator.loopPriority)
    }

    @Test func anIncrementalCycleRunsAtDefault() {
        #expect(ScanCoordinator.priority(for: .incremental) == .medium)
    }

    @Test func aVersionBumpCycleStaysAtUtility() {
        #expect(ScanCoordinator.priority(for: .versionBump) == .utility)
        #expect(ScanCoordinator.priority(for: .fullRescan) == .utility)
    }

    @Test func aColdStartStaysAtUtility() {
        #expect(ScanCoordinator.priority(for: .coldStart) == .utility)
    }

    @Test func aBackfillStaysAtUtility() {
        #expect(ScanCoordinator.priority(for: .backfill) == .utility)
    }

    /// Every kind but incremental is heavy; a new kind has to pick a side.
    @Test func onlyIncrementalLeavesUtility() {
        for kind in ScanCoordinator.CycleKind.allCases {
            let expected: TaskPriority = kind == .incremental ? .medium : .utility
            #expect(ScanCoordinator.priority(for: kind) == expected, "\(kind)")
        }
    }

    // MARK: - Outlook → kind

    @Test func anOrdinaryCycleIsIncremental() {
        #expect(ScanCoordinator.cycleKind(.init()) == .incremental)
    }

    @Test func aStoreAtAnOlderScanVersionIsAFullRescan() {
        #expect(ScanCoordinator.cycleKind(.init(launchWorkSettled: false, rereadsHistory: true))
                == .fullRescan)
    }

    @Test func aCostOrPathBumpIsAVersionBump() {
        #expect(ScanCoordinator.cycleKind(.init(launchWorkSettled: false, repricesHistory: true))
                == .versionBump)
    }

    /// The launch's first cycle failed: whatever it owed, the next one owes.
    @Test func anUnsettledLaunchIsAColdStart() {
        #expect(ScanCoordinator.cycleKind(.init(launchWorkSettled: false)) == .coldStart)
    }

    @Test func eachBackfillCauseIsABackfill() {
        #expect(ScanCoordinator.cycleKind(.init(dedupMapLoaded: false)) == .backfill)
        #expect(ScanCoordinator.cycleKind(.init(rebuildPending: true)) == .backfill)
        #expect(ScanCoordinator.cycleKind(.init(duplicateRepairDue: true)) == .backfill)
    }

    /// The heaviest thing a cycle may do names it.
    @Test func theHeaviestCauseWins() {
        let everything = ScanCoordinator.CycleOutlook(
            launchWorkSettled: false, rereadsHistory: true, repricesHistory: true,
            dedupMapLoaded: false, rebuildPending: true, duplicateRepairDue: true)
        #expect(ScanCoordinator.cycleKind(everything) == .fullRescan)
        var noReread = everything
        noReread.rereadsHistory = false
        #expect(ScanCoordinator.cycleKind(noReread) == .versionBump)
        noReread.repricesHistory = false
        #expect(ScanCoordinator.cycleKind(noReread) == .coldStart)
        noReread.launchWorkSettled = true
        #expect(ScanCoordinator.cycleKind(noReread) == .backfill)
    }

    // MARK: - The scan line's lag

    @Test func lagFormatsAsWholeSecondsAfterMs() {
        #expect(ScanCoordinator.lagToken(nil) == "")
        #expect(ScanCoordinator.lagToken(0.4) == " lag=0")
        #expect(ScanCoordinator.lagToken(1.5) == " lag=2")
        #expect(ScanCoordinator.lagToken(783.2) == " lag=783")
        // A turn stamped a moment ahead of the clock is no lag, not a negative one.
        #expect(ScanCoordinator.lagToken(-2) == " lag=0")
        #expect(ScanCoordinator.lagToken(.infinity) == "")
        #expect(ScanCoordinator.lagToken(.nan) == "")
    }

    /// From what the cycle inserted, and only when it inserted: a quiet cycle
    /// has no `lag=`, so an idle stretch never reads as lag.
    @ScanActor
    @Test func theScanLineCarriesLagOnlyWhenTheCycleInserted() async throws {
        let turnAt = Date().addingTimeInterval(-90)
        let r = try Self.root(files: ["a.jsonl": [Self.line("1", at: turnAt)]])
        defer { try? FileManager.default.removeItem(at: r) }
        let coordinator = Self.coordinator(root: r, container: try PacerStore.makeInMemoryContainer())

        let first = try await coordinator.runOnce()
        #expect(first.persisterStats.inserted == 1)
        let lag = try #require(first.ingestLagSeconds)
        #expect(lag >= 89, "\(lag)")
        let text = coordinator.formatReport(first)
        #expect(text.contains(" ms="))
        #expect(text.contains(" lag="))
        // After `ms=`, before the phase tail.
        let ms = try #require(text.range(of: " ms="))
        let lagAt = try #require(text.range(of: " lag="))
        let phases = try #require(text.range(of: " ["))
        #expect(ms.lowerBound < lagAt.lowerBound && lagAt.lowerBound < phases.lowerBound)

        let quiet = try await coordinator.runOnce()
        #expect(quiet.persisterStats.inserted == 0)
        #expect(quiet.ingestLagSeconds == nil)
        #expect(!coordinator.formatReport(quiet).contains("lag="))
    }

    // MARK: - The loop gives each cycle its priority

    /// End to end through `runForever`, from a loop started at utility as the
    /// app starts it: the launch's cycle and a backfill are started at utility,
    /// an incremental cycle at default.
    ///
    /// What is asserted is the priority each cycle is STARTED with, recorded
    /// by a stand-in for the cycle's body (`cycleBodyForTesting`); the cycle's
    /// real work is not run, and the next cycle's kind is chosen by the test
    /// (`outlookForTesting`). #630: this test used to run real cycles and wait
    /// for them, and on a loaded Mac utility-priority work is held back on
    /// purpose (#608), so the wait could outlast any limit. What a real cycle
    /// decides its kind from is covered by the `cycleKind` tests above and by
    /// `theLaunchsWorkIsOwedUntilACycleCommits`.
    @Test(.timeLimit(.minutes(5)))
    func theLoopRunsIncrementalCyclesAtDefaultAndTheRestAtUtility() async throws {
        let r = try Self.root(files: ["a.jsonl": [Self.line("1", at: Date().addingTimeInterval(-60))]])
        defer { try? FileManager.default.removeItem(at: r) }
        let coordinator = Self.coordinator(root: r, container: try PacerStore.makeInMemoryContainer())
        let seen = CycleLog()
        await Self.record(coordinator, into: seen)
        let run = Task.detached(priority: ScanCoordinator.loopPriority) {
            try await coordinator.runForever()
        }

        // 1. The launch's first cycle: a cold start, at utility.
        try await Self.waitFor { seen.contains(.coldStart, after: 0) }
        #expect(seen[0].kind == .coldStart)

        // 2. A duplicate repair owed: a backfill, handed back to the loop and
        //    started at utility.
        let afterStep1 = seen.count
        await Self.setOutlook(coordinator, .init(duplicateRepairDue: true))
        await coordinator.watcherForTesting.manualTrigger()
        try await Self.waitFor { seen.contains(.backfill, after: afterStep1) }

        // 3. A new turn and nothing owed: incremental, at default.
        let afterStep2 = seen.count
        await Self.setOutlook(coordinator, .init())
        await coordinator.watcherForTesting.manualTrigger()
        try await Self.waitFor { seen.contains(.incremental, after: afterStep2) }

        // 4. And the next one too: the reader stays at default between cycles.
        let afterStep3 = seen.count
        await coordinator.watcherForTesting.manualTrigger()
        try await Self.waitFor { seen.contains(.incremental, after: afterStep3) }

        await coordinator.stop()
        _ = try await run.value

        // Every cycle the loop started, a stray buffered trigger's included,
        // was started at the priority its kind gets.
        for i in 0..<seen.count {
            let entry = seen[i]
            let kind = try #require(entry.kind)
            #expect(entry.priority == ScanCoordinator.priority(for: kind), "cycle \(i): \(kind)")
        }
    }

    @ScanActor
    private static func record(_ coordinator: ScanCoordinator, into seen: CycleLog) {
        coordinator.cycleBodyForTesting = {
            seen.append(priority: Task.currentPriority, kind: coordinator.lastCycleKind)
        }
    }

    @ScanActor
    private static func setOutlook(_ coordinator: ScanCoordinator, _ outlook: ScanCoordinator.CycleOutlook) {
        coordinator.outlookForTesting = outlook
    }

    /// Until a cycle has committed, the launch's work is owed and the version
    /// records are read to say which; afterwards the outlook is memory only.
    @ScanActor
    @Test func theLaunchsWorkIsOwedUntilACycleCommits() async throws {
        let r = try Self.root(files: ["a.jsonl": [Self.line("1", at: Date())]])
        defer { try? FileManager.default.removeItem(at: r) }
        let coordinator = Self.coordinator(root: r, container: try PacerStore.makeInMemoryContainer())
        // A fresh store has no scan version: a full re-read.
        let before = coordinator.nextCycleOutlook()
        #expect(!before.launchWorkSettled && before.rereadsHistory && before.repricesHistory)
        #expect(ScanCoordinator.cycleKind(before) == .fullRescan)
        _ = try await coordinator.runOnce()
        let after = coordinator.nextCycleOutlook()
        #expect(after.launchWorkSettled)
        #expect(!after.rereadsHistory && !after.repricesHistory)
        #expect(after.dedupMapLoaded)
    }

    // MARK: - Fixtures

    static func root(files: [String: [String]]) throws -> URL {
        let root = URL(fileURLWithPath: TestSandbox.path)
            .appendingPathComponent("pacer-priority-\(UUID().uuidString)")
        let dir = root.appendingPathComponent("projects/-tmp-priority")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        for (name, lines) in files {
            try (lines.joined(separator: "\n") + "\n").write(
                to: dir.appendingPathComponent(name), atomically: true, encoding: .utf8)
        }
        return root
    }

    static func line(_ id: String, at date: Date) -> String {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let timestamp = formatter.string(from: date)
        return """
        {"type":"assistant","timestamp":"\(timestamp)","requestId":"r-\(id)","sessionId":"s-\(id)",\
        "cwd":"/tmp/priority","message":{"id":"m-\(id)","model":"claude-opus-4-7","stop_reason":"end_turn",\
        "usage":{"input_tokens":10,"output_tokens":20}}}
        """
    }

    static func append(_ text: String, to url: URL) throws {
        let handle = try FileHandle(forWritingTo: url)
        defer { try? handle.close() }
        try handle.seekToEnd()
        try handle.write(contentsOf: Data((text + "\n").utf8))
    }

    static func coordinator(root: URL, container: ModelContainer,
                            backlog: IngestBacklog? = nil) -> ScanCoordinator {
        ScanCoordinator(
            container: container,
            configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false,
                                 ingestBacklog: backlog),
            resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path]))
    }

    /// Polls a lock, off the scan actor, without awaiting the loop's task:
    /// awaiting it would raise its priority, which is what the test measures.
    /// The deadline is generous because a utility cycle in a full parallel
    /// run waits behind the rest.
    static func waitFor(_ condition: @Sendable () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(240)
        while !condition() {
            guard Date() < deadline else {
                Issue.record("timed out waiting for the scan loop")
                throw CancellationError()
            }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
    }

    /// What each cycle ran at, written by the cycle's hook and read by the
    /// test, under a lock rather than on the scan actor.
    final class CycleLog: Sendable {
        struct Entry: Sendable {
            let priority: TaskPriority
            let kind: ScanCoordinator.CycleKind?
        }
        private let entries = Mutex<[Entry]>([])
        func append(priority: TaskPriority, kind: ScanCoordinator.CycleKind?) {
            entries.withLock { $0.append(Entry(priority: priority, kind: kind)) }
        }
        var count: Int { entries.withLock { $0.count } }
        /// A cycle of `kind` recorded after the first `index` entries.
        func contains(_ kind: ScanCoordinator.CycleKind, after index: Int) -> Bool {
            entries.withLock { $0.dropFirst(index).contains { $0.kind == kind } }
        }
        subscript(_ i: Int) -> Entry { entries.withLock { $0[i] } }
    }
}
