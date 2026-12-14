import Foundation
import SQLite3
import SwiftData

/// Reads every `TokenSample` as a `SampleSnapshot.Row` straight from SQLite,
/// bypassing SwiftData (#335).
///
/// **Why.** A rebuild's snapshot is the whole sample table. Through SwiftData
/// that is object materialisation for every row (~20 s for 744k rows, and
/// the 1.4–1.6 GB footprint floor #335 measured), and every page is a fetch on
/// the container's own coordinator — a coordinator the main thread's
/// `@Query`s wait their turn on. This is a read-only connection of its own, so
/// it costs neither, the same way `RawLimitReader` reads the limit tables.
///
/// **Order.** `Z_PK` is the row id, which is the order an unsorted SwiftData
/// fetch returns (a full table scan). The rollups sum costs in snapshot order,
/// so a different order would move totals in the last bits.
/// `RawSampleReaderParityTests` holds the two readers to the same rows in the
/// same order.
///
/// **Safety.** Any failure — the file, a renamed column, a NULL where the model
/// has none — and the caller walks the store through SwiftData instead: slow
/// again, never wrong.
enum RawSampleReader {

    /// The container's store file, or nil for an in-memory store (tests, the
    /// screenshot harness), which only SwiftData can read.
    static func storeURL(of container: ModelContainer) -> URL? {
        guard let config = container.configurations.first, !config.isStoredInMemoryOnly,
              config.url.isFileURL, config.url.path != "/dev/null" else { return nil }
        return config.url
    }

    /// Every sample, in table order; nil if anything in the file surprised it.
    static func rows(storeURL: URL) -> [SampleSnapshot.Row]? {
        var out: [SampleSnapshot.Row] = []
        let complete = forEach(storeURL: storeURL, reserve: { out.reserveCapacity($0) }) { out.append($0) }
        return complete ? out : nil
    }

    /// Hand every sample to `body`, in table order, without keeping them.
    /// Returns false if the read stopped early: `body` has then seen some of
    /// the rows, never a wrong one.
    @discardableResult
    static func forEach(storeURL: URL, reserve: (Int) -> Void = { _ in },
                        _ body: (SampleSnapshot.Row) -> Void) -> Bool {
        var db: OpaquePointer?
        guard sqlite3_open_v2(storeURL.path, &db, SQLITE_OPEN_READONLY, nil) == SQLITE_OK,
              let db
        else {
            if db != nil { sqlite3_close(db) }
            return false
        }
        defer { sqlite3_close(db) }
        // A WAL reader is rarely refused, but a refusal here costs the whole
        // SwiftData walk, so give a moment's contention a second to clear.
        sqlite3_busy_timeout(db, 1_000)

        var stmt: OpaquePointer?
        guard sqlite3_prepare_v2(db, "SELECT \(rowColumns) FROM ZTOKENSAMPLE ORDER BY Z_PK", -1,
                                 &stmt, nil) == SQLITE_OK, let stmt else { return false }
        defer { sqlite3_finalize(stmt) }

        var count: OpaquePointer?
        var expected = 0
        if sqlite3_prepare_v2(db, "SELECT COUNT(*) FROM ZTOKENSAMPLE", -1, &count, nil) == SQLITE_OK,
           let count {
            if sqlite3_step(count) == SQLITE_ROW { expected = Int(sqlite3_column_int64(count, 0)) }
            sqlite3_finalize(count)
        }

        var decoder = RowDecoder()
        reserve(expected)
        while true {
            let step = sqlite3_step(stmt)
            if step == SQLITE_DONE { return true }
            guard step == SQLITE_ROW, let row = decoder.row(stmt) else { return false }
            body(row)
        }
    }

    /// The columns `RowDecoder` reads, in its order.
    private static let rowColumns = """
        ZDATE, ZMODEL, ZPROJECTPATH, ZSESSIONID, ZSAMPLEDAT, ZLOCALHOUR, ZCCVERSION,
        ZINPUTTOKENS, ZOUTPUTTOKENS, ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS,
        ZCACHECREATION1HTOKENS, ZSOURCECOSTUSD, ZACCOUNTID, ZSPEED, ZINFERENCEGEO
        """

    /// One `SampleSnapshot.Row` from a statement selecting `rowColumns`.
    private struct RowDecoder {
        // One column cache each: consecutive rows mostly repeat their date,
        // model, project, session and account, so most rows build no string.
        private var columns = (0..<7).map { _ in TextColumn() }
        private var strings = StringInterner()

