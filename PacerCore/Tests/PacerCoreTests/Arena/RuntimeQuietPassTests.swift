import Foundation
import PacerTestSandbox
import Testing
import SwiftData
@testable import PacerCore

/// A grader pass reads nothing of an account with nothing new to grade, and
/// everything it used to of one that has (`ArenaRecordScorer.quietCheck`):
/// a cycle another has followed, a followed cycle's reset passing, older rows
/// rewritten, new grade inputs, and a day without a full pass all read again.
@Suite("Arena grader: quiet passes read nothing", .serialized, .hangBackstop)
struct RuntimeQuietPassTests {
    typealias Fx = RuntimeEngineTests
    static let account = Fx.account
    static let now = Fx.now

    static func runtime(_ container: ModelContainer, writes: RateLimitWriteCounter?,
                        roster: [ArenaModelSpec] = [Fx.peeker],
                        weights: @escaping @Sendable (String) -> URL? = { _ in nil }) -> ArenaRuntime {
        var config = Fx.noSleep()
        config.limitWrites = writes
        return ArenaRuntime(container: container, roster: ArenaRoster(registry: roster), weights: weights,
                            ensureWeights: { _ in }, config: config, progress: ArenaScoringProgressBoard(),
                            pressure: MemoryPressure(), onRecordLanded: { _, _ in }, onLiveLanded: { _ in })
    }

    /// Five-hour readings of a cycle that resets at `reset`, every ten minutes
    /// over `from...to`, as the poller writes them.
    static func write(_ container: ModelContainer, reset: Date, from: Date, to: Date, pct: Double = 10) throws {
        let ctx = ModelContext(container)
        var t = from
        while t <= to {
            ctx.insert(RateLimitSample(sampledAt: t, window: "five_hour", usedPercentage: pct, resetsAt: reset,
                                       source: "oauth", accountId: account))
            t = t.addingTimeInterval(600)
        }
        try ctx.save()
    }

    /// The live cycle's reset in `RuntimeEngineTests.seeded`.
    static let liveReset = now.addingTimeInterval(-2 * 3600 + Fx.fiveHours)

    @Test func aPassWithNothingNewReadsNothing() async throws {
        let container = try Fx.seeded()
        let writes = RateLimitWriteCounter()
        let rt = Self.runtime(container, writes: writes)
        let first = await rt.scorer.pass(accounts: [Self.account], now: Self.now)
        #expect(first.accountsRead == 1)
        #expect(first.outcomes > 0)
        let before = rt.scorer.reads.history
        #expect(before > 0)

        // Fifteen minutes on, nothing written, no cycle due: no read at all.
        let second = await rt.scorer.pass(accounts: [Self.account], now: Self.now.addingTimeInterval(900))
        #expect(second.accountsQuiet == 1)
        #expect(second.accountsRead == 0)
        #expect(second.outcomes == 0)
        // Only the two rows naming the grade inputs (`ArenaStoreReads.Kind.gradeInputs`).
        #expect(rt.scorer.reads.history == before)
    }

    @Test func rowsWrittenWithoutANewCycleAreReadAloneAndGradeNothing() async throws {
        let container = try Fx.seeded()
        let writes = RateLimitWriteCounter()
        let rt = Self.runtime(container, writes: writes)
        _ = await rt.scorer.pass(accounts: [Self.account], now: Self.now)
        // Another poll of the live cycle.
        try Self.write(container, reset: Self.liveReset, from: Self.now.addingTimeInterval(60),
                       to: Self.now.addingTimeInterval(60))
        writes.note(account: Self.account)
        let limits = rt.scorer.reads.count(.limits) + rt.scorer.reads.count(.fullLimits)
        let probes = rt.scorer.reads.count(.probe)
        let second = await rt.scorer.pass(accounts: [Self.account], now: Self.now.addingTimeInterval(900))
        #expect(second.accountsProbed == 1)
        #expect(rt.scorer.reads.count(.probe) == probes + 1)
        #expect(rt.scorer.reads.count(.limits) + rt.scorer.reads.count(.fullLimits) == limits)
        // And having read them, the next pass with nothing written reads nothing.
        let total = rt.scorer.reads.history
        let third = await rt.scorer.pass(accounts: [Self.account], now: Self.now.addingTimeInterval(1800))
        #expect(third.accountsQuiet == 1)
        #expect(rt.scorer.reads.history == total)
    }

