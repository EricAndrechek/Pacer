import Foundation
import SwiftData
import Synchronization
import Testing
@testable import PacerCore

/// A turn the store holds on more than one row (#487).
///
/// The archive's hourly check read such a key as an archive gap, every hour,
/// and set off a full reconcile each time, while the repair that can remove
/// it ran once per version. Now the check counts each key once
/// (`StoreDuplicates`) and asks the scan to re-run the repair, at most once a
/// day. The check's own half runs beside DuckDB, in `RawArchiveReconcileTests`.
@Suite("Store duplicates (#487)")
struct StoreDuplicateRepairTests {

    static let model = "claude-opus-5"
    static let dayA: Date = Calendar.current.date(
        from: DateComponents(year: 2026, month: 5, day: 1, hour: 12))!
    static let dayB: Date = Calendar.current.date(byAdding: .day, value: 1, to: dayA)!
    /// Rows dated `dayA` are before it, `dayB`'s are not.
    static let cutoff = TokenSample.formatDate(dayB)

    static func sample(_ key: String?, at: Date, input: Int64, output: Int64,
                       cacheRead: Int64 = 0, cc5m: Int64 = 0, cc1h: Int64 = 0) -> TokenSample {
        TokenSample(
            sampledAt: at, date: TokenSample.formatDate(at), model: model,
            inputTokens: input, outputTokens: output, cacheReadTokens: cacheRead,
            cacheCreation5mTokens: cc5m, cacheCreation1hTokens: cc1h,
            sourceCostUSD: nil, dedupKey: key, sessionId: "s", projectPath: "/tmp/p",
            ccVersion: "2.1.1")
    }

    /// Every shape the keeper rule has to settle, in save order (row-id order
    /// where it matters: the full tie on `c` is saved a row at a time).
    static func seed(_ container: ModelContainer) throws {
        let context = ModelContext(container)
        // Three copies, output decides: 900 kept.
        context.insert(sample("a", at: dayA, input: 10, output: 50, cacheRead: 1))
        context.insert(sample("a", at: dayA.addingTimeInterval(1), input: 20, output: 900, cacheRead: 2))
        context.insert(sample("a", at: dayA.addingTimeInterval(2), input: 30, output: 300, cacheRead: 3))
        // Equal output: the earlier copy is kept, though written second.
        context.insert(sample("b", at: dayA.addingTimeInterval(5), input: 7, output: 70))
        context.insert(sample("b", at: dayA, input: 8, output: 70))
        // Both after the cutoff: neither counts.
        context.insert(sample("d", at: dayB, input: 1, output: 1))
        context.insert(sample("d", at: dayB, input: 2, output: 2))
        // Kept copy after the cutoff, the extra before it: the extra counts.
        context.insert(sample("e", at: dayB, input: 1, output: 100))
        context.insert(sample("e", at: dayA, input: 3, output: 10))
        // Kept copy before the cutoff, the extra after: nothing counts.
        context.insert(sample("f", at: dayA, input: 5, output: 100))
        context.insert(sample("f", at: dayB, input: 4, output: 10))
        // Not duplicates: one row, no key, an empty key (the repair skips both).
        context.insert(sample("solo", at: dayA, input: 9, output: 9))
        context.insert(sample(nil, at: dayA, input: 1, output: 1))
        context.insert(sample(nil, at: dayA, input: 1, output: 1))
        context.insert(sample("", at: dayA, input: 1, output: 1))
        context.insert(sample("", at: dayA, input: 1, output: 1))
        try context.save()
        // Equal output and instant: the lower row id is kept.
        context.insert(sample("c", at: dayA, input: 1, output: 5, cc5m: 4))
        try context.save()
        context.insert(sample("c", at: dayA, input: 2, output: 5, cc1h: 6))
        try context.save()
    }

    /// The extras dated before `cutoff`, by hand: a's 50 and 300, b's later
    /// copy, c's second row, e's `dayA` copy.
    static let expected = StoreDuplicates.Excess(
        rows: 2 + 1 + 1 + 1,
        input: (10 + 30) + 7 + 2 + 3,
        output: (50 + 300) + 70 + 5 + 10,
        cacheRead: 1 + 3,
        cc5m: 0,
        cc1h: 6)

