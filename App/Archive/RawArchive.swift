import Foundation
import PacerCore

/// Append-only columnar store of every billable turn Pacer has ever seen.
///
/// Pacer never deletes raw data — that's what makes it possible to evaluate
/// prediction models against real history, build metrics nobody has designed
/// yet, and recompute values that old code got wrong. SwiftData can hold that
/// forever too, just expensively: measured on a real store, the same rows cost
/// **99.7 MB there against 13.0 MB here**, and projected five years out,
/// **1,460 MB against 180 MB**. The difference is structural rather than
/// clever — 75% of a row is strings, nearly all of them low-cardinality
/// repeats (60 distinct project paths, 8 models) that columnar dictionary
/// encoding collapses for free.
///
/// ## What this is not, yet
///
/// This writes a second copy. The storage win only arrives once SwiftData
/// stops holding the full history and keeps a recent window plus rollups —
/// and it can't do that until something else holds the rest, which is why the
/// archive has to exist first. Until then the cost is ~13 MB of duplication
/// and the benefit is that the raw truth is queryable analytically.
///
/// ## Rules
///
/// - **Append-only.** Rows are facts about what was observed. Anything derived
///   — canonicalized project paths, prices — belongs in a view over this, not
///   a rewrite of it. Columnar stores have no cheap `UPDATE` anyway, so the
///   format enforces the discipline.
/// - **The store is still the system of record.** Every write here is
///   verifiable against SwiftData (`make verify-data`), and on any
///   disagreement SwiftData wins.
/// - **Failures are non-fatal.** The archive is additive; if it can't be
///   opened or written, Pacer logs and carries on. Nothing user-visible reads
///   it yet.
///
/// DuckDB takes an exclusive per-process file lock, so only the app may open
/// this — never the widget extension, which links neither DuckDB nor this
/// file. See `docs/duckdb-archive.md`.
final class RawArchive {

    enum ArchiveError: Error {
        case openFailed(String)
        case queryFailed(String)
    }

    private var db: duckdb_database?
    private var con: duckdb_connection?
    /// This instance's entry in `openWriters`, while it is one.
    private var writerKey: String?

    /// Read-write instances open in this process, by file (#526), and the
    /// lock a restore's read holds from opening the file to closing it.
    ///
    /// Never two DuckDB instances on one file in one process: the file lock
    /// is per process, so a second instance would not be stopped by it, and
    /// a reader beside a writer could read a half-written block. A writer
    /// registers under the lock before it opens, so it waits out a restore
    /// read in progress; a restore read finding a writer open doesn't open
    /// at all (`ArchiveRestoreError.inUse`), and the next launch reads it
    /// before the writer opens. Per file, so tests on their own archives
    /// don't see each other.
    private static let accessLock = NSLock()
    nonisolated(unsafe) private static var openWriters: [String: Int] = [:]

    private static func accessKey(_ url: URL) -> String {
        url.standardizedFileURL.resolvingSymlinksInPath().path
    }

    /// Opens (creating if needed) the archive beside the SwiftData store.
    ///
    /// **Configured, not defaulted.** DuckDB sizes its worker pool to the
    /// machine's core count and parks every one of those threads in
    /// `TaskScheduler::ExecuteForever`. That's the right default for an
    /// analytics box running big queries; it is completely wrong for a menu-bar
    /// app that holds a connection open for its entire lifetime to append a
    /// handful of rows per scan cycle.
    ///
    /// Shipped without this, it cost **a full core, continuously**: measured
    /// at 100.3% average CPU over 22 hours on a 14-core machine, with 14
    /// threads sampled inside `ExecuteForever` — one per core, doing nothing.
    /// Pacer's whole reason to exist is that it sits quietly in the
    /// background, and the perf work behind it fought to reach ~0% idle.
    init(url: URL) throws {
        let key = Self.accessKey(url)
        Self.accessLock.lock()
        Self.openWriters[key, default: 0] += 1
        Self.accessLock.unlock()
        writerKey = key
        do {
            try openAsWriter(url)
        } catch {
            // Unregistered here rather than left to `deinit`, so a failed
            // open never leaves the file looking held.
            unregisterWriter()
            throw error
        }
    }

    private func openAsWriter(_ url: URL) throws {
        try open(url, readOnly: false)
        try exec("""
            CREATE TABLE IF NOT EXISTS turn(
                sampled_at TIMESTAMP NOT NULL,
                date VARCHAR NOT NULL,
                local_hour INTEGER NOT NULL,
                model VARCHAR NOT NULL,
                input_tokens BIGINT NOT NULL,
                output_tokens BIGINT NOT NULL,
                cache_read BIGINT NOT NULL,
                cache_creation_5m BIGINT NOT NULL,
                cache_creation_1h BIGINT NOT NULL,
                source_cost DOUBLE,
                dedup_key VARCHAR,
                session_id VARCHAR,
                -- The RAW cwd, never the canonicalized path. Canonicalization
                -- depends on the alias graph, which changes; storing its
                -- output would bake a decision into a table that must only
                -- hold observations.
                original_project_path VARCHAR,
                cc_version VARCHAR)
            """)
        try migrate()
        try createMetadataTables()
        try recordSchemaVersion()
    }

    /// Opened read-only, for a restore (#526): no table created, no column
    /// added, no duplicate collapsed, nothing written. Only through
    /// `reading(_:_:)`, which keeps it from opening beside a writer.
    private init(readingOnly url: URL) throws {
        try open(url, readOnly: true)
    }

    private func open(_ url: URL, readOnly: Bool) throws {
        var config: duckdb_config?
        if duckdb_create_config(&config) == DuckDBSuccess {
            // One worker. The heaviest thing this connection ever does is a
            // COUNT/SUM over ~200k rows, which finishes in milliseconds
            // single-threaded; parallelism here buys nothing and costs a core.
            _ = "threads".withCString { name in
                "1".withCString { value in duckdb_set_config(config, name, value) }
            }
            // The buffer manager otherwise sizes itself to a share of system
            // RAM. The archive is 13 MB.
            _ = "memory_limit".withCString { name in
                "256MB".withCString { value in duckdb_set_config(config, name, value) }
            }
            if readOnly {
                _ = "access_mode".withCString { name in
                    "READ_ONLY".withCString { value in duckdb_set_config(config, name, value) }
                }
            }
        }
        defer { duckdb_destroy_config(&config) }

        var message: UnsafeMutablePointer<CChar>?
        let opened = url.path.withCString { duckdb_open_ext($0, &db, config, &message) }
        guard opened == DuckDBSuccess else {
            let detail = message.map { String(cString: $0) } ?? "unknown"
            duckdb_free(message)
            throw ArchiveError.openFailed(detail)
        }
        guard duckdb_connect(db, &con) == DuckDBSuccess else {
            throw ArchiveError.openFailed("connect")
        }
    }

    /// Columns added after `turn` first shipped, oldest first (#352).
    ///
    /// Each is appended to the END of the table, on a fresh archive and an
    /// old one alike, so both end with the same column order, which the
    /// appender writes by position. Nullable with no default: rows archived
    /// before a column existed read NULL, which means "not recorded", never
    /// "standard" or "no account".
    ///
    /// - `account_id`: the account the store attributed the turn to when it
    ///   was archived (`TokenSample.accountId`). Attribution is a decision,
    ///   and the store can correct it later (`make reassign-account`); the
    ///   archive keeps what it was given, so a later correction is not
    ///   reflected here. Kept anyway: it is the only copy that survives if
    ///   the store ever sheds history.
    /// - `speed`, `inference_geo`: `usage.speed` and `usage.inference_geo` as
    ///   parsed. Both change what a turn costs (fast mode, US residency), and
    ///   transcripts are pruned after about 30 days.
    ///
    /// - `thinking_tokens` (#543): `TokenSample.thinkingTokens`, the thinking
    ///   share of `output_tokens` (#362), so a turn restored from the archive
    ///   alone keeps it. NULL is "not reported" on a row written since and
    ///   "not recorded" on one written before; the store reads both as nil.
    /// - `observationColumns` (#543, #222): what the transcript line said that
    ///   the store doesn't keep, carried from the scan by
    ///   `ArchiveObservationLedger`. See there for each one.
    ///
    /// Not backfilled: the store still holds every older row's values, and a
    /// columnar UPDATE joined against a million-row walk of the store is not
    /// a step to run on the scan actor for data that is not at risk yet. The
    /// line observations can't be backfilled at all: the store never had them.
    static let addedColumns: [(name: String, type: String)] = [
        ("account_id", "VARCHAR"),
        ("speed", "VARCHAR"),
        ("inference_geo", "VARCHAR"),
        ("thinking_tokens", "BIGINT"),
    ] + observationColumns.map { ($0.name, $0.value.sqlType) }

    /// How one observation column reads and writes its field. Key paths are
    /// immutable values, safe to share; Swift doesn't infer that for a
    /// stored `WritableKeyPath`.
    enum ObservationValue: @unchecked Sendable {
        case text(WritableKeyPath<ObservationRecord, String?>)
        case int(WritableKeyPath<ObservationRecord, Int?>)
        case bool(WritableKeyPath<ObservationRecord, Bool?>)

        var sqlType: String {
            switch self {
            case .text: return "VARCHAR"
            case .int: return "BIGINT"
            case .bool: return "BOOLEAN"
            }
        }
    }

    /// `ArchiveObservations` flattened, so each column is one key path.
    struct ObservationRecord: Equatable {
        var rootPath: String?
        var entrypoint: String?
        var fields = LineObservations.Fields()

        init(_ o: ArchiveObservations) {
            rootPath = o.rootPath
            entrypoint = o.entrypoint
            fields = o.line.fields
        }
        init() {}