    /// The live cycle ends and the next begins: the pass after reads, grades
    /// the cycle that ended, and grades it exactly as a pass that read
    /// everything would.
    @Test func aNewCycleIsGradedAsAFullReadGradesIt() async throws {
        let later = Self.liveReset.addingTimeInterval(3600)
        let nextReset = Self.liveReset.addingTimeInterval(1800 + Fx.fiveHours)
        func store() throws -> ModelContainer {
            let c = try Fx.seeded()
            // The live cycle's last readings, then a new cycle from half an
            // hour after its reset.
            try Self.write(c, reset: Self.liveReset, from: Self.now.addingTimeInterval(600),
                           to: Self.liveReset.addingTimeInterval(-600), pct: 40)
            return c
        }
        let container = try store()
        let writes = RateLimitWriteCounter()
        let rt = Self.runtime(container, writes: writes)
        _ = await rt.scorer.pass(accounts: [Self.account], now: Self.now)
        try Self.write(container, reset: nextReset, from: Self.liveReset.addingTimeInterval(1800), to: later)
        writes.note(account: Self.account)
        let second = await rt.scorer.pass(accounts: [Self.account], now: later)
        #expect(second.accountsRead == 1)
        #expect(second.outcomes > 0)

        // The same store, read whole by a scorer of its own.
        let reference = try store()
        try Self.write(reference, reset: nextReset, from: Self.liveReset.addingTimeInterval(1800), to: later)
        _ = await Self.runtime(reference, writes: nil).scorer.pass(accounts: [Self.account], now: later)
        let period = EngineSelfEval.periodKeyRL(Self.liveReset)
        func grades(_ c: ModelContainer) throws -> [String: Double] {
            Dictionary(try Fx.arenaRows(c, method: Fx.peeker.name).filter { $0.periodKey == period }
                .map { ($0.key, $0.predicted) }, uniquingKeysWith: { a, _ in a })
        }
        let mine = try grades(container), theirs = try grades(reference)
        #expect(!mine.isEmpty)
        #expect(mine == theirs)
    }

    /// A cycle another has followed early is graded once its own reset passes,
    /// though nothing is written in between.
    @Test func aFollowedCycleIsGradedWhenItsResetPasses() async throws {
        let container = try Fx.seeded()
        let writes = RateLimitWriteCounter()
        let rt = Self.runtime(container, writes: writes)
        _ = await rt.scorer.pass(accounts: [Self.account], now: Self.now)
        // An early reset: a new cycle begins ten minutes on, its reset after
        // the live one's.
        let early = Self.now.addingTimeInterval(600)
        try Self.write(container, reset: early.addingTimeInterval(Fx.fiveHours), from: early, to: early)
        writes.note(account: Self.account)
        let seen = await rt.scorer.pass(accounts: [Self.account], now: early.addingTimeInterval(300))
        #expect(seen.accountsRead == 1)
        #expect(seen.outcomes == 0)          // followed, but its reset is ahead
        let quiet = await rt.scorer.pass(accounts: [Self.account], now: Self.liveReset.addingTimeInterval(-60))
        #expect(quiet.accountsQuiet == 1)
        let due = await rt.scorer.pass(accounts: [Self.account], now: Self.liveReset.addingTimeInterval(60))
        #expect(due.accountsRead == 1)
        #expect(due.outcomes > 0)
    }

