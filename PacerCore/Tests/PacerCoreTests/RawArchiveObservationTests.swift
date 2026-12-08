#if canImport(CDuckDB)
import CDuckDB
import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// The archive keeps what a transcript line said that the store doesn't
/// (#543, #222), and the thinking tokens the store does: new columns at the
/// end of `turn`, NULL ("not recorded") on every row archived before them,
/// filled from the scan's `ArchiveObservationLedger` as rows are archived.
///
/// Each value is checked by its column NAME in SQL, not only read back through
/// `RawArchive`'s own column list: a list with two columns swapped would read
/// its own writes back perfectly.
///
/// `RawArchive` and `ArchiveSync` live in the app target, beside DuckDB, so
/// this runs where DuckDB is linked: `bin/dev-ingest-parity.sh --fixtures`
/// (`make test-ingest-parity`, CI's app job).
@Suite("Raw archive observations", .serialized)
struct RawArchiveObservationTests {

    static let opus = "claude-opus-5-5"

    /// Noon yesterday, inside the reconcile's 30-day window.
    static let noon: Date = {
        let cal = Calendar.current
        return cal.date(byAdding: .hour, value: -12, to: cal.startOfDay(for: Date()))!
    }()

    static func iso(_ date: Date) -> String {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return f.string(from: date)
    }

    /// One assistant line carrying every observed field.
    static func line(_ id: String, at: Date, output: Int64 = 666, input: Int64 = 2,
                     stop: String? = "tool_use", agent: String = "a0123456789abcdef") -> String {
        let stopJSON = stop.map { "\"\($0)\"" } ?? "null"
        let parts: [String] = [
            "{\"type\":\"assistant\",\"timestamp\":\"\(iso(at))\",\"requestId\":\"r-\(id)\",",
            "\"sessionId\":\"s1\",\"cwd\":\"/tmp/acme\",\"version\":\"2.1.316\",\"entrypoint\":\"cli\",",
            "\"isSidechain\":true,\"agentId\":\"\(agent)\",\"requestedModel\":\"\(opus)\",",
            "\"advisorModel\":\"claude-fable-5-2\",\"effort\":\"xhigh\",\"perTurnEffort\":\"high\",",
            "\"promptCacheRequested\":\"1h\",\"sessionKind\":\"bg\",\"gitBranch\":\"feat/acme\",",
            "\"attributionAgent\":\"Explore\",\"attributionSkill\":\"acme-skill\",",
            "\"attributionPlugin\":\"globex\",\"attributionMcpServer\":\"acme-mcp\",",
            "\"attributionMcpTool\":\"list_things\",\"isApiErrorMessage\":false,",
            "\"message\":{\"id\":\"m-\(id)\",\"model\":\"\(opus)\",\"stop_reason\":\(stopJSON),",
            "\"diagnostics\":{\"cache_miss_reason\":{\"type\":\"tools_changed\"}},",
            "\"usage\":{\"input_tokens\":\(input),\"output_tokens\":\(output),",
            "\"cache_read_input_tokens\":1000,\"service_tier\":\"priority\",",
            "\"server_tool_use\":{\"web_search_requests\":3,\"web_fetch_requests\":1},",
            "\"output_tokens_details\":{\"thinking_tokens\":435},",
            "\"iterations\":[{\"input_tokens\":\(input),\"output_tokens\":\(output),\"type\":\"message\"}]}}}",
        ]
        return parts.joined()
    }

    static func parse(_ raw: String) -> [ParsedUsageEntry] {
        JSONLLineParser.parseAll(line: Data(raw.utf8), rootPath: "/Users/u/.claude", fileKind: "subagent")
    }

    /// The entries stored by a persister that records into `ledger`, as a
    /// scan cycle does.
    @ScanActor
    static func store(_ entries: [ParsedUsageEntry], in container: ModelContainer,
                      ledger: ArchiveObservationLedger?) throws {
        let context = ModelContext(container)
        let persister = try SamplePersister(context: context)
        persister.observationLedger = ledger
        for entry in entries { try persister.insert(entry) }
        try persister.flush()
        try context.save()
    }