        var observations: ArchiveObservations {
            ArchiveObservations(rootPath: rootPath, entrypoint: entrypoint,
                                line: LineObservations(fields))
        }
    }

    /// The archive-only observation columns (#543), in table order: one list
    /// for the DDL, the appender and every reader, so the three can't drift.
    /// Each is an observation as the line (or the scan) recorded it, never a
    /// value worked out from one: `root_path` is the data root the transcript
    /// was read under, not the project it resolves to (see
    /// `ArchiveObservations`), and `file_kind` names where the transcript sat,
    /// never its path. Append-only: a new one goes at the end.
    static let observationColumns: [(name: String, value: ObservationValue)] = [
        ("root_path", .text(\.rootPath)),
        ("entrypoint", .text(\.entrypoint)),
        ("file_kind", .text(\.fields.fileKind)),
        ("stop_reason", .text(\.fields.stopReason)),
        ("service_tier", .text(\.fields.serviceTier)),
        ("web_search_requests", .int(\.fields.webSearchRequests)),
        ("web_fetch_requests", .int(\.fields.webFetchRequests)),
        ("iteration_count", .int(\.fields.iterationCount)),
        ("iteration_type", .text(\.fields.iterationType)),
        ("cache_miss_reason", .text(\.fields.cacheMissReason)),
        ("is_sidechain", .bool(\.fields.isSidechain)),
        ("agent_id", .text(\.fields.agentId)),
        ("is_api_error", .bool(\.fields.isApiError)),
        ("requested_model", .text(\.fields.requestedModel)),
        ("advisor_model", .text(\.fields.advisorModel)),
        ("effort", .text(\.fields.effort)),
        ("per_turn_effort", .text(\.fields.perTurnEffort)),
        ("prompt_cache_requested", .text(\.fields.promptCacheRequested)),
        ("session_kind", .text(\.fields.sessionKind)),
        ("git_branch", .text(\.fields.gitBranch)),
        ("attribution_agent", .text(\.fields.attributionAgent)),
        ("attribution_skill", .text(\.fields.attributionSkill)),
        ("attribution_plugin", .text(\.fields.attributionPlugin)),
        ("attribution_mcp_server", .text(\.fields.attributionMcpServer)),
        ("attribution_mcp_tool", .text(\.fields.attributionMcpTool)),
    ]

    /// `observationColumns`' names, comma-separated, for a SELECT.
    static var observationSelectList: String {
        observationColumns.map(\.name).joined(separator: ", ")
    }

    /// Bring `turn` up to `addedColumns`. Checks the catalog first, so an
    /// archive that already has them issues no DDL at all.
    private func migrate() throws {
        for column in Self.addedColumns {
            let present = try scalar("""
                SELECT COUNT(*) FROM information_schema.columns
                WHERE table_name = 'turn' AND column_name = '\(column.name)'
                """)
            guard present == 0 else { continue }
            try exec("ALTER TABLE turn ADD COLUMN \(column.name) \(column.type)")
            Log.write("RawArchive", "added column turn.\(column.name)")
        }
    }

    deinit {
        duckdb_disconnect(&con)
        duckdb_close(&db)
        unregisterWriter()
    }

    private func unregisterWriter() {
        guard let writerKey else { return }
        self.writerKey = nil
        Self.accessLock.lock()
        Self.openWriters[writerKey, default: 1] -= 1
        if Self.openWriters[writerKey] == 0 { Self.openWriters[writerKey] = nil }
        Self.accessLock.unlock()
    }

    // MARK: - Schema version (#526)

    /// What the archive's tables mean, recorded in it (`archive_meta`) so a
    /// build can tell an archive written by a newer one, whose rows it might
    /// misread, from one it understands. Bump it with any change to `turn`
    /// a reader must know about: a column, or a column's meaning.
    ///
    /// - 1: `turn` as first shipped.
    /// - 2: `addedColumns` (#352). Recorded from #526 on; an archive with no
    ///   record is read by its columns.
    /// - 3: `thinking_tokens` and `observationColumns` (#543, #222).
    /// - 4: the transcript metadata tables beside `turn` (#275):
    ///   `turn_start`, `tool_use`, `tool_result`, `agent`, and the `tool_call`
    ///   view joining a tool's use to its result. `turn` is unchanged.
    static let schemaVersion = 4

    /// `turn`'s columns, in table order, that this build knows.
    static let knownColumns: [String] = [
        "sampled_at", "date", "local_hour", "model", "input_tokens", "output_tokens",
        "cache_read", "cache_creation_5m", "cache_creation_1h", "source_cost",
        "dedup_key", "session_id", "original_project_path", "cc_version",
    ] + addedColumns.map(\.name)

    /// Record `schemaVersion`, unless the archive already records it or a
    /// later one (a newer build's archive, opened by this one after a
    /// downgrade, keeps its record). Checks first, as `migrate` does, so an
    /// up-to-date archive issues no write.
    private func recordSchemaVersion() throws {
        let hasMeta = try scalar("""
            SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'archive_meta'
            """) > 0
        if hasMeta, try recordedSchemaVersion() >= Self.schemaVersion { return }
        if !hasMeta { try exec("CREATE TABLE archive_meta(key VARCHAR PRIMARY KEY, value VARCHAR)") }
        try exec("INSERT OR REPLACE INTO archive_meta VALUES ('schema_version', '\(Self.schemaVersion)')")
    }

    /// The recorded schema version, 0 when none is.
    private func recordedSchemaVersion() throws -> Int {
        Int(try scalar("""
            SELECT COALESCE(MAX(TRY_CAST(value AS BIGINT)), 0) FROM archive_meta
            WHERE key = 'schema_version'
            """))
    }

    // MARK: - Writing

    /// Append turns. Caller guarantees these are new — dedup happens upstream
    /// in `SamplePersister`, and re-running it here would mean a second
    /// implementation of the rule that decides what a duplicate is.
    func append(_ rows: [ArchiveRow]) throws {
        guard !rows.isEmpty else { return }
        var appender: duckdb_appender?
        guard duckdb_appender_create(con, nil, "turn", &appender) == DuckDBSuccess else {
            throw ArchiveError.queryFailed("appender_create")
        }
        defer { duckdb_appender_destroy(&appender) }

        for row in rows {
            duckdb_append_timestamp(appender, duckdb_timestamp(
                micros: ArchiveRow.micros(row.sampledAt)))
            appendText(appender, row.date)
            duckdb_append_int32(appender, Int32(row.localHour))
            appendText(appender, row.model)
            duckdb_append_int64(appender, row.breakdown.inputTokens)
            duckdb_append_int64(appender, row.breakdown.outputTokens)
            duckdb_append_int64(appender, row.breakdown.cacheReadTokens)
            duckdb_append_int64(appender, row.breakdown.cacheCreation5mTokens)
            duckdb_append_int64(appender, row.breakdown.cacheCreation1hTokens)
            if let cost = row.sourceCostUSD { duckdb_append_double(appender, cost) }
            else { duckdb_append_null(appender) }
            appendText(appender, row.dedupKey)
            appendText(appender, row.sessionId)
            appendText(appender, row.originalProjectPath)
            appendText(appender, row.ccVersion)
            // `addedColumns`, in order.
            appendText(appender, row.accountId)
            appendText(appender, row.speed)
            appendText(appender, row.inferenceGeo)
            appendInt(appender, row.thinkingTokens)
            let record = row.observations.map(ObservationRecord.init) ?? ObservationRecord()
            for column in Self.observationColumns {
                switch column.value {
                case .text(let path): appendText(appender, record[keyPath: path])
                case .int(let path): appendInt(appender, record[keyPath: path])
                case .bool(let path):
                    if let value = record[keyPath: path] { duckdb_append_bool(appender, value) }
                    else { duckdb_append_null(appender) }
                }
            }
            duckdb_appender_end_row(appender)
        }
        guard duckdb_appender_close(appender) == DuckDBSuccess else {
            throw ArchiveError.queryFailed("appender_close")
        }
    }

    // MARK: - Reading

    struct Totals: Equatable {
        var rows: Int64 = 0
        var input: Int64 = 0
        var output: Int64 = 0
        var cacheRead: Int64 = 0
        var cc5m: Int64 = 0
        var cc1h: Int64 = 0
    }