    static func fileStore() throws -> (ModelContainer, URL) {
        let url = URL(fileURLWithPath: NSTemporaryDirectory())
            .appendingPathComponent("pacer-dupes-\(UUID().uuidString).sqlite")
        return (try PacerStore.makeModelContainer(at: url), url)
    }

    static func removeStore(_ url: URL) {
        for suffix in ["", "-wal", "-shm"] {
            try? FileManager.default.removeItem(atPath: url.path + suffix)
        }
    }

    @Test("every extra row is counted, from SQL and from a walk alike")
    func excessByHand() throws {
        let (container, url) = try Self.fileStore()
        defer { Self.removeStore(url) }
        try Self.seed(container)

        #expect(StoreDuplicates.excess(storeURL: url, beforeDate: Self.cutoff) == Self.expected)
        #expect(try StoreDuplicates.walkedExcess(in: container, beforeDate: Self.cutoff) == Self.expected)
        #expect(StoreDuplicates.excess(in: container, beforeDate: Self.cutoff) == Self.expected)

        let memory = try PacerStore.makeInMemoryContainer()
        try Self.seed(memory)
        #expect(StoreDuplicates.excess(in: memory, beforeDate: Self.cutoff) == Self.expected)
    }

    @Test("an unreadable store gives no answer, not zero")
    func unreadableStore() {
        let missing = URL(fileURLWithPath: NSTemporaryDirectory())
            .appendingPathComponent("pacer-no-store-\(UUID().uuidString).sqlite")
        #expect(StoreDuplicates.excess(storeURL: missing, beforeDate: Self.cutoff) == nil)
    }