    /// One `syncNewTurns` with a fresh sync, as a launch does (its reconcile
    /// runs); the archive is closed when this returns.
    @ArchiveActor
    static func sync(_ container: ModelContainer, _ url: URL,
                     ledger: ArchiveObservationLedger?) -> ArchiveSync.ReconcileCounts? {
        let sync = ArchiveSync(container: container, archiveURL: url, observationLedger: ledger)
        sync.syncNewTurns()
        return sync.lastReconcile
    }

    /// Rows of raw SQL on a closed archive file, every value as text ("∅" for
    /// NULL), outside `RawArchive`.
    static func query(_ url: URL, _ sql: String) -> [[String]] {
        var db: duckdb_database?
        var con: duckdb_connection?
        #expect(url.path.withCString { duckdb_open($0, &db) } == DuckDBSuccess)
        #expect(duckdb_connect(db, &con) == DuckDBSuccess)
        defer { duckdb_disconnect(&con); duckdb_close(&db) }
        var result = duckdb_result()
        defer { duckdb_destroy_result(&result) }
        guard sql.withCString({ duckdb_query(con, $0, &result) }) == DuckDBSuccess else {
            Issue.record("query failed: \(sql)")
            return []
        }
        var rows: [[String]] = []
        for r in 0..<duckdb_row_count(&result) {
            var row: [String] = []
            for c in 0..<duckdb_column_count(&result) {
                if duckdb_value_is_null(&result, c, r) { row.append("∅"); continue }
                let p = duckdb_value_varchar(&result, c, r)
                row.append(p.map { String(cString: $0) } ?? "∅")
                duckdb_free(p)
            }
            rows.append(row)
        }
        return rows
    }

    static func columns(_ url: URL) -> [String] {
        query(url, """
            SELECT column_name || ' ' || data_type FROM information_schema.columns
            WHERE table_name = 'turn' ORDER BY ordinal_position
            """).map { $0[0] }
    }

    /// Every new column of `key`'s rows, by name, as text.
    static let newColumns: [String] = ["thinking_tokens"] + RawArchive.observationColumns.map(\.name)

    static func newValues(_ url: URL, _ key: String) -> [[String]] {
        query(url, "SELECT \(newColumns.map { "CAST(\($0) AS VARCHAR)" }.joined(separator: ", ")) "
              + "FROM turn WHERE dedup_key = '\(key)' ORDER BY rowid")
    }

    /// The line's values, written out by hand, in `newColumns` order.
    static let everyValue: [String] = [
        "435", "/Users/u/.claude", "cli", "subagent", "tool_use", "priority", "3", "1", "1",
        "message", "tools_changed", "true", "a0123456789abcdef", "false", opus,
        "claude-fable-5-2", "xhigh", "high", "1h", "bg", "feat/acme", "Explore", "acme-skill",
        "globex", "acme-mcp", "list_things",
    ]

    // MARK: - The table