    /// Sums for verifying against SwiftData. `CAST(... AS BIGINT)` because
    /// `SUM(BIGINT)` yields HUGEINT, which the C scalar accessor can't read —
    /// the same trap that made an early spike report a phantom mismatch.
    /// - Parameter beforeDate: only count turns whose local `date` sorts
    ///   before this `YYYY-MM-DD` string. Day-bounded rather than
    ///   instant-bounded so the store side can be answered from
    ///   `DailyAggregate` — comparing whole days is the difference between a
    ///   200-row read and materializing every sample.
    func totals(beforeDate: String? = nil) throws -> Totals {
        // Safe to interpolate: callers pass a formatted date, and the column
        // is compared as text. Quoted defensively all the same.
        let filter = beforeDate.map { " WHERE date < '\($0.replacingOccurrences(of: "'", with: ""))'" } ?? ""
        var t = Totals()
        t.rows = try scalar("SELECT COUNT(*) FROM turn" + filter)
        t.input = try scalar("SELECT CAST(COALESCE(SUM(input_tokens),0) AS BIGINT) FROM turn" + filter)
        t.output = try scalar("SELECT CAST(COALESCE(SUM(output_tokens),0) AS BIGINT) FROM turn" + filter)
        t.cacheRead = try scalar("SELECT CAST(COALESCE(SUM(cache_read),0) AS BIGINT) FROM turn" + filter)
        t.cc5m = try scalar("SELECT CAST(COALESCE(SUM(cache_creation_5m),0) AS BIGINT) FROM turn" + filter)
        t.cc1h = try scalar("SELECT CAST(COALESCE(SUM(cache_creation_1h),0) AS BIGINT) FROM turn" + filter)
        return t
    }

    /// A bucket of turns by the local date and hour they were sampled in, as
    /// the store's `HourlyAggregate` keys them.
    struct HourKey: Hashable, Sendable {
        var date: String
        var hour: Int
    }

    /// Rows and token sums per (`date`, `local_hour`) from `sinceDate` on:
    /// the archive's half of the reconcile's check for what changed (#527).
    /// One columnar scan of seven columns over the window; the store's half is
    /// its hourly rollup, a few thousand rows, where walking the window's
    /// samples read about 0.5 GB of the store every pass.
    func hourlyTotals(sinceDate: String) throws -> [HourKey: Totals] {
        var result = duckdb_result()
        let safe = sinceDate.replacingOccurrences(of: "'", with: "")
        // Column order is what the reader below indexes. `CAST(... AS BIGINT)`
        // as in `totals`: a HUGEINT sum has no Int64 vector to read.
        let sql = """
            SELECT date, local_hour, CAST(COUNT(*) AS BIGINT),
                   CAST(COALESCE(SUM(input_tokens), 0) AS BIGINT),
                   CAST(COALESCE(SUM(output_tokens), 0) AS BIGINT),
                   CAST(COALESCE(SUM(cache_read), 0) AS BIGINT),
                   CAST(COALESCE(SUM(cache_creation_5m), 0) AS BIGINT),
                   CAST(COALESCE(SUM(cache_creation_1h), 0) AS BIGINT)
            FROM turn WHERE date >= '\(safe)' GROUP BY date, local_hour
            """
        let ok = sql.withCString { duckdb_query(con, $0, &result) } == DuckDBSuccess
        defer { duckdb_destroy_result(&result) }
        guard ok else {
            throw ArchiveError.queryFailed(
                duckdb_result_error(&result).map { String(cString: $0) } ?? "unknown")
        }
        var out: [HourKey: Totals] = [:]
        while let chunk = duckdb_fetch_chunk(result) {
            defer { var c: duckdb_data_chunk? = chunk; duckdb_destroy_data_chunk(&c) }
            let count = Int(duckdb_data_chunk_get_size(chunk))
            guard count > 0 else { continue }
            let vectors = (0..<8).map { duckdb_data_chunk_get_vector(chunk, UInt64($0)) }
            let data = vectors.map { duckdb_vector_get_data($0) }
            let validity = vectors.map { duckdb_vector_get_validity($0) }
            func isNull(_ col: Int, _ row: Int) -> Bool {
                guard let v = validity[col] else { return false }
                return !duckdb_validity_row_is_valid(v, UInt64(row))
            }
            func int64(_ col: Int, _ row: Int) -> Int64 {
                data[col]?.assumingMemoryBound(to: Int64.self)[row] ?? 0
            }
            for row in 0..<count {
                guard let date = Self.text(data[0], row, isNull: isNull(0, row)), !isNull(1, row),
                      let hour = data[1]?.assumingMemoryBound(to: Int32.self)[row]
                else { continue }
                out[HourKey(date: date, hour: Int(hour))] = Totals(
                    rows: int64(2, row), input: int64(3, row), output: int64(4, row),
                    cacheRead: int64(5, row), cc5m: int64(6, row), cc1h: int64(7, row))
            }
        }
        return out
    }

    /// Newest turn already archived, so the caller knows where to resume.
    func watermark() throws -> Date? {
        let micros = try scalar(
            "SELECT COALESCE(CAST(EPOCH_US(MAX(sampled_at)) AS BIGINT), -1) FROM turn")
        return micros < 0 ? nil : Date(timeIntervalSince1970: Double(micros) / 1_000_000)
    }

    /// Dedup keys already archived at or after `since`, so a caller can tell
    /// which store turns are genuinely missing rather than merely older than
    /// the newest thing archived.
    ///
    /// Bounded by the caller's window rather than scanning the whole table —
    /// this runs periodically, and a columnar scan of one string column over
    /// a month of turns is cheap where a scan of five years would not be.
    func dedupKeys(since: Date) throws -> Set<String> {
        var result = duckdb_result()
        let micros = Int64(since.timeIntervalSince1970 * 1_000_000)
        let sql = """
            SELECT dedup_key FROM turn
            WHERE dedup_key IS NOT NULL
              AND sampled_at >= make_timestamp(\(micros))
            """
        let ok = sql.withCString { duckdb_query(con, $0, &result) } == DuckDBSuccess
        defer { duckdb_destroy_result(&result) }
        guard ok else {
            throw ArchiveError.queryFailed(
                duckdb_result_error(&result).map { String(cString: $0) } ?? "unknown")
        }

        var keys: Set<String> = []
        // Vectorized chunk reads. The per-value accessors are deprecated and
        // slow enough to eat the point of doing this at all.
        while let chunk = duckdb_fetch_chunk(result) {
            defer { var c: duckdb_data_chunk? = chunk; duckdb_destroy_data_chunk(&c) }
            let count = Int(duckdb_data_chunk_get_size(chunk))
            guard count > 0 else { continue }
            let vector = duckdb_data_chunk_get_vector(chunk, 0)
            guard let data = duckdb_vector_get_data(vector) else { continue }
            let validity = duckdb_vector_get_validity(vector)
            let strings = data.assumingMemoryBound(to: duckdb_string_t.self)
            for row in 0..<count {
                if let validity, !duckdb_validity_row_is_valid(validity, UInt64(row)) { continue }
                var value = strings[row]
                let length = Int(duckdb_string_t_length(value))
                guard length > 0 else { continue }
                if duckdb_string_is_inlined(value) {
                    withUnsafeBytes(of: &value.value.inlined.inlined) { raw in
                        _ = keys.insert(String(decoding: raw.prefix(length), as: UTF8.self))
                    }
                } else if let pointer = duckdb_string_t_data(&value) {
                    keys.insert(String(
                        decoding: UnsafeRawBufferPointer(start: pointer, count: length),
                        as: UTF8.self))
                }
            }
        }
        return keys
    }

    /// Which of a turn's copies the collapse keeps: the most output, then the
    /// copy appended last.
    ///
    /// - **Most output first** is rule 7 as far as the archive can see it. It
    ///   holds no `stop_reason`, and a streamed message's finished copy is the
    ///   one with the most output (true for every key on a real corpus,
    ///   `docs/duckdb-archive.md`), so a partial copy never wins, however late
    ///   it was appended.
    /// - **Then the latest append**, because every row is written from the
    ///   store as it was at the time, so the newest copy is the store's
    ///   current one. The store rewrites a row at EQUAL output when a full
    ///   re-read brings the pricing detail it predates (fast mode,
    ///   `inference_geo`, a response split into several calls): input and
    ///   cache change, output does not. The reconcile re-appends that row, and
    ///   the tie-break this replaced (earliest `sampled_at`, then lowest
    ///   `rowid`) kept the stale copy, so the hourly check failed on one Mac
    ///   from 0.8.2 on and the full reconcile it triggers never converged
    ///   (#433).
    ///
    /// `rowid` is the append order: DuckDB appends to the end of the table and
    /// never reuses a deleted row's slot, and a checkpoint that compacts row
    /// groups renumbers rows without reordering them
    /// (`RawArchiveReconcileTests` checks that on the vendored engine). Rows
    /// are compared by it only within one key, so its values never matter,
    /// only their order. `reconcileView` picks the same copy in Swift; the
    /// tests pin the two together.
    static let collapseOrder = "output_tokens DESC, rowid DESC"

    /// Collapse turns held more than once, keeping the copy `collapseOrder`
    /// ranks first.
    ///
    /// Sits uneasily with "append-only", so: append-only is a rule about not
    /// rewriting *observations*. Two rows describing one turn aren't two
    /// observations, they're one bookkeeping error, and this file's own
    /// contract already says the store is the system of record and wins on
    /// any disagreement. When the store collapses a duplicate, an archive
    /// that kept both would be permanently, visibly wrong. The same holds for
    /// a copy the store has since rewritten: the reconcile appends the store's
    /// current copy, and this supersedes the stale one.
    ///
    /// Returns the number of rows removed. Checks first and executes nothing
    /// when there is nothing to do, so the common path issues no DELETE at
    /// all.
    @discardableResult
    func collapseDuplicates() throws -> Int64 {
        let duplicated = try scalar("""
            SELECT COUNT(*) FROM (
                SELECT dedup_key FROM turn
                WHERE dedup_key IS NOT NULL
                GROUP BY dedup_key HAVING COUNT(*) > 1)
            """)
        guard duplicated > 0 else { return 0 }

        let before = try scalar("SELECT COUNT(*) FROM turn")
        try exec("""
            DELETE FROM turn WHERE rowid IN (
                SELECT rowid FROM (
                    SELECT rowid, row_number() OVER (
                        PARTITION BY dedup_key
                        ORDER BY \(Self.collapseOrder)) AS rn
                    FROM turn WHERE dedup_key IS NOT NULL)
                WHERE rn > 1)
            """)
        return before - (try scalar("SELECT COUNT(*) FROM turn"))
    }

    /// Per dedup key, at or after `since`: the copy the collapse keeps, as
    /// the reconcile compares it (`ArchivedTurn`).
    ///
    /// Presence alone isn't enough to tell whether a turn is faithfully
    /// archived: the store rewrites rows in place — a streamed message when
    /// its finished copy arrives, a finished one when a full re-read brings
    /// pricing detail it predates — so a key can be present and still be
    /// wrong. The archive can't see those writes, so the caller compares
    /// values: output, and a fingerprint of every other field the store
    /// can rewrite.
    ///
    /// A plain scan, with the winner picked here, rather than a window
    /// function in SQL: on a 1.2M-row archive with one thread the scan took
    /// 0.20 s, `row_number()` 0.46 s (and the output-only `GROUP BY` this
    /// replaced 0.14 s). Duplicates exist only between an append and its
    /// collapse, so the winner test almost never runs.
    ///
    /// Read in `rowid` pages, ascending, and each page returns its rows in
    /// insertion order (DuckDB preserves it for a query without `ORDER BY`,
    /// `preserve_insertion_order`, on by default and never changed here),
    /// which is `rowid` order. So a later row of a key is a later append, and
    /// the map holds no `rowid`. Paged because `duckdb_query` materializes its
    /// whole result before the first chunk is fetched: ten columns of every
    /// row at once raised a full reconcile's peak footprint by 190 MB on a
    /// real 1.2M-row copy (the streaming result API is deprecated in 1.5).
    /// A `rowid` range is pushed into the scan: 15 ms a page.
    func reconcileView(since: Date?) throws -> [String: ArchivedTurn] {
        try reconcileView(filter: since.map {
            " AND sampled_at >= make_timestamp(\(ArchiveRow.micros($0)))"
        } ?? "")
    }

    /// The same view, of the turns sampled inside `spans` only: what a pass
    /// that walks a few changed hours compares against (#527). One read in
    /// `rowid` order whatever the number of spans, so a key archived in two
    /// of them still resolves to the copy the collapse keeps.
    func reconcileView(spans: [DateInterval]) throws -> [String: ArchivedTurn] {
        guard !spans.isEmpty else { return [:] }
        return try reconcileView(filter: " AND (" + spans.map {
            "(sampled_at >= make_timestamp(\(ArchiveRow.micros($0.start)))"
                + " AND sampled_at < make_timestamp(\(ArchiveRow.micros($0.end))))"
        }.joined(separator: " OR ") + ")")
    }

    private func reconcileView(filter: String) throws -> [String: ArchivedTurn] {
        // Sized up front: growing a million-entry map doubles it, and the
        // old and new storage coexist while it does.
        var out: [String: ArchivedTurn] = [:]
        out.reserveCapacity(Int(try scalar(
            "SELECT COUNT(*) FROM turn WHERE dedup_key IS NOT NULL" + filter)))
        let last = try scalar("SELECT COALESCE(MAX(rowid), -1) FROM turn")
        var low: Int64 = 0
        while low <= last {
            let high = low + Self.reconcilePageRows
            try readReconcilePage(
                "\(filter) AND rowid >= \(low) AND rowid < \(high)", into: &out)
            low = high
        }
        return out
    }

    /// About one row group.
    static let reconcilePageRows: Int64 = 131_072

    private func readReconcilePage(_ filter: String, into out: inout [String: ArchivedTurn]) throws {
        var result = duckdb_result()
        // Column order is what the reader below indexes.
        let sql = """
            SELECT dedup_key, output_tokens, input_tokens, cache_read,
                   cache_creation_5m, cache_creation_1h, source_cost,
                   CAST(EPOCH_US(sampled_at) AS BIGINT), speed, inference_geo,
                   account_id IS NULL
            FROM turn WHERE dedup_key IS NOT NULL\(filter)
            """
        let ok = sql.withCString { duckdb_query(con, $0, &result) } == DuckDBSuccess
        defer { duckdb_destroy_result(&result) }
        guard ok else {
            throw ArchiveError.queryFailed(
                duckdb_result_error(&result).map { String(cString: $0) } ?? "unknown")
        }

        while let chunk = duckdb_fetch_chunk(result) {
            defer { var c: duckdb_data_chunk? = chunk; duckdb_destroy_data_chunk(&c) }
            let count = Int(duckdb_data_chunk_get_size(chunk))
            guard count > 0 else { continue }
            let vectors = (0..<11).map { duckdb_data_chunk_get_vector(chunk, UInt64($0)) }
            let data = vectors.map { duckdb_vector_get_data($0) }
            let validity = vectors.map { duckdb_vector_get_validity($0) }
            func isNull(_ col: Int, _ row: Int) -> Bool {
                guard let v = validity[col] else { return false }
                return !duckdb_validity_row_is_valid(v, UInt64(row))
            }
            func int64(_ col: Int, _ row: Int) -> Int64 {
                data[col]?.assumingMemoryBound(to: Int64.self)[row] ?? 0
            }
            for row in 0..<count {
                guard let key = Self.text(data[0], row, isNull: isNull(0, row)), !key.isEmpty
                else { continue }
                let output = int64(1, row)
                // `collapseOrder`, in Swift: most output, then the later
                // append, which is the later row read.
                if let kept = out[key], kept.outputTokens > output { continue }
                let speed = Self.text(data[8], row, isNull: isNull(8, row))
                let geo = Self.text(data[9], row, isNull: isNull(9, row))
                // An account means the row was written with #352's columns,
                // so a NULL speed or region there is a recorded nil.
                let attributed = data[10]?.assumingMemoryBound(to: Bool.self)[row] == false
                let recorded: ArchivedTurn.Recorded = [
                    (speed != nil || attributed) ? .speed : [],
                    (geo != nil || attributed) ? .inferenceGeo : [],
                ]
                out[key] = ArchivedTurn(
                    outputTokens: output,
                    fingerprint: ArchivedTurn.fingerprint(
                        input: int64(2, row), cacheRead: int64(3, row),
                        cc5m: int64(4, row), cc1h: int64(5, row),
                        sourceCostUSD: isNull(6, row)
                            ? nil : data[6]?.assumingMemoryBound(to: Double.self)[row],
                        sampledAtMicros: int64(7, row),
                        speed: speed, inferenceGeo: geo),
                    recorded: recorded)
            }
        }
    }

    /// A VARCHAR value out of a chunk's vector data, or nil when NULL.
    private static func text(_ base: UnsafeMutableRawPointer?, _ row: Int, isNull: Bool) -> String? {
        guard !isNull, let base else { return nil }
        var value = base.assumingMemoryBound(to: duckdb_string_t.self)[row]
        let length = Int(duckdb_string_t_length(value))
        guard length > 0 else { return "" }
        if duckdb_string_is_inlined(value) {
            return withUnsafeBytes(of: &value.value.inlined.inlined) {
                String(decoding: $0.prefix(length), as: UTF8.self)
            }
        }
        guard let pointer = duckdb_string_t_data(&value) else { return nil }
        return String(decoding: UnsafeRawBufferPointer(start: pointer, count: length), as: UTF8.self)
    }

    /// Read whole turns back out for one local date.
    ///
    /// Until this existed the archive was **write-only**: it could report how
    /// many turns it held and what they summed to, but not hand one back. That
    /// makes it a checksum, not a record — and it is the reason trimming
    /// SwiftData was never safe to attempt. A trim you cannot undo is a
    /// deletion; a trim you can undo is a cache eviction.
    ///
    /// Bounded by date deliberately: restoring is a targeted operation (this
    /// day looks wrong / I want this range back), and an unbounded read would
    /// materialize five years of turns to answer it.
    func turns(onDate date: String) throws -> [ArchiveRow] {
        let safe = date.replacingOccurrences(of: "'", with: "")
        var rows: [ArchiveRow] = []
        // Column order is what the reader below indexes.
        try forEachRow("""
            SELECT CAST(EPOCH_US(sampled_at) AS BIGINT), date, local_hour, model,
                   input_tokens, output_tokens, cache_read,
                   cache_creation_5m, cache_creation_1h, source_cost,
                   dedup_key, session_id, original_project_path, cc_version,
                   account_id, speed, inference_geo, thinking_tokens,
                   \(Self.observationSelectList)
            FROM turn WHERE date = '\(safe)' ORDER BY sampled_at
            """) { chunk, row in
            rows.append(ArchiveRow(
                sampledAt: ArchiveRow.date(fromMicros: chunk.int64(0, row)),
                date: chunk.text(1, row) ?? date,
                localHour: Int(chunk.int32(2, row)),
                model: chunk.text(3, row) ?? "",
                breakdown: TokenBreakdown(
                    inputTokens: chunk.int64(4, row),
                    outputTokens: chunk.int64(5, row),
                    cacheReadTokens: chunk.int64(6, row),
                    cacheCreation5mTokens: chunk.int64(7, row),
                    cacheCreation1hTokens: chunk.int64(8, row)),
                sourceCostUSD: chunk.double(9, row),
                dedupKey: chunk.text(10, row),
                sessionId: chunk.text(11, row),
                originalProjectPath: chunk.text(12, row),
                ccVersion: chunk.text(13, row),
                accountId: chunk.text(14, row),
                speed: chunk.text(15, row),
                inferenceGeo: chunk.text(16, row),
                thinkingTokens: chunk.optionalInt64(17, row).map(Int.init),
                observations: Self.observations(chunk, row, from: 18)))
        }
        return rows
    }

    // MARK: - Plumbing

    private func appendText(_ appender: duckdb_appender?, _ value: String?) {
        guard let value else { duckdb_append_null(appender); return }
        value.withCString { _ = duckdb_append_varchar(appender, $0) }
    }

    private func appendInt(_ appender: duckdb_appender?, _ value: Int?) {
        guard let value else { duckdb_append_null(appender); return }
        duckdb_append_int64(appender, Int64(value))
    }

    private func exec(_ sql: String) throws {
        var result = duckdb_result()
        let ok = sql.withCString { duckdb_query(con, $0, &result) } == DuckDBSuccess
        defer { duckdb_destroy_result(&result) }
        guard ok else {
            throw ArchiveError.queryFailed(
                duckdb_result_error(&result).map { String(cString: $0) } ?? "unknown")
        }
    }

    private func scalar(_ sql: String) throws -> Int64 {
        var result = duckdb_result()
        let ok = sql.withCString { duckdb_query(con, $0, &result) } == DuckDBSuccess
        defer { duckdb_destroy_result(&result) }
        guard ok else {
            throw ArchiveError.queryFailed(
                duckdb_result_error(&result).map { String(cString: $0) } ?? "unknown")
        }
        return duckdb_value_int64(&result, 0, 0)
    }
}

/// One turn, as a plain value — so the archive never touches SwiftData objects
/// and can be fed from any actor.
struct ArchiveRow: Sendable {
    let sampledAt: Date
    let date: String
    let localHour: Int
    let model: String
    let breakdown: TokenBreakdown
    let sourceCostUSD: Double?
    let dedupKey: String?
    let sessionId: String?
    let originalProjectPath: String?
    let ccVersion: String?
    /// `RawArchive.addedColumns`. Nil on rows archived before they existed.
    let accountId: String?
    let speed: String?
    let inferenceGeo: String?
    /// `thinking_tokens` and the observation columns (#543). Nil observations
    /// write every one of those columns NULL, "not recorded".
    var thinkingTokens: Int? = nil
    var observations: ArchiveObservations? = nil