        /// Nil for a row the model could not have written (a NULL where it
        /// has none).
        mutating func row(_ stmt: OpaquePointer) -> SampleSnapshot.Row? {
            guard let date = columns[0].read(stmt, 0, &strings),
                  let model = columns[1].read(stmt, 1, &strings),
                  sqlite3_column_type(stmt, 4) != SQLITE_NULL
            else { return nil }
            let sampledAt = Date(timeIntervalSinceReferenceDate: sqlite3_column_double(stmt, 4))
            let storedHour = Int(sqlite3_column_int64(stmt, 5))
            return SampleSnapshot.Row(
                date: date,
                model: model,
                projectPath: columns[2].read(stmt, 2, &strings),
                sessionId: columns[3].read(stmt, 3, &strings),
                sampledAt: sampledAt,
                localHour: storedHour >= 0
                    ? storedHour
                    : Calendar.current.component(.hour, from: sampledAt),
                ccVersion: columns[4].read(stmt, 6, &strings),
                breakdown: TokenBreakdown(
                    inputTokens: sqlite3_column_int64(stmt, 7),
                    outputTokens: sqlite3_column_int64(stmt, 8),
                    cacheReadTokens: sqlite3_column_int64(stmt, 9),
                    cacheCreation5mTokens: sqlite3_column_int64(stmt, 10),
                    cacheCreation1hTokens: sqlite3_column_int64(stmt, 11)),
                sourceCostUSD: sqlite3_column_type(stmt, 12) == SQLITE_NULL
                    ? nil : sqlite3_column_double(stmt, 12),
                accountId: columns[5].read(stmt, 13, &strings),
                speed: columns[6].read(stmt, 14, &strings),
                inferenceGeo: text(stmt, 15))
        }
    }

    /// The samples of one `(projectPath, date)` bucket, for its rebuild
    /// (#653): the columns a rollup reads and nothing else, in row-id order,
    /// on a read-only connection held for one recompute.
    ///
    /// **Why.** The SwiftData fetch it replaces (`date == d && projectPath ==
    /// p`) was always planned on the project-path index: every sample the
    /// project ever had, read to keep one day's. A project's history only
    /// grows (Pacer never deletes raw data), so the rebuild did too: 76,447
    /// rows read for 378 on a 1.55M-row store, and 2.1 s for one verification
    /// rebuild on a loaded Mac. The date index has the opposite weakness: on a
    /// busy day it holds tens of thousands of rows, most of other projects.
    /// So the read counts which of the two holds fewer of the rows it would
    /// visit, capped at the smaller count so counting never costs more than
    /// reading, and plans on that one (a `+` in front of the other column
    /// keeps SQLite off its index). On that store's busiest day, the
    /// fetch's worst project-day took 1,139 ms and the date index alone
    /// 137 ms, but a small project took 9 ms fetched against 13 ms through
    /// the date index.
    ///
    /// **Order.** Row id, as the fetch returned a named project's rows (the
    /// project-path index holds a path's rows in row-id order) and as the bulk
    /// path's snapshot sums them, so a bucket's cost comes out to the same
    /// bits either way.
    ///
    /// **What it cannot see.** Only what the store has committed. The caller
    /// adds the scan context's unsaved inserts and falls back to the fetch
    /// when that context holds an unsaved change to a stored sample.
    final class BucketReader {
        private let db: OpaquePointer
        /// Prepared once a recompute, reused for each bucket.
        private var statements: [Query: OpaquePointer] = [:]
        /// Rows per day, counted once a recompute.
        private var dayRows: [String: Int64] = [:]
        /// Why the last `projectDay` gave nil, for the caller's log line.
        private(set) var failure: ReadFailure?

        enum Query: CaseIterable {
            /// A named project's day, through the date index.
            case byDate
            /// A named project's day, through the project-path index.
            case byProject
            /// The samples with no project, through the date index.
            case noProject
            case countDay
            /// A project's rows, up to `?2`.
            case countProjectUpTo

            var sql: String {
                switch self {
                case .byDate:
                    "SELECT \(rowColumns) FROM ZTOKENSAMPLE WHERE ZDATE = ?1 AND +ZPROJECTPATH = ?2 ORDER BY Z_PK"
                case .byProject:
                    "SELECT \(rowColumns) FROM ZTOKENSAMPLE WHERE +ZDATE = ?1 AND ZPROJECTPATH = ?2 ORDER BY Z_PK"
                case .noProject:
                    "SELECT \(rowColumns) FROM ZTOKENSAMPLE WHERE ZDATE = ?1 AND +ZPROJECTPATH IS NULL ORDER BY Z_PK"
                case .countDay:
                    "SELECT COUNT(*) FROM ZTOKENSAMPLE WHERE ZDATE = ?1"
                case .countProjectUpTo:
                    "SELECT COUNT(*) FROM (SELECT 1 FROM ZTOKENSAMPLE WHERE ZPROJECTPATH = ?1 LIMIT ?2)"
                }
            }
        }

