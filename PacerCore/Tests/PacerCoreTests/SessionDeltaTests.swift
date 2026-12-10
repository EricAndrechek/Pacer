import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// A session takes every new turn of a scan as a delta on its cached totals,
/// however many there are (#177). Until then a scan that added more than 32
/// turns to one session (any agent wave) marked it polluted (`sPol=cap`) and
/// rebuilt it from every turn it had: a median 2.7 s on the scan actor, 101
/// times in 60 hours on the owner's Mac.
///
/// Each test ends on the same check: the rows the delta wrote, every column,
/// equal what a rebuild from the samples writes.
@Suite struct SessionDeltaTests {

    /// 100 turns into one session in one scan, across models (the top model
    /// changes), accounts, both cache-write tiers, a turn older than any
    /// stored one, and a newer project path and Claude Code version.
    @ScanActor
    @Test func aHundredTurnsInOneScanAreADeltaThatMatchesARebuild() async throws {
        let fx = try Fixture()
        let first = try await fx.cycle([
            fx.turn(0, model: Self.opus, input: 1_000, output: 2_000, account: "acct-1"),
            fx.turn(60, model: Self.opus, input: 500, output: 800, account: "acct-1"),
            fx.turn(120, model: Self.opus, input: 10, output: 20, account: "acct-1"),
        ])
        #expect(first.fastPathApplied == 0)          // first touch seeds the cache

        var batch: [Fixture.Turn] = []
        for i in 0..<100 {
            batch.append(fx.turn(
                Double(180 + i * 30),
                model: i % 3 == 0 ? Self.haiku : Self.sonnet,
                input: Int64(40 + i), output: Int64(300 + 7 * i),
                cacheRead: Int64(9_000 + 13 * i),
                cache5m: i.isMultiple(of: 4) ? Int64(200 + i) : 0,
                cache1h: i.isMultiple(of: 5) ? Int64(1_500 + i) : 0,
                account: i.isMultiple(of: 2) ? "acct-1" : "acct-2",
                project: i == 99 ? "/acme/app/sub" : "/acme/app",
                version: i == 99 ? "2.1.0" : "2.0.9"))
        }
        // A replayed turn from before the session's first stored one.
        batch[37] = fx.turn(-600, model: Self.sonnet, input: 77, output: 99, cacheRead: 5_000,
                            account: "acct-2", key: "early")

        let second = try await fx.cycle(batch)

        #expect(fx.persister.stats.sessionPollution.isEmpty)
        #expect(fx.persister.pollutedSessionIds.isEmpty)
        #expect(fx.persister.pendingSessionSamples[Self.sid]?.count == 100)
        #expect(second.fastPathApplied == 1)
        #expect(second.missPolluted == 0)

        let delta = try fx.rows()
        let global = try #require(try fx.context.fetch(FetchDescriptor<SessionInfo>()).first)
        // The top model moved from Opus to Sonnet, by all five token kinds.
        #expect(global.topModel == Self.sonnet)
        #expect(global.firstSeenAt == fx.t0.addingTimeInterval(-600))
        #expect(global.lastSeenAt == fx.t0.addingTimeInterval(180 + 99 * 30))
        #expect(global.projectPath == "/acme/app/sub")
        #expect(global.ccVersion == "2.1.0")
        #expect(global.cumulativeCostUSD > 0)        // priced, not a silent zero
        #expect(global.pricedByRecordIds.split(separator: "\n").count == 4)   // both Sonnet prices
        var batchInput: Int64 = 0
        for i in 0..<100 { batchInput += Int64(40 + i) }
        let expectedInput: Int64 = 1_510 + batchInput - Int64(40 + 37) + 77
        #expect(global.cumulativeInputTokens == expectedInput)
        #expect(try await fx.rebuilt() == delta)
        #expect(delta.count == 3)                    // global + acct-1 + acct-2
    }