    /// `sampled_at` as the archive stores it: whole microseconds, truncated.
    /// One function for the write and for the reconcile's comparison, so the
    /// two can't round differently and see every turn as changed.
    static func micros(_ date: Date) -> Int64 {
        Int64(date.timeIntervalSince1970 * 1_000_000)
    }

    /// The instant a `sampled_at` of `m` microseconds is read back as (#526),
    /// the same as `watermark()` reads it. It has to archive again as `m`:
    /// the reconcile compares `sampled_at` in its fingerprint, so a restored
    /// turn read back a microsecond off would look rewritten and be appended
    /// again. `ArchiveRestoreReaderTests` pins the round trip (and found no
    /// value that misses it in 3M random ones and 2M millisecond instants).
    static func date(fromMicros m: Int64) -> Date {
        Date(timeIntervalSince1970: Double(m) / 1_000_000)
    }
}

/// One archived turn as the reconcile compares it against the store: the copy
/// the duplicate collapse keeps (`RawArchive.collapseOrder`), reduced to what
/// the store can rewrite after archiving (#433).
///
/// The store rewrites a row through `SamplePersister.apply`: input, output,
/// cache read, both cache-creation tiers, source cost, speed and
/// `inference_geo` (and thinking tokens, which the archive doesn't carry).
/// Output is kept as a number, because its direction decides what to do. The
/// rest are a fingerprint, plus `sampled_at`, which no store write changes:
/// the collapse no longer breaks ties on it, so a pair of copies that differ
/// only there (residue of a store duplicate, `repairDuplicateSamples`) has to
/// be caught here instead.
///
/// A fingerprint rather than the values: a full reconcile holds one of these
/// per archived turn (1.2M on a real archive), at 24 bytes each where the
/// values would take about 96 (the output-only reconcile held 8). `Hasher` is
/// seeded per process, which is enough: both sides are hashed by the same
/// process, in the same pass, and a collision between two different rows of
/// one turn is a 1-in-2^64 chance of leaving one stale.
struct ArchivedTurn: Sendable {