        init?(storeURL: URL) {
            var db: OpaquePointer?
            guard sqlite3_open_v2(storeURL.path, &db, SQLITE_OPEN_READONLY, nil) == SQLITE_OK,
                  let db
            else {
                if db != nil { sqlite3_close(db) }
                return nil
            }
            // As `forEach`: a moment's contention is worth a second, the
            // fallback costs the fetch.
            sqlite3_busy_timeout(db, 1_000)
            self.db = db
        }

        deinit {
            for stmt in statements.values { sqlite3_finalize(stmt) }
            sqlite3_close(db)
        }

        /// The bucket's committed samples; nil if anything surprised it.
        /// A nil `projectPath` is the samples that have none, as
        /// `ProjectDailyAggregate.unknownProjectPath` collects them.
        func projectDay(date: String, projectPath: String?) -> [SampleSnapshot.Row]? {
            // An explicit if/else, not `projectPath.map { query(…) } ?? .noProject`:
            // Xcode 26 (CI's macos-15/26 runners) neither infers `.noProject`
            // through `??` nor resolves `query(…)` past a local named `query`.
            let chosen: Query
            if let projectPath {
                chosen = self.query(date: date, projectPath: projectPath)
            } else {
                chosen = .noProject
            }
            guard let stmt = statement(chosen) else { return fail(.prepare, code: sqlite3_errcode(db)) }
            guard bind(stmt, date, projectPath) else { return fail(.bind, code: sqlite3_errcode(db)) }
            defer { reset(stmt) }
            var decoder = RowDecoder()
            var out: [SampleSnapshot.Row] = []
            while true {
                let step = sqlite3_step(stmt)
                if step == SQLITE_DONE { return out }
                guard step == SQLITE_ROW else { return fail(.step, code: step) }
                guard let row = decoder.row(stmt) else { return fail(.decode, code: nil) }
                out.append(row)
            }
        }

        /// Note why, and give the caller its nil.
        private func fail(_ stage: ReadFailure.Stage, code: Int32?) -> [SampleSnapshot.Row]? {
            failure = ReadFailure(stage: stage, code: code)
            return nil
        }

        /// Which index a named project's day is read through: the project's,
        /// when it holds fewer rows than the day's. Any surprise counting
        /// reads by date, which is bounded by the day.
        func query(date: String, projectPath: String) -> Query {
            guard let day = dayCount(date), let stmt = statement(.countProjectUpTo) else { return .byDate }
            defer { reset(stmt) }
            guard bind(stmt, projectPath, nil), sqlite3_bind_int64(stmt, 2, day) == SQLITE_OK,
                  sqlite3_step(stmt) == SQLITE_ROW else { return .byDate }
            return sqlite3_column_int64(stmt, 0) < day ? .byProject : .byDate
        }

        /// A query's plan, for the tests that hold each to its index.
        func plan(_ query: Query) -> String? {
            var stmt: OpaquePointer?
            guard sqlite3_prepare_v2(db, "EXPLAIN QUERY PLAN " + query.sql, -1, &stmt, nil) == SQLITE_OK,
                  let stmt else { return nil }
            defer { sqlite3_finalize(stmt) }
            var lines: [String] = []
            while sqlite3_step(stmt) == SQLITE_ROW {
                if let detail = sqlite3_column_text(stmt, 3) { lines.append(String(cString: detail)) }
            }
            return lines.joined(separator: "\n")
        }

        private func dayCount(_ date: String) -> Int64? {
            if let known = dayRows[date] { return known }
            guard let stmt = statement(.countDay) else { return nil }
            defer { reset(stmt) }
            guard bind(stmt, date, nil), sqlite3_step(stmt) == SQLITE_ROW else { return nil }
            let n = sqlite3_column_int64(stmt, 0)
            dayRows[date] = n
            return n
        }

        private func statement(_ query: Query) -> OpaquePointer? {
            if let ready = statements[query] { return ready }
            var stmt: OpaquePointer?
            guard sqlite3_prepare_v2(db, query.sql, -1, &stmt, nil) == SQLITE_OK, let stmt else { return nil }
            statements[query] = stmt
            return stmt
        }

        /// Text into `?1` and, when given, `?2`.
        private func bind(_ stmt: OpaquePointer, _ first: String, _ second: String?) -> Bool {
            // SQLITE_TRANSIENT: SQLite copies the bytes.
            let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
            guard sqlite3_bind_text(stmt, 1, first, -1, transient) == SQLITE_OK else { return false }
            if let second, sqlite3_bind_text(stmt, 2, second, -1, transient) != SQLITE_OK { return false }
            return true
        }

        private func reset(_ stmt: OpaquePointer) {
            sqlite3_reset(stmt)
            sqlite3_clear_bindings(stmt)
        }
    }

