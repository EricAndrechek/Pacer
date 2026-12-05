#if canImport(CDuckDB)
import CDuckDB
import CryptoKit
import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// The DuckDB half of the archive restore (#526): `ArchiveRestoreReader`
/// over real archive files. It reads what `ArchiveSync` wrote, one copy per
/// turn as the collapse keeps it, never changes the file, refuses an archive
/// a newer build wrote, and gives back rows the reconcile then finds equal to
/// the archive's, so a restore is never archived a second time.
///
/// `RawArchive` and the reader live in the app target, beside DuckDB, so this
/// runs where DuckDB is linked: `bin/dev-ingest-parity.sh --fixtures` (CI's
/// app job, `make test-ingest-parity`).
@Suite("Archive restore reader", .serialized)
struct ArchiveRestoreReaderTests {

    static let opus = "claude-opus-5-5"

    static func tempURL() throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("pacer-restore-reader-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.appendingPathComponent("raw-archive.duckdb")
    }

    /// Noon yesterday, plus milliseconds, as a transcript writes them: a whole
    /// day before today (the integrity check's window) and inside the
    /// reconcile's 30 days.
    static func yesterday(_ ms: Int) -> Date {
        let cal = Calendar.current
        let noon = cal.date(byAdding: .hour, value: -12, to: cal.startOfDay(for: Date()))!
        return noon.addingTimeInterval(Double(ms) / 1000)
    }

    static func b(_ input: Int64, _ output: Int64, _ cacheRead: Int64,
                  _ cc5m: Int64, _ cc1h: Int64) -> TokenBreakdown {
        TokenBreakdown(inputTokens: input, outputTokens: output, cacheReadTokens: cacheRead,
                       cacheCreation5mTokens: cc5m, cacheCreation1hTokens: cc1h)
    }

    static func row(_ key: String?, _ tokens: TokenBreakdown, at: Date, account: String? = "acct-a",
                    speed: String? = "standard", geo: String? = "global", cost: Double? = 0.5) -> ArchiveRow {
        ArchiveRow(sampledAt: at, date: TokenSample.formatDate(at), localHour: 12, model: opus,
                   breakdown: tokens, sourceCostUSD: cost, dedupKey: key, sessionId: "s1",
                   originalProjectPath: "/tmp/acme/sub", ccVersion: "2.1.1", accountId: account,
                   speed: speed, inferenceGeo: geo)
    }

    static func sha(_ url: URL) throws -> String {
        let bytes = try Data(contentsOf: url)
        return SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
    }

    /// Raw SQL on a file, outside `RawArchive` (which would migrate it).
    static func exec(_ url: URL, _ statements: [String]) {
        var db: duckdb_database?
        var con: duckdb_connection?
        #expect(url.path.withCString { duckdb_open($0, &db) } == DuckDBSuccess)
        #expect(duckdb_connect(db, &con) == DuckDBSuccess)
        defer { duckdb_disconnect(&con); duckdb_close(&db) }
        for sql in statements {
            var result = duckdb_result()
            #expect(sql.withCString { duckdb_query(con, $0, &result) } == DuckDBSuccess, "\(sql)")
            duckdb_destroy_result(&result)
        }
    }

    static func allTurns(_ reader: ArchiveRestoreReader, _ dates: [String]) throws -> [RestoredTurn] {
        var out: [RestoredTurn] = []
        try reader.turns(onDates: dates) { _, turns in out += turns }
        return out
    }

    // MARK: - Reading

    @Test("reads back one copy per turn, the one the collapse keeps, field for field")
    func readsTheCollapsedCopy() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let t1 = Self.yesterday(123), t2 = Self.yesterday(60_456), t3 = Self.yesterday(120_789)
        do {
            let archive = try RawArchive(url: url)
            try archive.append([
                Self.row("m1:r1", Self.b(10, 1, 900, 0, 0), at: t1),             // partial
                Self.row("m2:r2", Self.b(20, 412, 800, 7, 3), at: t2, cost: 1.25),
                Self.row(nil, Self.b(1, 2, 3, 4, 5), at: t3, account: nil, speed: nil, geo: nil),
            ])
            try archive.append([Self.row("m1:r1", Self.b(10, 289, 900, 0, 0), at: t1)])  // finished
            // A late partial of m2, appended after its finished copy.
            try archive.append([Self.row("m2:r2", Self.b(20, 3, 800, 7, 3), at: t2)])
        }
        let reader = ArchiveRestoreReader(url: url)
        let day = TokenSample.formatDate(t1)
        #expect(try reader.dayCounts() == [day: 5])   // every row counted