    /// Which of the columns added in #352 this copy recorded. A NULL speed or
    /// region on a row archived before them (never backfilled) means "not
    /// recorded" and is compared as matching whatever the store holds, as
    /// `ArchiveRoundTrip` does. Comparing it as nil would re-append every
    /// pre-#352 turn the store has a speed or region for — a backfill the
    /// archive deliberately never ran, on the scan actor: 544k of 1.2M rows
    /// on a real archive.
    ///
    /// Those rows are told apart by `account_id`, added with the other two:
    /// on a real archive every row with an account has speed and region set
    /// and every row without one has neither (about 199k with an account,
    /// 1,025,217 without, none mixed). So a NULL beside an account is a recorded nil, and a store
    /// that later says "fast" re-archives the turn. A row archived since
    /// without an account (unattributed) can't be told from an old one and
    /// keeps the "not recorded" reading.
    ///
    /// The same byte carries two marks the reconcile sets while it walks the
    /// store, so they cost no memory: `visited`, any store row of this turn
    /// seen this pass, and `reached`, one seen with at least the archived
    /// output (see `visit`).
    struct Recorded: OptionSet, Sendable {
        let rawValue: UInt8
        static let speed = Recorded(rawValue: 1 << 0)
        static let inferenceGeo = Recorded(rawValue: 1 << 1)
        static let visited = Recorded(rawValue: 1 << 2)
        static let reached = Recorded(rawValue: 1 << 3)
    }

    enum Verdict: Equatable {
        /// The archived copy matches the store's.
        case same
        /// The store holds more output: the archived copy is mid-stream.
        case upgraded
        /// Equal output, something else rewritten (#433).
        case patched
        /// The archive holds MORE output than the store. An append can't fix
        /// that — the collapse keeps the larger copy — so it is left, and
        /// counted per turn when no store row of it reached the archived
        /// output. The six-day soak, and every check since, found none.
        case ahead
        /// Equal output, but an earlier store row of the same turn already
        /// reached it: a store duplicate, not compared (see `visit`).
        case superseded
    }

    let outputTokens: Int64
    let fingerprint: Int
    var recorded: Recorded

    /// What the reconcile does with a store row of this turn, given in the
    /// walk's order (`sampledAt`, then row id), and marks the turn.
    ///
    /// **One store row per turn is compared at equal output: the first.**
    /// The store can hold the same key twice (residue from before its dedup
    /// guard, until `repairDuplicateSamples` runs), at equal output and a
    /// different `sampledAt`. Comparing both against the archive's one copy
    /// re-appended whichever differed, the collapse kept it, and the next
    /// pass re-appended the other: re-appends 0, 1, 0, 1 forever. The first
    /// row at equal output in this order is the one the store's repair keeps
    /// (largest output, then earliest, ties in row-id order), so that is the
    /// copy the archive follows. A later row with MORE output than the
    /// archive is still an upgrade: the repair would keep it, and the
    /// collapse keeps the largest output whatever else was appended.
    mutating func visit(storeOutput: Int64, storeFingerprint: () -> Int) -> Verdict {
        defer { recorded.insert(.visited) }
        if storeOutput < outputTokens { return .ahead }
        if storeOutput > outputTokens {
            recorded.insert(.reached)
            return .upgraded
        }
        guard !recorded.contains(.reached) else { return .superseded }
        recorded.insert(.reached)
        return storeFingerprint() == fingerprint ? .same : .patched
    }

    /// Visited this pass, and no store row of it reached the archived output.
    var isAhead: Bool { recorded.contains(.visited) && !recorded.contains(.reached) }

    /// The store's side, hashed the way this turn was archived: a column
    /// this copy didn't record is left out on both sides. Plain values, so a
    /// full reconcile hashes a million store rows without building a row
    /// value for each.
    func storeFingerprint(
        input: Int64, cacheRead: Int64, cc5m: Int64, cc1h: Int64,
        sourceCostUSD: Double?, sampledAt: Date, speed: String?, inferenceGeo: String?
    ) -> Int {
        Self.fingerprint(
            input: input, cacheRead: cacheRead, cc5m: cc5m, cc1h: cc1h,
            sourceCostUSD: sourceCostUSD, sampledAtMicros: ArchiveRow.micros(sampledAt),
            speed: recorded.contains(.speed) ? speed : nil,
            inferenceGeo: recorded.contains(.inferenceGeo) ? inferenceGeo : nil)
    }

    /// Every compared field but output. Both sides call this one function.
    static func fingerprint(
        input: Int64, cacheRead: Int64, cc5m: Int64, cc1h: Int64,
        sourceCostUSD: Double?, sampledAtMicros: Int64,
        speed: String?, inferenceGeo: String?
    ) -> Int {
        var hasher = Hasher()
        hasher.combine(input)
        hasher.combine(cacheRead)
        hasher.combine(cc5m)
        hasher.combine(cc1h)
        // The bits, not the value: the archive stores the store's Double
        // exactly, and bits are what round-trip.
        hasher.combine(sourceCostUSD?.bitPattern)
        hasher.combine(sampledAtMicros)
        hasher.combine(speed)
        hasher.combine(inferenceGeo)
        return hasher.finalize()
    }
}

// MARK: - Reading back for a restore (#526)

extension RawArchive {

    /// Read the archive at `url` without changing it, or nil when there is no
    /// archive. The whole read happens under the access lock, so no writer
    /// opens the file meanwhile; a writer already open refuses it
    /// (`ArchiveRestoreError.inUse`).
    ///
    /// Read-only is the point: whatever the restore finds, it can't change
    /// the archive, and it never migrates one. An archive this build doesn't
    /// understand (`schemaVersion`, `knownColumns`) is refused before a row is
    /// read: the restore is then skipped and the transcripts feed the store.
    static func reading<T>(_ url: URL, _ body: (RawArchive) throws -> T) throws -> T? {
        let key = accessKey(url)
        accessLock.lock()
        defer { accessLock.unlock() }
        guard openWriters[key, default: 0] == 0 else { throw ArchiveRestoreError.inUse }
        // `/dev/null` is `AppBackgroundService.archiveURL()` with no container.
        guard url.path != "/dev/null", FileManager.default.fileExists(atPath: url.path) else { return nil }
        let archive = try RawArchive(readingOnly: url)
        return try body(archive)
    }