    /// Why a raw read gave up, so the fetch it falls back to is not silent.
    struct ReadFailure: Equatable, Sendable, CustomStringConvertible {
        enum Stage: String, Sendable {
            /// The store file would not open read-only.
            case open
            /// A query would not prepare: a renamed table or column.
            case prepare
            case bind
            /// SQLite stopped mid-read (busy past the timeout, I/O, corrupt).
            case step
            /// A row the model could not have written (a NULL where it has none).
            case decode
        }
        let stage: Stage
        /// SQLite's result code, where it gave one.
        let code: Int32?

        var description: String { code.map { "\(stage.rawValue) (SQLite \($0))" } ?? stage.rawValue }
    }

    /// What a dedup rebuild needs of one sample.
    struct DedupRow: Equatable {
        var dedupKey: String?
        var date: String
        var model: String
        var projectPath: String?
        var sessionId: String?
        var sampledAt: Date
        var outputTokens: Int64
        var localHour: Int
    }

    /// Hand every sample's dedup columns to `body`, in table order. Returns
    /// false if the read stopped early: `body` has then seen some of the rows,
    /// never a wrong one.
    ///
    /// One pass over the table. `ModelWalk` used to page with `fetchOffset`,
    /// stepping over every earlier row again for each page: on a Mac whose
    /// file cache was gone (swap full, load 100+), a 1.4 GB store read 11 GB in
    /// 44 minutes of a dedup rebuild, with transcript ingestion waiting behind
    /// it. It pages by row id now (#394), but each page is still a SwiftData
    /// fetch materialising model objects, which this skips.
    @discardableResult
    static func forEachDedupRow(storeURL: URL, _ body: (DedupRow) -> Void) -> Bool {
        var db: OpaquePointer?
        guard sqlite3_open_v2(storeURL.path, &db, SQLITE_OPEN_READONLY, nil) == SQLITE_OK,
              let db
        else {
            if db != nil { sqlite3_close(db) }
            return false
        }
        defer { sqlite3_close(db) }
        sqlite3_busy_timeout(db, 1_000)

        let sql = """
            SELECT ZDEDUPKEY, ZDATE, ZMODEL, ZPROJECTPATH, ZSESSIONID, ZSAMPLEDAT, ZOUTPUTTOKENS, ZLOCALHOUR
            FROM ZTOKENSAMPLE ORDER BY Z_PK
            """
        var stmt: OpaquePointer?
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK, let stmt else { return false }
        defer { sqlite3_finalize(stmt) }

        // The key is different on every row, so it gets no column cache.
        var columns = (0..<4).map { _ in TextColumn() }
        var strings = StringInterner()
        while true {
            let step = sqlite3_step(stmt)
            if step == SQLITE_DONE { return true }
            guard step == SQLITE_ROW,
                  let date = columns[0].read(stmt, 1, &strings),
                  let model = columns[1].read(stmt, 2, &strings),
                  sqlite3_column_type(stmt, 5) != SQLITE_NULL
            else { return false }
            let sampledAt = Date(timeIntervalSinceReferenceDate: sqlite3_column_double(stmt, 5))
            let storedHour = Int(sqlite3_column_int64(stmt, 7))
            body(DedupRow(
                dedupKey: text(stmt, 0),
                date: date,
                model: model,
                projectPath: columns[2].read(stmt, 3, &strings),
                sessionId: columns[3].read(stmt, 4, &strings),
                sampledAt: sampledAt,
                outputTokens: sqlite3_column_int64(stmt, 6),
                localHour: storedHour >= 0
                    ? storedHour
                    : Calendar.current.component(.hour, from: sampledAt)))
        }
    }

    private static func text(_ stmt: OpaquePointer, _ index: Int32) -> String? {
        guard let c = sqlite3_column_text(stmt, index) else { return nil }
        return String(cString: c)
    }

    /// The previous row's value of one text column, kept with its bytes so the
    /// next row can reuse it after a `memcmp` instead of building a string.
    private struct TextColumn {
        private var bytes: [UInt8] = []
        private var value: String?
        private var isNull = true

        mutating func read(_ stmt: OpaquePointer, _ index: Int32,
                           _ strings: inout StringInterner) -> String? {
            guard let c = sqlite3_column_text(stmt, index) else {
                isNull = true
                value = nil
                return nil
            }
            let n = Int(sqlite3_column_bytes(stmt, index))
            if !isNull, n == bytes.count,
               bytes.withUnsafeBytes({ memcmp($0.baseAddress, c, n) == 0 }) {
                return value
            }
            let buffer = UnsafeBufferPointer(start: c, count: n)
            let s = strings(String(decoding: buffer, as: UTF8.self))
            bytes = Array(buffer)
            value = s
            isNull = false
            return s
        }
    }
}
