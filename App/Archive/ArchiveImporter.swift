import Foundation
import PacerCore

/// Bulk-reads Claude Code transcripts with DuckDB and hands back the same
/// `ParsedUsageEntry` values the Swift line parser produces.
///
/// **Why this exists.** A first launch has to chew through the user's entire
/// history, and measured on a real 1,697-file corpus that is ~50 s of which
/// **70% is JSON parsing** — a new user watching Pacer apparently hang. DuckDB
/// reads the same corpus in ~2.4 s. So the parse moves; nothing downstream
/// does. The entries flow into the ordinary `SamplePersister`, which keeps
/// dedup, canonicalization, cost mode, and every rollup on exactly one code
/// path, so a bulk import and a live scan cannot disagree about what a row
/// means.
///
/// **What it deliberately does not do.** It is not a replacement for the live
/// scan. The scanner is FSEvents-hinted with per-file byte cursors and touches
/// only changed bytes (33-80 ms a cycle, ~0% idle CPU); DuckDB has no
/// incremental cursor and re-reads whole files. This is for the cold path —
/// first launch, and re-deriving history when a parsing rule changes.
struct ArchiveImporter: BulkTranscriptImporter {

    enum ImportError: Error {
        case openFailed
        case queryFailed(String)
    }

    /// Where a full scan asks for the raw archive's transcript metadata pass
    /// (#275): `requestMetadataPass` records the request there, and
    /// `ArchiveSync` runs the pass after the scan (`stageMetadata`), never in
    /// it. Nil (the default: tests, diagnostic runs) asks for nothing.
    var metadataStaging: URL? = nil

    /// Worker threads the import may use. DuckDB's default is one per core,
    /// and uncapped the import was the heaviest thing Pacer ever does: on a
    /// real 13 GB transcript tree the process peaked at 10.7 GB footprint,
    /// on a user's first launch of a new build, while they work. Two threads
    /// keep it near two cores; the whole upgrade is minutes either way, and
    /// a menu-bar app that spins the fans is the worse trade (#326).
    static let threads = 2
    /// Worker threads for the transcript metadata pass (#275). It runs after
    /// the full scan's cycle has committed, beside nothing a user waits on,
    /// so its threads are chosen for memory: its own peak at or below the
    /// usage import's. On 2.9 GB of real transcripts the cycle peaked at
    /// 0.99 GB; the pass at one thread 0.81 GB in 6.0 s, at two 1.09 GB in
    /// 3.2 s.
    static let metadataThreads = 1
    /// What DuckDB's buffer manager may hold before it spills to
    /// `temp_directory` (its default is 80% of physical memory).
    ///
    /// Sized from measurement, not wished smaller. On that tree the query
    /// needs ~0.9 GB at two threads — it fails at 768 MB and passes at 1 GB —
    /// almost all of it parsing, which can't spill. A cap below that is
    /// worse than none: the import fails within a second and the upgrade
    /// falls back to the line parser, minutes slower. 512 MB, the first
    /// figure tried, did exactly that. This leaves headroom for histories
    /// with larger lines.
    static let memoryLimit = "1536MB"

    /// An in-memory database, capped (see `threads`, `memoryLimit`). The
    /// import is a pure parse — nothing is persisted here, the archive is a
    /// separate concern — but an in-memory database cannot spill without a
    /// `temp_directory`, and one that cannot spill fails at the cap instead
    /// of slowing down. The caller removes `spill` afterwards.
    static func openDatabase(spillingTo spill: URL, threads: Int = ArchiveImporter.threads) throws -> duckdb_database? {
        var config: duckdb_config?
        guard duckdb_create_config(&config) == DuckDBSuccess else { throw ImportError.openFailed }
        defer { duckdb_destroy_config(&config) }
        let settings = [
            ("threads", String(threads)),
            ("memory_limit", memoryLimit),
            ("temp_directory", spill.path),
        ]
        for (name, value) in settings {
            let set = name.withCString { n in value.withCString { v in duckdb_set_config(config, n, v) } }
            guard set == DuckDBSuccess else { throw ImportError.queryFailed("config \(name)=\(value)") }
        }
        var db: duckdb_database?
        var message: UnsafeMutablePointer<CChar>?
        guard duckdb_open_ext(nil, &db, config, &message) == DuckDBSuccess else {
            let detail = message.map { String(cString: $0) } ?? "unknown"
            duckdb_free(message)
            throw ImportError.queryFailed("open: \(detail)")
        }
        return db
    }