    /// `turn`'s columns, once the archive is known to be one this build can
    /// read. Empty when there is no `turn` table at all.
    func restorableColumns() throws -> Set<String> {
        var present: Set<String> = []
        try forEachRow("""
            SELECT column_name FROM information_schema.columns
            WHERE table_name = 'turn' AND table_schema = 'main'
            """) { chunk, row in
            if let name = chunk.text(0, row) { present.insert(name) }
        }
        guard !present.isEmpty else { return [] }
        let unknown = present.subtracting(Self.knownColumns)
        guard unknown.isEmpty else { throw ArchiveRestoreError.unknownColumns(unknown.sorted()) }
        let hasMeta = try scalar("""
            SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'archive_meta'
            """) > 0
        if hasMeta {
            let found = try recordedSchemaVersion()
            guard found <= Self.schemaVersion else {
                throw ArchiveRestoreError.newerSchema(found: found, known: Self.schemaVersion)
            }
        }
        return present
    }

    /// Turns per local date, every row counted.
    func restoreDayCounts() throws -> [String: Int] {
        guard !(try restorableColumns()).isEmpty else { return [:] }
        var out: [String: Int] = [:]
        try forEachRow("SELECT date, COUNT(*) FROM turn GROUP BY date") { chunk, row in
            if let date = chunk.text(0, row) { out[date] = Int(chunk.int64(1, row)) }
        }
        return out
    }

    /// The account each turn on `dates` was archived under, by dedup key,
    /// from the copy the collapse keeps, where one was recorded.
    func restoreAccounts(onDates dates: Set<String>) throws -> [String: String] {
        let columns = try restorableColumns()
        guard columns.contains("account_id"), !dates.isEmpty else { return [:] }
        var out: [String: String] = [:]
        try forEachRow("""
            SELECT dedup_key, account_id FROM (
                SELECT dedup_key, account_id FROM turn
                WHERE dedup_key IS NOT NULL\(Self.dateFilter(dates))
                QUALIFY row_number() OVER (PARTITION BY dedup_key ORDER BY \(Self.collapseOrder)) = 1)
            WHERE account_id IS NOT NULL
            """) { chunk, row in
            if let key = chunk.text(0, row), let account = chunk.text(1, row) { out[key] = account }
        }
        return out
    }

    /// Every turn archived on `date`, one copy per dedup key: the one the
    /// duplicate collapse keeps (`collapseOrder`), so a restore puts back
    /// the copy the archive would. Ascending by time. `columns` is
    /// `restorableColumns()`: a column an older archive lacks reads NULL,
    /// "not recorded", as its rows do in a migrated one.
    func restoreTurns(onDate date: String, columns: Set<String>) throws -> [RestoredTurn] {
        guard !columns.isEmpty else { return [] }
        func optional(_ name: String, _ type: String = "VARCHAR") -> String {
            columns.contains(name) ? name : "CAST(NULL AS \(type))"
        }
        let safe = date.replacingOccurrences(of: "'", with: "")
        var out: [RestoredTurn] = []
        try forEachRow("""
            SELECT CAST(EPOCH_US(sampled_at) AS BIGINT), date, local_hour, model,
                   input_tokens, output_tokens, cache_read, cache_creation_5m, cache_creation_1h,
                   source_cost, dedup_key, session_id, original_project_path, cc_version,
                   \(optional("account_id")), \(optional("speed")), \(optional("inference_geo")),
                   \(optional("thinking_tokens", "BIGINT")), \(optional("root_path")),
                   \(optional("entrypoint"))
            FROM turn WHERE date = '\(safe)'
            QUALIFY dedup_key IS NULL
                 OR row_number() OVER (PARTITION BY dedup_key ORDER BY \(Self.collapseOrder)) = 1
            ORDER BY sampled_at, rowid
            """) { chunk, row in
            out.append(RestoredTurn(
                sampledAt: ArchiveRow.date(fromMicros: chunk.int64(0, row)),
                date: chunk.text(1, row) ?? date,
                localHour: Int(chunk.int32(2, row)),
                model: chunk.text(3, row) ?? "",
                breakdown: TokenBreakdown(
                    inputTokens: chunk.int64(4, row), outputTokens: chunk.int64(5, row),
                    cacheReadTokens: chunk.int64(6, row), cacheCreation5mTokens: chunk.int64(7, row),
                    cacheCreation1hTokens: chunk.int64(8, row)),
                sourceCostUSD: chunk.double(9, row),
                dedupKey: chunk.text(10, row),
                sessionId: chunk.text(11, row),
                originalProjectPath: chunk.text(12, row),
                ccVersion: chunk.text(13, row),
                accountId: chunk.text(14, row),
                speed: chunk.text(15, row),
                inferenceGeo: chunk.text(16, row),
                thinkingTokens: chunk.optionalInt64(17, row).map(Int.init),
                rootPath: chunk.text(18, row),
                entrypoint: chunk.text(19, row)))
        }
        return out
    }

