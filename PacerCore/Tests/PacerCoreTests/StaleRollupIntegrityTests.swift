import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// The daily integrity check compares a rollup row's totals with its samples,
/// not only whether it exists (#405). A quit between a batch save of turns and
/// the save of their rollups leaves an existing row short; the closed-bucket
/// verifier never revisits a bucket that had closed before that cycle, and the
/// presence check saw a row and moved on.
@Suite struct StaleRollupIntegrityTests {

    static let opus = "claude-opus-5"
    static let sonnet = "claude-sonnet-5-5"
    static func at(_ day: Int, _ hour: Int, _ minute: Int = 0) -> Date {
        Calendar.current.date(from: DateComponents(year: 2026, month: 5, day: day, hour: hour, minute: minute))!
    }

    static func sample(_ key: String, _ at: Date, _ model: String, _ project: String,
                       input: Int64, output: Int64, cost: Double) -> TokenSample {
        let s = TokenSample(
            sampledAt: at, date: TokenSample.formatDate(at), model: model,
            inputTokens: input, outputTokens: output, cacheReadTokens: 3,
            cacheCreation5mTokens: 2, cacheCreation1hTokens: 1, sourceCostUSD: cost,
            dedupKey: key, sessionId: "s-\(project)", projectPath: project, ccVersion: "2.1.1")
        s.localHour = Calendar.current.component(.hour, from: at)
        return s
    }

    /// Two days, two models, two projects, rollups built from them in
    /// display mode (cost = the stored cost, so every number is by hand).
    @ScanActor
    static func store() async throws -> ModelContainer {
        let c = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(c)
        let samples = [
            sample("m1:r1", at(1, 12), opus, "/p/a", input: 10, output: 20, cost: 0.5),
            sample("m2:r2", at(1, 12, 30), opus, "/p/a", input: 5, output: 6, cost: 0.25),
            sample("m3:r3", at(1, 15), sonnet, "/p/b", input: 7, output: 8, cost: 0.125),
            sample("m4:r4", at(2, 9), opus, "/p/a", input: 1, output: 2, cost: 0.0625),
        ]
        for s in samples { context.insert(s) }
        try context.save()
        let pairs = Set(samples.map { DateModelPair(date: $0.date, model: $0.model) })
        let triples = Set(samples.map { DateHourModelTriple(date: $0.date, hour: $0.localHour, model: $0.model) })
        let projects = Set(samples.map { ProjectDatePair(projectPath: $0.projectPath!, date: $0.date) })
        _ = try await AggregateRecomputer(container: c, context: context, mode: .display)
            .recompute(pairs: pairs, polluted: pairs)
        _ = try await HourlyAggregateRecomputer(container: c, context: context, mode: .display)
            .recompute(buckets: triples, polluted: triples)
        _ = try await ProjectAggregateRecomputer(container: c, context: context, mode: .display)
            .recompute(pairs: projects, polluted: projects)
        try context.save()
        return c
    }

    /// The daily read's sums, everything before `before` summed.
    @ScanActor
    static func read(_ c: ModelContainer, before: String = "9999-12-31",
                     costs: Bool = true) throws -> StoredBuckets {
        try StoredBuckets.read(
            from: c, totalsBefore: before,
            pricing: costs ? .init(mode: .display, snapshot: SampleCostCache.current(),
                                   generation: SampleCostCache.generation) : nil)
    }

    @ScanActor
    static func check(_ c: ModelContainer, _ stored: StoredBuckets) throws
        -> (daily: Set<DateModelPair>, project: Set<ProjectDatePair>, hourly: Set<DateHourModelTriple>) {
        let persister = try SamplePersister(context: ModelContext(c))
        try persister.checkIntegrity(against: stored)
        #expect(persister.consumeMissingAggregatePairs().isEmpty)
        #expect(persister.consumeMissingProjectAggregatePairs().isEmpty)
        #expect(persister.consumeMissingHourBuckets().isEmpty)
        #expect(persister.consumeStrandedHourBuckets().isEmpty)
        return persister.consumeStaleBuckets()
    }

