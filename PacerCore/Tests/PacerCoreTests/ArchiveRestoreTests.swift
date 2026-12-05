import Foundation
import SwiftData
import PacerTestSandbox
import Testing
@testable import PacerCore

/// Any turn the raw archive holds and the store lacks comes back on launch
/// (#526), under the rules every ingest path keeps: one row per dedup key
/// (rule 1), the copy with more output wins (rule 7), the rollups rebuilt for
/// what changed. A turn the transcripts still hold keeps the transcript's
/// copy unless the archive's has more output.
///
/// The archive here is a stub `ArchiveRestoreSource`; the DuckDB reader is
/// tested where DuckDB links (`ArchiveRestoreReaderTests`,
/// `make test-ingest-parity`). Every number is written out by hand. Costs run
/// in `.display` mode, so a rollup's cost is the sum of its turns' stored
/// costs and needs no price list.
@Suite("Archive restore")
struct ArchiveRestoreTests {

    static let opus = "claude-opus-5-5"
    static let haiku = "claude-haiku-5-5"

    /// The archive: turns as `ArchiveSync` wrote them.
    final class StubArchive: ArchiveRestoreSource, @unchecked Sendable {
        var turns: [RestoredTurn]
        var dayCountsError: Error?
        /// Throws once this many days have been handed over.
        var failAfterDays: Int?
        /// Called after each day is handed over, with its index.
        /// `daysRead`: the days the restore took in full.
        var afterDay: ((Int) -> Void)?
        private(set) var turnsCalls = 0
        private(set) var daysRead: [String] = []
        private(set) var accountsCalls = 0

        struct Broken: Error {}

        init(_ turns: [RestoredTurn]) { self.turns = turns }

        func dayCounts() throws -> [String: Int] {
            if let dayCountsError { throw dayCountsError }
            return turns.reduce(into: [:]) { $0[$1.date, default: 0] += 1 }
        }

        func recordedAccounts(onDates dates: Set<String>) throws -> [String: String] {
            accountsCalls += 1
            var out: [String: String] = [:]
            for t in turns where dates.contains(t.date) {
                if let key = t.dedupKey, let account = t.accountId { out[key] = account }
            }
            return out
        }

        func turns(onDates dates: [String],
                   _ body: (String, [RestoredTurn]) throws -> Void) throws {
            turnsCalls += 1
            for (i, date) in dates.enumerated() {
                if let failAfterDays, i >= failAfterDays { throw Broken() }
                try body(date, turns.filter { $0.date == date }.sorted { $0.sampledAt < $1.sampledAt })
                daysRead.append(date)
                afterDay?(i)
            }
        }
    }

    /// Transcripts, through the bulk importer's seam: a first launch reads
    /// them all.
    final class StubTranscripts: BulkTranscriptImporter, @unchecked Sendable {
        let entries: [ParsedUsageEntry]
        init(_ entries: [ParsedUsageEntry]) { self.entries = entries }
        func importAll(roots: [ClaudePathResolver.ResolvedRoot],
                       aliases: [String: String]) throws -> BulkImportResult {
            BulkImportResult(entries: entries.sorted { $0.timestamp < $1.timestamp },
                             fileMarks: [:], seconds: 0)
        }
    }

    static func b(_ input: Int64, _ output: Int64, _ cacheRead: Int64,
                  _ cc5m: Int64, _ cc1h: Int64) -> TokenBreakdown {
        TokenBreakdown(inputTokens: input, outputTokens: output, cacheReadTokens: cacheRead,
                       cacheCreation5mTokens: cc5m, cacheCreation1hTokens: cc1h)
    }

    /// Noon UTC on a May day, filed (as the original insert filed it) under
    /// `date` and `hour`, whatever time zone this runs in.
    static func at(_ day: Int, _ minute: Int = 0) -> Date {
        Date(timeIntervalSince1970: 1_778_414_400 + Double((day - 10) * 86_400 + minute * 60))
    }

    static func archived(_ key: String?, day: Int, minute: Int = 0, hour: Int = 9,
                         model: String = opus, _ tokens: TokenBreakdown, cost: Double,
                         session: String = "s1", cwd: String = "/tmp/acme",
                         account: String? = nil, speed: String? = nil, geo: String? = nil,
                         thinking: Int? = nil, root: String? = nil, entrypoint: String? = nil) -> RestoredTurn {
        RestoredTurn(
            sampledAt: at(day, minute), date: String(format: "2026-05-%02d", day), localHour: hour, model: model,
            breakdown: tokens, sourceCostUSD: cost, dedupKey: key, sessionId: session,
            originalProjectPath: cwd, ccVersion: "2.1.0", accountId: account,
            speed: speed, inferenceGeo: geo, thinkingTokens: thinking, rootPath: root,
            entrypoint: entrypoint)
    }

    static func transcript(_ key: String?, day: Int, minute: Int = 0, _ tokens: TokenBreakdown,
                           cost: Double, session: String = "s1", thinking: Int? = nil,
                           complete: Bool = true) -> ParsedUsageEntry {
        ParsedUsageEntry(
            timestamp: at(day, minute), model: opus, breakdown: tokens, storedCostUSD: cost,
            dedupKey: key, sessionId: session, projectPath: "/tmp/acme",
            originalProjectPath: "/tmp/acme", claudeCodeVersion: "2.1.0",
            isComplete: complete, thinkingTokens: thinking)
    }