    /// The observations each of `keys` was archived with, from the copy the
    /// collapse keeps (`collapseOrder`), where any were recorded (#543).
    ///
    /// For the reconcile: a turn the store rewrote at equal output is the same
    /// finished line, re-appended for its tokens or pricing detail, and the
    /// collapse then keeps the new copy. A re-append whose observations the
    /// ledger no longer holds (the app restarted since the rewrite) takes the
    /// archived copy's, so the collapse never drops what was recorded.
    func recordedObservations(forKeys keys: [String]) throws -> [String: ArchiveObservations] {
        var out: [String: ArchiveObservations] = [:]
        for start in stride(from: 0, to: keys.count, by: 500) {
            let list = keys[start..<min(start + 500, keys.count)]
                .map { "'\($0.replacingOccurrences(of: "'", with: "''"))'" }
                .joined(separator: ",")
            try forEachRow("""
                SELECT dedup_key, \(Self.observationSelectList) FROM turn
                WHERE dedup_key IN (\(list))
                QUALIFY row_number() OVER (PARTITION BY dedup_key ORDER BY \(Self.collapseOrder)) = 1
                """) { chunk, row in
                if let key = chunk.text(0, row), let found = Self.observations(chunk, row, from: 1) {
                    out[key] = found
                }
            }
        }
        return out
    }

    /// The observation columns read back from `first` on, in
    /// `observationColumns` order; nil when every one is NULL.
    private static func observations(_ chunk: ChunkReader, _ row: Int, from first: Int) -> ArchiveObservations? {
        var record = ObservationRecord()
        var any = false
        for (offset, column) in observationColumns.enumerated() {
            let col = first + offset
            guard !chunk.isNull(col, row) else { continue }
            any = true
            switch column.value {
            case .text(let path): record[keyPath: path] = chunk.text(col, row)
            case .int(let path): record[keyPath: path] = chunk.optionalInt64(col, row).map(Int.init)
            case .bool(let path): record[keyPath: path] = chunk.bool(col, row)
            }
        }
        return any ? record.observations : nil
    }

    /// ` AND date IN (…)`, or nothing when every date is wanted anyway.
    private static func dateFilter(_ dates: Set<String>) -> String {
        let quoted = dates.sorted().map { "'\($0.replacingOccurrences(of: "'", with: ""))'" }
        return " AND date IN (\(quoted.joined(separator: ",")))"
    }

    /// Run `sql` and hand each row of each chunk to `body`.
    private func forEachRow(_ sql: String, _ body: (ChunkReader, Int) throws -> Void) throws {
        var result = duckdb_result()
        let ok = sql.withCString { duckdb_query(con, $0, &result) } == DuckDBSuccess
        defer { duckdb_destroy_result(&result) }
        guard ok else {
            throw ArchiveError.queryFailed(
                duckdb_result_error(&result).map { String(cString: $0) } ?? "unknown")
        }
        let columns = Int(duckdb_column_count(&result))
        while let chunk = duckdb_fetch_chunk(result) {
            defer { var c: duckdb_data_chunk? = chunk; duckdb_destroy_data_chunk(&c) }
            let count = Int(duckdb_data_chunk_get_size(chunk))
            guard count > 0 else { continue }
            let reader = ChunkReader(chunk: chunk, columns: columns)
            for row in 0..<count { try body(reader, row) }
        }
    }

    /// One chunk's columns, read by position.
    private struct ChunkReader {
        let data: [UnsafeMutableRawPointer?]
        let validity: [UnsafeMutablePointer<UInt64>?]

        init(chunk: duckdb_data_chunk, columns: Int) {
            let vectors = (0..<columns).map { duckdb_data_chunk_get_vector(chunk, UInt64($0)) }
            data = vectors.map { duckdb_vector_get_data($0) }
            validity = vectors.map { duckdb_vector_get_validity($0) }
        }

        func isNull(_ col: Int, _ row: Int) -> Bool {
            guard let v = validity[col] else { return false }
            return !duckdb_validity_row_is_valid(v, UInt64(row))
        }
        func int64(_ col: Int, _ row: Int) -> Int64 {
            isNull(col, row) ? 0 : data[col]?.assumingMemoryBound(to: Int64.self)[row] ?? 0
        }
        func optionalInt64(_ col: Int, _ row: Int) -> Int64? {
            isNull(col, row) ? nil : data[col]?.assumingMemoryBound(to: Int64.self)[row]
        }
        func bool(_ col: Int, _ row: Int) -> Bool? {
            isNull(col, row) ? nil : data[col]?.assumingMemoryBound(to: Bool.self)[row]
        }
        func int32(_ col: Int, _ row: Int) -> Int32 {
            isNull(col, row) ? -1 : data[col]?.assumingMemoryBound(to: Int32.self)[row] ?? -1
        }
        func double(_ col: Int, _ row: Int) -> Double? {
            isNull(col, row) ? nil : data[col]?.assumingMemoryBound(to: Double.self)[row]
        }
        func text(_ col: Int, _ row: Int) -> String? {
            RawArchive.text(data[col], row, isNull: isNull(col, row))
        }
    }
}

// MARK: - Transcript metadata (#275)

extension RawArchive {

    /// The tables beside `turn` that keep what a transcript says about how its
    /// session ran: what started each turn (`turn_start`), each tool call's
    /// two halves (`tool_use`, `tool_result`, joined by the `tool_call` view)
    /// and each subagent's spawn settings (`agent`). Sizes, labels and ids
    /// only: see `TranscriptMetadata` for every column and what is never kept.
    ///
    /// Not written from the store, which keeps none of it: the scan reads it
    /// off transcript lines (`TranscriptMetadataExtractor`, or
    /// `ArchiveImporter.metadataSQL` on a full scan) and `ArchiveSync` appends
    /// it (`appendMetadata`, `ingestStagedMetadata`). So the archive is these
    /// rows' only record, and each table keeps **one row per identity**,
    /// whatever arrives twice: a `uuid`, a `tool_use_id`, an agent's whole row.
    /// A re-read (a full scan, a cursor reset) and a replay (a resumed session,
    /// a forked subagent: 30-41% of a real tree's user records and tool calls)
    /// add nothing. Append-only otherwise: a row is never rewritten, and an
    /// agent whose meta file changed gets a second row, the later append
    /// being the later reading.
    ///
    /// Created on open when missing, in this order; new columns go at the end,
    /// as `turn`'s do.
    static let metadataTables: [(name: String, sql: String)] = [
        ("turn_start", """
            CREATE TABLE turn_start(
                ts TIMESTAMP NOT NULL,
                uuid UUID NOT NULL,
                session_id VARCHAR,
                file_kind VARCHAR,
                is_sidechain BOOLEAN,
                agent_id VARCHAR,
                entrypoint VARCHAR,
                origin_kind VARCHAR,
                prompt_source VARCHAR,
                turn_origin VARCHAR,
                scheduled_task_id VARCHAR,
                wakeup_source VARCHAR,
                is_meta BOOLEAN,
                is_compact_summary BOOLEAN,
                notification_kind VARCHAR,
                notification_status VARCHAR,
                notification_task_id VARCHAR,
                notification_tool_use_id VARCHAR,
                text_chars BIGINT)
            """),
        ("tool_use", """
            CREATE TABLE tool_use(
                ts TIMESTAMP NOT NULL,
                tool_use_id VARCHAR NOT NULL,
                session_id VARCHAR,
                file_kind VARCHAR,
                is_sidechain BOOLEAN,
                agent_id VARCHAR,
                turn_key VARCHAR,
                name VARCHAR,
                mcp_server VARCHAR,
                caller_type VARCHAR,
                input_chars BIGINT)
            """),
        ("tool_result", """
            CREATE TABLE tool_result(
                ts TIMESTAMP NOT NULL,
                tool_use_id VARCHAR NOT NULL,
                session_id VARCHAR,
                file_kind VARCHAR,
                is_sidechain BOOLEAN,
                agent_id VARCHAR,
                result_chars BIGINT,
                is_error BOOLEAN)
            """),
        ("agent", """
            CREATE TABLE agent(
                agent_id VARCHAR NOT NULL,
                session_id VARCHAR,
                file_kind VARCHAR,
                workflow_run_id VARCHAR,
                agent_type VARCHAR,
                requested_model VARCHAR,
                is_fork BOOLEAN,
                is_built_in BOOLEAN,
                spawn_depth BIGINT,
                request_shape VARCHAR,
                request_non_interactive BOOLEAN,
                tool_use_id VARCHAR,
                parent_agent_id VARCHAR,
                effort VARCHAR,
                picked_effort_model VARCHAR,
                spawned_with_worktree BOOLEAN,
                in_workflow_run BOOLEAN)
            """),
        // A view, so the two halves stay append-only observations: a result
        // arrives in a later line, often a later cycle, than its use.
        ("tool_call", """
            CREATE VIEW tool_call AS
            SELECT u.ts, u.tool_use_id, u.session_id, u.file_kind, u.is_sidechain, u.agent_id,
                   u.turn_key, u.name, u.mcp_server, u.caller_type, u.input_chars,
                   r.ts AS result_ts, r.result_chars, r.is_error
            FROM tool_use u LEFT JOIN tool_result r USING (tool_use_id)
            """),
    ]

    /// The one wide row a turn start, tool use or tool result is staged as,
    /// `kind` saying which: what `ArchiveImporter` writes to parquet and what
    /// `appendMetadata` appends to a temporary table, so one set of inserts
    /// (`insertStagedSQL`) reads either. `key` is the row's identity (the
    /// `uuid`, or the `tool_use_id`); `ord` the order rows were read in.
    static let stagedMetadataColumns: [(name: String, type: String)] = [
        ("kind", "VARCHAR"), ("ord", "BIGINT"), ("ts_us", "BIGINT"), ("key", "VARCHAR"),
        ("session_id", "VARCHAR"), ("file_kind", "VARCHAR"), ("is_sidechain", "BOOLEAN"),
        ("agent_id", "VARCHAR"), ("entrypoint", "VARCHAR"), ("origin_kind", "VARCHAR"),
        ("prompt_source", "VARCHAR"), ("turn_origin", "VARCHAR"), ("scheduled_task_id", "VARCHAR"),
        ("wakeup_source", "VARCHAR"), ("is_meta", "BOOLEAN"), ("is_compact_summary", "BOOLEAN"),
        ("notification_kind", "VARCHAR"), ("notification_status", "VARCHAR"),
        ("notification_task_id", "VARCHAR"), ("notification_tool_use_id", "VARCHAR"),
        ("text_chars", "BIGINT"), ("turn_key", "VARCHAR"), ("name", "VARCHAR"),
        ("mcp_server", "VARCHAR"), ("caller_type", "VARCHAR"), ("input_chars", "BIGINT"),
        ("result_chars", "BIGINT"), ("is_error", "BOOLEAN"),
    ]

    /// `agent`'s columns, for its staging table.
    static let agentColumns: [String] = [
        "agent_id", "session_id", "file_kind", "workflow_run_id", "agent_type", "requested_model",
        "is_fork", "is_built_in", "spawn_depth", "request_shape", "request_non_interactive",
        "tool_use_id", "parent_agent_id", "effort", "picked_effort_model", "spawned_with_worktree",
        "in_workflow_run",
    ]

    /// How far from a batch's own instants an identity is looked for when
    /// appending it. A replay carries its line's timestamp (every replayed
    /// copy on a real tree was within a second of its original), so a day
    /// either way finds it, and the archive reads only the row groups whose
    /// instants are near the batch's: a live cycle's few rows never scan the
    /// whole table. A full scan's staged file is checked against everything.
    static let metadataDedupMargin: Int64 = 86_400 * 1_000_000

    /// What an append added, per table.
    struct MetadataCounts: Equatable {
        var turnStarts: Int64 = 0
        var toolUses: Int64 = 0
        var toolResults: Int64 = 0
        var agents: Int64 = 0
        var total: Int64 { turnStarts + toolUses + toolResults + agents }
    }

    /// Create whichever metadata tables (and the view) the archive lacks.
    /// Checks the catalog first, so an up-to-date archive issues no DDL.
    func createMetadataTables() throws {
        for table in Self.metadataTables {
            let present = try scalar("""
                SELECT COUNT(*) FROM information_schema.tables
                WHERE table_name = '\(table.name)' AND table_catalog <> 'temp'
                """)
            guard present == 0 else { continue }
            try exec(table.sql)
            Log.write("RawArchive", "created \(table.name)")
        }
    }

    /// Append what a scan read, keeping one row per identity: a row whose
    /// identity the table already holds near the batch's instants
    /// (`metadataDedupMargin`), or that came earlier in the batch, is left
    /// out. Returns what was added.
    @discardableResult
    func appendMetadata(_ metadata: TranscriptMetadata) throws -> MetadataCounts {
        guard !metadata.isEmpty else { return MetadataCounts() }
        try prepareMetadataStaging()
        defer {
            try? exec("DELETE FROM temp.main.metadata_staged")
            try? exec("DELETE FROM temp.main.agent_staged")
        }
        var lo = Int64.max
        var hi = Int64.min
        try withStagingAppender("metadata_staged") { appender in
            var ord: Int64 = 0
            func begin(_ kind: String, _ ts: Int64, _ key: String) {
                lo = min(lo, ts)
                hi = max(hi, ts)
                appendText(appender, kind)
                duckdb_append_int64(appender, ord)
                duckdb_append_int64(appender, ts)
                appendText(appender, key)
                ord += 1
            }
            func nulls(_ n: Int) { for _ in 0..<n { duckdb_append_null(appender) } }
            for r in metadata.turnStarts {
                begin("turn_start", r.timestampMicros, r.uuid)
                appendText(appender, r.sessionId)
                appendText(appender, r.fileKind)
                appendBool(appender, r.isSidechain)
                appendText(appender, r.agentId)
                appendText(appender, r.entrypoint)
                appendText(appender, r.originKind)
                appendText(appender, r.promptSource)
                appendText(appender, r.turnOrigin)
                appendText(appender, r.scheduledTaskId)
                appendText(appender, r.wakeupSource)
                appendBool(appender, r.isMeta)
                appendBool(appender, r.isCompactSummary)
                appendText(appender, r.notificationKind)
                appendText(appender, r.notificationStatus)
                appendText(appender, r.notificationTaskId)
                appendText(appender, r.notificationToolUseId)
                appendInt64(appender, r.textChars)
                nulls(7)
                duckdb_appender_end_row(appender)
            }
            for r in metadata.toolUses {
                begin("tool_use", r.timestampMicros, r.toolUseId)
                appendText(appender, r.sessionId)
                appendText(appender, r.fileKind)
                appendBool(appender, r.isSidechain)
                appendText(appender, r.agentId)
                nulls(13)
                appendText(appender, r.turnKey)
                appendText(appender, r.name)
                appendText(appender, r.mcpServer)
                appendText(appender, r.callerType)
                appendInt64(appender, r.inputChars)
                nulls(2)
                duckdb_appender_end_row(appender)
            }
            for r in metadata.toolResults {
                begin("tool_result", r.timestampMicros, r.toolUseId)
                appendText(appender, r.sessionId)
                appendText(appender, r.fileKind)
                appendBool(appender, r.isSidechain)
                appendText(appender, r.agentId)
                nulls(18)
                appendInt64(appender, r.resultChars)
                appendBool(appender, r.isError)
                duckdb_appender_end_row(appender)
            }
        }
        try withStagingAppender("agent_staged") { appender in
            var ord: Int64 = 0
            for a in metadata.agents {
                duckdb_append_int64(appender, ord)
                ord += 1
                appendText(appender, a.agentId)
                appendText(appender, a.sessionId)
                appendText(appender, a.fileKind)
                appendText(appender, a.workflowRunId)
                appendText(appender, a.agentType)
                appendText(appender, a.requestedModel)
                appendBool(appender, a.isFork)
                appendBool(appender, a.isBuiltIn)
                appendInt64(appender, a.spawnDepth)
                appendText(appender, a.requestShape)
                appendBool(appender, a.requestNonInteractive)
                appendText(appender, a.toolUseId)
                appendText(appender, a.parentAgentId)
                appendText(appender, a.effort)
                appendText(appender, a.pickedEffortModel)
                appendBool(appender, a.spawnedWithWorktree)
                appendBool(appender, a.inWorkflowRun)
                duckdb_appender_end_row(appender)
            }
        }
        let window = lo <= hi ? (lo - Self.metadataDedupMargin, hi + Self.metadataDedupMargin) : nil
        var counts = MetadataCounts()
        let source = "temp.main.metadata_staged"
        counts.turnStarts = try changes(Self.insertStagedSQL(.turnStart, from: source, window: window, rankSource: true))
        counts.toolUses = try changes(Self.insertStagedSQL(.toolUse, from: source, window: window, rankSource: true))
        counts.toolResults = try changes(Self.insertStagedSQL(.toolResult, from: source, window: window, rankSource: true))
        if !metadata.agents.isEmpty { counts.agents = try changes(Self.insertAgentsSQL) }
        return counts
    }

    /// Append a full scan's staged rows (`ArchiveImporter`), a parquet file in
    /// the staging shape, one row per identity already: each is left out if
    /// the table holds its identity anywhere.
    @discardableResult
    func ingestStagedMetadata(parquet url: URL) throws -> MetadataCounts {
        let source = "read_parquet('\(url.path.replacingOccurrences(of: "'", with: "''"))')"
        var counts = MetadataCounts()
        counts.turnStarts = try changes(Self.insertStagedSQL(.turnStart, from: source, window: nil, rankSource: false))
        counts.toolUses = try changes(Self.insertStagedSQL(.toolUse, from: source, window: nil, rankSource: false))
        counts.toolResults = try changes(Self.insertStagedSQL(.toolResult, from: source, window: nil, rankSource: false))
        return counts
    }

    enum StagedKind: String {
        case turnStart = "turn_start"
        case toolUse = "tool_use"
        case toolResult = "tool_result"
    }

    /// The insert of one kind's staged rows into its table, leaving out any
    /// whose identity the table holds (within `window`, microseconds, when
    /// given) and, with `rankSource`, all but the first read of each identity
    /// in the source.
    static func insertStagedSQL(_ kind: StagedKind, from source: String,
                                window: (Int64, Int64)?, rankSource: Bool) -> String {
        let near = window.map {
            " AND t.ts BETWEEN make_timestamp(\($0.0)) AND make_timestamp(\($0.1))"
        } ?? ""
        let identity: String
        let match: String
        let columns: String
        switch kind {
        case .turnStart:
            identity = "TRY_CAST(s.key AS UUID)"
            match = "t.uuid = TRY_CAST(s.key AS UUID)"
            columns = """
                make_timestamp(s.ts_us), TRY_CAST(s.key AS UUID), s.session_id, s.file_kind,
                s.is_sidechain, s.agent_id, s.entrypoint, s.origin_kind, s.prompt_source,
                s.turn_origin, s.scheduled_task_id, s.wakeup_source, s.is_meta,
                s.is_compact_summary, s.notification_kind, s.notification_status,
                s.notification_task_id, s.notification_tool_use_id, s.text_chars
                """
        case .toolUse:
            identity = "s.key"
            match = "t.tool_use_id = s.key"
            columns = """
                make_timestamp(s.ts_us), s.key, s.session_id, s.file_kind, s.is_sidechain,
                s.agent_id, s.turn_key, s.name, s.mcp_server, s.caller_type, s.input_chars
                """
        case .toolResult:
            identity = "s.key"
            match = "t.tool_use_id = s.key"
            columns = """
                make_timestamp(s.ts_us), s.key, s.session_id, s.file_kind, s.is_sidechain,
                s.agent_id, s.result_chars, s.is_error
                """
        }
        let rank = rankSource ? "\nQUALIFY row_number() OVER (PARTITION BY \(identity) ORDER BY s.ord) = 1" : ""
        return """
            INSERT INTO \(kind.rawValue)
            SELECT \(columns)
            FROM \(source) s
            WHERE s.kind = '\(kind.rawValue)' AND s.ts_us IS NOT NULL AND \(identity) IS NOT NULL
              AND NOT EXISTS (SELECT 1 FROM \(kind.rawValue) t WHERE \(match)\(near))\(rank)
            ORDER BY s.ord
            """
    }

    /// Agents not already held with every column equal; the first of a batch's
    /// equal rows.
    static let insertAgentsSQL: String = {
        let cols = agentColumns.map { "s.\($0)" }.joined(separator: ", ")
        let same = agentColumns.map { "a.\($0) IS NOT DISTINCT FROM s.\($0)" }.joined(separator: " AND ")
        return """
            INSERT INTO agent
            SELECT \(cols) FROM temp.main.agent_staged s
            WHERE NOT EXISTS (SELECT 1 FROM agent a WHERE \(same))
            QUALIFY row_number() OVER (PARTITION BY \(cols) ORDER BY s.ord) = 1
            ORDER BY s.ord
            """
    }()

    /// Rows per metadata table, for diagnostics and tests.
    func metadataRowCounts() throws -> MetadataCounts {
        MetadataCounts(
            turnStarts: try scalar("SELECT COUNT(*) FROM turn_start"),
            toolUses: try scalar("SELECT COUNT(*) FROM tool_use"),
            toolResults: try scalar("SELECT COUNT(*) FROM tool_result"),
            agents: try scalar("SELECT COUNT(*) FROM agent"))
    }

    /// The temporary staging tables, on this connection, once.
    private func prepareMetadataStaging() throws {
        let staged = Self.stagedMetadataColumns.map { "\($0.name) \($0.type)" }.joined(separator: ", ")
        try exec("CREATE TEMP TABLE IF NOT EXISTS metadata_staged(\(staged))")
        let agentTypes: [String: String] = [
            "is_fork": "BOOLEAN", "is_built_in": "BOOLEAN", "spawn_depth": "BIGINT",
            "request_non_interactive": "BOOLEAN", "spawned_with_worktree": "BOOLEAN",
            "in_workflow_run": "BOOLEAN",
        ]
        let agents = (["ord BIGINT"] + Self.agentColumns.map { "\($0) \(agentTypes[$0] ?? "VARCHAR")" })
            .joined(separator: ", ")
        try exec("CREATE TEMP TABLE IF NOT EXISTS agent_staged(\(agents))")
    }

    private func withStagingAppender(_ table: String, _ body: (duckdb_appender?) -> Void) throws {
        var appender: duckdb_appender?
        guard duckdb_appender_create_ext(con, "temp", "main", table, &appender) == DuckDBSuccess else {
            throw ArchiveError.queryFailed("appender_create \(table)")
        }
        defer { duckdb_appender_destroy(&appender) }
        body(appender)
        guard duckdb_appender_close(appender) == DuckDBSuccess else {
            let detail = duckdb_appender_error(appender).map { String(cString: $0) } ?? "unknown"
            throw ArchiveError.queryFailed("appender_close \(table): \(detail)")
        }
    }

    private func appendBool(_ appender: duckdb_appender?, _ value: Bool?) {
        guard let value else { duckdb_append_null(appender); return }
        duckdb_append_bool(appender, value)
    }

    private func appendInt64(_ appender: duckdb_appender?, _ value: Int64?) {
        guard let value else { duckdb_append_null(appender); return }
        duckdb_append_int64(appender, value)
    }

    /// Run `sql` and return the rows it changed.
    private func changes(_ sql: String) throws -> Int64 {
        var result = duckdb_result()
        let ok = sql.withCString { duckdb_query(con, $0, &result) } == DuckDBSuccess
        defer { duckdb_destroy_result(&result) }
        guard ok else {
            throw ArchiveError.queryFailed(
                duckdb_result_error(&result).map { String(cString: $0) } ?? "unknown")
        }
        return Int64(duckdb_rows_changed(&result))
    }
}