    /// Update one stored turn without touching its rollups: what a batch
    /// save followed by a quit leaves (an upgrade, or an insert, committed).
    @ScanActor
    static func commitWithoutRollups(_ c: ModelContainer, key: String, input: Int64) throws {
        let context = ModelContext(c)
        let row = try #require(try context.fetch(FetchDescriptor<TokenSample>(
            predicate: #Predicate<TokenSample> { $0.dedupKey == key })).first)
        row.inputTokens += input
        try context.save()
    }

    @ScanActor
    @Test("matching rollups are left alone")
    func matchingBucketsUntouched() async throws {
        let c = try await Self.store()
        let stale = try Self.check(c, try Self.read(c))
        #expect(stale.daily.isEmpty && stale.project.isEmpty && stale.hourly.isEmpty)
    }

    @ScanActor
    @Test("a stale daily, hourly and project row is found, rebuilt, and nothing else is")
    func staleBucketsFoundAndRebuilt() async throws {
        let c = try await Self.store()
        try Self.commitWithoutRollups(c, key: "m2:r2", input: 100)

        let day1 = TokenSample.formatDate(Self.at(1, 12))
        let stale = try Self.check(c, try Self.read(c))
        #expect(stale.daily == [DateModelPair(date: day1, model: Self.opus)])
        #expect(stale.hourly == [DateHourModelTriple(date: day1, hour: 12, model: Self.opus)])
        #expect(stale.project == [ProjectDatePair(projectPath: "/p/a", date: day1)])

        // Marked for a rebuild from samples, as the coordinator does.
        let context = ModelContext(c)
        let persister = try SamplePersister(context: context)
        persister.addDirtyPairs(stale.daily)
        persister.addDirtyHourBuckets(stale.hourly)
        persister.addDirtyProjectDates(stale.project)
        _ = try await AggregateRecomputer(container: c, context: context, mode: .display)
            .recompute(pairs: persister.dirtyPairs, polluted: persister.pollutedDailyPairs)
        _ = try await HourlyAggregateRecomputer(container: c, context: context, mode: .display)
            .recompute(buckets: persister.dirtyHourBuckets, polluted: persister.pollutedHourBuckets)
        _ = try await ProjectAggregateRecomputer(container: c, context: context, mode: .display)
            .recompute(pairs: persister.dirtyProjectDates, polluted: persister.pollutedProjectPairs)
        try context.save()

        let rows = ModelContext(c)
        let daily = try rows.fetch(FetchDescriptor<DailyAggregate>())
        // 10 + (5 + 100) on day 1 for opus, by hand.
        #expect(daily.first { $0.date == day1 && $0.model == Self.opus }?.inputTokens == 115)
        #expect(daily.first { $0.date == day1 && $0.model == Self.sonnet }?.inputTokens == 7)
        let hourly = try rows.fetch(FetchDescriptor<HourlyAggregate>())
        #expect(hourly.first { $0.date == day1 && $0.hour == 12 }?.inputTokens == 115)
        #expect(hourly.first { $0.date == day1 && $0.hour == 12 }?.sampleCount == 2)
        let project = try rows.fetch(FetchDescriptor<ProjectDailyAggregate>())
        #expect(project.first { $0.projectPath == "/p/a" && $0.date == day1 }?.inputTokens == 115)
        let again = try Self.check(c, try Self.read(c))
        #expect(again.daily.isEmpty && again.project.isEmpty && again.hourly.isEmpty)
    }

    @ScanActor
    @Test("cost is compared to within float summation, and only when the prices still match")
    func costWithinEpsilon() async throws {
        let c = try await Self.store()
        let day2 = TokenSample.formatDate(Self.at(2, 9))
        let context = ModelContext(c)
        let row = try #require(try context.fetch(FetchDescriptor<DailyAggregate>(
            predicate: #Predicate<DailyAggregate> { $0.date == day2 })).first)

        // The last bits of a sum taken in another order: not stale.
        row.totalCostUSD = 0.0625 * (1 + 1e-12)
        try context.save()
        #expect(try Self.check(c, try Self.read(c)).daily.isEmpty)

        // A cent off, tokens equal: stale on cost alone.
        row.totalCostUSD = 0.0725
        try context.save()
        #expect(try Self.check(c, try Self.read(c)).daily == [DateModelPair(date: day2, model: Self.opus)])

        // Read with other prices (no basis): tokens only, so not stale.
        #expect(try Self.check(c, try Self.read(c, costs: false)).daily.isEmpty)
    }