    /// An empty `projects/` tree: never the developer's real `~/.claude`.
    static func isolatedResolver() throws -> (ClaudePathResolver, URL) {
        let root = URL(fileURLWithPath: TestSandbox.path)
            .appendingPathComponent("pacer-restore-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(
            at: root.appendingPathComponent("projects"), withIntermediateDirectories: true)
        return (ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path]), root)
    }

    /// One launch: a coordinator's first cycle.
    @discardableResult
    static func launch(_ container: ModelContainer, archive: StubArchive?,
                       transcripts: [ParsedUsageEntry] = [],
                       resolver: ClaudePathResolver) async throws -> ScanCoordinator.ScanReport {
        let coordinator = ScanCoordinator(
            container: container,
            configuration: .init(costMode: .display, probeStatsCache: false,
                                 bulkImporter: StubTranscripts(transcripts),
                                 archiveRestore: archive),
            resolver: resolver)
        return try await coordinator.runOnce()
    }

    static func samples(_ container: ModelContainer) throws -> [TokenSample] {
        try ModelContext(container).fetch(FetchDescriptor<TokenSample>())
            .sorted { ($0.dedupKey ?? "", $0.sampledAt) < ($1.dedupKey ?? "", $1.sampledAt) }
    }

    /// Every stored field of every row, for "nothing changed".
    static func dump(_ container: ModelContainer) throws -> [String] {
        // Appended field by field into a typed array: one 14-element literal
        // of `??` and interpolations timed out Xcode 16's type checker (CI).
        try samples(container).map { (s: TokenSample) -> String in
            var fields: [String] = []
            fields.append(s.dedupKey ?? "-")
            fields.append(String(s.sampledAt.timeIntervalSince1970))
            fields.append(s.date)
            fields.append(String(s.localHour))
            fields.append(s.model)
            fields.append(String(describing: s.breakdown))
            fields.append(String(s.sourceCostUSD ?? -1))
            fields.append(s.sessionId ?? "-")
            fields.append(s.projectPath ?? "-")
            fields.append(s.originalProjectPath ?? "-")
            fields.append(s.accountId ?? "-")
            fields.append(s.speed ?? "-")
            fields.append(s.inferenceGeo ?? "-")
            fields.append(String(s.thinkingTokens ?? -1))
            return fields.joined(separator: "|")
        }
    }

    static func totals(_ rows: [TokenSample]) -> TokenBreakdown {
        rows.reduce(into: TokenBreakdown()) { t, s in
            t.inputTokens += s.inputTokens
            t.outputTokens += s.outputTokens
            t.cacheReadTokens += s.cacheReadTokens
            t.cacheCreation5mTokens += s.cacheCreation5mTokens
            t.cacheCreation1hTokens += s.cacheCreation1hTokens
        }
    }

    // MARK: - An empty store

    /// Three days, two models, two projects, two sessions, one keyless turn:
    /// every one comes back, with the archive's own date and hour, its
    /// recorded account (or none), and rollups that sum to it.
    @MainActor
    @Test func anEmptyStoreGetsEveryArchivedTurnBack() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        let archive = StubArchive([
            Self.archived("m1:r1", day: 10, Self.b(10, 100, 1_000, 5, 1), cost: 1.00, account: "acct-a"),
            Self.archived("m2:r2", day: 10, minute: 5, model: Self.haiku, Self.b(20, 200, 2_000, 0, 7),
                          cost: 0.25, account: "acct-a"),
            Self.archived("m3:r3", day: 11, hour: 14, Self.b(30, 300, 0, 9, 0), cost: 2.00,
                          session: "s2", cwd: "/tmp/globex"),
            Self.archived(nil, day: 11, minute: 30, hour: 14, Self.b(1, 2, 3, 4, 5), cost: 0.50,
                          session: "s2", cwd: "/tmp/globex"),
            Self.archived("m5:r5", day: 12, Self.b(40, 400, 4_000, 0, 0), cost: 3.00,
                          account: "acct-b", speed: "fast", geo: "us"),
        ])
        // Filed on the 13th where it was first stored (a Mac a day ahead):
        // it stays on the 13th, whatever this Mac's calendar says.
        archive.turns[4].date = "2026-05-13"

        let report = try await Self.launch(container, archive: archive, resolver: resolver)

        let rows = try Self.samples(container)
        #expect(rows.count == 5)
        #expect(report.persisterStats.inserted == 5)
        // 10+20+30+1+40, 100+200+300+2+400, 1000+2000+0+3+4000, 5+0+9+4+0, 1+7+0+5+0.
        #expect(Self.totals(rows) == Self.b(101, 1_002, 7_003, 18, 13))

        let m3 = try #require(rows.first { $0.dedupKey == "m3:r3" })
        #expect(m3.date == "2026-05-11" && m3.localHour == 14)
        #expect(m3.projectPath == "/tmp/globex" && m3.originalProjectPath == "/tmp/globex")
        #expect(m3.accountId == nil)       // not recorded: unattributed, never guessed
        #expect(m3.thinkingTokens == nil)  // archived as not reported
        let m5 = try #require(rows.first { $0.dedupKey == "m5:r5" })
        #expect(m5.accountId == "acct-b" && m5.speed == "fast" && m5.inferenceGeo == "us")
        #expect(m5.date == "2026-05-13")
        #expect(rows.filter { $0.dedupKey == nil }.count == 1)

        let context = ModelContext(container)
        let daily = try context.fetch(FetchDescriptor<DailyAggregate>())
        let day10opus = try #require(daily.first { $0.date == "2026-05-10" && $0.model == Self.opus })
        #expect(day10opus.outputTokens == 100 && day10opus.cacheCreation5mTokens == 5)
        #expect(abs(day10opus.totalCostUSD - 1.00) < 1e-9)
        let day11 = try #require(daily.first { $0.date == "2026-05-11" })
        #expect(day11.inputTokens == 31 && day11.outputTokens == 302)
        #expect(abs(day11.totalCostUSD - 2.50) < 1e-9)
        #expect(abs(daily.reduce(0) { $0 + $1.totalCostUSD } - 6.75) < 1e-9)
        #expect(daily.first { $0.date == "2026-05-13" }?.outputTokens == 400)

        let hourly = try context.fetch(FetchDescriptor<HourlyAggregate>())
        #expect(hourly.reduce(0) { $0 + $1.sampleCount } == 5)
        let fourteen = try #require(hourly.first { $0.date == "2026-05-11" && $0.hour == 14 })
        #expect(fourteen.sampleCount == 2 && fourteen.outputTokens == 302)

        let projects = try context.fetch(FetchDescriptor<ProjectDailyAggregate>())
        let globex = try #require(projects.first { $0.projectPath == "/tmp/globex" })
        #expect(globex.outputTokens == 302 && abs(globex.totalCostUSD - 2.50) < 1e-9)
        #expect(abs(projects.reduce(0) { $0 + $1.totalCostUSD } - 6.75) < 1e-9)

        let sessions = try context.fetch(FetchDescriptor<SessionInfo>())
        let s2 = try #require(sessions.first { $0.sessionId == "s2" })
        #expect(s2.cumulativeOutputTokens == 302 && abs(s2.cumulativeCostUSD - 2.50) < 1e-9)
    }

    /// Account totals are counted incrementally by row id (#536); a restore
    /// reports itself, so the next refresh counts every row again and the
    /// restored turns are in the totals.
    @ScanActor
    static func recount(_ container: ModelContainer, account: String) -> (turns: Int, counts: Int) {
        let store = AccountTotalsStore.shared
        store.refreshIfNeeded(container: container, force: true)
        return (store.snapshot().first { $0.accountId == account }?.turns ?? 0, store.exactCounts)
    }

    @MainActor
    @Test func aRestoreMakesAccountTotalsCountTheRestoredRows() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        let seed = ModelContext(container)
        seed.insert(Account(id: "acct-a", organizationId: "acct-a", displayName: "a", isActive: true,
                            firstSeenAt: Date(), lastSeenAt: Date(), latestPolledAt: Date()))
        try seed.save()
        let primed = await Self.recount(container, account: "acct-a")
        #expect(primed.turns == 0)

        let archive = StubArchive([
            Self.archived("m1:r1", day: 10, Self.b(10, 100, 0, 0, 0), cost: 1, account: "acct-a"),
            Self.archived("m2:r2", day: 11, Self.b(20, 200, 0, 0, 0), cost: 2, account: "acct-a"),
        ])
        try await Self.launch(container, archive: archive, resolver: resolver)

        let after = await Self.recount(container, account: "acct-a")
        #expect(after.turns == 2)
        #expect(after.counts > primed.counts)  // counted from every row, not folded
    }

    /// What the archive carries since #543 comes back too: a turn's thinking
    /// tokens, and a Claude Desktop agent-mode turn counted under the agent
    /// project, by the root its transcript was read under, as the scan
    /// counted it, rather than under its sandbox `cwd`.
    @MainActor
    @Test func aRestoredTurnKeepsItsThinkingTokensAndItsAgentProject() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        let agentRoot = "/Users/u/Library/Application Support/Claude/local-agent-mode-sessions/"
            + "user/org/local_abc/.claude"
        let archive = StubArchive([
            Self.archived("m1:r1", day: 10, Self.b(10, 100, 1_000, 0, 0), cost: 1.00,
                          thinking: 40, root: "/Users/u/.claude", entrypoint: "cli"),
            Self.archived("m2:r2", day: 10, minute: 5, Self.b(20, 200, 0, 0, 0), cost: 2.00,
                          cwd: "/sessions/quiet-otter", thinking: 0, root: agentRoot,
                          entrypoint: "local-agent"),
            // Archived before #543: no root, no thinking.
            Self.archived("m3:r3", day: 10, minute: 9, Self.b(30, 300, 0, 0, 0), cost: 3.00,
                          cwd: "/sessions/old-otter"),
        ])

        try await Self.launch(container, archive: archive, resolver: resolver)

        let rows = try Self.samples(container)
        #expect(rows.count == 3)
        let m1 = try #require(rows.first { $0.dedupKey == "m1:r1" })
        #expect(m1.thinkingTokens == 40 && m1.projectPath == "/tmp/acme")
        let m2 = try #require(rows.first { $0.dedupKey == "m2:r2" })
        #expect(m2.thinkingTokens == 0)
        #expect(m2.projectPath == DesktopSessionDirectory.agentProjectPath)
        #expect(m2.originalProjectPath == "/sessions/quiet-otter")
        let m3 = try #require(rows.first { $0.dedupKey == "m3:r3" })
        #expect(m3.thinkingTokens == nil && m3.projectPath == "/sessions/old-otter")

        let projects = try ModelContext(container).fetch(FetchDescriptor<ProjectDailyAggregate>())
        let agent = try #require(projects.first { $0.projectPath == DesktopSessionDirectory.agentProjectPath })
        #expect(agent.outputTokens == 200 && abs(agent.totalCostUSD - 2.00) < 1e-9)
    }

    /// The next launch's check finds every day whole, reads no turn, and
    /// changes nothing.
    @MainActor
    @Test func aWholeStoreIsLeftAlone() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        let archive = StubArchive([
            Self.archived("m1:r1", day: 10, Self.b(10, 100, 0, 0, 0), cost: 1),
            Self.archived("m2:r2", day: 11, Self.b(20, 200, 0, 0, 0), cost: 2),
        ])
        try await Self.launch(container, archive: archive, resolver: resolver)
        let before = try Self.dump(container)
        #expect(archive.turnsCalls == 1)

        let again = StubArchive(archive.turns)
        let report = try await Self.launch(container, archive: again, resolver: resolver)

        #expect(again.turnsCalls == 0)
        #expect(report.persisterStats.inserted == 0 && report.persisterStats.upgradedFromPartial == 0)
        #expect(try Self.dump(container) == before)
    }

    // MARK: - Transcripts and archive together

    /// A first launch with both: transcripts read first, then the archive.
    /// - A: both hold it, the transcript's copy finished with more output.
    ///   The transcript's copy stays (thinking tokens and all), with the
    ///   account the archive recorded for it.
    /// - B: both, the transcript's copy partial with LESS output: the
    ///   archive's wins (rule 7).
    /// - C: both, equal output: the transcript's, which was there first.
    /// - D: only archived (its transcript deleted): restored.
    /// - E: only in a transcript (never archived): kept.
    @MainActor
    @Test func aTurnInBothIsCountedOnceWithTheRule7Winner() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        let archive = StubArchive([
            Self.archived("A", day: 10, Self.b(10, 100, 1_000, 0, 0), cost: 1, account: "acct-a"),
            Self.archived("B", day: 10, minute: 1, Self.b(10, 500, 1_000, 0, 0), cost: 5, account: "acct-a",
                          speed: "standard", geo: "global"),
            Self.archived("C", day: 10, minute: 2, Self.b(10, 70, 1_000, 0, 0), cost: 0.7),
            Self.archived("D", day: 9, Self.b(10, 40, 1_000, 0, 0), cost: 0.4, account: "acct-b"),
        ])
        let transcripts = [
            Self.transcript("A", day: 10, Self.b(10, 300, 1_000, 0, 0), cost: 3, thinking: 120),
            Self.transcript("B", day: 10, minute: 1, Self.b(10, 20, 1_000, 0, 0), cost: 0.2,
                            thinking: 4, complete: false),
            Self.transcript("C", day: 10, minute: 2, Self.b(10, 70, 1_000, 0, 0), cost: 0.7, thinking: 9),
            Self.transcript("E", day: 10, minute: 3, Self.b(10, 60, 1_000, 0, 0), cost: 0.6),
        ]

        try await Self.launch(container, archive: archive, transcripts: transcripts, resolver: resolver)

        let rows = try Self.samples(container)
        #expect(rows.map { $0.dedupKey ?? "-" } == ["A", "B", "C", "D", "E"])
        let a = rows[0], bRow = rows[1], c = rows[2], d = rows[3], e = rows[4]
        #expect(a.outputTokens == 300 && a.thinkingTokens == 120 && a.accountId == "acct-a")
        #expect(bRow.outputTokens == 500 && bRow.sourceCostUSD == 5)
        // The archive's partial-free copy: its thinking count is unknown.
        #expect(bRow.thinkingTokens == nil)
        #expect(bRow.speed == "standard" && bRow.inferenceGeo == "global")
        #expect(c.outputTokens == 70 && c.thinkingTokens == 9)
        #expect(d.outputTokens == 40 && d.accountId == "acct-b" && d.date == "2026-05-09")
        #expect(e.outputTokens == 60)
        // 300 + 500 + 70 + 40 + 60.
        #expect(Self.totals(rows) == Self.b(50, 970, 5_000, 0, 0))

        let daily = try ModelContext(container).fetch(FetchDescriptor<DailyAggregate>())
        #expect(daily.reduce(0) { $0 + $1.outputTokens } == 970)
        // 3 + 5 + 0.7 + 0.4 + 0.6.
        #expect(abs(daily.reduce(0) { $0 + $1.totalCostUSD } - 9.7) < 1e-9)
        let hourly = try ModelContext(container).fetch(FetchDescriptor<HourlyAggregate>())
        #expect(hourly.reduce(0) { $0 + $1.sampleCount } == 5)
        #expect(hourly.reduce(0) { $0 + $1.outputTokens } == 970)
    }

    /// An archived copy recorded before `speed` and `inference_geo` existed
    /// (#352) says nothing about them. When it wins on output, the stored
    /// row keeps its markers rather than losing them to NULL.
    @MainActor
    @Test func anUpgradeFromAnOldArchivedCopyKeepsTheStoredMarkers() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        let fast = ParsedUsageEntry(
            timestamp: Self.at(10), model: Self.opus, breakdown: Self.b(10, 20, 0, 0, 0),
            storedCostUSD: 0.2, dedupKey: "K", sessionId: "s1", projectPath: "/tmp/acme",
            originalProjectPath: "/tmp/acme", isComplete: false, speed: "fast", inferenceGeo: "us")
        let archive = StubArchive([Self.archived("K", day: 10, Self.b(10, 900, 0, 0, 0), cost: 9)])
        #expect(archive.turns[0].detailRecorded == false)

        try await Self.launch(container, archive: archive, transcripts: [fast], resolver: resolver)

        let row = try #require(try Self.samples(container).first)
        #expect(row.outputTokens == 900)
        #expect(row.speed == "fast" && row.inferenceGeo == "us")
    }

    /// A keyless turn can't be matched by key; it is matched by model,
    /// microsecond and tokens, as a count. One whose twin a transcript
    /// already gave is not taken twice; one with no twin is; two that
    /// differ only by half a millisecond are two turns (a real archive holds
    /// such pairs, and a tolerance once dropped one of them); and two
    /// archived copies the store held as two rows come back as two.
    @MainActor
    @Test func aKeylessTurnIsTakenOnlyWithoutATwin() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        var halfAMillisecondLater = Self.archived(nil, day: 10, Self.b(1, 2, 3, 4, 5), cost: 0.1)
        halfAMillisecondLater.sampledAt = halfAMillisecondLater.sampledAt.addingTimeInterval(0.0005)
        let archive = StubArchive([
            Self.archived(nil, day: 10, Self.b(1, 2, 3, 4, 5), cost: 0.1),
            halfAMillisecondLater,
            Self.archived(nil, day: 10, minute: 9, Self.b(6, 7, 8, 9, 10), cost: 0.2),
            Self.archived(nil, day: 10, minute: 9, Self.b(6, 7, 8, 9, 10), cost: 0.2),
        ])
        let transcripts = [Self.transcript(nil, day: 10, Self.b(1, 2, 3, 4, 5), cost: 0.1)]

        let report = try await Self.launch(container, archive: archive, transcripts: transcripts,
                                           resolver: resolver)

        let rows = try Self.samples(container)
        #expect(rows.count == 4)
        #expect(report.persisterStats.inserted == 4)   // one from the transcript, three restored
        // (1,2,3,4,5) twice and (6,7,8,9,10) twice.
        #expect(Self.totals(rows) == Self.b(14, 18, 22, 26, 30))
    }

    // MARK: - A store that is not empty

    /// A store rebuilt from recent transcripts, beside an archive holding
    /// more: the older days come back; the turns the store held are left as
    /// they were, field for field, including one the store holds with MORE
    /// output than the archive.
    @MainActor
    @Test func olderDaysComeBackAndStoredTurnsAreUntouched() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        // The rebuild: day 12 from transcripts, no archive yet.
        try await Self.launch(container, archive: nil, transcripts: [
            Self.transcript("new1", day: 12, Self.b(10, 600, 0, 0, 0), cost: 6, thinking: 50),
            Self.transcript("new2", day: 12, minute: 1, Self.b(10, 10, 0, 0, 0), cost: 0.1),
        ], resolver: resolver)
        let stored = try Self.dump(container)

        let archive = StubArchive([
            Self.archived("old1", day: 10, Self.b(10, 100, 0, 0, 0), cost: 1, account: "acct-a"),
            Self.archived("old2", day: 11, Self.b(10, 200, 0, 0, 0), cost: 2),
            // Held by the store with more output: the archive's copy loses.
            Self.archived("new1", day: 12, Self.b(10, 500, 0, 0, 0), cost: 5, account: "acct-a"),
            Self.archived("new2", day: 12, minute: 1, Self.b(10, 10, 0, 0, 0), cost: 0.1),
        ])
        let report = try await Self.launch(container, archive: archive, resolver: resolver)

        #expect(archive.daysRead == ["2026-05-10", "2026-05-11"])
        #expect(report.persisterStats.inserted == 2)
        let old1 = try #require(try Self.samples(container).first { $0.dedupKey == "old1" })
        #expect(old1.accountId == "acct-a" && old1.outputTokens == 100)
        let rows = try Self.dump(container)
        #expect(rows.count == 4)
        for row in stored { #expect(rows.contains(row)) }
        let daily = try ModelContext(container).fetch(FetchDescriptor<DailyAggregate>())
        #expect(daily.reduce(0) { $0 + $1.outputTokens } == 910)
        #expect(abs(daily.reduce(0) { $0 + $1.totalCostUSD } - 9.1) < 1e-9)
    }

    /// A day the count flags for good (here a turn the store files under
    /// another date than the archive does) is read once, found whole by key,
    /// and not read again while the archive's count for it stands.
    @MainActor
    @Test func aDayFoundWholeIsNotReadAgain() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        // The store files K under the 10th; the archive under the 11th.
        try await Self.launch(container, archive: nil, transcripts: [
            Self.transcript("K", day: 10, Self.b(1, 5, 0, 0, 0), cost: 0.05),
        ], resolver: resolver)
        var turn = Self.archived("K", day: 11, Self.b(1, 5, 0, 0, 0), cost: 0.05)
        turn.date = "2026-05-11"

        let first = StubArchive([turn])
        try await Self.launch(container, archive: first, resolver: resolver)
        #expect(first.daysRead == ["2026-05-11"])
        #expect(try Self.samples(container).count == 1)

        let second = StubArchive([turn])
        try await Self.launch(container, archive: second, resolver: resolver)
        #expect(second.turnsCalls == 0)

        // A new turn archived on that day is read: the count moved.
        let third = StubArchive([turn, Self.archived("L", day: 11, Self.b(1, 6, 0, 0, 0), cost: 0.06)])
        try await Self.launch(container, archive: third, resolver: resolver)
        #expect(third.daysRead == ["2026-05-11"])
        #expect(try Self.samples(container).count == 2)
    }

    // MARK: - An archive that can't be read

    /// The check throws (a corrupt or locked archive): the launch goes on,
    /// and the transcripts feed the store as if there were no archive.
    @MainActor
    @Test func anUnreadableArchiveFallsBackToTheTranscripts() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        let archive = StubArchive([Self.archived("old", day: 9, Self.b(1, 1, 0, 0, 0), cost: 0)])
        archive.dayCountsError = StubArchive.Broken()

        try await Self.launch(container, archive: archive, transcripts: [
            Self.transcript("T", day: 10, Self.b(10, 100, 0, 0, 0), cost: 1),
        ], resolver: resolver)

        #expect(archive.turnsCalls == 0)
        #expect(try Self.samples(container).map(\.dedupKey) == ["T"])
    }

    /// An archive a newer Pacer wrote is refused before a row is read.
    @MainActor
    @Test func aNewerArchiveIsRefused() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        let archive = StubArchive([Self.archived("old", day: 9, Self.b(1, 1, 0, 0, 0), cost: 0)])
        archive.dayCountsError = ArchiveRestoreError.newerSchema(found: 3, known: 2)

        try await Self.launch(container, archive: archive, transcripts: [
            Self.transcript("T", day: 10, Self.b(10, 100, 0, 0, 0), cost: 1),
        ], resolver: resolver)

        #expect(archive.turnsCalls == 0 && archive.accountsCalls == 0)
        #expect(try Self.samples(container).map(\.dedupKey) == ["T"])
    }

    /// An archive that fails part-way keeps what it gave, the launch
    /// completes with its rollups, and the next launch restores the rest.
    @MainActor
    @Test func anArchiveFailingPartWayIsFinishedNextLaunch() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        let turns = [
            Self.archived("d10", day: 10, Self.b(1, 10, 0, 0, 0), cost: 0.1),
            Self.archived("d11", day: 11, Self.b(1, 20, 0, 0, 0), cost: 0.2),
            Self.archived("d12", day: 12, Self.b(1, 30, 0, 0, 0), cost: 0.3),
        ]
        let failing = StubArchive(turns)
        failing.failAfterDays = 1

        try await Self.launch(container, archive: failing, resolver: resolver)
        #expect(try Self.samples(container).map(\.dedupKey) == ["d10"])
        let daily = try ModelContext(container).fetch(FetchDescriptor<DailyAggregate>())
        #expect(daily.map(\.outputTokens) == [10])

        let healthy = StubArchive(turns)
        try await Self.launch(container, archive: healthy, resolver: resolver)
        #expect(healthy.daysRead == ["2026-05-11", "2026-05-12"])
        #expect(try Self.samples(container).map(\.dedupKey) == ["d10", "d11", "d12"])
    }

    /// A quit mid-restore stops it between days, with what it inserted kept;
    /// the next launch restores the rest.
    @MainActor
    @Test func aQuitMidRestoreIsFinishedNextLaunch() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        let turns = [
            Self.archived("d10", day: 10, Self.b(1, 10, 0, 0, 0), cost: 0.1),
            Self.archived("d11", day: 11, Self.b(1, 20, 0, 0, 0), cost: 0.2),
        ]
        let quitting = StubArchive(turns)
        let coordinator = ScanCoordinator(
            container: container,
            configuration: .init(costMode: .display, probeStatsCache: false,
                                 bulkImporter: StubTranscripts([]), archiveRestore: quitting),
            resolver: resolver)
        quitting.afterDay = { _ in coordinator.raiseStopFlag() }
        await #expect(throws: ScanCoordinator.ScanStopped.self) { try await coordinator.runOnce() }
        #expect(quitting.daysRead == ["2026-05-10"])

        let next = StubArchive(turns)
        try await Self.launch(container, archive: next, resolver: resolver)
        #expect(try Self.samples(container).map(\.dedupKey) == ["d10", "d11"])
        let daily = try ModelContext(container).fetch(FetchDescriptor<DailyAggregate>())
        #expect(daily.reduce(0) { $0 + $1.outputTokens } == 30)
    }

    /// The same quit on a store FILE, which the in-memory test above can't
    /// see. The turns the pass saved in batches have no rollups (those come
    /// later in the cycle), and the clean quit writes the dedup index, so the
    /// next launch loads it and gets no free integrity check; with the daily
    /// check not due, nothing else marks those buckets. Its restore finds the
    /// turns stored by key, and has to mark their buckets for a rebuild
    /// anyway: a day short in the rollups and whole by key has stale
    /// rollups. Before that fix the 10th ended this with no rollup rows at
    /// all, and was recorded as checked, so no later launch looked again.
    @MainActor
    @Test func aQuitMidRestoreOnAStoreFileLeavesNoDayWithoutRollups() async throws {
        let dir = URL(fileURLWithPath: TestSandbox.path)
            .appendingPathComponent("pacer-restore-disk-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let container = try PacerStore.makeModelContainer(at: dir.appendingPathComponent("pacer.sqlite"))
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        func coordinator(_ archive: StubArchive?, saveBatchSize: Int = 1_000) -> ScanCoordinator {
            ScanCoordinator(
                container: container,
                configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false,
                                     saveBatchSize: saveBatchSize,
                                     bulkImporter: StubTranscripts([]), archiveRestore: archive),
                resolver: resolver)
        }
        let turns = [
            Self.archived("a", day: 10, Self.b(1, 10, 0, 0, 0), cost: 0.1),
            Self.archived("b", day: 10, minute: 5, hour: 11, Self.b(2, 20, 0, 0, 0), cost: 0.2,
                          session: "s2", cwd: "/tmp/globex"),
            Self.archived("c", day: 11, Self.b(3, 30, 0, 0, 0), cost: 0.3),
        ]

        // Launch 0: an ordinary first launch; the daily integrity check just ran.
        let seed = ModelContext(container)
        seed.insert(ClaudeCodeMeta(key: ClaudeCodeMetaKey.lastIntegrityWalkAt,
                                   value: String(Date().timeIntervalSince1970)))
        try seed.save()
        let zero = coordinator(nil)
        try await zero.runOnce()
        await zero.stop()

        // Launch 1: every insert saved as it lands, and a quit after the 10th.
        let quitting = StubArchive(turns)
        let one = coordinator(quitting, saveBatchSize: 1)
        quitting.afterDay = { _ in one.raiseStopFlag() }
        await #expect(throws: ScanCoordinator.ScanStopped.self) { try await one.runOnce() }
        await one.stop()
        #expect(quitting.daysRead == ["2026-05-10"])
        #expect(try Self.samples(container).map(\.dedupKey) == ["a", "b"])
        #expect(try ModelContext(container).fetch(FetchDescriptor<HourlyAggregate>()).isEmpty)
        #expect(FileManager.default.fileExists(atPath: dir.appendingPathComponent(DedupIndex.fileName).path))

        // Launch 2: two cycles.
        let next = StubArchive(turns)
        let two = coordinator(next)
        let report = try await two.runOnce()
        try await two.runOnce()
        await two.stop()
        #expect(next.daysRead == ["2026-05-10", "2026-05-11"])
        #expect(report.persisterStats.inserted == 1)

        let context = ModelContext(container)
        let daily = try context.fetch(FetchDescriptor<DailyAggregate>())
        #expect(daily.first { $0.date == "2026-05-10" }?.outputTokens == 30)
        #expect(daily.first { $0.date == "2026-05-11" }?.outputTokens == 30)
        let hourly = try context.fetch(FetchDescriptor<HourlyAggregate>())
        #expect(hourly.filter { $0.date == "2026-05-10" }.map(\.sampleCount).sorted() == [1, 1])
        #expect(hourly.reduce(0) { $0 + $1.sampleCount } == 3)
        let projects = try context.fetch(FetchDescriptor<ProjectDailyAggregate>())
        #expect(projects.first { $0.projectPath == "/tmp/globex" && $0.date == "2026-05-10" }?
            .outputTokens == 20)
        #expect(projects.filter { $0.date == "2026-05-10" }.reduce(0) { $0 + $1.outputTokens } == 30)
        let sessions = try context.fetch(FetchDescriptor<SessionInfo>())
        #expect(sessions.first { $0.sessionId == "s2" }?.cumulativeOutputTokens == 20)
        #expect(sessions.first { $0.sessionId == "s1" }?.cumulativeOutputTokens == 40)

        // Launch 3: every day whole, nothing read.
        let third = StubArchive(turns)
        let three = coordinator(third)
        try await three.runOnce()
        await three.stop()
        #expect(third.turnsCalls == 0)
    }

    /// A quit after the restore and before the rollups (the cycle's longest
    /// stretch on a real store): the record of days found whole is written
    /// with the rollups, never ahead of them, so the next launch reads the
    /// days again and builds them.
    @ScanActor
    @Test func aQuitBeforeTheRollupsLeavesTheDaysToCheckAgain() async throws {
        let dir = URL(fileURLWithPath: TestSandbox.path)
            .appendingPathComponent("pacer-restore-disk-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let container = try PacerStore.makeModelContainer(at: dir.appendingPathComponent("pacer.sqlite"))
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        func coordinator(_ archive: StubArchive?, saveBatchSize: Int = 1_000) -> ScanCoordinator {
            ScanCoordinator(
                container: container,
                configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false,
                                     saveBatchSize: saveBatchSize,
                                     bulkImporter: StubTranscripts([]), archiveRestore: archive),
                resolver: resolver)
        }
        let turns = [
            Self.archived("a", day: 10, Self.b(1, 10, 0, 0, 0), cost: 0.1),
            Self.archived("b", day: 11, Self.b(2, 20, 0, 0, 0), cost: 0.2),
        ]
        let seed = ModelContext(container)
        seed.insert(ClaudeCodeMeta(key: ClaudeCodeMetaKey.lastIntegrityWalkAt,
                                   value: String(Date().timeIntervalSince1970)))
        try seed.save()
        let zero = coordinator(nil)
        try await zero.runOnce()
        await zero.stop()

        let first = StubArchive(turns)
        let one = coordinator(first, saveBatchSize: 1)
        one.beforeRecomputeHook = { throw ScanCoordinator.ScanStopped() }
        await #expect(throws: ScanCoordinator.ScanStopped.self) { try await one.runOnce() }
        await one.stop()
        #expect(try Self.samples(container).count == 2)
        let recorded = try ModelContext(container).fetch(FetchDescriptor<ClaudeCodeMeta>())
            .first { $0.key == ClaudeCodeMetaKey.archiveRestoreChecked }?.value ?? ""
        #expect(recorded.isEmpty)

        let again = StubArchive(turns)
        let two = coordinator(again)
        try await two.runOnce()
        await two.stop()
        #expect(again.daysRead == ["2026-05-10", "2026-05-11"])
        let daily = try ModelContext(container).fetch(FetchDescriptor<DailyAggregate>())
        #expect(daily.reduce(0) { $0 + $1.outputTokens } == 30)
        let hourly = try ModelContext(container).fetch(FetchDescriptor<HourlyAggregate>())
        #expect(hourly.reduce(0) { $0 + $1.sampleCount } == 2)
    }

    /// A cycle that throws after the check handed the persister the
    /// archive's recorded accounts, and before the restore (here, in its
    /// transcript read), lets go of them all the same. Left on the
    /// long-lived persister, they attributed every later re-read by them.
    @ScanActor
    @Test func aCycleThatThrowsBeforeTheRestoreLetsGoOfTheRecordedAccounts() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        let archive = StubArchive([
            Self.archived("K", day: 10, Self.b(1, 10, 0, 0, 0), cost: 0.1, account: "acct-a"),
            Self.archived("L", day: 11, Self.b(1, 20, 0, 0, 0), cost: 0.2, account: "acct-b"),
        ])
        let coordinator = ScanCoordinator(
            container: container,
            configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false,
                                 bulkImporter: StubTranscripts([]), archiveRestore: archive),
            resolver: resolver)
        struct ReadFailed: Error {}
        final class Seen { var held = -1 }
        let seen = Seen()
        coordinator.afterTranscriptReadHook = {
            seen.held = coordinator.persisterForTesting?.archivedAccountCount ?? -1
            throw ReadFailed()
        }
        await #expect(throws: ReadFailed.self) { try await coordinator.runOnce() }
        #expect(archive.accountsCalls == 1)
        #expect(seen.held == 2, "a first launch re-reads history, so the accounts were handed over")
        #expect(archive.turnsCalls == 0)
        #expect(coordinator.persisterForTesting?.archivedAccountCount == 0)
    }

    /// Rule 2 holds on this path too.
    @MainActor
    @Test func aSyntheticTurnIsNeverRestored() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let (resolver, root) = try Self.isolatedResolver()
        defer { try? FileManager.default.removeItem(at: root) }
        let archive = StubArchive([
            Self.archived("syn", day: 10, model: "<synthetic>", Self.b(1, 1, 0, 0, 0), cost: 0),
            Self.archived("real", day: 10, minute: 1, Self.b(1, 2, 0, 0, 0), cost: 0),
        ])
        try await Self.launch(container, archive: archive, resolver: resolver)
        #expect(try Self.samples(container).map(\.dedupKey) == ["real"])
    }

    /// The record of days found whole round-trips and ignores junk. One
    /// written by another version of the restore's rules (or by none) is
    /// dropped, so its days are read again.
    @Test func theCheckedRecordRoundTrips() {
        let record = ["2026-05-11": 412, "2026-05-02": 9]
        let text = ArchiveRestore.encodeChecked(record)
        #expect(text == "1;2026-05-02=9,2026-05-11=412")
        #expect(ArchiveRestore.decodeChecked(text) == record)
        #expect(ArchiveRestore.decodeChecked("1;garbage,2026-05-01=x,2026-05-03=4") == ["2026-05-03": 4])
        #expect(ArchiveRestore.decodeChecked("2026-05-02=9").isEmpty)
        #expect(ArchiveRestore.decodeChecked("0;2026-05-02=9").isEmpty)
        #expect(ArchiveRestore.decodeChecked(nil).isEmpty)
        #expect(ArchiveRestore.encodeChecked([:]).isEmpty)
    }
}