    /// The extraction, mirroring `JSONLLineParser` rule for rule.
    ///
    /// Reads lines as raw JSON objects rather than letting DuckDB infer a
    /// schema — 1,697 files written by many Claude Code versions do not share
    /// one, and an inferred union would both cost memory and silently change
    /// shape as the user's history grows.
    ///
    /// Dedup happens here, in SQL, rather than downstream. That is a
    /// deliberate exception to "one implementation, not two", and it is worth
    /// it: handing the persister every copy meant 149,395 inserts and 17,786
    /// fetch-and-upgrade round-trips instead of 54,046 clean inserts, and the
    /// persist phase dominated the import. The rule is small enough to state
    /// exactly once in each language — `ParsedUsageEntry.isKept` and the
    /// ORDER BY below — and `IngestParityTests` pins them together on every
    /// row the two paths leave, not only on the six token totals.
    ///
    /// The ordering is `ParsedUsageEntry.isKept`, the rule the line scanner
    /// keeps a copy by, written as SQL: the *finished* message first
    /// (`stop_reason` present — Claude Code appends the same turn several
    /// times while streaming and only the last copy carries the real
    /// `output_tokens`), then the largest output, then the earliest instant,
    /// then the file path. Rows with no dedup key fall through untouched,
    /// exactly as the Swift path leaves them. The rows still pass through
    /// `CopySelection` on the way out, which keeps one per key whatever this
    /// returns; it is what ranks multi-call responses (below).
    ///
    /// `projectsDirectories` are the roots' `projects/` folders, read the way
    /// the line scanner walks them: every `*.jsonl` beneath, except under a
    /// hidden name. DuckDB's glob, unlike `FileManager`'s `.skipsHiddenFiles`,
    /// matches dot-files and descends into dot-directories, so without the
    /// filter a transcript there would be read by one path and not the other.
    static func extractionSQL(projectsDirectories: [String]) -> String {
        func quoted(_ s: String) -> String { "'\(s.replacingOccurrences(of: "'", with: "''"))'" }
        let sources = projectsDirectories.map { quoted($0 + "/**/*.jsonl") }.joined(separator: ", ")
        // The part of each file's path below its root, from its leading
        // slash, for the hidden-name test: the roots themselves live under
        // `~/.claude`. `replace` rather than `substr`, which counts characters
        // where Swift would count bytes.
        let relative = projectsDirectories.isEmpty ? "fname" : "CASE "
            + projectsDirectories.map {
                "WHEN starts_with(fname, \(quoted($0 + "/"))) THEN replace(fname, \(quoted($0 + "/")), '/')"
            }.joined(separator: " ") + " ELSE fname END"
        let observedSQL = Self.observedSQL
        return """
        WITH lines AS (
            SELECT json AS j, filename AS fname FROM read_ndjson_objects([\(sources)],
                ignore_errors = true, maximum_object_size = 67108864, filename = true)
            -- Before any parsing: an assistant line's `type` is the string
            -- "assistant", so a line without those bytes can't be one. Four
            -- fifths of the bytes are user lines (tool results, up to MBs),
            -- and parsing them only to discard them was most of the work.
            WHERE contains(json, '"assistant"')
              AND NOT contains(\(relative), '/.')
        ),
        -- Each line parsed twice, not once per field. DuckDB parses the
        -- document again for every `json_extract`, and with ~22 per line the
        -- query needed a 2 GB memory limit at two threads (1 GB with this).
        -- The list forms return exactly what the single-path calls did,
        -- field by field.
        parsed AS (
            SELECT
                json_extract_string(j, ['$.type', '$.timestamp', '$.message.model', '$.message.id',
                                        '$.requestId', '$.sessionId', '$.cwd', '$.version',
                                        '$.message.stop_reason', '$.entrypoint',
                                        '$.message.usage.speed', '$.message.usage.inference_geo']) AS s,
                json_extract(j, ['$.message.usage.input_tokens', '$.message.usage.output_tokens',
                                 '$.message.usage.cache_read_input_tokens',
                                 '$.message.usage.cache_creation.ephemeral_5m_input_tokens',
                                 '$.message.usage.cache_creation.ephemeral_1h_input_tokens',
                                 '$.message.usage.cache_creation_input_tokens',
                                 '$.costUSD', '$.isApiErrorMessage', '$.message.usage.iterations',
                                 '$.message.usage.output_tokens_details.thinking_tokens',
                                 '$.message.usage.service_tier',
                                 '$.message.usage.server_tool_use.web_search_requests',
                                 '$.message.usage.server_tool_use.web_fetch_requests',
                                 '$.message.diagnostics.cache_miss_reason.type',
                                 '$.isSidechain', '$.agentId', '$.requestedModel', '$.advisorModel',
                                 '$.effort', '$.perTurnEffort', '$.promptCacheRequested',
                                 '$.sessionKind', '$.gitBranch', '$.attributionAgent',
                                 '$.attributionSkill', '$.attributionPlugin',
                                 '$.attributionMcpServer', '$.attributionMcpTool']) AS x,
                fname
            FROM lines
        ),
        turns AS (
        SELECT
            s[2]                                                         AS ts,
            s[3]                                                         AS model,
            COALESCE(TRY_CAST(x[1] AS BIGINT), 0)                        AS input_tokens,
            COALESCE(TRY_CAST(x[2] AS BIGINT), 0)                        AS output_tokens,
            COALESCE(TRY_CAST(x[3] AS BIGINT), 0)                        AS cache_read,
            COALESCE(TRY_CAST(x[4] AS BIGINT), 0)                        AS explicit_5m,
            COALESCE(TRY_CAST(x[5] AS BIGINT), 0)                        AS explicit_1h,
            COALESCE(TRY_CAST(x[6] AS BIGINT), 0)                        AS summed_cc,
            TRY_CAST(x[7] AS DOUBLE)                                     AS source_cost,
            s[4]                                                         AS message_id,
            s[5]                                                         AS request_id,
            s[6]                                                         AS session_id,
            s[7]                                                         AS cwd,
            s[8]                                                         AS cc_version,
            s[9] IS NOT NULL                                             AS is_complete,
            COALESCE(TRY_CAST(x[8] AS BOOLEAN), false)                   AS api_error,
            s[10]                                                        AS entrypoint,
            s[11]                                                        AS speed,
            s[12]                                                        AS inference_geo,
            TRY_CAST(x[10] AS BIGINT)                                    AS thinking_tokens,
            -- Only multi-call responses need the per-iteration split (#218);
            -- everything else stays on the top-level fields, as before.
            CASE WHEN json_array_length(x[9]) > 1 THEN CAST(x[9] AS VARCHAR) END AS iterations,
            \(observedSQL) AS observed,
            fname
        FROM parsed
        WHERE s[1] = 'assistant'
          AND s[3] IS NOT NULL
          AND s[3] <> ''
          AND s[3] <> '\(JSONLLineParser.syntheticModelSentinel)'
          AND s[2] IS NOT NULL
        ),
        ranked AS (
            SELECT *, CASE
                -- No dedup key ⇒ never a duplicate, same as the Swift path.
                WHEN message_id IS NULL OR request_id IS NULL THEN 1
                -- A multi-call response is split into one entry per call
                -- (#218), and the line scanner keeps a copy per CALL. Ranking
                -- its lines here would pick every call from one line, by the
                -- final call's numbers, where the line scanner can pick each
                -- call's copy from a different line. So all of its lines go
                -- through, and `CopySelection` ranks the calls after the
                -- split, by the same code the line scanner uses.
                WHEN bool_or(iterations IS NOT NULL)
                    OVER (PARTITION BY message_id || ':' || request_id) THEN 1
                ELSE ROW_NUMBER() OVER (
                    PARTITION BY message_id || ':' || request_id
                    -- `ParsedUsageEntry.isKept` as an ordering: finished first,
                    -- then largest output, then the earliest, then the file.
                    -- The instant, not the text: a line without fractional
                    -- seconds sorts after one with them at the same second as
                    -- text, and offsets don't sort as text at all. The file
                    -- breaks what is left: the same message replayed into
                    -- several transcripts (subagent sidechains, resumed
                    -- sessions) ties on all the rest, and without it which
                    -- copy won depended on how DuckDB's threads happened to
                    -- read the files — 875 of 386k rows differed between 2
                    -- and 4 threads on a real corpus. DuckDB compares text by
                    -- bytes, as `isKept` does.
                    ORDER BY is_complete DESC, output_tokens DESC,
                             TRY_CAST(ts AS TIMESTAMPTZ) ASC NULLS LAST, ts ASC, fname ASC)
            END AS rn
            FROM turns
        )
        -- Explicit projection, in the exact order the Swift reader indexes
        -- its columns. Never `SELECT *` here: the reader addresses columns
        -- positionally, so a reordering would silently misread every row.
        SELECT ts, model, input_tokens, output_tokens, cache_read,
               explicit_5m, explicit_1h, summed_cc, source_cost,
               message_id, request_id, session_id, cwd, cc_version,
               is_complete, api_error, entrypoint, fname,
               speed, inference_geo, iterations, thinking_tokens, observed
        FROM ranked WHERE rn = 1
        """
    }

    /// The line's archive-only observations (#543), as one JSON array in the
    /// order `observedFields` reads it, typed as the line parser decodes them:
    /// a value of another JSON type than the field's reads NULL, as the Swift
    /// decode drops it (`RawJSONLine`). The file's kind isn't in it: the
    /// reader works that out once per file (`ResolvedRoot.fileKind`).
    ///
    /// One column, not one per field: the result is materialized whole before
    /// a row is read, at a 16-byte slot per value however short or NULL, so 22
    /// more columns would have added about 260 MB to it on a 750k-row tree,
    /// against an import that already needs about 1 GB. And the values repeat
    /// turn after turn, so the reader decodes each distinct array once.
    static let observedSQL: String = {
        func text(_ i: Int) -> String { "CASE WHEN json_type(x[\(i)]) = 'VARCHAR' THEN x[\(i)]->>'$' END" }
        func int(_ i: Int) -> String {
            "CASE WHEN json_type(x[\(i)]) IN ('UBIGINT', 'BIGINT') THEN TRY_CAST(x[\(i)] AS BIGINT) END"
        }
        func bool(_ i: Int) -> String { "CASE WHEN json_type(x[\(i)]) = 'BOOLEAN' THEN CAST(x[\(i)] AS BOOLEAN) END" }
        let parts: [String] = [
            "s[9]",                                                  // stopReason
            text(11),                                                // serviceTier
            int(12),                                                 // webSearchRequests
            int(13),                                                 // webFetchRequests
            "CASE WHEN json_type(x[9]) = 'ARRAY' THEN json_array_length(x[9]) END",  // iterationCount
            // iterationType: a single call's own, whether or not the call's
            // token counts decode, as the line parser reads it
            // (`RawUsage.singleIterationType`); a split response's calls get
            // theirs in `JSONLLineParser.expand`.
            "CASE WHEN json_type(x[9]) = 'ARRAY' AND json_array_length(x[9]) = 1"
                + " AND json_type(x[9], '$[0].type') = 'VARCHAR' THEN x[9]->>'$[0].type' END",
            text(14),                                                // cacheMissReason
            bool(15),                                                // isSidechain
            text(16),                                                // agentId
            bool(8),                                                 // isApiError
            text(17), text(18), text(19), text(20), text(21), text(22), text(23),
            text(24), text(25), text(26), text(27), text(28),
        ]
        return "json_array(" + parts.joined(separator: ", ") + ")"
    }()

    /// `observedSQL`'s array, decoded. Nil for anything but an array of the
    /// expected length.
    static func observedFields(_ json: String, fileKind: String?) -> LineObservations.Fields? {
        guard let array = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [Any],
              array.count == 22 else { return nil }
        func text(_ i: Int) -> String? { array[i] as? String }
        func int(_ i: Int) -> Int? { (array[i] as? NSNumber)?.intValue }
        func bool(_ i: Int) -> Bool? { (array[i] as? NSNumber)?.boolValue }
        return LineObservations.Fields(
            stopReason: text(0), serviceTier: text(1),
            webSearchRequests: int(2), webFetchRequests: int(3),
            iterationCount: int(4), iterationType: text(5), cacheMissReason: text(6),
            isSidechain: bool(7), agentId: text(8), isApiError: bool(9),
            requestedModel: text(10), advisorModel: text(11), effort: text(12),
            perTurnEffort: text(13), promptCacheRequested: text(14), sessionKind: text(15),
            gitBranch: text(16), attributionAgent: text(17), attributionSkill: text(18),
            attributionPlugin: text(19), attributionMcpServer: text(20),
            attributionMcpTool: text(21), fileKind: fileKind)
    }

    /// Import every transcript under `roots` (each root being a `projects/`
    /// directory). `aliases` is threaded through so project paths canonicalize
    /// identically to the live path.
    func importAll(roots: [ClaudePathResolver.ResolvedRoot], aliases: [String: String] = [:]) throws -> BulkImportResult {
        let started = Date()
        let spill = FileManager.default.temporaryDirectory
            .appendingPathComponent("pacer-import-\(ProcessInfo.processInfo.processIdentifier)-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: spill) }
        var db = try Self.openDatabase(spillingTo: spill)
        var con: duckdb_connection?
        defer { duckdb_close(&db) }
        guard duckdb_connect(db, &con) == DuckDBSuccess else { throw ImportError.openFailed }
        defer { duckdb_disconnect(&con) }

        // Marked BEFORE the read. Taken after it, as they were, a turn a live
        // session appended between DuckDB reading its file and the mark was
        // inside the mark but not the import, and the next incremental scan
        // fast-skipped it: lost until the next full scan. Marked first, the
        // live scanner resumes at or before everything the import may have
        // missed, and re-reads cost nothing (the persister rejects them by key).
        let marks = Self.fileMarks(roots: roots.map(\.projectsDirectory))
        let marked = Date()
        // The transcript metadata (#275) is read after this scan, not in it:
        // a full scan is a new user's first launch, and the metadata query
        // took as long again as the turn query (11.7 s -> 17.1 s for the
        // cycle on 2.9 GB of transcripts). Asked for before the read, so a
        // failed import, which the line parser then redoes, still asks.
        if let staging = metadataStaging {
            do { try Self.requestMetadataPass(directories: roots.map(\.projectsDirectory.path), in: staging) }
            catch { Log.write("ArchiveImporter", "metadata pass not requested: \(error)") }
        }

        var result = duckdb_result()
        let sql = Self.extractionSQL(projectsDirectories: roots.map(\.projectsDirectory.path))
        guard sql.withCString({ duckdb_query(con, $0, &result) }) == DuckDBSuccess else {
            let message = duckdb_result_error(&result).map { String(cString: $0) } ?? "unknown"
            duckdb_destroy_result(&result)
            throw ImportError.queryFailed(message)
        }
        defer { duckdb_destroy_result(&result) }
        let queried = Date()

        // One copy per key, by the line scanner's own rule. The query has
        // already ranked every key but a multi-call response's, so for the
        // rest this keeps the one row it is handed.
        var kept = CopySelection()
        kept.reserveCapacity(64 * 1024)
        // One string per file, not per row: `CopySelection` holds the file
        // of every kept copy, and DuckDB hands back a fresh copy of the path
        // on each of ~400k rows.
        var fileNames: [String: String] = [:]
        var rootByFile: [String: ClaudePathResolver.ResolvedRoot?] = [:]
        // Each row's project, by root and cwd: canonicalizing is two regex
        // searches, run per row on a few hundred distinct answers. The
        // aliases are fixed for the import, so one answer per (root, cwd)
        // is the same answer.
        var projectByRootAndCwd: [String: [String: String?]] = [:]
        // Each file's kind, and each distinct observation array decoded once
        // per kind: they repeat turn after turn (#543).
        var kindByFile: [String: String?] = [:]
        var observedByKind: [String: [String: LineObservations]] = [:]

        // Vectorized read. The row-at-a-time accessors are deprecated and
        // allocate per value; at ~150k rows × 17 columns that difference is
        // the whole point of moving the parse here in the first place.
        let chunkCount = duckdb_result_chunk_count(result)
        for chunkIndex in 0..<chunkCount {
            guard let chunk = duckdb_result_get_chunk(result, chunkIndex) else { continue }
            defer { var c: duckdb_data_chunk? = chunk; duckdb_destroy_data_chunk(&c) }
            let rows = Int(duckdb_data_chunk_get_size(chunk))
            guard rows > 0 else { continue }

            let ts = Column(chunk, 0), model = Column(chunk, 1)
            let input = Column(chunk, 2), output = Column(chunk, 3), cacheRead = Column(chunk, 4)
            let cc5m = Column(chunk, 5), cc1h = Column(chunk, 6), summedCC = Column(chunk, 7)
            let cost = Column(chunk, 8)
            let messageId = Column(chunk, 9), requestId = Column(chunk, 10)
            let sessionId = Column(chunk, 11), cwd = Column(chunk, 12), version = Column(chunk, 13)
            let complete = Column(chunk, 14), apiError = Column(chunk, 15)
            let entrypoint = Column(chunk, 16), fileName = Column(chunk, 17)
            let speed = Column(chunk, 18), inferenceGeo = Column(chunk, 19)
            let iterations = Column(chunk, 20), thinking = Column(chunk, 21)
            let observedColumn = Column(chunk, 22)

            for row in 0..<rows {
                guard let timestampText = ts.string(row),
                      let timestamp = JSONLLineParser.parseTimestampForImport(timestampText),
                      let modelName = model.string(row)
                else { continue }

                // Same legacy-sum fallback the Swift breakdown applies: when
                // neither explicit tier is present, an older line's summed
                // cache_creation counts as the cheaper 5m tier so we never
                // over-estimate cost on historical data.
                let explicit5m = cc5m.int64(row), explicit1h = cc1h.int64(row)
                let summed = summedCC.int64(row)
                let useLegacySum = explicit5m == 0 && explicit1h == 0 && summed > 0

                let dedupKey: String? = {
                    guard let mid = messageId.string(row), let rid = requestId.string(row)
                    else { return nil }
                    return "\(mid):\(rid)"
                }()
                let rawCwd = cwd.string(row)
                var file = fileName.string(row) ?? ""
                if let known = fileNames[file] { file = known } else { fileNames[file] = file }
                // The root the line parser would have stamped (see
                // `rootPath(forFile:among:)`), without which a pinned
                // profile's turns are attributed by the default login's
                // trail. One lookup per file, not per row.
                let root: ClaudePathResolver.ResolvedRoot? = {
                    if let known = rootByFile[file] { return known }
                    let found = ClaudePathResolver.ResolvedRoot.root(forFile: file, among: roots)
                    rootByFile[file] = .some(found)
                    return found
                }()

                let fileKind: String? = {
                    if let known = kindByFile[file] { return known }
                    let kind = root?.fileKind(forFile: file)
                    kindByFile[file] = .some(kind)
                    return kind
                }()
                let observed: LineObservations = {
                    guard let json = observedColumn.string(row) else { return .none }
                    let kindKey = fileKind ?? ""
                    if let known = observedByKind[kindKey]?[json] { return known }
                    let decoded = Self.observedFields(json, fileKind: fileKind)
                        .map(LineObservations.init) ?? .none
                    observedByKind[kindKey, default: [:]][json] = decoded
                    return decoded
                }()

                let base = ParsedUsageEntry(
                    timestamp: timestamp,
                    model: modelName,
                    breakdown: TokenBreakdown(
                        inputTokens: input.int64(row),
                        outputTokens: output.int64(row),
                        cacheReadTokens: cacheRead.int64(row),
                        cacheCreation5mTokens: useLegacySum ? summed : explicit5m,
                        cacheCreation1hTokens: useLegacySum ? 0 : explicit1h),
                    storedCostUSD: cost.double(row),
                    dedupKey: dedupKey,
                    sessionId: sessionId.string(row),
                    // Through the root, so a root with a fixed project (Claude
                    // Desktop's agent mode) is counted as the line parser
                    // counts it.
                    projectPath: {
                        let rootKey = root?.root.path ?? "", cwdKey = rawCwd ?? "\u{0}"
                        if let known = projectByRootAndCwd[rootKey]?[cwdKey] { return known }
                        let path = root.map { $0.projectPath(forCwd: rawCwd, aliases: aliases) }
                            ?? rawCwd.map { ProjectPathCanonicalizer.canonicalize($0, aliases: aliases) }
                        projectByRootAndCwd[rootKey, default: [:]][cwdKey] = .some(path)
                        return path
                    }(),
                    originalProjectPath: rawCwd,
                    claudeCodeVersion: version.string(row),
                    rootPath: root?.root.path,
                    entrypoint: entrypoint.string(row),
                    isApiErrorMessage: apiError.bool(row),
                    isComplete: complete.bool(row),
                    speed: speed.string(row),
                    inferenceGeo: inferenceGeo.string(row),
                    thinkingTokens: thinking.optionalInt64(row).map(Int.init),
                    observed: observed)
                // The same per-iteration split the line parser makes, by the
                // same code, so the two ingest paths agree.
                for entry in JSONLLineParser.expand(base, iterationsJSON: iterations.string(row)) {
                    kept.offer(entry, from: file)
                }
            }
        }

        // Entries must reach the persister in time order: the rollups'
        // pending-sample lists and the session recomputer both assume
        // ascending arrival.
        var entries = kept.takeEntries()
        entries.sort { $0.timestamp < $1.timestamp }
        let rowsRead = Date()
        Log.write("ArchiveImporter", String(
            format: "marks %.1f s · query %.1f s · rows %.1f s (%d threads, %@ cap)",
            marked.timeIntervalSince(started), queried.timeIntervalSince(marked),
            rowsRead.timeIntervalSince(queried), Self.threads, Self.memoryLimit))

        // Once per full rebuild (an update that re-reads history), so rare.
        let importSeconds = Date().timeIntervalSince(started)
        Telemetry.span(Telemetry.Span.sequential(
            op: "history.bulk_import", name: "import", start: started,
            phases: [("marks", marked.timeIntervalSince(started)),
                     ("query", queried.timeIntervalSince(marked)),
                     ("rows", rowsRead.timeIntervalSince(queried))],
            attributes: ["entries": .int(entries.count), "files": .int(marks.count),
                         "threads": .int(Self.threads)]))
        return BulkImportResult(entries: entries,
                                fileMarks: marks,
                                seconds: importSeconds)
    }

    // MARK: - Transcript metadata (#275)

    /// A full scan's request for the bulk metadata pass, kept in the staging
    /// folder until the pass has archived everything: the projects folders
    /// to read, and how many passes have started on it. Written before a
    /// pass starts, so a pass a quit or a crash cuts short is counted, and
    /// the next launch retries it once (`maxMetadataPassAttempts`): its rows
    /// are idempotent, so a retry adds only what the cut-short pass didn't.
    struct MetadataPassRequest: Codable, Equatable {
        var directories: [String]
        var attempts: Int
    }

    static let metadataPassFile = "metadata-pass.json"
    /// A first pass and one retry. A pass that keeps failing (or keeps being
    /// cut short) is dropped, and logged, rather than costing every launch.
    static let maxMetadataPassAttempts = 2

    static func requestMetadataPass(directories: [String], in staging: URL) throws {
        try writeMetadataPass(MetadataPassRequest(directories: directories, attempts: 0), in: staging)
    }

    static func metadataPassRequest(in staging: URL) -> MetadataPassRequest? {
        guard let data = FileManager.default.contents(
            atPath: staging.appendingPathComponent(metadataPassFile).path) else { return nil }
        return try? JSONDecoder().decode(MetadataPassRequest.self, from: data)
    }

    static func writeMetadataPass(_ request: MetadataPassRequest, in staging: URL) throws {
        try FileManager.default.createDirectory(at: staging, withIntermediateDirectories: true)
        try JSONEncoder().encode(request).write(
            to: staging.appendingPathComponent(metadataPassFile), options: .atomic)
    }

    static func clearMetadataPass(in staging: URL) {
        try? FileManager.default.removeItem(at: staging.appendingPathComponent(metadataPassFile))
    }

    /// Stage the transcript metadata of every transcript under `roots` for
    /// the raw archive: the turn starts, tool uses and tool results as one
    /// parquet file in `staging` (`metadataSQL`, written whole under a
    /// temporary name, then renamed), and the agents, read from each
    /// subagent's `meta.json` by the line scanner's own reader, returned.
    ///
    /// On disk, not in memory: a large tree holds millions of these rows,
    /// which never need to be Swift values. Run by `ArchiveSync`'s metadata
    /// pass, after the full scan that asked for it, in a database of its own.
    static func stageMetadata(spill: URL, roots: [ClaudePathResolver.ResolvedRoot], into staging: URL,
                              threads: Int = metadataThreads) throws -> TranscriptMetadata {
        var db = try openDatabase(spillingTo: spill, threads: threads)
        defer { duckdb_close(&db) }
        var con: duckdb_connection?
        guard duckdb_connect(db, &con) == DuckDBSuccess else { throw ImportError.openFailed }
        defer { duckdb_disconnect(&con) }
        let directories = roots.map(\.projectsDirectory.path)
        // The transcripts as DuckDB's glob names them, which is how
        // `read_ndjson_objects` reports each line's file: each one's kind,
        // and hidden ones left out, as the line scanner's walk leaves them.
        var files: [String] = []
        for directory in directories {
            try forEachRow(con, "SELECT file FROM glob('\(quoted(directory + "/**/*.jsonl"))')") { file in
                files.append(file)
            }
        }
        try exec(con, "CREATE OR REPLACE TABLE transcript_file(fname VARCHAR, file_kind VARCHAR)")
        var appender: duckdb_appender?
        guard duckdb_appender_create(con, nil, "transcript_file", &appender) == DuckDBSuccess else {
            throw ImportError.queryFailed("appender_create transcript_file")
        }
        var selection = TranscriptMetadataSelection()
        var seen: Set<String> = []
        for file in files where seen.insert(file).inserted && !isHidden(file, under: directories) {
            let kind = ClaudePathResolver.ResolvedRoot.root(forFile: file, among: roots)?.fileKind(forFile: file)
            file.withCString { _ = duckdb_append_varchar(appender, $0) }
            if let kind { kind.withCString { _ = duckdb_append_varchar(appender, $0) } }
            else { duckdb_append_null(appender) }
            duckdb_appender_end_row(appender)
            if let agent = AgentMetaReader.row(forTranscript: file, fileKind: kind) { selection.offer(agent) }
        }
        let closed = duckdb_appender_close(appender) == DuckDBSuccess
        duckdb_appender_destroy(&appender)
        guard closed else { throw ImportError.queryFailed("appender_close transcript_file") }

        try FileManager.default.createDirectory(at: staging, withIntermediateDirectories: true)
        let name = "metadata-\(Int(Date().timeIntervalSince1970))-\(UUID().uuidString)"
        let partial = staging.appendingPathComponent(name + ".partial")
        let whole = staging.appendingPathComponent(name + ".parquet")
        do {
            try exec(con, "COPY (\(metadataSQL(projectsDirectories: directories))) "
                     + "TO '\(quoted(partial.path))' (FORMAT parquet)")
            try FileManager.default.moveItem(at: partial, to: whole)
        } catch {
            try? FileManager.default.removeItem(at: partial)
            throw error
        }
        return selection.metadata
    }

    /// The bulk importer's half of the transcript metadata, rule for rule
    /// with `TranscriptMetadataExtractor` (the line scanner's), in the staged
    /// shape `RawArchive.stagedMetadataColumns` names: one row per turn start,
    /// tool use and tool result, one per identity, the copy kept by
    /// `SelectableMetadataRow.isKept`'s rule (earliest, then the file, then
    /// every other value, NULL first).
    ///
    /// Which lines: those holding `"type":"user"`, and assistant lines
    /// holding `"type":"tool_use"`, as Claude Code writes them. The line
    /// scanner reads a line's structure instead, so a line spelling these
    /// with spaces or escapes could be read by it alone; no Claude Code line
    /// does, and the turn query draws the same line (`"assistant"`).
    ///
    /// Each field is read only as its JSON type (`text`, `bool`): a value of
    /// another type reads NULL, as the line scanner reads nil. Characters
    /// are `length()`, Unicode scalars, as the scanner counts them. Joined to
    /// `transcript_file` for each file's kind, which also leaves out hidden
    /// files.
    static func metadataSQL(projectsDirectories: [String]) -> String {
        let sources = projectsDirectories.map { "'\(quoted($0 + "/**/*.jsonl"))'" }.joined(separator: ", ")
        func text(_ e: String) -> String { "(CASE WHEN json_type(\(e)) = 'VARCHAR' THEN \(e)->>'$' END)" }
        func bool(_ e: String) -> String { "(CASE WHEN json_type(\(e)) = 'BOOLEAN' THEN CAST(\(e) AS BOOLEAN) END)" }
        // A content array's `text` blocks whose text is a string. Each lambda
        // names its own parameter: they nest.
        func textBlocks(_ e: String) -> String {
            "list_filter(json_extract(\(e), '$[*]'), lambda tb: json_extract_string(tb, '$.type') = 'text' "
                + "AND json_type(tb, '$.text') = 'VARCHAR')"
        }
        func textChars(_ e: String) -> String {
            "(CASE json_type(\(e)) WHEN 'VARCHAR' THEN length(\(e)->>'$') "
                + "WHEN 'ARRAY' THEN CAST(COALESCE(list_sum(list_transform(\(textBlocks(e)), "
                + "lambda tc: length(tc->>'$.text'))), 0) AS BIGINT) END)"
        }
        // A free-form label, capped at `TranscriptMetadataExtractor.maxLabelScalars`
        // characters (`substr` counts code points, as the line scanner counts scalars).
        func label(_ e: String) -> String { "substr(\(e), 1, \(TranscriptMetadataExtractor.maxLabelScalars))" }
        // The first `<tag>…</tag>` with no `<` inside, when it is a token.
        func tag(_ name: String) -> String {
            let found = "regexp_extract(t, '<\(name)>([^<]*)</\(name)>', 1)"
            return "(CASE WHEN is_notification AND regexp_full_match(\(found), '[A-Za-z0-9_-]{1,64}') "
                + "THEN \(found) END)"
        }
        // The characters of every string value in a JSON text, at any
        // depth, keys left out: each string token, with a `:` after it when
        // it is a key, read left to right (so a match never starts inside a
        // string), each escape one character. On DuckDB's own minified JSON,
        // where a value is never followed by `:`. Row by row: `json_tree` in
        // a correlated subquery made DuckDB hold every input at once (2 GB
        // more on 2.9 GB of transcripts).
        func stringValueChars(_ json: String) -> String {
            "CAST(COALESCE(list_sum(list_transform("
                + "regexp_extract_all(\(json), '\"(?:[^\"\\\\]|\\\\.)*\":?', 0), "
                + "lambda st: CASE WHEN suffix(st, ':') THEN 0 "
                + "ELSE length(regexp_replace(st[2:-2], '\\\\u[0-9a-fA-F]{4}|\\\\.', 'x', 'g')) END)), 0) AS BIGINT)"
        }
        let summary = "regexp_extract(t, '<summary>([^<]*)</summary>', 1)"
        let uuidShape = "[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}"
        let tieBreak = RawArchive.stagedMetadataColumns.dropFirst(4)
            .map { "\($0.name) ASC NULLS FIRST" }.joined(separator: ", ")
        let columns = RawArchive.stagedMetadataColumns.map(\.name).joined(separator: ", ")
        // A message's first text: the content as a string, or its first `text` block's.
        let firstText = "CASE json_type(content) WHEN 'VARCHAR' THEN content->>'$' "
            + "WHEN 'ARRAY' THEN (\(textBlocks("content")))[1]->>'$.text' END"
        // Each tool block as a small struct; a tool use keeps its `input`
        // for `json_tree` below, a tool result nothing of its content.
        let item = "STRUCT(key VARCHAR, name VARCHAR, caller_type VARCHAR, input JSON, result_chars BIGINT, is_error BOOLEAN)"
        func resultItem(_ id: String, _ isError: String, _ content: String) -> String {
            "{'key': \(text(id)), 'name': NULL, 'caller_type': NULL, 'input': NULL, "
                + "'result_chars': \(textChars(content)), 'is_error': \(bool(isError))}"
        }
        func useItem(_ id: String, _ name: String, _ caller: String, _ input: String) -> String {
            "{'key': \(text(id)), 'name': \(text(name)), 'caller_type': \(text(caller)), "
                + "'input': \(input), 'result_chars': NULL, 'is_error': NULL}"
        }
        // Memory decides the shape. A tool result's content is most of the
        // bytes read, written twice on its line, and every JSON function call
        // on it parses and copies it again: computed block by block from the
        // content array, the query needed 2.9 GB on 2.9 GB of transcripts and
        // ran out of its 1.5 GB cap within seconds (as it did with a UNION
        // over a shared CTE, which DuckDB materialized). So each line is
        // parsed once for every field, its first block's included, by fixed
        // paths in one call (each `json_extract` call parses the whole line
        // again, and DuckDB holds every parse of a 2,048-line chunk at once);
        // the content array is extracted only for a turn start (a prompt,
        // small) and for the rare line with more than one block. Then each line is a list of small structs (a turn start is
        // one NULL item), unnested; only small columns reach the ranking.
        return """
        WITH lines AS (
            SELECT json AS j, filename AS fname FROM read_ndjson_objects([\(sources)],
                ignore_errors = true, maximum_object_size = 67108864, filename = true)
            WHERE contains(json, '"type":"user"')
               OR (contains(json, '"assistant"') AND contains(json, '"type":"tool_use"'))
        ),
        parsed AS (
            SELECT j, f.fname, f.file_kind,
                   json_extract(j, ['$.type', '$.timestamp', '$.uuid', '$.sessionId', '$.agentId',
                                    '$.entrypoint', '$.origin.kind', '$.promptSource', '$.turnOrigin',
                                    '$.scheduledTaskId', '$.wakeupSource', '$.isSidechain', '$.isMeta',
                                    '$.isCompactSummary', '$.message.id', '$.requestId',
                                    '$.message.content[0].type', '$.message.content[0].tool_use_id',
                                    '$.message.content[0].is_error', '$.message.content[0].content',
                                    '$.message.content[0].id', '$.message.content[0].name',
                                    '$.message.content[0].caller.type', '$.message.content[0].input',
                                    '$.message.content[1]']) AS x
            FROM lines JOIN transcript_file f ON f.fname = lines.fname
        ),
        typed AS (
            SELECT *,
                   -- At most one block, typed: its fields are x[17…24].
                   x[25] IS NULL AND x[17] IS NOT NULL AS single,
                   COALESCE(type = 'user' AND CASE WHEN x[25] IS NULL THEN x[17]->>'$' = 'tool_result'
                       ELSE list_contains(json_extract_string(j, '$.message.content[*].type'), 'tool_result') END,
                       false) AS has_result
            FROM (SELECT *, x[1]->>'$' AS type, epoch_us(TRY_CAST(x[2]->>'$' AS TIMESTAMPTZ)) AS ts_us FROM parsed)
            WHERE ts_us IS NOT NULL AND type IN ('user', 'assistant')
        ),
        reduced AS (
            SELECT * EXCLUDE (j, x, content),
                   CASE WHEN type = 'assistant' THEN 'tool_use' WHEN has_result THEN 'tool_result'
                        ELSE 'turn_start' END AS kind,
                   \(text("x[3]")) AS uuid, \(text("x[4]")) AS session_id, \(text("x[5]")) AS agent_id,
                   \(text("x[6]")) AS entrypoint, \(text("x[7]")) AS origin_kind,
                   \(text("x[8]")) AS prompt_source, \(text("x[9]")) AS turn_origin,
                   \(text("x[10]")) AS scheduled_task_id, \(text("x[11]")) AS wakeup_source,
                   \(bool("x[12]")) AS is_sidechain, \(bool("x[13]")) AS is_meta,
                   \(bool("x[14]")) AS is_compact_summary,
                   CASE WHEN \(text("x[15]")) IS NOT NULL AND \(text("x[16]")) IS NOT NULL
                        THEN \(text("x[15]")) || ':' || \(text("x[16]")) END AS line_turn_key,
                   CASE WHEN type = 'user' AND NOT has_result THEN \(textChars("content")) END AS text_chars,
                   CASE WHEN type = 'user' AND NOT has_result THEN \(firstText) END AS t,
                   CASE WHEN type = 'user' AND NOT has_result THEN [NULL::\(item)]
                        WHEN single AND has_result THEN [\(resultItem("x[18]", "x[19]", "x[20]"))]
                        WHEN single THEN CASE WHEN x[17]->>'$' = 'tool_use'
                                              THEN [\(useItem("x[21]", "x[22]", "x[23]", "x[24]"))]
                                              ELSE []::\(item)[] END
                        WHEN type = 'user' THEN list_transform(list_filter(json_extract(content, '$[*]'),
                            lambda fb: json_extract_string(fb, '$.type') = 'tool_result'),
                            lambda rb: \(resultItem("rb->'$.tool_use_id'", "rb->'$.is_error'", "rb->'$.content'")))
                        WHEN json_type(content) = 'ARRAY' THEN list_transform(list_filter(json_extract(content, '$[*]'),
                            lambda fb: json_extract_string(fb, '$.type') = 'tool_use'),
                            lambda ub: \(useItem("ub->'$.id'", "ub->'$.name'", "ub->'$.caller.type'", "ub->'$.input'")))
                        ELSE []::\(item)[] END AS items
            FROM (SELECT *, CASE WHEN (type = 'user' AND NOT has_result) OR NOT single
                                 THEN json_extract(j, '$.message.content') END AS content
                  FROM typed)
            WHERE type <> 'user' OR has_result OR regexp_full_match(\(text("x[3]")), '\(uuidShape)')
        ),
        noted AS (
            SELECT * EXCLUDE (t),
                   CASE WHEN is_notification THEN
                       CASE WHEN contains(t, '<event>') THEN 'monitor'
                            WHEN starts_with(\(summary), 'Background command') THEN 'background_command'
                            WHEN starts_with(\(summary), 'Agent ') THEN 'agent_finished'
                            ELSE 'other' END
                   END AS notification_kind,
                   \(tag("status")) AS notification_status,
                   \(tag("task-id")) AS notification_task_id,
                   \(tag("tool-use-id")) AS notification_tool_use_id
            FROM (SELECT *, COALESCE(starts_with(t, '<task-notification>'), false) AS is_notification FROM reduced)
        ),
        unnested AS (
            SELECT * EXCLUDE (items, is_notification), unnest(items) AS item FROM noted
        ),
        all_rows AS (
            SELECT kind, ts_us, fname,
                   CASE WHEN kind = 'turn_start' THEN lower(uuid) ELSE item.key END AS key,
                   session_id, file_kind, is_sidechain, agent_id,
                   CASE WHEN kind = 'turn_start' THEN \(label("entrypoint")) END AS entrypoint,
                   CASE WHEN kind = 'turn_start' THEN \(label("origin_kind")) END AS origin_kind,
                   CASE WHEN kind = 'turn_start' THEN \(label("prompt_source")) END AS prompt_source,
                   CASE WHEN kind = 'turn_start' THEN \(label("turn_origin")) END AS turn_origin,
                   CASE WHEN kind = 'turn_start' THEN \(label("scheduled_task_id")) END AS scheduled_task_id,
                   CASE WHEN kind = 'turn_start' THEN \(label("wakeup_source")) END AS wakeup_source,
                   CASE WHEN kind = 'turn_start' THEN is_meta END AS is_meta,
                   CASE WHEN kind = 'turn_start' THEN is_compact_summary END AS is_compact_summary,
                   notification_kind, notification_status, notification_task_id, notification_tool_use_id,
                   text_chars,
                   CASE WHEN kind = 'tool_use' THEN line_turn_key END AS turn_key,
                   \(label("item.name")) AS name,
                   CASE WHEN starts_with(item.name, 'mcp__') AND strpos(substr(item.name, 6), '__') > 1
                        THEN \(label("substr(item.name, 6, strpos(substr(item.name, 6), '__') - 1)")) END AS mcp_server,
                   \(label("item.caller_type")) AS caller_type,
                   CASE WHEN kind = 'tool_use' AND item.input IS NOT NULL
                        THEN \(stringValueChars("CAST(item.input AS VARCHAR)")) END AS input_chars,
                   item.result_chars AS result_chars,
                   item.is_error AS is_error
            FROM unnested
        )
        SELECT \(columns) FROM (SELECT *, 0::BIGINT AS ord FROM all_rows WHERE key IS NOT NULL)
        QUALIFY row_number() OVER (PARTITION BY kind, key
                                   ORDER BY ts_us, fname, \(tieBreak)) = 1
        """
    }

    /// Whether `file` sits under a hidden name below its root, as the turn
    /// query decides it (`extractionSQL`): the path below the first root it
    /// starts with, else the whole path, holds `/.`.
    static func isHidden(_ file: String, under directories: [String]) -> Bool {
        var relative = file
        for directory in directories where file.hasPrefix(directory + "/") {
            relative = "/" + file.dropFirst(directory.count + 1)
            break
        }
        return relative.contains("/.")
    }

    private static func quoted(_ s: String) -> String { s.replacingOccurrences(of: "'", with: "''") }

    private static func exec(_ con: duckdb_connection?, _ sql: String) throws {
        var result = duckdb_result()
        let ok = sql.withCString { duckdb_query(con, $0, &result) } == DuckDBSuccess
        defer { duckdb_destroy_result(&result) }
        guard ok else {
            throw ImportError.queryFailed(duckdb_result_error(&result).map { String(cString: $0) } ?? "unknown")
        }
    }

    /// The first column of every row of `sql`, as text.
    private static func forEachRow(_ con: duckdb_connection?, _ sql: String, _ body: (String) -> Void) throws {
        var result = duckdb_result()
        let ok = sql.withCString { duckdb_query(con, $0, &result) } == DuckDBSuccess
        defer { duckdb_destroy_result(&result) }
        guard ok else {
            throw ImportError.queryFailed(duckdb_result_error(&result).map { String(cString: $0) } ?? "unknown")
        }
        let chunks = duckdb_result_chunk_count(result)
        for index in 0..<chunks {
            guard let chunk = duckdb_result_get_chunk(result, index) else { continue }
            defer { var c: duckdb_data_chunk? = chunk; duckdb_destroy_data_chunk(&c) }
            let column = Column(chunk, 0)
            for row in 0..<Int(duckdb_data_chunk_get_size(chunk)) {
                if let value = column.string(row) { body(value) }
            }
        }
    }

    /// Where the live scanner should resume each transcript, so the caller
    /// can seed its cursors. Without this the next scan re-reads all 1.8 GB
    /// and the import saves nothing.
    ///
    /// The offset is the end of the last complete line, not the size: the
    /// scanner's own cursors only ever advance by whole lines, and a mark in
    /// the middle of a line still being written would have it resume
    /// mid-line and drop the rest of that line as garbage.
    static func fileMarks(roots: [URL]) -> [String: BulkImportResult.FileMark] {
        var marks: [String: BulkImportResult.FileMark] = [:]
        let fm = FileManager.default
        for root in roots {
            guard let walker = fm.enumerator(
                at: root, includingPropertiesForKeys: [.fileSizeKey, .contentModificationDateKey],
                options: [.skipsHiddenFiles]) else { continue }
            for case let url as URL in walker where url.pathExtension == "jsonl" {
                guard let values = try? url.resourceValues(
                    forKeys: [.fileSizeKey, .contentModificationDateKey]),
                      let size = values.fileSize,
                      let mtime = values.contentModificationDate else { continue }
                marks[url.path] = BulkImportResult.FileMark(
                    size: endOfLastLine(url, size: Int64(size)), mtime: mtime)
            }
        }
        return marks
    }

    /// The offset just past the last `\n` in the first `size` bytes of the
    /// file, or `size` if it can't be read. One small read per file: almost
    /// every transcript ends in a newline.
    static func endOfLastLine(_ url: URL, size: Int64) -> Int64 {
        guard size > 0, let handle = try? FileHandle(forReadingFrom: url) else { return size }
        defer { try? handle.close() }
        var end = size
        var step: Int64 = 4 * 1024   // almost always enough; widens for a long line
        while end > 0 {
            let start = max(0, end - step)
            step = 64 * 1024
            guard (try? handle.seek(toOffset: UInt64(start))) != nil,
                  let chunk = try? handle.read(upToCount: Int(end - start)),
                  chunk.count == Int(end - start) else { return size }
            if let newline = chunk.lastIndex(of: 0x0A) {
                return start + Int64(chunk.distance(from: chunk.startIndex, to: newline)) + 1
            }
            end = start
        }
        return 0
    }

    /// One column of a DuckDB result chunk, with the validity mask applied.
    ///
    /// DuckDB hands back a raw pointer per column plus a bitmask of which rows
    /// are non-NULL; reading the data without consulting the mask yields
    /// garbage for NULL rows rather than an error, which is exactly the sort
    /// of silent wrongness this whole exercise is trying to avoid.
    private struct Column {
        private let data: UnsafeMutableRawPointer?
        private let validity: UnsafeMutablePointer<UInt64>?

        init(_ chunk: duckdb_data_chunk, _ index: Int) {
            let vector = duckdb_data_chunk_get_vector(chunk, UInt64(index))
            self.data = duckdb_vector_get_data(vector)
            self.validity = duckdb_vector_get_validity(vector)
        }

        private func isValid(_ row: Int) -> Bool {
            guard let validity else { return true }   // no mask ⇒ no NULLs
            return duckdb_validity_row_is_valid(validity, UInt64(row))
        }

        func int64(_ row: Int) -> Int64 {
            guard isValid(row), let data else { return 0 }
            return data.assumingMemoryBound(to: Int64.self)[row]
        }

        /// Nil for SQL NULL, unlike `int64`, which reads NULL as 0: for a
        /// field where "not reported" and "reported as 0" differ.
        func optionalInt64(_ row: Int) -> Int64? {
            guard isValid(row), let data else { return nil }
            return data.assumingMemoryBound(to: Int64.self)[row]
        }

        func double(_ row: Int) -> Double? {
            guard isValid(row), let data else { return nil }
            return data.assumingMemoryBound(to: Double.self)[row]
        }

        func bool(_ row: Int) -> Bool {
            guard isValid(row), let data else { return false }
            return data.assumingMemoryBound(to: Bool.self)[row]
        }

        /// DuckDB stores short strings inline in the 16-byte struct and longer
        /// ones behind a pointer; both carry an explicit length and neither is
        /// NUL-terminated, so the length has to be honoured.
        func string(_ row: Int) -> String? {
            guard isValid(row), let data else { return nil }
            var value = data.assumingMemoryBound(to: duckdb_string_t.self)[row]
            let length = Int(duckdb_string_t_length(value))
            guard length > 0 else { return "" }
            if duckdb_string_is_inlined(value) {
                return withUnsafeBytes(of: &value.value.inlined.inlined) { raw in
                    String(decoding: raw.prefix(length), as: UTF8.self)
                }
            }
            guard let pointer = duckdb_string_t_data(&value) else { return nil }
            return String(decoding: UnsafeRawBufferPointer(start: pointer, count: length),
                          as: UTF8.self)
        }
    }
}
