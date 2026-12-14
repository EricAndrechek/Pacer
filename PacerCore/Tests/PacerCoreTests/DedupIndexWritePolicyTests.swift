import Foundation
import SwiftData
import Testing
@testable import PacerCore
import PacerTestSandbox

/// When the dedup index is written (#653), and what a launch decides after a
/// hard kill at any point of that schedule.
///
/// The index is written once the dedup map has gone `indexQuietInterval`
/// without a change, and at a quit; never on a timer while turns arrive. The
/// index on disk is therefore usually behind the store, and these tests hold
/// the launch after a kill to exactly what a walk of the store (a fresh map)
/// decides: the same answer for every copy, the same rows after every cycle.
@Suite struct DedupIndexWritePolicyTests {

    private static let base = Date(timeIntervalSince1970: 1_800_000_000)

    private static func entry(_ turn: Int, output: Int64, speed: String? = nil) -> ParsedUsageEntry {
        ParsedUsageEntry(
            timestamp: base.addingTimeInterval(Double(turn) * 60),
            model: "claude-opus-5",
            breakdown: TokenBreakdown(inputTokens: 10, outputTokens: output, cacheReadTokens: 0,
                                      cacheCreation5mTokens: 0, cacheCreation1hTokens: 0),
            storedCostUSD: nil,
            dedupKey: "msg_\(turn):req_\(turn)",
            sessionId: "s",
            projectPath: "/Users/dev/code/p",
            isComplete: output >= Self.finished(0),
            speed: speed)
    }

    /// A streamed turn's copies, smallest first. `early` is never in the
    /// transcript before the kill: it is a copy the next launch reads (a
    /// replay) whose output falls between a partial and a mid-stream copy, so
    /// a map left behind the store would take it for an upgrade.
    private static let partial: Int64 = 10
    private static let early: Int64 = 15
    private static let mid: Int64 = 20
    private static func finished(_ turn: Int) -> Int64 { 30 + Int64(turn) }

