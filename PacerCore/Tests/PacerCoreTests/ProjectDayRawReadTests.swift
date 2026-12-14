import Foundation
import SQLite3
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

    /// Three days, three projects (`project(_:)`) and the no-project bucket, two accounts,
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
                projectPath: Self.project(i),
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

    /// Half the rows in one project, more than any day holds, so its days
    /// are read through the date index and the others' through their own.
    /// One path not ASCII: SQLite compares the bytes SwiftData wrote.
    private static func project(_ i: Int) -> String? {
        if i.isMultiple(of: 5) { return nil }
        if !i.isMultiple(of: 3) { return "/work/big" }
        return i % 4 == 3 ? "/work/projet-é" : "/work/project-1"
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

    /// A raw read that gives up says why, and the rest of its recompute takes
    /// the fetch without trying again.
    @Test func aRawReadThatGivesUpSaysWhy() throws {
        let dir = URL(fileURLWithPath: TestSandbox.path).appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let pair = ProjectDatePair(projectPath: ProjectDailyAggregate.unknownProjectPath, date: "2026-12-01")
        func failure(_ url: URL?) -> RawSampleReader.ReadFailure? {
            var source = ProjectBucketSource(storeURL: url)
            guard source.samples(for: pair) == nil else { return nil }
            #expect(source.samples(for: pair) == nil)
            return source.failure
        }
        func database(_ name: String, _ sql: String) throws -> URL {
            let url = dir.appendingPathComponent(name)
            var db: OpaquePointer?
            #expect(sqlite3_open(url.path, &db) == SQLITE_OK)
            defer { sqlite3_close(db) }
            #expect(sqlite3_exec(db, sql, nil, nil, nil) == SQLITE_OK, "\(name)")
            return url
        }

        // No file: it will not open read-only.
        #expect(failure(dir.appendingPathComponent("missing.sqlite"))?.stage == .open)
        // A database without the table: the query will not prepare.
        let other = try database("other.sqlite", "CREATE TABLE ZOTHER (Z_PK INTEGER PRIMARY KEY)")
        #expect(failure(other) == RawSampleReader.ReadFailure(stage: .prepare, code: SQLITE_ERROR))
        // A row the model could not have written: no model.
        let columns = "Z_PK INTEGER PRIMARY KEY, ZDATE TEXT, ZMODEL TEXT, ZPROJECTPATH TEXT, ZSESSIONID TEXT, "
            + "ZSAMPLEDAT REAL, ZLOCALHOUR INTEGER, ZCCVERSION TEXT, ZINPUTTOKENS INTEGER, "
            + "ZOUTPUTTOKENS INTEGER, ZCACHEREADTOKENS INTEGER, ZCACHECREATION5MTOKENS INTEGER, "
            + "ZCACHECREATION1HTOKENS INTEGER, ZSOURCECOSTUSD REAL, ZACCOUNTID TEXT, ZSPEED TEXT, "
            + "ZINFERENCEGEO TEXT"
        let broken = try database("broken.sqlite", "CREATE TABLE ZTOKENSAMPLE (\(columns)); "
            + "INSERT INTO ZTOKENSAMPLE (ZDATE, ZSAMPLEDAT, ZLOCALHOUR) VALUES ('2026-12-01', 1.0, 3)")
        #expect(failure(broken) == RawSampleReader.ReadFailure(stage: .decode, code: nil))
        #expect("\(RawSampleReader.ReadFailure(stage: .prepare, code: SQLITE_ERROR))" == "prepare (SQLite 1)")
        #expect(ProjectAggregateRecomputer.fallbackCounter(.decode) == "data.project_raw_read.fallback.decode")
    }

    /// The whole point: each read is planned on the index it was chosen for.
    /// SQLite left to itself plans the bucket on the project-path index,
    /// every row a project ever had.
    @Test func eachReadIsPlannedOnItsIndex() throws {
        let c = try makeStore()
        try seed(c)
        let url = try #require(RawSampleReader.storeURL(of: c))
        let reader = try #require(RawSampleReader.BucketReader(storeURL: url))
        for query in [RawSampleReader.BucketReader.Query.byDate, .noProject, .countDay] {
            let plan = try #require(reader.plan(query))
            #expect(plan.contains("datemodel") && !plan.contains("projectPath"), "\(query): \(plan)")
        }
        for query in [RawSampleReader.BucketReader.Query.byProject, .countProjectUpTo] {
            let plan = try #require(reader.plan(query))
            #expect(plan.contains("projectPath") && !plan.contains("datemodel"), "\(query): \(plan)")
        }
    }

    /// A project with fewer rows than the day is read through its own index;
    /// one with more, through the day's.
    @Test func theSmallerIndexIsChosen() throws {
        let c = try makeStore()
        try seed(c)
        let url = try #require(RawSampleReader.storeURL(of: c))
        let reader = try #require(RawSampleReader.BucketReader(storeURL: url))
        let samples = try ModelContext(c).fetch(FetchDescriptor<TokenSample>())
        let perDay = Dictionary(grouping: samples, by: \.date).mapValues(\.count)
        var chosen: [RawSampleReader.BucketReader.Query] = []
        for (day, rows) in perDay {
            for path in ["/work/big", "/work/project-1"] {
                let projectRows = samples.filter { $0.projectPath == path }.count
                let query = reader.query(date: day, projectPath: path)
                #expect(query == (projectRows < rows ? .byProject : .byDate), "\(day) \(path)")
                chosen.append(query)
            }
        }
        #expect(chosen.contains(.byProject) && chosen.contains(.byDate))
    }

    // MARK: - Drift count

    /// A rebuild of a bucket the verifier picked, and nothing else wrote,
    /// that changes the row it replaces is drift; one that leaves it as it
    /// was is not. Counted for each rollup.
    @ScanActor
    @Test func aVerifiedRebuildCountsTheRowsItCorrected() async throws {
        let c = try makeStore()
        try seed(c)
        let context = ModelContext(c)
        let pairs = try buckets(c)
        let project = ProjectAggregateRecomputer(
            container: c, context: context, mode: .auto, pricing: Self.pricing)
        let daily = AggregateRecomputer(container: c, context: context, mode: .auto,
                                        pricing: Self.pricing)
        let hourly = HourlyAggregateRecomputer(container: c, context: context, mode: .auto,
                                               pricing: Self.pricing)
        let days = Set(try context.fetch(FetchDescriptor<TokenSample>()).map {
            DateModelPair(date: $0.date, model: $0.model)
        })
        let allHours = Set(try context.fetch(FetchDescriptor<TokenSample>()).map {
            DateHourModelTriple(date: $0.date, hour: $0.localHour, model: $0.model)
        })
        _ = try await project.recompute(pairs: pairs, polluted: pairs)
        _ = try await daily.recompute(pairs: days, polluted: days)
        _ = try await hourly.recompute(buckets: allHours, polluted: allHours)
        try context.save()
        // A cycle's few, under the bulk path's threshold, which counts nothing.
        let hours = Set(allHours.sorted { "\($0.date)\($0.hour)\($0.model)" < "\($1.date)\($1.hour)\($1.model)" }
            .prefix(10))
        #expect(pairs.count < 64 && days.count < 64)

        // One row of each drifts: a cost, a token count, a sample count.
        let driftedProject = try #require(try context.fetch(FetchDescriptor<ProjectDailyAggregate>()).first)
        driftedProject.totalCostUSD += 0.5
        let driftedDay = try #require(try context.fetch(FetchDescriptor<DailyAggregate>()).first)
        driftedDay.inputTokens += 1
        let firstHour = try #require(hours.sorted { "\($0.date)\($0.hour)\($0.model)" < "\($1.date)\($1.hour)\($1.model)" }.first)
        let hourKey = HourlyAggregate.makeKey(date: firstHour.date, hour: firstHour.hour, model: firstHour.model)
        let driftedHour = try #require(try context.fetch(FetchDescriptor<HourlyAggregate>(
            predicate: #Predicate { $0.dateHourModelKey == hourKey })).first)
        driftedHour.sampleCount += 1
        try context.save()

        let p = try await project.recompute(pairs: pairs, polluted: pairs, verifying: pairs)
        let d = try await daily.recompute(pairs: days, polluted: days, verifying: days)
        let h = try await hourly.recompute(buckets: hours, polluted: hours, verifying: hours)
        #expect((p.driftFound, p.driftChecked) == (1, pairs.count))
        #expect((d.driftFound, d.driftChecked) == (1, days.count))
        #expect((h.driftFound, h.driftChecked) == (1, hours.count))
        try context.save()

        // Rebuilt: nothing left to find.
        let again = try await project.recompute(pairs: pairs, polluted: pairs, verifying: pairs)
        #expect(again.driftFound == 0)
        // And a rebuild nobody asked to verify counts nothing.
        let unverified = try await project.recompute(pairs: pairs, polluted: pairs)
        #expect(unverified.driftChecked == 0)
    }
}