    /// A poll that reports the seven-day window alone, as an Ultra account's
    /// do: the grader drops the five-hour window (`presentFixedWindows`).
    static func sevenDayOnly(_ container: ModelContainer, at: Date) throws {
        let ctx = ModelContext(container)
        ctx.insert(RateLimitSample(sampledAt: at, window: "seven_day", usedPercentage: 30,
                                   resetsAt: at.addingTimeInterval(5 * 86400), source: "oauth", accountId: account))
        try ctx.save()
    }

    /// The five-hour window drops out of a poll just after its cycle ends,
    /// and the next poll brings it back with the reset already seen. The pass
    /// after reads (`new_cycle`) and grades the cycle that ended, rather than
    /// leaving it for the window's next cycle or the day's full pass.
    @Test func aWindowThatComesBackIsReadAndGraded() async throws {
        let later = Self.liveReset.addingTimeInterval(3600)
        let nextReset = Self.liveReset.addingTimeInterval(1800 + Fx.fiveHours)
        let container = try Fx.seeded()
        try Self.write(container, reset: Self.liveReset, from: Self.now.addingTimeInterval(600),
                       to: Self.liveReset.addingTimeInterval(-600), pct: 40)
        let writes = RateLimitWriteCounter()
        let rt = Self.runtime(container, writes: writes)
        _ = await rt.scorer.pass(accounts: [Self.account], now: Self.now)

        // The next cycle begins, then a poll reports the seven-day window alone.
        try Self.write(container, reset: nextReset, from: Self.liveReset.addingTimeInterval(1800), to: later)
        try Self.sevenDayOnly(container, at: later.addingTimeInterval(60))
        writes.note(account: Self.account)
        let gone = await rt.scorer.pass(accounts: [Self.account], now: later.addingTimeInterval(120))
        #expect(gone.accountsRead == 1)
        #expect(gone.outcomes == 0)          // no five-hour window to grade the ended cycle in

        // Back, with the reset it had: no reset the account had not shown.
        try Self.write(container, reset: nextReset, from: later.addingTimeInterval(600),
                       to: later.addingTimeInterval(600))
        writes.note(account: Self.account)
        let newCycles = rt.scorer.reads.count(.newCycle)
        let back = await rt.scorer.pass(accounts: [Self.account], now: later.addingTimeInterval(700))
        #expect(back.accountsRead == 1)
        #expect(rt.scorer.reads.count(.newCycle) == newCycles + 1)
        #expect(back.outcomes > 0)
        let period = EngineSelfEval.periodKeyRL(Self.liveReset)
        #expect(try Fx.arenaRows(container, method: Fx.peeker.name).contains { $0.periodKey == period })
    }

    /// The windows a read names are its latest poll's, as the grader builds
    /// them: scoped identities only from the newest batch, account-wide twins
    /// left out, and nothing said of a kind the read had no rows of.
    @Test func aReadMarkNamesItsLatestPollsWindows() {
        let t = Self.now
        func scoped(_ identity: String, _ model: String?, at: Date) -> EngineFeatures.ScopedRow {
            .init(identity: identity, group: "weekly", label: "x", modelId: model, modelDisplayName: nil, surface: nil,
                  at: at, usedPercentage: 5, resetsAt: t.addingTimeInterval(86400), inLatestBatch: false,
                  isActive: true)
        }
        let rows = ArenaHistoryBuilder.LimitRows(rate: [], scoped: [
            scoped("weekly_scoped|a|", "a", at: t), scoped("weekly_scoped|b|", "b", at: t),
            scoped("weekly_all||", nil, at: t.addingTimeInterval(60)),
            scoped("weekly_scoped|a|", "a", at: t.addingTimeInterval(60)),
        ])
        let mark = ArenaRecordScorer.ReadMark(rows)
        #expect(mark.scopedWindows == ["weekly_scoped|a|"])
        #expect(mark.fixedWindows == nil)
        let ultra = ArenaRecordScorer.ReadMark(ArenaHistoryBuilder.LimitRows(rate: [
            .init(window: "five_hour", at: t, usedPercentage: 5, resetsAt: t.addingTimeInterval(3600)),
            .init(window: "seven_day", at: t.addingTimeInterval(600), usedPercentage: 5,
                  resetsAt: t.addingTimeInterval(86400)),
        ], scoped: []))
        #expect(ultra.fixedWindows == ["seven_day"])
        #expect(ultra.scopedWindows == nil)
    }