    /// A streamed turn's finished copy inside a large batch: one replaces a
    /// row stored in an earlier scan (a delta: the partial copy off, the
    /// finished one on), one replaces a row inserted in this same batch (the
    /// pending add already reads the finished counts, so no delta at all).
    @ScanActor
    @Test func supersedingTurnsInsideALargeBatchLandWhereARebuildDoes() async throws {
        let fx = try Fixture()
        _ = try await fx.cycle([
            fx.turn(0, model: Self.opus, input: 100, output: 200, account: "acct-1"),
            fx.turn(30, model: Self.opus, input: 100, output: 20, account: "acct-1", key: "stored-partial"),
        ])

        // A typed loop, not `(0..<100).map { … }`: inferring that closure's
        // arguments all at once timed out the type checker on CI's runners.
        var batch: [Fixture.Turn] = []
        for i in 0..<100 {
            let account: String = i.isMultiple(of: 3) ? "acct-2" : "acct-1"
            batch.append(fx.turn(Double(60 + i * 10), model: Self.sonnet, input: 50,
                                 output: Int64(100 + i), account: account))
        }
        batch.append(fx.turn(30, model: Self.opus, input: 100, output: 900, account: "acct-1",
                             key: "stored-partial"))
        batch.append(fx.turn(2_000, model: Self.sonnet, input: 60, output: 15, account: "acct-2",
                             key: "new-partial"))
        batch.append(fx.turn(2_000, model: Self.sonnet, input: 60, output: 700, account: "acct-2",
                             key: "new-partial"))
        let stats = try await fx.cycle(batch)

        #expect(fx.persister.stats.upgradedFromPartial == 2)
        #expect(fx.persister.stats.sessionPollution.isEmpty)
        // Only the stored row's upgrade is a delta of its own.
        #expect(fx.persister.pendingSessionUpgrades[Self.sid]?.count == 1)
        #expect(fx.persister.pendingSessionSamples[Self.sid]?.count == 101)
        #expect(stats.fastPathApplied == 1)

        let global = try #require(try fx.context.fetch(FetchDescriptor<SessionInfo>()).first)
        var batchOutput: Int64 = 0
        for i in 0..<100 { batchOutput += Int64(100 + i) }
        let expectedOutput: Int64 = 200 + 900 + 700 + batchOutput
        #expect(global.cumulativeOutputTokens == expectedOutput)
        let delta = try fx.rows()
        #expect(try await fx.rebuilt() == delta)
    }

    /// A turn rewritten underneath the session (moved to another account)
    /// inside a large batch: no delta describes that, so the session is
    /// polluted for the rewrite, not for its size, and rebuilt.
    @ScanActor
    @Test func aRewriteInsideALargeBatchStillRebuilds() async throws {
        let fx = try Fixture()
        _ = try await fx.cycle([
            fx.turn(0, model: Self.opus, input: 100, output: 200, account: "acct-1", key: "moved"),
        ])

        var batch: [Fixture.Turn] = []
        for i in 0..<100 {
            batch.append(fx.turn(Double(60 + i * 10), model: Self.opus, input: 10, output: 20,
                                 account: "acct-1"))
        }
        let stats = try await fx.cycle(batch) {
            let moved = try #require(try fx.context.fetch(FetchDescriptor<TokenSample>(
                predicate: #Predicate { $0.dedupKey == "moved" })).first)
            moved.accountId = "acct-2"
            fx.persister.markSamplesForRebuild([moved])
        }

        #expect(fx.persister.stats.sessionPollution == ["restamp": 1])
        #expect(fx.persister.pendingSessionSamples[Self.sid] == nil)
        #expect(stats.fastPathApplied == 0)
        #expect(stats.missPolluted == 1)
        let delta = try fx.rows()
        #expect(delta.contains { $0.hasPrefix("A acct-2|\(Self.sid) ") })
        #expect(try await fx.rebuilt() == delta)
    }

