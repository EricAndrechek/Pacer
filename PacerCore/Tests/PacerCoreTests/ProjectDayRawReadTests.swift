import Foundation
import SwiftData
import Testing
@testable import PacerCore
import PacerTestSandbox

/// A project-day rebuild reads its samples straight from SQLite on the date
/// index (#653), where the SwiftData fetch it replaces was planned on the
/// project-path index and read the project's whole history. The fetch stays
/// the reference: same rows, same totals, to the bit.
@Suite("Project-day rebuilds read SQLite on the date index")
struct ProjectDayRawReadTests {

    /// No catalog: a sample costs what Claude Code stored for it (`.auto`),
    /// so the stored costs in `seed` are summed, and the rest are zero.
    private static let pricing = PricingTable.Snapshot(pricingByModel: [:], ledger: .empty)
    private static let base = Date(timeIntervalSinceReferenceDate: 800_000_000.123_456_7)

    private func makeStore() throws -> ModelContainer {
        let url = URL(fileURLWithPath: TestSandbox.path)
            .appendingPathComponent("\(UUID().uuidString).sqlite")
        return try PacerStore.makeModelContainer(at: url)
    }

    /// Three days, four projects (one not ASCII) and the no-project bucket, two accounts,
    /// sessions, models, stored and missing costs; rows added out of time
    /// order and some deleted, so row-id order is not time order.
    private func seed(_ c: ModelContainer) throws {
        let context = ModelContext(c)
        for i in 0..<240 {
            let at = Self.base.addingTimeInterval(Double((i * 7_919) % 240) * 1_013.5)
            let s = TokenSample(
                sampledAt: at, date: TokenSample.formatDate(at),
                model: ["claude-opus-5", "claude-sonnet-5", "claude-fable-5"][(i / 3) % 3],
                inputTokens: Int64(i * 13), outputTokens: Int64(i * 7 + 1),
                cacheReadTokens: Int64(i) * 1_003, cacheCreation5mTokens: Int64(i % 5),
                cacheCreation1hTokens: Int64(i % 3) * 17,
                sourceCostUSD: i.isMultiple(of: 4) ? nil : Double(i) * 0.000_123_456_789,
                dedupKey: "k\(i)",
                sessionId: i.isMultiple(of: 9) ? nil : "session-\(i / 7)",
                // One path not ASCII: SQLite compares the bytes SwiftData wrote.
                projectPath: i.isMultiple(of: 5) ? nil : (i % 4 == 3 ? "/work/projet-é" : "/work/project-\(i % 4)"),
                ccVersion: "2.1.\(i / 60)")
            s.accountId = i.isMultiple(of: 6) ? nil : (i < 120 ? "org-a" : "org-b")
            context.insert(s)
        }
        try context.save()
        for s in try context.fetch(FetchDescriptor<TokenSample>()) where s.inputTokens % 91 == 0 {
            context.delete(s)
        }
        try context.save()
    }

    private func buckets(_ c: ModelContainer) throws -> Set<ProjectDatePair> {
        Set(try ModelContext(c).fetch(FetchDescriptor<TokenSample>()).map {
            ProjectDatePair(projectPath: $0.projectPath ?? ProjectDailyAggregate.unknownProjectPath,
                            date: $0.date)
        })
    }

    /// To 1e-12 of a dollar. A named project's rows come out of both reads in
    /// row-id order and agree to the bit; the no-project bucket's fetch is
    /// planned on the date index, (date, model, row id) order, so its sum can
    /// differ in the last bits.
    private static func cost(_ usd: Double) -> String { String(format: "%.12f", usd) }

    /// Every project rollup row and per-account row, as comparable text.
    private func rollups(_ context: ModelContext) throws -> [String] {
        let global = try context.fetch(FetchDescriptor<ProjectDailyAggregate>()).map { r in
            let sessions = (try? JSONDecoder().decode([String].self, from: r.sessionIdsJSON))?.sorted() ?? []
            let models = ProjectModelBreakdowns.decode(r.modelBreakdownJSON) ?? [:]
            return "\(r.projectDateKey) in=\(r.inputTokens) out=\(r.outputTokens) cr=\(r.cacheReadTokens) "
                + "c5=\(r.cacheCreation5mTokens) c1=\(r.cacheCreation1hTokens) "
                + "cost=\(Self.cost(r.totalCostUSD)) n=\(r.sessionCount)/\(r.modelCount) "
                + "last=\(r.lastActive.timeIntervalSinceReferenceDate) s=\(sessions) "
                + "m=\(models.keys.sorted().map { "\($0):\(models[$0]!.tokens.outputTokens)" })"
        }
        let accounts = try context.fetch(FetchDescriptor<AccountProjectDailyAggregate>()).map { r in
            "\(r.accountProjectDateKey) in=\(r.inputTokens) out=\(r.outputTokens) "
                + "cost=\(Self.cost(r.totalCostUSD)) n=\(r.sessionCount)/\(r.modelCount)"
        }
        return (global + accounts).sorted()
    }