    @ScanActor
    @Test("today's buckets are left to the closed-bucket verifier")
    func openDayNotCompared() async throws {
        let c = try await Self.store()
        try Self.commitWithoutRollups(c, key: "m4:r4", input: 100)
        let day2 = TokenSample.formatDate(Self.at(2, 9))
        let stale = try Self.check(c, try Self.read(c, before: day2))
        #expect(stale.daily.isEmpty && stale.project.isEmpty && stale.hourly.isEmpty)
    }

    /// End to end on a store file with a valid dedup index: the walk that is
    /// due reads and sums in the background, and the next cycle rebuilds the
    /// stale rows.
    @ScanActor
    @Test("the coordinator rebuilds a stale row the daily read finds")
    func coordinatorRebuildsStaleRow() async throws {
        let dir = URL(fileURLWithPath: NSTemporaryDirectory())
            .appendingPathComponent("pacer-stale-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let root = dir.appendingPathComponent("claude")
        let project = root.appendingPathComponent("projects/-Users-test-alpha")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        try (Self.lines.joined(separator: "\n") + "\n").write(
            to: project.appendingPathComponent("sess-stale.jsonl"), atomically: true, encoding: .utf8)
        let c = try PacerStore.makeModelContainer(at: dir.appendingPathComponent("pacer.sqlite"))
        func coordinator() -> ScanCoordinator {
            ScanCoordinator(
                container: c,
                configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false,
                                     desktopSessions: nil),
                resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path]),
                homeDirectory: dir.appendingPathComponent("home", isDirectory: true))
        }
        let first = coordinator()
        _ = try await first.runOnce()
        await first.stop()

        // A turn committed without its rollups (same row count, so the dedup
        // index still loads), and the walk made due.
        try Self.commitWithoutRollups(c, key: "msg-2:req-2", input: 1_000)
        let edit = ModelContext(c)
        for row in try edit.fetch(FetchDescriptor<ClaudeCodeMeta>())
        where row.key == ClaudeCodeMetaKey.lastIntegrityWalkAt { row.value = "0" }
        try edit.save()
        func sums() throws -> (samples: Int64, daily: Int64, hourly: Int64, project: Int64) {
            let r = ModelContext(c)
            return (try r.fetch(FetchDescriptor<TokenSample>()).reduce(0) { $0 + $1.inputTokens },
                    try r.fetch(FetchDescriptor<DailyAggregate>()).reduce(0) { $0 + $1.inputTokens },
                    try r.fetch(FetchDescriptor<HourlyAggregate>()).reduce(0) { $0 + $1.inputTokens },
                    try r.fetch(FetchDescriptor<ProjectDailyAggregate>()).reduce(0) { $0 + $1.inputTokens })
        }
        #expect(try sums() == (1_300, 300, 300, 300))

        let second = coordinator()
        _ = try await second.runOnce()          // loads the index, starts the read
        await second.awaitIntegrityRead()
        _ = try await second.runOnce()          // rebuilds what it found
        #expect(try sums() == (1_300, 1_300, 1_300, 1_300))
        await second.stop()
    }

    private static func line(at timestamp: String, input: Int, output: Int, id: String) -> String {
        let fields: [String: Any] = [
            "type": "assistant",
            "timestamp": timestamp,
            "requestId": "req-\(id)",
            "cwd": "/Users/test/alpha",
            "sessionId": "sess-stale",
            "message": [
                "model": "claude-opus-4-7",
                "id": "msg-\(id)",
                "stop_reason": "end_turn",
                "usage": [
                    "input_tokens": input,
                    "output_tokens": output,
                    "cache_read_input_tokens": 0,
                    "cache_creation": ["ephemeral_5m_input_tokens": 0, "ephemeral_1h_input_tokens": 0],
                ],
            ] as [String: Any],
        ]
        return String(data: try! JSONSerialization.data(withJSONObject: fields), encoding: .utf8)!
    }

    private static let lines = [
        line(at: "2026-04-30T12:00:00.000Z", input: 100, output: 50, id: "1"),
        line(at: "2026-04-30T12:05:00.000Z", input: 200, output: 80, id: "2"),
    ]
}