    /// What the lists hold in one pass is bounded across sessions, and a
    /// session past the budget is polluted (`cap`) and holds nothing.
    @ScanActor
    @Test func theBudgetBoundsWhatAPassHolds() async throws {
        let fx = try Fixture()
        fx.persister.pendingSessionBudget = 10
        var n = 0
        func insert(_ session: String, _ count: Int) throws {
            for _ in 0..<count {
                n += 1
                #expect(try fx.persister.insert(Self.makeEntry(
                    at: fx.t0.addingTimeInterval(Double(n)), model: Self.opus, input: 1, output: 1,
                    key: "b\(n)", session: session)))
            }
        }
        try insert("s-a", 6)
        try insert("s-b", 4)
        #expect(fx.persister.pollutedSessionIds.isEmpty)

        try insert("s-c", 1)                         // the eleventh: over budget
        try insert("s-a", 1)                         // a held session past it lets go
        #expect(fx.persister.pollutedSessionIds == ["s-c", "s-a"])
        #expect(fx.persister.stats.sessionPollution == ["cap": 2])
        #expect(fx.persister.pendingSessionSamples["s-a"] == nil)

        try insert("s-d", 3)                         // room again: 4 + 3 held
        #expect(fx.persister.pendingSessionSamples["s-b"]?.count == 4)
        #expect(fx.persister.pendingSessionSamples["s-d"]?.count == 3)
        try insert("s-d", 4)                         // 11th held: s-d goes too
        #expect(fx.persister.pendingSessionSamples["s-d"] == nil)
        #expect(fx.persister.stats.sessionPollution == ["cap": 3])

        try fx.persister.flush()
        fx.persister.clearDirtyPairs()
        try insert("s-e", 10)                        // a new pass starts empty
        #expect(fx.persister.pollutedSessionIds.isEmpty)
        #expect(fx.persister.pendingSessionSamples["s-e"]?.count == 10)
    }
}

// MARK: - Fixture