    /// A pending turn in one bucket, as the scan's context holds it between
    /// the insert and the cycle's save.
    private func pendingTurn() -> TokenSample {
        let at = Self.base.addingTimeInterval(5_000)
        let s = TokenSample(
            sampledAt: at, date: TokenSample.formatDate(at), model: "claude-opus-5",
            inputTokens: 11, outputTokens: 22, cacheReadTokens: 33, cacheCreation5mTokens: 0,
            cacheCreation1hTokens: 0, sourceCostUSD: nil, dedupKey: "pending",
            sessionId: "session-new", projectPath: "/work/project-1", ccVersion: "2.1.9")
        s.accountId = "org-b"
        return s
    }

    @ScanActor
    private func rebuildAll(_ c: ModelContainer, raw: Bool, pending: Bool) async throws
        -> (rows: [String], stats: ProjectAggregateRecomputer.Stats) {
        let context = ModelContext(c)
        if pending { context.insert(pendingTurn()) }
        let pairs = try buckets(c).union(pending
            ? [ProjectDatePair(projectPath: "/work/project-1",
                               date: TokenSample.formatDate(Self.base.addingTimeInterval(5_000)))]
            : [])
        let recomputer = ProjectAggregateRecomputer(
            container: c, context: context, mode: .auto, pricing: Self.pricing)
        recomputer.readsRaw = raw
        let stats = try await recomputer.recompute(pairs: pairs, polluted: pairs)
        return (try rollups(context), stats)
    }

    /// The claim: rebuilt from the raw read, every bucket — the no-project
    /// one, the one holding an unsaved turn — comes out as the fetch builds
    /// it, cost included to the last bit.
    @ScanActor
    @Test(arguments: [false, true])
    func aRawRebuildMatchesTheFetch(pending: Bool) async throws {
        let a = try makeStore(), b = try makeStore()
        try seed(a)
        try seed(b)
        let raw = try await rebuildAll(a, raw: true, pending: pending)
        let fetched = try await rebuildAll(b, raw: false, pending: pending)
        #expect(raw.rows == fetched.rows)
        #expect(raw.rows.count > 20)
        #expect(raw.stats.rawReads == raw.stats.pairsRecomputed)
        #expect(fetched.stats.rawReads == 0)
    }

    /// The raw read sees the store; an unsaved change to a stored sample is
    /// only in the context. The rebuild then takes the fetch, which sees it.
    @ScanActor
    @Test func anUnsavedChangeToAStoredSampleTakesTheFetch() async throws {
        let c = try makeStore()
        try seed(c)
        let context = ModelContext(c)
        let changed = try #require(try context.fetch(FetchDescriptor<TokenSample>(
            predicate: #Predicate { $0.projectPath != nil })).first)
        changed.outputTokens += 1_000
        let pair = ProjectDatePair(projectPath: changed.projectPath!, date: changed.date)
        let recomputer = ProjectAggregateRecomputer(
            container: c, context: context, mode: .auto, pricing: Self.pricing)
        let stats = try await recomputer.recompute(pairs: [pair], polluted: [pair])
        #expect(stats.rawReads == 0)
        let key = ProjectDailyAggregate.makeKey(projectPath: pair.projectPath, date: pair.date)
        let row = try #require(try context.fetch(FetchDescriptor<ProjectDailyAggregate>(
            predicate: #Predicate { $0.projectDateKey == key })).first)
        let expected = try ModelContext(c).fetch(FetchDescriptor<TokenSample>()).filter {
            $0.projectPath == pair.projectPath && $0.date == pair.date
        }.reduce(Int64(0)) { $0 + $1.outputTokens } + 1_000
        #expect(row.outputTokens == expected)
    }

    /// The whole point: SQLite must answer the read from the date index. The
    /// project-path index holds every row a project ever had.
    @Test func theReadIsPlannedOnTheDateIndex() throws {
        let c = try makeStore()
        try seed(c)
        let url = try #require(RawSampleReader.storeURL(of: c))
        let reader = try #require(RawSampleReader.BucketReader(storeURL: url))
        let plan = try #require(reader.projectDayPlan())
        #expect(plan.contains("datemodel"), "\(plan)")
        #expect(!plan.contains("projectPath"), "\(plan)")
    }
}
