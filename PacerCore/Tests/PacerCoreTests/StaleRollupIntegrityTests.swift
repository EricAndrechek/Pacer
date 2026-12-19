import Foundation
import SwiftData
import Testing
@testable import PacerCore
import PacerTestSandbox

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
        let sessions = Set(samples.compactMap(\.sessionId))
        _ = try await SessionInfoRecomputer(container: c, context: context, mode: .display)
            .recompute(sessionIds: sessions, polluted: sessions)
        try context.save()
        return c
    }

    /// Mark what the check found for a rebuild from samples and run it, as
    /// the coordinator does.
    @ScanActor
    static func rebuild(_ c: ModelContainer, _ stale: (daily: Set<DateModelPair>, project: Set<ProjectDatePair>,
                                                       hourly: Set<DateHourModelTriple>, sessions: Set<String>),
                        stranded: Set<DateHourModelTriple> = []) async throws {
        let context = ModelContext(c)
        let persister = try SamplePersister(context: context)
        persister.addDirtyPairs(stale.daily)
        persister.addDirtyHourBuckets(stale.hourly.union(stranded))
        persister.addDirtyProjectDates(stale.project)
        persister.addDirtySessionIds(stale.sessions, reason: .stale)
        _ = try await AggregateRecomputer(container: c, context: context, mode: .display)
            .recompute(pairs: persister.dirtyPairs, polluted: persister.pollutedDailyPairs)
        _ = try await HourlyAggregateRecomputer(container: c, context: context, mode: .display)
            .recompute(buckets: persister.dirtyHourBuckets, polluted: persister.pollutedHourBuckets)
        _ = try await ProjectAggregateRecomputer(container: c, context: context, mode: .display)
            .recompute(pairs: persister.dirtyProjectDates, polluted: persister.pollutedProjectPairs)
        _ = try await SessionInfoRecomputer(container: c, context: context, mode: .display)
            .recompute(sessionIds: persister.dirtySessionIds, polluted: persister.pollutedSessionIds)
        try context.save()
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
    static func check(_ c: ModelContainer, _ stored: StoredBuckets, stranded: Int = 0) throws
        -> (daily: Set<DateModelPair>, project: Set<ProjectDatePair>,
            hourly: Set<DateHourModelTriple>, sessions: Set<String>) {
        let persister = try SamplePersister(context: ModelContext(c))
        try persister.checkIntegrity(against: stored)
        #expect(persister.consumeMissingAggregatePairs().isEmpty)
        #expect(persister.consumeMissingProjectAggregatePairs().isEmpty)
        #expect(persister.consumeMissingHourBuckets().isEmpty)
        #expect(persister.consumeMissingSessionIds().isEmpty)
        #expect(persister.consumeStrandedHourBuckets().count == stranded)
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
        #expect(stale.daily.isEmpty && stale.project.isEmpty && stale.hourly.isEmpty && stale.sessions.isEmpty)
    }

    @ScanActor
    @Test("a stale daily, hourly, project and session row is found, rebuilt, and nothing else is")
    func staleBucketsFoundAndRebuilt() async throws {
        let c = try await Self.store()
        try Self.commitWithoutRollups(c, key: "m2:r2", input: 100)

        let day1 = TokenSample.formatDate(Self.at(1, 12))
        let stale = try Self.check(c, try Self.read(c))
        #expect(stale.daily == [DateModelPair(date: day1, model: Self.opus)])
        #expect(stale.hourly == [DateHourModelTriple(date: day1, hour: 12, model: Self.opus)])
        #expect(stale.project == [ProjectDatePair(projectPath: "/p/a", date: day1)])
        #expect(stale.sessions == ["s-/p/a"])

        try await Self.rebuild(c, stale)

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
        // 115 on day 1 and 1 on day 2.
        let session = try rows.fetch(FetchDescriptor<SessionInfo>()).first { $0.sessionId == "s-/p/a" }
        #expect(session?.cumulativeInputTokens == 116)
        let again = try Self.check(c, try Self.read(c))
        #expect(again.daily.isEmpty && again.project.isEmpty && again.hourly.isEmpty && again.sessions.isEmpty)
    }

    @ScanActor
    @Test("a session that names another project than its newest turn is stale; two newest turns that disagree are not")
    func sessionUnderAnotherProject() async throws {
        let c = try await Self.store()
        let context = ModelContext(c)
        func session(_ id: String) throws -> SessionInfo? {
            try ModelContext(c).fetch(FetchDescriptor<SessionInfo>()).first { $0.sessionId == id }
        }
        // The turn moved with its day, and the session was left behind.
        for row in try context.fetch(FetchDescriptor<SessionInfo>()) where row.sessionId == "s-/p/b" {
            row.projectPath = "/p/before"
        }
        try context.save()
        let stale = try Self.check(c, try Self.read(c))
        #expect(stale.daily.isEmpty && stale.project.isEmpty && stale.hourly.isEmpty)
        #expect(stale.sessions == ["s-/p/b"])
        try await Self.rebuild(c, stale)
        #expect(try session("s-/p/b")?.projectPath == "/p/b")
        #expect(try Self.check(c, try Self.read(c)).sessions.isEmpty)

        // Which of two turns of one instant is read first is nobody's rule.
        var stored = try Self.read(c)
        let twin = Self.sample("m5:r5", Self.at(1, 15), Self.sonnet, "/p/c", input: 0, output: 0, cost: 0)
        twin.sessionId = "s-/p/b"
        stored.note(twin, date: twin.date, hour: twin.localHour, pricing: nil)
        #expect(stored.sessionProjects["s-/p/b"]?.path == nil)
    }

    @ScanActor
    @Test("a closed day's rows with no samples left are rebuilt away, through the recomputers")
    func strandedClosedRowsRebuiltAway() async throws {
        let c = try await Self.store()
        // m3:r3 was the only turn of (day 1, sonnet), of /p/b on day 1 and of
        // its session: gone without its rollups, as a quit after an alias
        // rewrite leaves the old bucket.
        let context = ModelContext(c)
        for row in try context.fetch(FetchDescriptor<TokenSample>()) where row.dedupKey == "m3:r3" {
            context.delete(row)
        }
        try context.save()

        let day1 = TokenSample.formatDate(Self.at(1, 12))
        let persister = try SamplePersister(context: ModelContext(c))
        try persister.checkIntegrity(against: try Self.read(c))
        let stale = persister.consumeStaleBuckets()
        #expect(stale.daily == [DateModelPair(date: day1, model: Self.sonnet)])
        #expect(stale.project == [ProjectDatePair(projectPath: "/p/b", date: day1)])
        #expect(stale.sessions == ["s-/p/b"])
        #expect(stale.hourly.isEmpty, "an hourly row with no samples is stranded, not stale")
        let stranded = persister.consumeStrandedHourBuckets()
        #expect(stranded == [DateHourModelTriple(date: day1, hour: 15, model: Self.sonnet)])

        try await Self.rebuild(c, stale, stranded: stranded)
        let rows = ModelContext(c)
        #expect(try rows.fetch(FetchDescriptor<DailyAggregate>()).allSatisfy { $0.model != Self.sonnet })
        #expect(try rows.fetch(FetchDescriptor<ProjectDailyAggregate>()).allSatisfy { $0.projectPath != "/p/b" })
        #expect(try rows.fetch(FetchDescriptor<SessionInfo>()).allSatisfy { $0.sessionId != "s-/p/b" })
        #expect(try rows.fetch(FetchDescriptor<HourlyAggregate>()).allSatisfy { $0.model != Self.sonnet })
        let again = try Self.check(c, try Self.read(c))
        #expect(again.daily.isEmpty && again.project.isEmpty && again.hourly.isEmpty && again.sessions.isEmpty)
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
        // Its session has a turn on the open day, so it is not compared either.
        #expect(stale.daily.isEmpty && stale.project.isEmpty && stale.hourly.isEmpty && stale.sessions.isEmpty)
    }

    /// A store file fed two turns from a transcript, and coordinators on it.
    struct Fixture {
        let dir: URL
        let root: URL
        let container: ModelContainer

        init() throws {
            dir = URL(fileURLWithPath: TestSandbox.path)
                .appendingPathComponent("pacer-stale-\(UUID().uuidString)")
            root = dir.appendingPathComponent("claude")
            let project = root.appendingPathComponent("projects/-Users-test-alpha")
            try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
            try (StaleRollupIntegrityTests.lines.joined(separator: "\n") + "\n").write(
                to: project.appendingPathComponent("sess-stale.jsonl"), atomically: true, encoding: .utf8)
            container = try PacerStore.makeModelContainer(at: dir.appendingPathComponent("pacer.sqlite"))
        }

        func coordinator(_ mode: CostMode = .display) -> ScanCoordinator {
            ScanCoordinator(
                container: container,
                configuration: .init(costMode: mode, watcherMode: .manual, probeStatsCache: false,
                                     desktopSessions: nil),
                resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path]),
                homeDirectory: dir.appendingPathComponent("home", isDirectory: true))
        }

        func meta(_ key: String) throws -> String? {
            try ModelContext(container).fetch(FetchDescriptor<ClaudeCodeMeta>(
                predicate: #Predicate<ClaudeCodeMeta> { $0.key == key })).first?.value
        }

        func setMeta(_ key: String, _ value: String?) throws {
            let edit = ModelContext(container)
            for row in try edit.fetch(FetchDescriptor<ClaudeCodeMeta>()) where row.key == key {
                if let value { row.value = value } else { edit.delete(row) }
            }
            try edit.save()
        }

        func remove() { try? FileManager.default.removeItem(at: dir) }
    }

    /// End to end on a store file: the walk that is due reads and sums in
    /// the background, and the next cycle rebuilds the stale rows. With the
    /// dedup index gone, the launch rebuilds the map by walking the store,
    /// which checks presence only; the summing read must still run that day.
    @ScanActor
    @Test("the coordinator rebuilds a stale row the daily read finds", arguments: [false, true])
    func coordinatorRebuildsStaleRow(dedupIndexLost: Bool) async throws {
        let fixture = try Fixture()
        defer { fixture.remove() }
        let c = fixture.container
        let first = fixture.coordinator()
        _ = try await first.runOnce()
        await first.stop()

        // A turn committed without its rollups (same row count, so a kept
        // dedup index still loads), and the walk made due.
        try Self.commitWithoutRollups(c, key: "msg-2:req-2", input: 1_000)
        try fixture.setMeta(ClaudeCodeMetaKey.lastIntegrityWalkAt, "0")
        if dedupIndexLost {
            try FileManager.default.removeItem(at: fixture.dir.appendingPathComponent(DedupIndex.fileName))
        }
        func sums() throws -> [Int64] {
            let r = ModelContext(c)
            return [try r.fetch(FetchDescriptor<TokenSample>()).reduce(0) { $0 + $1.inputTokens },
                    try r.fetch(FetchDescriptor<DailyAggregate>()).reduce(0) { $0 + $1.inputTokens },
                    try r.fetch(FetchDescriptor<HourlyAggregate>()).reduce(0) { $0 + $1.inputTokens },
                    try r.fetch(FetchDescriptor<ProjectDailyAggregate>()).reduce(0) { $0 + $1.inputTokens },
                    try r.fetch(FetchDescriptor<SessionInfo>()).reduce(0) { $0 + $1.cumulativeInputTokens }]
        }
        #expect(try sums() == [1_300, 300, 300, 300, 300])

        let second = fixture.coordinator()
        _ = try await second.runOnce()          // loads (or rebuilds) the map, starts the read
        await second.awaitIntegrityRead()
        _ = try await second.runOnce()          // rebuilds what it found
        #expect(try sums() == [1_300, 1_300, 1_300, 1_300, 1_300])
        await second.stop()
    }

    /// The cost mode is read at launch. Rollups built under one mode and
    /// checked under another disagreed in cost almost everywhere, which the
    /// daily check took for damage; a launch under a new mode rebuilds them
    /// all instead, on purpose, as a cost-recompute version bump does.
    @ScanActor
    @Test("a launch under another cost mode rebuilds every rollup; a store with no record adopts its mode")
    func costModeChangeRebuilds() async throws {
        let fixture = try Fixture()
        defer { fixture.remove() }
        let key = ClaudeCodeMetaKey.rollupCostMode

        let first = fixture.coordinator(.display)
        _ = try await first.runOnce()
        await first.stop()
        #expect(try fixture.meta(key) == "display")

        // Same mode: nothing to rebuild.
        let same = fixture.coordinator(.display)
        #expect(try await same.runOnce().recomputeStats.pairsRecomputed == 0)
        await same.stop()

        // Another mode: every bucket rebuilt (one day, one model here), and
        // the new mode recorded.
        let other = fixture.coordinator(.calculate)
        let rebuilt = try await other.runOnce()
        #expect(rebuilt.recomputeStats.pairsRecomputed == 1)
        #expect(rebuilt.hourlyRecomputeStats.bucketsRecomputed == 1)
        #expect(rebuilt.sessionRecomputeStats.sessionsRecomputed == 1)
        await other.stop()
        #expect(try fixture.meta(key) == "calculate")

        // A store from before the record: its mode is taken as the current
        // one, nothing rebuilt, and the record written.
        try fixture.setMeta(key, nil)
        let adopting = fixture.coordinator(.calculate)
        #expect(try await adopting.runOnce().recomputeStats.pairsRecomputed == 0)
        await adopting.stop()
        #expect(try fixture.meta(key) == "calculate")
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