        let turns = try Self.allTurns(reader, [day])
        #expect(turns.map(\.dedupKey) == ["m1:r1", "m2:r2", nil])   // ascending by time
        #expect(turns[0].breakdown.outputTokens == 289)
        let m2 = turns[1]
        #expect(m2.breakdown == Self.b(20, 412, 800, 7, 3) && m2.sourceCostUSD == 1.25)
        #expect(m2.date == day && m2.localHour == 12 && m2.model == Self.opus)
        #expect(m2.sessionId == "s1" && m2.originalProjectPath == "/tmp/acme/sub" && m2.ccVersion == "2.1.1")
        #expect(m2.accountId == "acct-a" && m2.speed == "standard" && m2.inferenceGeo == "global")
        #expect(m2.detailRecorded)
        #expect(turns[2].detailRecorded == false)
        // Whole microseconds, as archived, and archived again as the same.
        for (turn, at) in zip(turns, [t1, t2, t3]) {
            #expect(ArchiveRow.micros(turn.sampledAt) == ArchiveRow.micros(at))
        }
        #expect(try reader.recordedAccounts(onDates: [day]) == ["m1:r1": "acct-a", "m2:r2": "acct-a"])
    }

    /// What a restore can now give back (#543): thinking tokens, and the root
    /// and client the turn was attributed by. The kept copy's, as for every
    /// other field.
    @Test("reads back thinking tokens, the root and the entrypoint the kept copy recorded")
    func readsTheObservedAttribution() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let at = Self.yesterday(5)
        let agentRoot = "/Users/u/Library/Application Support/Claude/local-agent-mode-sessions/u/o/local_a/.claude"
        do {
            let archive = try RawArchive(url: url)
            var partial = Self.row("m1:r1", Self.b(10, 1, 900, 0, 0), at: at)
            partial.thinkingTokens = 1
            partial.observations = ArchiveObservations(rootPath: "/elsewhere", entrypoint: "cli")
            var finished = Self.row("m1:r1", Self.b(10, 289, 900, 0, 0), at: at)
            finished.thinkingTokens = 120
            finished.observations = ArchiveObservations(
                rootPath: agentRoot, entrypoint: "local-agent",
                line: LineObservations(.init(stopReason: "end_turn")))
            try archive.append([partial, finished])
        }
        let turn = try #require(try Self.allTurns(ArchiveRestoreReader(url: url),
                                                  [TokenSample.formatDate(at)]).first)
        #expect(turn.breakdown.outputTokens == 289)
        #expect(turn.thinkingTokens == 120 && turn.rootPath == agentRoot && turn.entrypoint == "local-agent")
    }

    @Test("a micros value reads back as an instant that archives as the same value")
    func microsRoundTrip() {
        var generator = SystemRandomNumberGenerator()
        for _ in 0..<200_000 {
            let m = Int64.random(in: 1_700_000_000_000_000...1_900_000_000_000_000, using: &generator)
            #expect(ArchiveRow.micros(ArchiveRow.date(fromMicros: m)) == m)
        }
        // Millisecond instants, as transcripts give them.
        for ms in stride(from: 1_764_872_480_000, to: 1_764_872_490_000, by: 7) {
            let d = Date(timeIntervalSince1970: Double(ms) / 1000)
            let m = ArchiveRow.micros(d)
            #expect(ArchiveRow.micros(ArchiveRow.date(fromMicros: m)) == m)
        }
    }

    @Test("no archive reads as empty, and none is created")
    func noArchiveIsEmpty() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        #expect(try ArchiveRestoreReader(url: url).dayCounts().isEmpty)
        #expect(!FileManager.default.fileExists(atPath: url.path))
    }

    /// An archive from before #352, read by this build: the rows come back
    /// with nothing recorded for account, speed and region, and the file is
    /// exactly as it was. No column added, no table created.
    @Test("reading an old archive changes nothing in it")
    func readingChangesNothing() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        Self.exec(url, [
            """
            CREATE TABLE turn(
                sampled_at TIMESTAMP NOT NULL, date VARCHAR NOT NULL, local_hour INTEGER NOT NULL,
                model VARCHAR NOT NULL, input_tokens BIGINT NOT NULL, output_tokens BIGINT NOT NULL,
                cache_read BIGINT NOT NULL, cache_creation_5m BIGINT NOT NULL,
                cache_creation_1h BIGINT NOT NULL, source_cost DOUBLE, dedup_key VARCHAR,
                session_id VARCHAR, original_project_path VARCHAR, cc_version VARCHAR)
            """,
            """
            INSERT INTO turn VALUES (make_timestamp(1790000000123456), '2026-09-21', 10,
                'claude-opus-5-5', 1, 2, 3, 4, 5, NULL, 'm-old:r-old', 's-old', '/tmp/old', '2.1.0')
            """,
            "CHECKPOINT",
        ])
        let before = try Self.sha(url)
        let reader = ArchiveRestoreReader(url: url)

        #expect(try reader.dayCounts() == ["2026-09-21": 1])
        #expect(try reader.recordedAccounts(onDates: ["2026-09-21"]).isEmpty)
        let turn = try #require(try Self.allTurns(reader, ["2026-09-21"]).first)
        #expect(turn.dedupKey == "m-old:r-old" && turn.breakdown == Self.b(1, 2, 3, 4, 5))
        #expect(ArchiveRow.micros(turn.sampledAt) == 1_790_000_000_123_456)
        #expect(turn.accountId == nil && turn.speed == nil && turn.inferenceGeo == nil)
        #expect(turn.detailRecorded == false)
        // Nor the columns #543 added: not recorded.
        #expect(turn.thinkingTokens == nil && turn.rootPath == nil && turn.entrypoint == nil)

        #expect(try Self.sha(url) == before)
        #expect(!FileManager.default.fileExists(atPath: url.path + ".wal"))
    }

    // MARK: - Refusing

    @Test("an archive a newer build recorded is refused")
    func newerSchemaIsRefused() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        do {
            let archive = try RawArchive(url: url)
            try archive.append([Self.row("m1:r1", Self.b(1, 1, 1, 0, 0), at: Self.yesterday(0))])
        }
        // This build's own record reads fine.
        #expect(try ArchiveRestoreReader(url: url).dayCounts().count == 1)

        let newer = RawArchive.schemaVersion + 1
        Self.exec(url, ["UPDATE archive_meta SET value = '\(newer)' WHERE key = 'schema_version'"])
        #expect(throws: ArchiveRestoreError.newerSchema(found: newer, known: RawArchive.schemaVersion)) {
            try ArchiveRestoreReader(url: url).dayCounts()
        }
        // A downgraded writer keeps the newer record rather than lowering it.
        do { _ = try RawArchive(url: url) }
        #expect(throws: ArchiveRestoreError.newerSchema(found: newer, known: RawArchive.schemaVersion)) {
            try ArchiveRestoreReader(url: url).dayCounts()
        }
    }

    @Test("an archive with a column this build doesn't know is refused")
    func unknownColumnIsRefused() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        do { _ = try RawArchive(url: url) }
        Self.exec(url, ["ALTER TABLE turn ADD COLUMN tool_calls INTEGER"])
        #expect(throws: ArchiveRestoreError.unknownColumns(["tool_calls"])) {
            try ArchiveRestoreReader(url: url).dayCounts()
        }
    }

    @Test("a corrupt archive throws, and is left as it was")
    func corruptArchiveThrows() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let junk = Data((0..<65_536).map { UInt8(truncatingIfNeeded: $0 &* 2_654_435_761 >> 7) })
        try junk.write(to: url)
        #expect(throws: (any Error).self) { try ArchiveRestoreReader(url: url).dayCounts() }
        #expect(try Data(contentsOf: url) == junk)
    }

    @Test("a writer open in this process refuses the read; closed, it reads")
    func writerOpenRefusesTheRead() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        do {
            let writer = try RawArchive(url: url)
            try writer.append([Self.row("m1:r1", Self.b(1, 1, 1, 0, 0), at: Self.yesterday(0))])
            withExtendedLifetime(writer) {
                #expect(throws: ArchiveRestoreError.inUse) { try ArchiveRestoreReader(url: url).dayCounts() }
            }
        }
        #expect(try ArchiveRestoreReader(url: url).dayCounts().values.reduce(0, +) == 1)
    }

    // MARK: - End to end

    /// A store archived by `ArchiveSync`, lost, and restored from the archive
    /// into an empty store: every row comes back with the six token fields,
    /// cost and instant it had, and the next sync finds the archive and the
    /// restored store equal. Nothing is appended twice, and the hourly
    /// integrity check passes.
    @MainActor
    @Test("a restored store is one the archive already agrees with")
    func restoredStoreMatchesTheArchive() async throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }

        let original = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(original)
        var expected: [String: (TokenBreakdown, Date, Double?)] = [:]
        for i in 0..<50 {
            let at = Self.yesterday(i * 61_337 + 123)
            let tokens = Self.b(Int64(i), Int64(100 + i), Int64(1_000 * i), Int64(i % 3), Int64(i % 5))
            let cost: Double? = i % 4 == 0 ? nil : Double(i) / 7
            let sample = TokenSample(
                sampledAt: at, date: TokenSample.formatDate(at), model: Self.opus,
                inputTokens: tokens.inputTokens, outputTokens: tokens.outputTokens,
                cacheReadTokens: tokens.cacheReadTokens, cacheCreation5mTokens: tokens.cacheCreation5mTokens,
                cacheCreation1hTokens: tokens.cacheCreation1hTokens, sourceCostUSD: cost,
                dedupKey: "m\(i):r\(i)", sessionId: "s\(i % 3)", projectPath: "/tmp/acme",
                originalProjectPath: "/tmp/acme", ccVersion: "2.1.1")
            sample.accountId = i % 2 == 0 ? "acct-a" : nil
            sample.speed = i % 2 == 0 ? "standard" : nil
            sample.inferenceGeo = i % 2 == 0 ? "global" : nil
            context.insert(sample)
            expected["m\(i):r\(i)"] = (tokens, at, cost)
        }
        try context.save()
        _ = await Self.pass(original, url)
        let archivedRows = try await Self.archivedRowCount(url)
        #expect(archivedRows == 50)

        // The store is lost; an empty one restores from the archive.
        let restored = try PacerStore.makeInMemoryContainer()
        let root = URL(fileURLWithPath: NSTemporaryDirectory())
            .appendingPathComponent("pacer-restore-tree-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root.appendingPathComponent("projects"),
                                                withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let coordinator = ScanCoordinator(
            container: restored,
            configuration: .init(costMode: .display, probeStatsCache: false,
                                 archiveRestore: ArchiveRestoreReader(url: url)),
            resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path]))
        let report = try await coordinator.runOnce()
        #expect(report.persisterStats.inserted == 50)

        let rows = try ModelContext(restored).fetch(FetchDescriptor<TokenSample>())
        #expect(rows.count == 50)
        for row in rows {
            let (tokens, at, cost) = try #require(expected[row.dedupKey ?? ""])
            #expect(row.breakdown == tokens)
            #expect(ArchiveRow.micros(row.sampledAt) == ArchiveRow.micros(at))
            #expect(row.sourceCostUSD?.bitPattern == cost?.bitPattern)
        }

        // The next sync: nothing to append, the check passes.
        let counts = try #require(await Self.pass(restored, url))
        #expect(counts == ArchiveSync.ReconcileCounts())
        #expect(try await Self.archivedRowCount(url) == 50)
        let key = ClaudeCodeMetaKey.archiveIntegrity
        let verdict = try ModelContext(restored).fetch(FetchDescriptor<ClaudeCodeMeta>(
            predicate: #Predicate<ClaudeCodeMeta> { $0.key == key })).first?.value
        #expect(verdict?.hasPrefix("ok|") == true, "\(verdict ?? "no verdict")")
    }

    /// One sync with a fresh `ArchiveSync`, on the archive's actor (#527),
    /// as a launch's first is. Gone when this returns, so the archive is
    /// closed again.
    @ArchiveActor
    static func pass(_ container: ModelContainer, _ url: URL) -> ArchiveSync.ReconcileCounts? {
        let sync = ArchiveSync(container: container, archiveURL: url)
        sync.syncNewTurns()
        return sync.lastReconcile
    }

    @ArchiveActor
    static func archivedRowCount(_ url: URL) throws -> Int64 {
        try RawArchive(url: url).totals().rows
    }
}
#endif