    @Test func rewrittenHistoryIsReadAgain() async throws {
        let container = try Fx.seeded()
        let writes = RateLimitWriteCounter()
        let rt = Self.runtime(container, writes: writes)
        _ = await rt.scorer.pass(accounts: [Self.account], now: Self.now)
        writes.noteHistoryRewritten()
        let limits = rt.scorer.reads.count(.limits)
        let second = await rt.scorer.pass(accounts: [Self.account], now: Self.now.addingTimeInterval(900))
        #expect(second.accountsRead == 1)
        #expect(rt.scorer.reads.count(.limits) == limits + 1)
    }

    @Test func aDayWithoutAFullPassForcesOne() async throws {
        let container = try Fx.seeded()
        let writes = RateLimitWriteCounter()
        let rt = Self.runtime(container, writes: writes)
        _ = await rt.scorer.pass(accounts: [Self.account], now: Self.now)
        let full = rt.scorer.reads.count(.fullLimits)
        let quiet = await rt.scorer.pass(accounts: [Self.account], now: Self.now.addingTimeInterval(23 * 3600))
        #expect(quiet.accountsQuiet == 1)
        let day = await rt.scorer.pass(accounts: [Self.account], now: Self.now.addingTimeInterval(24 * 3600 + 60))
        #expect(day.accountsRead == 1)
        #expect(rt.scorer.reads.count(.fullLimits) == full + 1)
    }

    /// New grade inputs (here a model's weights arriving) read the whole
    /// depth again, whatever the account's rows say.
    @Test func newGradeInputsForceAFullPass() async throws {
        let container = try Fx.seeded()
        final class Flag: @unchecked Sendable { let lock = NSLock(); var on = false }
        let arrived = Flag()
        let pinned = ArenaModelSpec(name: "test-pinned-quiet", targets: Fx.meters, weights: ["acme/net@abc"]) {
            Fx.Peeker(context: $0)
        }
        let writes = RateLimitWriteCounter()
        let rt = Self.runtime(container, writes: writes, roster: [Fx.peeker, pinned], weights: { _ in
            arrived.lock.withLock { arrived.on } ? URL(fileURLWithPath: TestSandbox.path) : nil
        })
        _ = await rt.scorer.pass(accounts: [Self.account], now: Self.now)
        let full = rt.scorer.reads.count(.fullLimits)
        arrived.lock.withLock { arrived.on = true }
        let second = await rt.scorer.pass(accounts: [Self.account], now: Self.now.addingTimeInterval(900))
        #expect(second.accountsRead == 1)
        #expect(rt.scorer.reads.count(.fullLimits) == full + 1)
        #expect(second.outcomes > 0)          // the model that can now run is graded
    }

    /// Without the write counter (tests, a store written directly) every pass
    /// reads the rows written since, and still nothing more.
    @Test func withoutTheCounterAPassReadsOnlyTheNewRows() async throws {
        let container = try Fx.seeded()
        let rt = Self.runtime(container, writes: nil)
        _ = await rt.scorer.pass(accounts: [Self.account], now: Self.now)
        let limits = rt.scorer.reads.count(.limits) + rt.scorer.reads.count(.fullLimits)
        let second = await rt.scorer.pass(accounts: [Self.account], now: Self.now.addingTimeInterval(900))
        #expect(second.accountsProbed == 1)
        #expect(rt.scorer.reads.count(.limits) + rt.scorer.reads.count(.fullLimits) == limits)
    }

    /// An incremental pass reads the live tables only: they must hold more
    /// days than it reads, or it would miss rows moved to the archive.
    @Test func theLiveTablesOutlastTheIncrementalRead() {
        #expect(OAuthPoller.liveWindowDays > Double(ArenaRecordScorer.Config().incrementalDays))
    }
}