extension SessionDeltaTests {

fileprivate static let sid = "sess-177"
fileprivate static let opus = "claude-opus-4-8"
fileprivate static let sonnet = "claude-sonnet-4-6"
fileprivate static let haiku = "claude-haiku-4-5"

fileprivate static func makeEntry(at: Date, model: String, input: Int64, output: Int64,
                       cacheRead: Int64 = 0, cache5m: Int64 = 0, cache1h: Int64 = 0,
                       key: String, session: String = sid, project: String = "/acme/app",
                       version: String? = "2.0.9") -> ParsedUsageEntry {
    ParsedUsageEntry(
        timestamp: at, model: model,
        breakdown: TokenBreakdown(inputTokens: input, outputTokens: output,
                                  cacheReadTokens: cacheRead, cacheCreation5mTokens: cache5m,
                                  cacheCreation1hTokens: cache1h),
        dedupKey: key, sessionId: session, projectPath: project, claudeCodeVersion: version)
}

@ScanActor
fileprivate final class Fixture {
    struct Turn {
        let entry: ParsedUsageEntry
        let account: String
    }

    let container: ModelContainer
    let context: ModelContext
    let persister: SamplePersister
    let t0 = Date(timeIntervalSince1970: 1_764_000_000)
    /// A rate per model and per part, and a Sonnet price change part-way
    /// through the session, so a turn priced at the wrong rate, time or part
    /// moves the cost and the priced-by tokens.
    lazy var pricing: PricingTable.Snapshot = {
        func record(_ model: String, _ scale: Double, from: Date = .distantPast,
                    to: Date? = nil) -> PriceRecordValue {
            PriceRecordValue(key: CanonicalModelID(model: model),
                             rates: PriceRates(input: 3e-6 * scale, output: 15e-6 * scale,
                                               cacheRead: 0.3e-6 * scale, cacheWrite5m: 3.75e-6 * scale,
                                               cacheWrite1h: 6e-6 * scale),
                             effectiveFrom: from, effectiveTo: to, source: .litellm, reviewedAt: nil)
        }
        let change = t0.addingTimeInterval(1_500)
        return PricingTable.Snapshot(pricingByModel: [:], ledger: PriceLedger(records: [
            record(opus, 5), record(haiku, 0.33),
            record(sonnet, 1, to: change), record(sonnet, 1.7, from: change),
        ]))
    }()
    private var nextKey = 0

    init() throws {
        container = try ModelContainer(
            for: Schema(PacerStore.allModelTypes),
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        context = ModelContext(container)
        persister = try SamplePersister(context: context)
    }

    lazy var recomputer = SessionInfoRecomputer(
        container: container, context: context, mode: .calculate,
        cache: SessionRollupCache(), pricing: pricing)

    func turn(_ offset: TimeInterval, model: String, input: Int64, output: Int64,
              cacheRead: Int64 = 0, cache5m: Int64 = 0, cache1h: Int64 = 0,
              account: String, key: String? = nil, project: String = "/acme/app",
              version: String? = "2.0.9") -> Turn {
        nextKey += 1
        return Turn(entry: makeEntry(
            at: t0.addingTimeInterval(offset), model: model, input: input, output: output,
            cacheRead: cacheRead, cache5m: cache5m, cache1h: cache1h,
            key: key ?? "t\(nextKey)", project: project, version: version), account: account)
    }

    /// One scan's inserts, then its session recompute and save, as
    /// `ScanCoordinator.runScanCycle` orders them. `beforeFlush` stands in
    /// for whatever else the pass does to stored rows.
    func cycle(_ turns: [Turn],
               beforeFlush: () throws -> Void = {}) async throws -> SessionInfoRecomputer.Stats {
        persister.clearDirtyPairs()
        let byKey = Dictionary(turns.map { ($0.entry.dedupKey!, $0.account) },
                               uniquingKeysWith: { $1 })
        for t in turns { _ = try persister.insert(t.entry) }
        // Stand in for the account trail, which stamps samples at insert.
        for sample in persister.pendingSessionSamples.values.joined() {
            sample.accountId = sample.dedupKey.flatMap { byKey[$0] }
        }
        try beforeFlush()
        try persister.flush()
        let stats = try await recomputer.recompute(
            sessionIds: persister.dirtySessionIds,
            pending: persister.pendingSessionSamples,
            polluted: persister.pollutedSessionIds,
            upgrades: persister.pendingSessionUpgrades)
        try context.save()
        return stats
    }

    /// Every column of every session row, global and per account.
    func rows() throws -> [String] {
        func fields(_ c: CostComponents) -> String {
            [c.input, c.output, c.cacheRead, c.cacheWrite5m, c.cacheWrite1h]
                .map { String(Int64(($0 * 1e9).rounded())) }.joined(separator: ",")
        }
        // Appended field by field into a typed array: one big literal of
        // interpolations and `??` in an untyped closure can time out Xcode 16's
        // type checker (CI), as ArchiveRestoreTests.dump once did.
        let global = try context.fetch(FetchDescriptor<SessionInfo>()).map { (s: SessionInfo) -> String in
            var f: [String] = ["S", s.sessionId]
            f.append("\(s.firstSeenAt.timeIntervalSince1970)")
            f.append("\(s.lastSeenAt.timeIntervalSince1970)")
            f.append(s.projectPath)
            f.append(s.ccVersion ?? "-")
            f.append("\(Int64((s.cumulativeCostUSD * 1e9).rounded()))")
            f.append(fields(s.costComponents))
            f.append(s.pricedByRecordIds.replacingOccurrences(of: "\n", with: ";"))
            f.append("\(s.cumulativeInputTokens)")
            f.append("\(s.cumulativeOutputTokens)")
            f.append("\(s.cumulativeCacheReadTokens)")
            f.append("\(s.cumulativeCacheCreation5mTokens)")
            f.append("\(s.cumulativeCacheCreation1hTokens)")
            f.append(s.topModel)
            return f.joined(separator: " ")
        }
        let perAccount = try context.fetch(FetchDescriptor<AccountSessionInfo>()).map { (s: AccountSessionInfo) -> String in
            var f: [String] = ["A", s.accountSessionKey, s.accountId, s.sessionId]
            f.append("\(s.firstSeenAt.timeIntervalSince1970)")
            f.append("\(s.lastSeenAt.timeIntervalSince1970)")
            f.append(s.projectPath)
            f.append(s.ccVersion ?? "-")
            f.append("\(Int64((s.cumulativeCostUSD * 1e9).rounded()))")
            f.append(fields(s.costComponents))
            f.append("\(s.cumulativeInputTokens)")
            f.append("\(s.cumulativeOutputTokens)")
            f.append("\(s.cumulativeCacheReadTokens)")
            f.append("\(s.cumulativeCacheCreation5mTokens)")
            f.append("\(s.cumulativeCacheCreation1hTokens)")
            f.append(s.topModel)
            return f.joined(separator: " ")
        }
        return (global + perAccount).sorted()
    }

    /// The session rebuilt from its samples by a recomputer with nothing
    /// cached, the path every delta must agree with.
    func rebuilt() async throws -> [String] {
        let fresh = SessionInfoRecomputer(
            container: container, context: context, mode: .calculate,
            cache: SessionRollupCache(), pricing: pricing)
        let stats = try await fresh.recompute(sessionIds: [sid], polluted: [sid])
        #expect(stats.fastPathApplied == 0)
        try context.save()
        return try rows()
    }
}
}