    /// An archive from before #352, one from before #543 and a fresh one end
    /// with the same columns in the same order: the appender writes by
    /// position.
    @Test func freshAndUpgradedArchivesHaveTheSameColumns() throws {
        let v1 = try RawArchiveMigrationTests.tempURL()
        let v2 = try RawArchiveMigrationTests.tempURL()
        let fresh = try RawArchiveMigrationTests.tempURL()
        defer {
            for url in [v1, v2, fresh] { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        }
        try RawArchiveMigrationTests.writeOriginalArchive(at: v1)
        try RawArchiveMigrationTests.writeOriginalArchive(at: v2)
        _ = Self.query(v2, "ALTER TABLE turn ADD COLUMN account_id VARCHAR")
        _ = Self.query(v2, "ALTER TABLE turn ADD COLUMN speed VARCHAR")
        _ = Self.query(v2, "ALTER TABLE turn ADD COLUMN inference_geo VARCHAR")
        _ = Self.query(v2, "CREATE TABLE archive_meta(key VARCHAR PRIMARY KEY, value VARCHAR)")
        _ = Self.query(v2, "INSERT INTO archive_meta VALUES ('schema_version', '2')")
        for url in [v1, v2, fresh] { _ = try RawArchive(url: url) }

        let expected = Self.columns(fresh)
        #expect(expected.map { $0.components(separatedBy: " ")[0] } == RawArchive.knownColumns)
        #expect(expected.suffix(Self.newColumns.count).map { $0.components(separatedBy: " ")[0] }
                == Self.newColumns)
        #expect(Self.columns(v1) == expected)
        #expect(Self.columns(v2) == expected)
        for url in [v1, v2, fresh] {
            #expect(Self.query(url, "SELECT value FROM archive_meta WHERE key = 'schema_version'")
                    == [[String(RawArchive.schemaVersion)]])
        }
        // The old row reads NULL in every new column: not recorded.
        #expect(Self.newValues(v1, "m-old:r-old") == [Array(repeating: "∅", count: Self.newColumns.count)])
        let old = try #require(try RawArchive(url: v1).turns(onDate: "2026-09-21").first)
        #expect(old.thinkingTokens == nil && old.observations == nil)
    }

    // MARK: - From the line to the archive

    /// A parsed line's every field lands in its own column; the split
    /// response's calls keep their own; the ledger lets go once archived.
    @Test func aParsedLineRoundTripsIntoTheArchive() async throws {
        let url = try RawArchiveMigrationTests.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let container = try PacerStore.makeInMemoryContainer()
        let ledger = ArchiveObservationLedger()
        let entries = Self.parse(Self.line("1", at: Self.noon))
        try await Self.store(entries, in: container, ledger: ledger)
        #expect(ledger.count == 1)

        _ = await Self.sync(container, url, ledger: ledger)

        #expect(Self.newValues(url, "m-1:r-1") == [Self.everyValue])
        let row = try #require(try RawArchive(url: url)
            .turns(onDate: TokenSample.formatDate(Self.noon)).first)
        #expect(row.thinkingTokens == 435)
        #expect(row.observations == ArchiveObservations(try #require(entries.first)))
        #expect(ledger.count == 0)
    }

    /// A turn the store held before this launch has nothing in the ledger:
    /// its line observations are archived NULL, never guessed, and its
    /// thinking tokens still come from the store.
    @Test func aTurnTheLedgerNeverSawArchivesNull() async throws {
        let url = try RawArchiveMigrationTests.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let container = try PacerStore.makeInMemoryContainer()
        try await Self.store(Self.parse(Self.line("1", at: Self.noon)), in: container, ledger: nil)

        _ = await Self.sync(container, url, ledger: ArchiveObservationLedger())

        #expect(Self.newValues(url, "m-1:r-1")
                == [["435"] + Array(repeating: "∅", count: Self.newColumns.count - 1)])
    }

    /// A re-read rewrites a stored turn at equal output (#433) after a
    /// restart, so the ledger has nothing for it. The reconcile re-appends the
    /// store's copy and the collapse keeps that copy: it takes the archived
    /// copy's observations, which describe the same finished line, so none
    /// are lost.
    @Test func aRewriteAtEqualOutputKeepsWhatWasRecorded() async throws {
        let url = try RawArchiveMigrationTests.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let container = try PacerStore.makeInMemoryContainer()
        let ledger = ArchiveObservationLedger()
        try await Self.store(Self.parse(Self.line("1", at: Self.noon)), in: container, ledger: ledger)
        _ = await Self.sync(container, url, ledger: ledger)

        // The rewrite, as `SamplePersister.apply` leaves it: input changed.
        let context = ModelContext(container)
        let stored = try #require(try context.fetch(FetchDescriptor<TokenSample>()).first)
        stored.inputTokens = 9
        try context.save()

        var counts = ArchiveSync.ReconcileCounts()
        counts.patched = 1
        #expect(await Self.sync(container, url, ledger: ArchiveObservationLedger()) == counts)
        #expect(Self.query(url, "SELECT input_tokens FROM turn WHERE dedup_key = 'm-1:r-1'") == [["9"]])
        #expect(Self.newValues(url, "m-1:r-1") == [Self.everyValue])
    }

    /// A streamed message archived mid-stream, then finished: the finished
    /// line's observations (its stop reason above all) replace the partial
    /// copy's, through the ledger the upgrade recorded into.
    @Test func anUpgradeTakesTheFinishedLinesObservations() async throws {
        let url = try RawArchiveMigrationTests.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let container = try PacerStore.makeInMemoryContainer()
        let ledger = ArchiveObservationLedger()
        try await Self.store(Self.parse(Self.line("1", at: Self.noon, output: 3, stop: nil)),
                             in: container, ledger: ledger)
        _ = await Self.sync(container, url, ledger: ledger)
        #expect(Self.query(url, "SELECT CAST(stop_reason AS VARCHAR) FROM turn") == [["∅"]])

        try await Self.store(Self.parse(Self.line("1", at: Self.noon.addingTimeInterval(2))),
                             in: container, ledger: ledger)
        var counts = ArchiveSync.ReconcileCounts()
        counts.upgraded = 1
        #expect(await Self.sync(container, url, ledger: ledger) == counts)
        #expect(Self.newValues(url, "m-1:r-1") == [Self.everyValue])
        #expect(ledger.count == 0)
    }

    // MARK: - A sync beside the scan

    /// The sync runs beside the scan, and the persister records a copy at
    /// `insert`, before its cycle saves. A cycle upgrading a streamed turn can
    /// record the finished copy while a sync is between looking the partial
    /// row up and letting its entry go: that append lets go of the partial
    /// copy's entry only, and the upgrade's re-append finds the finished
    /// copy's. Keyed by turn alone, the finished copy's entry went with the
    /// partial's, and the turn ended with every observation NULL.
    @Test func anUpgradeRecordedDuringASyncKeepsItsObservations() async throws {
        let url = try RawArchiveMigrationTests.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let container = try PacerStore.makeInMemoryContainer()
        let ledger = ArchiveObservationLedger()
        try await Self.store(Self.parse(Self.line("1", at: Self.noon, output: 3, stop: nil)),
                             in: container, ledger: ledger)
        let finished = Self.parse(Self.line("1", at: Self.noon.addingTimeInterval(2)))
        // The next cycle's insert records the finished copy mid-sync...
        await Self.syncDuring(container, url, ledger: ledger) {
            for entry in finished { ledger.record(entry) }
        }
        #expect(Self.query(url, "SELECT CAST(output_tokens AS VARCHAR), CAST(stop_reason AS VARCHAR) FROM turn")
                == [["3", "∅"]])
        // ...and then saves the upgrade, its record already made.
        try await Self.store(finished, in: container, ledger: nil)
        var counts = ArchiveSync.ReconcileCounts()
        counts.upgraded = 1
        #expect(await Self.sync(container, url, ledger: ledger) == counts)
        #expect(Self.newValues(url, "m-1:r-1") == [Self.everyValue])
        #expect(ledger.count == 0)
    }

    /// A sync that reads the store after the finished copy is recorded and
    /// before its cycle saves archives the partial row it read with the
    /// partial copy's own observations, never the finished one's; the upgrade
    /// then archives the finished copy with its own. Keyed by turn alone, the
    /// partial row was archived with the finished line's stop reason and the
    /// finished row with nothing.
    @Test func aCopyRecordedBeforeItsSaveStaysOffTheRowBeforeIt() async throws {
        let url = try RawArchiveMigrationTests.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let container = try PacerStore.makeInMemoryContainer()
        let ledger = ArchiveObservationLedger()
        try await Self.store(Self.parse(Self.line("1", at: Self.noon, output: 3, stop: nil)),
                             in: container, ledger: ledger)
        let finished = Self.parse(Self.line("1", at: Self.noon.addingTimeInterval(2)))
        for entry in finished { ledger.record(entry) }          // the cycle's insert
        _ = await Self.sync(container, url, ledger: ledger)       // reads the saved partial
        #expect(Self.query(url, "SELECT CAST(output_tokens AS VARCHAR), CAST(stop_reason AS VARCHAR) FROM turn")
                == [["3", "∅"]])
        try await Self.store(finished, in: container, ledger: nil) // the cycle's save
        _ = await Self.sync(container, url, ledger: ledger)
        #expect(Self.newValues(url, "m-1:r-1") == [Self.everyValue])
        #expect(ledger.count == 0)
    }

    /// One `syncNewTurns` with a fresh sync whose reconcile runs `during`
    /// after reading the archive and before walking the store, as a cycle
    /// running beside it may.
    @ArchiveActor
    static func syncDuring(_ container: ModelContainer, _ url: URL, ledger: ArchiveObservationLedger?,
                           _ during: @escaping @ArchiveActor () -> Void) {
        let sync = ArchiveSync(container: container, archiveURL: url, observationLedger: ledger)
        sync.beforeReconcileWalk = during
        sync.syncNewTurns()
    }
}
#endif