    /// Rule 7: the repair keeps the copy `ParsedUsageEntry.isKept` picks, as
    /// far as a row can show it (every copy here is finished; rows store no
    /// file, so the row id stands in for its path), and removes exactly the
    /// rows `StoreDuplicates` counts.
    @ScanActor
    @Test("the repair keeps isKept's copy and removes exactly what was counted")
    func repairKeepsIsKeptCopy() throws {
        let (container, url) = try Self.fileStore()
        defer { Self.removeStore(url) }
        try Self.seed(container)
        let context = ModelContext(container)

        // Each duplicated key's rows as transcript copies, file named by row id.
        var copies: [String: [(entry: ParsedUsageEntry, file: String)]] = [:]
        try ModelWalk.forEach(FetchDescriptor<TokenSample>(), in: container) { s in
            guard let key = s.dedupKey, !key.isEmpty else { return }
            let file = String(format: "%06d", copies[key]?.count ?? 0)
            copies[key, default: []].append((ParsedUsageEntry(
                timestamp: s.sampledAt, model: s.model, breakdown: s.breakdown,
                dedupKey: key), file))
        }
        var keptByIsKept: [String: TokenBreakdown] = [:]
        for (key, rows) in copies where rows.count > 1 {
            let best = rows.dropFirst().reduce(rows[0]) { best, next in
                next.entry.isKept(from: next.file, over: best.entry, from: best.file) ? next : best
            }
            keptByIsKept[key] = best.entry.breakdown
        }
        #expect(keptByIsKept.count == 6)

        let everything = StoreDuplicates.excess(storeURL: url, beforeDate: "9999-12-31")
        let before = try context.fetch(FetchDescriptor<TokenSample>())
        let persister = try SamplePersister(context: context)
        #expect(try persister.repairDuplicateSamples() == 7)
        try context.save()

        let after = try ModelContext(container).fetch(FetchDescriptor<TokenSample>())
        for (key, kept) in keptByIsKept {
            #expect(after.filter { $0.dedupKey == key }.map(\.breakdown) == [kept], "\(key)")
        }
        #expect(Int64(before.count - after.count) == everything?.rows)
        #expect(before.reduce(0) { $0 + $1.inputTokens } - after.reduce(0) { $0 + $1.inputTokens }
                == everything?.input)
        #expect(before.reduce(0) { $0 + $1.outputTokens } - after.reduce(0) { $0 + $1.outputTokens }
                == everything?.output)
        #expect(StoreDuplicates.excess(storeURL: url, beforeDate: "9999-12-31")
                == StoreDuplicates.Excess())
    }

    @Test("the repair's stamp keeps its version and the day it ran")
    func repairStamp() {
        typealias Stamp = StoreDuplicates.RepairStamp
        #expect(Stamp(stored: nil) == Stamp(version: nil, day: nil))
        // Written before the day was kept.
        #expect(Stamp(stored: "1") == Stamp(version: "1", day: nil))
        #expect(Stamp(stored: "1|2026-12-01") == Stamp(version: "1", day: "2026-12-01"))
        #expect(Stamp(version: "1", day: "2026-12-01").stored == "1|2026-12-01")
        #expect(Stamp(stored: Stamp(version: "2", day: "2027-01-31").stored)
                == Stamp(version: "2", day: "2027-01-31"))
    }

    // MARK: - The re-run

    /// A coordinator over an empty transcript tree and a scratch home, so a
    /// cycle reads nothing but the store.
    @ScanActor
    static func coordinator(_ container: ModelContainer, root: URL,
                            day: @escaping () -> Date) -> ScanCoordinator {
        let coordinator = ScanCoordinator(
            container: container,
            configuration: .init(costMode: .display, watcherMode: .manual,
                                 probeStatsCache: false, desktopSessions: nil),
            resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path]),
            homeDirectory: root.appendingPathComponent("home", isDirectory: true))
        coordinator.repairClock = day
        return coordinator
    }

    static func emptyRoot() throws -> URL {
        let root = URL(fileURLWithPath: NSTemporaryDirectory())
            .appendingPathComponent("pacer-dupe-rerun-\(UUID().uuidString)")
        try FileManager.default.createDirectory(
            at: root.appendingPathComponent("projects"), withIntermediateDirectories: true)
        return root
    }

    static func stamp(_ container: ModelContainer) throws -> String? {
        let key = ClaudeCodeMetaKey.duplicateRepairVersion
        return try ModelContext(container).fetch(FetchDescriptor<ClaudeCodeMeta>(
            predicate: #Predicate<ClaudeCodeMeta> { $0.key == key })).first?.value
    }

    static func rows(_ container: ModelContainer, _ key: String) throws -> Int {
        try ModelContext(container).fetchCount(FetchDescriptor<TokenSample>(
            predicate: #Predicate<TokenSample> { $0.dedupKey == key }))
    }

    /// The hourly and daily rollups hold what the samples do.
    static func rollupsMatchSamples(_ container: ModelContainer) throws -> Bool {
        let context = ModelContext(container)
        let samples = try context.fetch(FetchDescriptor<TokenSample>())
        let hourly = try context.fetch(FetchDescriptor<HourlyAggregate>())
        let daily = try context.fetch(FetchDescriptor<DailyAggregate>())
        let rows = samples.count, input = samples.reduce(0) { $0 + $1.inputTokens }
        let output = samples.reduce(0) { $0 + $1.outputTokens }
        return hourly.reduce(0) { $0 + $1.sampleCount } == rows
            && hourly.reduce(0) { $0 + $1.inputTokens } == input
            && hourly.reduce(0) { $0 + $1.outputTokens } == output
            && daily.reduce(0) { $0 + $1.inputTokens } == input
            && daily.reduce(0) { $0 + $1.outputTokens } == output
    }

    @ScanActor
    @Test("a request re-runs the repair once a day, and the bound survives a relaunch")
    func rerunOnceADay() async throws {
        let root = try Self.emptyRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let container = try PacerStore.makeInMemoryContainer()
        do {
            // A store whose one repair ran before this change (no day kept),
            // holding a turn twice anyway.
            let context = ModelContext(container)
            context.insert(ClaudeCodeMeta(key: ClaudeCodeMetaKey.duplicateRepairVersion,
                                          value: ScanCoordinator.currentDuplicateRepairVersion))
            context.insert(Self.sample("m1:r1", at: Self.dayA, input: 10, output: 20))
            context.insert(Self.sample("m1:r1", at: Self.dayA.addingTimeInterval(1), input: 11, output: 20))
            context.insert(Self.sample("m2:r2", at: Self.dayA, input: 5, output: 6))
            try context.save()
        }
        var now = Self.dayB
        let scan = Self.coordinator(container, root: root) { now }
        let today = TokenSample.formatDate(Self.dayB)

        // Nothing asked: the version has run, so the duplicate stays, and the
        // first cycle's rebuild counts both of its rows, as on a real store.
        _ = try await scan.runOnce()
        #expect(scan.duplicateRepairRuns == 0)
        #expect(try Self.rows(container, "m1:r1") == 2)
        #expect(try Self.rollupsMatchSamples(container))

        // Asked (the archive's check found it) once the warm-up is over:
        // repaired, rollups rebuilt.
        now = now.addingTimeInterval(Self.pastWarmUp)
        scan.requestDuplicateRepair()
        _ = try await scan.runOnce()
        #expect(scan.duplicateRepairRuns == 1)
        #expect(!scan.duplicateRepairRequested)
        #expect(try Self.rows(container, "m1:r1") == 1)
        #expect(try Self.rollupsMatchSamples(container))
        #expect(try Self.stamp(container) == "\(ScanCoordinator.currentDuplicateRepairVersion)|\(today)")
        #expect(StoreDuplicates.excess(in: container, beforeDate: "9999-12-31") == StoreDuplicates.Excess())

        // Another duplicate the same day: asked again, not run.
        do {
            let context = ModelContext(container)
            context.insert(Self.sample("m2:r2", at: Self.dayA.addingTimeInterval(1), input: 5, output: 6))
            try context.save()
        }
        scan.requestDuplicateRepair()
        _ = try await scan.runOnce()
        #expect(scan.duplicateRepairRuns == 1)
        #expect(try Self.rows(container, "m2:r2") == 2)

        // A relaunch the same day, past its warm-up: the bound is in the
        // store, not the process.
        let relaunched = Self.coordinator(container, root: root) { now }
        _ = try await relaunched.runOnce()
        now = now.addingTimeInterval(Self.pastWarmUp)
        relaunched.requestDuplicateRepair()
        _ = try await relaunched.runOnce()
        #expect(relaunched.duplicateRepairRuns == 0)
        #expect(!relaunched.duplicateRepairRequested, "dropped: today's run is saved")
        #expect(try Self.rows(container, "m2:r2") == 2)

        // A cycle the next day without a finding leaves it; the next day's
        // finding runs it.
        now = Calendar.current.date(byAdding: .day, value: 1, to: Self.dayB)!
        _ = try await relaunched.runOnce()
        #expect(relaunched.duplicateRepairRuns == 0)
        relaunched.requestDuplicateRepair()
        _ = try await relaunched.runOnce()
        #expect(relaunched.duplicateRepairRuns == 1)
        #expect(try Self.rows(container, "m2:r2") == 1)
        #expect(try Self.stamp(container)
                == "\(ScanCoordinator.currentDuplicateRepairVersion)|\(TokenSample.formatDate(now))")
    }

    /// Longer than the warm-up, well inside one day from noon.
    static let pastWarmUp = ScanCoordinator.duplicateRepairWarmUp + 60

    /// A store whose one repair ran before #487, holding `m1:r1` twice,
    /// beside `others` single turns.
    @ScanActor
    static func duplicatedStore(others: Int = 0) throws -> ModelContainer {
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        for i in 0..<others {
            context.insert(sample("solo\(i)", at: dayA, input: 1, output: 1))
        }
        context.insert(ClaudeCodeMeta(key: ClaudeCodeMetaKey.duplicateRepairVersion,
                                      value: ScanCoordinator.currentDuplicateRepairVersion))
        context.insert(sample("m1:r1", at: dayA, input: 10, output: 20))
        context.insert(sample("m1:r1", at: dayA.addingTimeInterval(1), input: 11, output: 20))
        try context.save()
        return container
    }

    @ScanActor
    @Test("a request waits out the warm-up after launch")
    func requestWaitsForWarmUp() async throws {
        let root = try Self.emptyRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let container = try Self.duplicatedStore()
        var now = Self.dayB
        let scan = Self.coordinator(container, root: root) { now }
        // Asked before the first cycle, as a launch's first archive check
        // can: the first cycle leaves it, and so does one just short of the
        // warm-up, with the request kept.
        scan.requestDuplicateRepair()
        _ = try await scan.runOnce()
        now = now.addingTimeInterval(ScanCoordinator.duplicateRepairWarmUp - 1)
        _ = try await scan.runOnce()
        #expect(scan.duplicateRepairRuns == 0)
        #expect(scan.duplicateRepairRequested)
        #expect(try Self.rows(container, "m1:r1") == 2)
        now = now.addingTimeInterval(1)
        _ = try await scan.runOnce()
        #expect(scan.duplicateRepairRuns == 1)
        #expect(!scan.duplicateRepairRequested)
        #expect(try Self.rows(container, "m1:r1") == 1)
    }

    /// Spins until `stop()` has been asked for. The deadline only keeps a
    /// hang from holding the suite: a loaded Mac can take seconds to start
    /// the task that asks.
    nonisolated static func waitForStop(_ scan: ScanCoordinator) {
        let deadline = Date().addingTimeInterval(60)
        while !scan.stopRequested, Date() < deadline { usleep(1_000) }
    }

    @ScanActor
    @Test("a quit stops the repair part-way: stop returns, nothing is deleted or stamped, the request stays",
          .timeLimit(.minutes(1)))
    func stopMidRepair() async throws {
        let root = try Self.emptyRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        // Enough rows for several of the repair's checks (one per 256): its
        // two walks over 602 rows check at rows 0, 256, 512, 768 and 1,024.
        let container = try Self.duplicatedStore(others: 600)
        var now = Self.dayB
        let scan = Self.coordinator(container, root: root) { now }
        _ = try await scan.runOnce()
        now = now.addingTimeInterval(Self.pastWarmUp)

        // The quit arrives while the repair holds the actor: `stop()` is
        // called from elsewhere, and the repair's next check sees it.
        let checks = Mutex(0)
        // A Sendable box rather than a captured `Mutex`: the detached task is
        // created inside the ScanActor-isolated hook, and older compilers (the
        // CI runners' Swift) reject sending a closure that captures the hook's
        // local `Mutex` as a data race. A Sendable class is fine on both.
        final class StopResult: Sendable {
            let value = Mutex<(drained: Bool, took: Duration)?>(nil)
        }
        let stopped = StopResult()
        scan.duplicateRepairStopCheckHook = {
            guard checks.withLock({ $0 += 1; return $0 }) == 2 else { return }
            Task.detached {
                let clock = ContinuousClock()
                let started = clock.now
                let drained = await scan.stop()
                stopped.value.withLock { $0 = (drained, clock.now - started) }
            }
            Self.waitForStop(scan)
        }
        scan.requestDuplicateRepair()
        await #expect(throws: ScanCoordinator.ScanStopped.self) { try await scan.runOnce() }
        // Waited for with a cancellable sleep, not on the task: a `stop()`
        // that never returns then fails on the time limit instead of hanging.
        while stopped.value.withLock({ $0 }) == nil { try await Task.sleep(for: .milliseconds(10)) }
        let (drained, took) = try #require(stopped.value.withLock { $0 })
        #expect(drained)
        // Progress, not time: the stop landed at the check it arrived at,
        // the second of five, part-way through the first walk. Time is only a
        // backstop; a `stop()` that never returns fails on the time limit.
        #expect(checks.withLock { $0 } == 2, "stopped at the check the quit arrived at, no further")
        #expect(took < .seconds(60))
        #expect(scan.duplicateRepairRuns == 0)
        #expect(scan.duplicateRepairRequested)
        #expect(try Self.rows(container, "m1:r1") == 2)
        #expect(try Self.stamp(container) == ScanCoordinator.currentDuplicateRepairVersion)

        // The next launch: its archive check asks again, and once warmed up
        // the repair runs, the day unstamped.
        let relaunched = Self.coordinator(container, root: root) { now }
        relaunched.requestDuplicateRepair()
        _ = try await relaunched.runOnce()
        now = now.addingTimeInterval(Self.pastWarmUp)
        _ = try await relaunched.runOnce()
        #expect(relaunched.duplicateRepairRuns == 1)
        #expect(try Self.rows(container, "m1:r1") == 1)
        #expect(try Self.stamp(container)
                == "\(ScanCoordinator.currentDuplicateRepairVersion)|\(TokenSample.formatDate(now))")
    }

    struct AfterRepair: Error {}

    @ScanActor
    @Test("a cycle that throws after the repair leaves the request until a save settles it")
    func throwAfterRepairKeepsRequest() async throws {
        let root = try Self.emptyRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let container = try Self.duplicatedStore()
        var now = Self.dayB
        let scan = Self.coordinator(container, root: root) { now }
        _ = try await scan.runOnce()
        now = now.addingTimeInterval(Self.pastWarmUp)

        // After the repair, before the cycle's terminal save.
        scan.beforeRecomputeHook = { throw AfterRepair() }
        scan.requestDuplicateRepair()
        await #expect(throws: AfterRepair.self) { try await scan.runOnce() }
        #expect(scan.duplicateRepairRuns == 1)
        #expect(scan.duplicateRepairRequested)
        #expect(try Self.stamp(container) == ScanCoordinator.currentDuplicateRepairVersion,
                "nothing saved")

        // The next cycle commits what the last left in its context, the day
        // with it, and only then lets the request go; the repair is not run
        // twice.
        scan.beforeRecomputeHook = nil
        _ = try await scan.runOnce()
        #expect(scan.duplicateRepairRuns == 1)
        #expect(!scan.duplicateRepairRequested)
        #expect(try Self.rows(container, "m1:r1") == 1)
        #expect(try Self.stamp(container)
                == "\(ScanCoordinator.currentDuplicateRepairVersion)|\(TokenSample.formatDate(now))")
    }

    @ScanActor
    @Test("a request that arrives while a cycle is suspended outlives that cycle's clear")
    func requestMidCycleSurvives() async throws {
        let root = try Self.emptyRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let container = try Self.duplicatedStore()
        var now = Self.dayB
        let scan = Self.coordinator(container, root: root) { now }
        _ = try await scan.runOnce()
        now = now.addingTimeInterval(Self.pastWarmUp)

        // The cycle runs the repair, then suspends before its terminal save,
        // and the archive's check asks again meanwhile.
        scan.beforeRecomputeHook = { scan.requestDuplicateRepair() }
        scan.requestDuplicateRepair()
        _ = try await scan.runOnce()
        #expect(scan.duplicateRepairRuns == 1)
        #expect(scan.duplicateRepairRequested, "the newer request outlives the clear")

        // The next cycle settles it: today's run is saved, so it is dropped.
        scan.beforeRecomputeHook = nil
        _ = try await scan.runOnce()
        #expect(scan.duplicateRepairRuns == 1)
        #expect(!scan.duplicateRepairRequested)
    }

    @ScanActor
    @Test("a new repair version still runs unasked, and stamps its day")
    func versionStillRunsUnasked() async throws {
        let root = try Self.emptyRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let container = try PacerStore.makeInMemoryContainer()
        do {
            let context = ModelContext(container)
            context.insert(Self.sample("m1:r1", at: Self.dayA, input: 10, output: 20))
            context.insert(Self.sample("m1:r1", at: Self.dayA, input: 10, output: 20))
            try context.save()
        }
        let scan = Self.coordinator(container, root: root) { Self.dayB }
        _ = try await scan.runOnce()
        #expect(scan.duplicateRepairRuns == 1)
        #expect(try Self.rows(container, "m1:r1") == 1)
        #expect(try Self.stamp(container)
                == "\(ScanCoordinator.currentDuplicateRepairVersion)|\(TokenSample.formatDate(Self.dayB))")
        // And once run, not again the same day, asked or not.
        scan.requestDuplicateRepair()
        _ = try await scan.runOnce()
        #expect(scan.duplicateRepairRuns == 1)
    }
}