    private func store() throws -> (ModelContainer, URL) {
        let container = try ModelContainer(for: Schema(PacerStore.allModelTypes),
                                           configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let url = URL(fileURLWithPath: TestSandbox.path)
            .appendingPathComponent("dedup-\(UUID().uuidString).bin")
        return (container, url)
    }

    private func rows(_ container: ModelContainer) throws -> [String] {
        try ModelContext(container).fetch(FetchDescriptor<TokenSample>())
            .map { "\($0.dedupKey ?? "nil")=\($0.outputTokens)" }
            .sorted()
    }

    // MARK: - The schedule

    /// Nothing is written while turns arrive; the first write comes once the
    /// map has been unchanged for the quiet interval, and every new turn
    /// starts the interval again.
    @ScanActor
    @Test func writesOnlyOnceTheMapHasBeenQuiet() throws {
        let (container, url) = try store()
        defer { try? FileManager.default.removeItem(at: url) }
        let context = ModelContext(container)
        let persister = try SamplePersister(context: context, indexURL: url)
        var now = Self.base
        persister.indexClock = { now }
        func cycle(_ entries: [ParsedUsageEntry]) throws {
            for e in entries { try persister.insert(e) }
            try persister.flush()
            try context.save()
            persister.writeDedupIndexIfNeeded()
        }
        let quiet = SamplePersister.indexQuietInterval

        try cycle([Self.entry(1, output: Self.partial)])
        #expect(DedupIndex.load(from: url) == nil, "not at the end of the cycle that inserted")
        now += quiet - 1
        try cycle([])
        #expect(DedupIndex.load(from: url) == nil)
        now += 1
        try cycle([])
        #expect(try #require(DedupIndex.load(from: url)).rowCount == 1)

        // Unchanged since: nothing to write, however long it stays quiet.
        try FileManager.default.removeItem(at: url)
        now += 6 * 3_600
        try cycle([])
        #expect(DedupIndex.load(from: url) == nil)

        // Turns five minutes apart keep it from being written at all.
        for turn in 2...5 {
            now += 5 * 60
            try cycle([Self.entry(turn, output: Self.partial)])
            #expect(DedupIndex.load(from: url) == nil)
        }
        now += quiet
        try cycle([])
        #expect(try #require(DedupIndex.load(from: url)).rowCount == 5)
    }

    /// A quit writes whatever the interval says: it is the one write certain
    /// to be the last.
    @ScanActor
    @Test func aQuitWritesAtOnce() throws {
        let (container, url) = try store()
        defer { try? FileManager.default.removeItem(at: url) }
        let context = ModelContext(container)
        let persister = try SamplePersister(context: context, indexURL: url)
        persister.indexClock = { Self.base }
        try persister.insert(Self.entry(1, output: Self.partial))
        try persister.flush()
        try context.save()
        persister.writeDedupIndexIfNeeded()
        #expect(DedupIndex.load(from: url) == nil)
        persister.writeDedupIndexIfNeeded(force: true)
        #expect(try #require(DedupIndex.load(from: url)).rowCount == 1)
    }

    /// An upgrade changes no row count, so the next launch would load an
    /// index written before it. It is a change like an insert: it starts the
    /// interval, and the write after it carries the finished output.
    @ScanActor
    @Test func anUpgradeAloneIsWrittenOnceQuiet() throws {
        let (container, url) = try store()
        defer { try? FileManager.default.removeItem(at: url) }
        let context = ModelContext(container)
        let persister = try SamplePersister(context: context, indexURL: url)
        var now = Self.base
        persister.indexClock = { now }
        func cycle(_ entries: [ParsedUsageEntry]) throws {
            for e in entries { try persister.insert(e) }
            try persister.flush()
            try context.save()
            persister.writeDedupIndexIfNeeded()
        }
        try cycle([Self.entry(1, output: Self.partial)])
        now += SamplePersister.indexQuietInterval
        try cycle([])
        #expect(try #require(DedupIndex.load(from: url)).entries[DedupIndex.Key("msg_1:req_1")] == Self.partial)

        now += 60
        try cycle([Self.entry(1, output: Self.finished(1))])
        #expect(persister.stats.upgradedFromPartial == 1)
        now += SamplePersister.indexQuietInterval - 1
        try cycle([])
        #expect(try #require(DedupIndex.load(from: url)).entries[DedupIndex.Key("msg_1:req_1")] == Self.partial)
        now += 1
        try cycle([])
        let written = try #require(DedupIndex.load(from: url))
        #expect(written.rowCount == 1)
        #expect(written.entries[DedupIndex.Key("msg_1:req_1")] == Self.finished(1))
    }

    // MARK: - A hard kill at any point

    /// One step of the run the kill interrupts.
    enum Step: CaseIterable, Sendable {
        case inserted, flushed, saved, indexWritten
    }

    /// Cycles before the kill: (minutes since start, copies read). An empty
    /// cycle is a backstop tick, which is where a quiet write happens.
    private static let beforeKill: [(minute: Double, copies: [(Int, Int64)])] = [
        (0, [(0, partial), (1, finished(1))]),
        (1, [(0, finished(0)), (2, partial)]),
        (12, []),                              // quiet since minute 1: written
        (13, [(2, mid)]),                      // an upgrade, no insert
        (15, []),                              // not quiet yet
        (16, [(3, partial), (1, finished(1))]),
        (30, []),                              // written
        (31, [(3, mid)]),                      // an upgrade, no insert
        (32, [(4, partial)]),
    ]

    /// What the next launch reads: a replayed copy of every turn between its
    /// partial and mid-stream ones, then the finished copies of all but turn
    /// 2, which never gets one (6.3% of real turns don't).
    private static let afterKill: [[(Int, Int64)]] = [
        [(0, early), (1, early), (2, early), (3, early), (4, early), (5, partial)],
        [(0, finished(0)), (1, finished(1)), (3, finished(3)), (4, finished(4)), (5, finished(5))],
    ]

    /// Run the cycles before the kill, stopping after `step` of cycle
    /// `cycle`; a quit's write first if `quitWrite`. What was not saved is
    /// lost with the process.
    @ScanActor
    private func runUntilKilled(_ container: ModelContainer, indexURL: URL?,
                                cycle killCycle: Int, step killStep: Step, quitWrite: Bool) throws {
        let context = ModelContext(container)
        let persister = try SamplePersister(context: context, indexURL: indexURL)
        var now = Self.base
        persister.indexClock = { now }
        for (index, cycle) in Self.beforeKill.enumerated() {
            now = Self.base.addingTimeInterval(cycle.minute * 60)
            func killed(after step: Step) -> Bool {
                guard index == killCycle, step == killStep else { return false }
                if quitWrite { persister.writeDedupIndexIfNeeded(force: true) }
                return true
            }
            for (turn, output) in cycle.copies { try persister.insert(Self.entry(turn, output: output)) }
            if killed(after: .inserted) { return }
            try persister.flush()
            if killed(after: .flushed) { return }
            try context.save()
            if killed(after: .saved) { return }
            persister.writeDedupIndexIfNeeded()
            if killed(after: .indexWritten) { return }
        }
    }

    /// The launch after the kill: every copy's answer, the stats of each
    /// cycle, and the stored rows after each.
    struct Launch: Equatable, CustomStringConvertible {
        var decisions: [Bool] = []
        var stats: [String] = []
        var rows: [[String]] = []
        var loadedIndex = false
        var description: String { "decisions \(decisions) stats \(stats) rows \(rows)" }
        static func == (a: Launch, b: Launch) -> Bool {
            a.decisions == b.decisions && a.stats == b.stats && a.rows == b.rows
        }
    }

    @ScanActor
    private func relaunch(_ container: ModelContainer, indexURL: URL?) throws -> Launch {
        let context = ModelContext(container)
        let persister = try SamplePersister(context: context, indexURL: indexURL)
        var launch = Launch()
        for copies in Self.afterKill {
            for (turn, output) in copies {
                launch.decisions.append(try persister.insert(Self.entry(turn, output: output)))
            }
            try persister.flush()
            try context.save()
            let s = persister.stats
            launch.stats.append("ins=\(s.inserted) dup=\(s.skippedAsDuplicate) upg=\(s.upgradedFromPartial)")
            launch.rows.append(try rows(container))
        }
        launch.loadedIndex = persister.loadedDedupIndex
        return launch
    }

    /// Whether turn 2's mid-stream copy (cycle 3) was saved before the kill.
    private static func midSaved(cycle: Int, step: Step) -> Bool {
        cycle > 3 || (cycle == 3 && (step == .saved || step == .indexWritten))
    }

    /// The claim: after a kill anywhere — mid-cycle, between a save and the
    /// write, after a quiet write that later upgrades went past — the next
    /// launch decides exactly as a launch that walks the store. One row per
    /// turn, none lost, and each turn ends at its largest output (rule 7):
    /// turn 2, which never gets a finished copy, keeps the mid-stream copy
    /// the store holds and is not put back to the replayed smaller one.
    @ScanActor
    @Test(arguments: 0..<beforeKill.count, [false, true])
    func aKillAnywhereDecidesAsAFreshMap(cycle: Int, quitWrite: Bool) throws {
        for step in Step.allCases {
            let (killed, url) = try store()
            defer { try? FileManager.default.removeItem(at: url) }
            try runUntilKilled(killed, indexURL: url, cycle: cycle, step: step, quitWrite: quitWrite)
            let withIndex = try relaunch(killed, indexURL: url)

            let (reference, _) = try store()
            try runUntilKilled(reference, indexURL: nil, cycle: cycle, step: step, quitWrite: false)
            let walked = try relaunch(reference, indexURL: nil)

            #expect(withIndex == walked, "cycle \(cycle) step \(step) quitWrite \(quitWrite)")
            let final = try #require(withIndex.rows.last)
            #expect(final == [
                "msg_0:req_0=\(Self.finished(0))", "msg_1:req_1=\(Self.finished(1))",
                "msg_2:req_2=\(Self.midSaved(cycle: cycle, step: step) ? Self.mid : Self.early)",
                "msg_3:req_3=\(Self.finished(3))", "msg_4:req_4=\(Self.finished(4))",
                "msg_5:req_5=\(Self.finished(5))",
            ], "cycle \(cycle) step \(step)")
        }
    }

    /// The case the row count cannot see, on its own. A quiet write records a
    /// partial copy; the finished copy is saved after it; a kill comes before
    /// the next quiet write. The index still matches the store's row count, so
    /// the next launch loads it with the partial's output. A replayed copy
    /// smaller than the finished one then reads as an upgrade: it must not
    /// replace the finished row.
    @ScanActor
    @Test func aStaleIndexNeverPutsASmallerCopyOverAFinishedTurn() throws {
        let (container, url) = try store()
        defer { try? FileManager.default.removeItem(at: url) }
        let first = ModelContext(container)
        let before = try SamplePersister(context: first, indexURL: url)
        var now = Self.base
        before.indexClock = { now }
        try before.insert(Self.entry(1, output: Self.partial))
        try before.flush()
        try first.save()
        now += SamplePersister.indexQuietInterval
        before.writeDedupIndexIfNeeded()
        try before.insert(Self.entry(1, output: Self.finished(1)))
        try before.flush()
        try first.save()
        // Killed: no write.

        let second = ModelContext(container)
        let after = try SamplePersister(context: second, indexURL: url)
        #expect(try !after.insert(Self.entry(1, output: Self.mid)))
        #expect(after.loadedDedupIndex, "the stale index loaded: its row count matches")
        try after.flush()
        try second.save()
        #expect(try rows(container) == ["msg_1:req_1=\(Self.finished(1))"])
        #expect(after.stats.upgradedFromPartial == 0)
        #expect(after.stats.skippedAsDuplicate == 1)
        #expect(after.stats.keptStoredOverBehindMap == 1)
        // And the map now holds what the store does.
        #expect(try !after.insert(Self.entry(1, output: Self.finished(1))))
        try after.flush()
        #expect(after.stats.upgradedFromPartial == 0)
        #expect(after.stats.skippedAsDuplicate == 2)
    }

    /// During a re-read that patches pricing detail, a copy with the output a
    /// stale index recorded is a patch to it, and the store holds more. The
    /// patch would write the smaller copy's tokens over the finished row.
    @ScanActor
    @Test func aPatchAgainstAStaleIndexLeavesAFinishedTurnAlone() throws {
        let (container, url) = try store()
        defer { try? FileManager.default.removeItem(at: url) }
        let first = ModelContext(container)
        let before = try SamplePersister(context: first, indexURL: url)
        try before.insert(Self.entry(1, output: Self.partial))
        try before.flush()
        try first.save()
        before.writeDedupIndexIfNeeded(force: true)
        try before.insert(Self.entry(1, output: Self.finished(1)))
        try before.flush()
        try first.save()

        let second = ModelContext(container)
        let after = try SamplePersister(context: second, indexURL: url)
        after.backfillsPricingDetail = true
        let fast = Self.entry(1, output: Self.partial, speed: "fast")
        #expect(fast.carriesPricingDetail)
        #expect(try !after.insert(fast))
        #expect(after.loadedDedupIndex)
        #expect(after.stats.patchedPricingDetail == 1, "decided against the stale map")
        try after.flush()
        try second.save()
        #expect(try rows(container) == ["msg_1:req_1=\(Self.finished(1))"])
        #expect(after.stats.patchedPricingDetail == 0)
        let row = try #require(try ModelContext(container).fetch(FetchDescriptor<TokenSample>()).first)
        #expect(row.speed == nil)
    }
}
