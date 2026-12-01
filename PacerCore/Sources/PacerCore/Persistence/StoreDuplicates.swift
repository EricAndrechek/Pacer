import Foundation
import SQLite3
import SwiftData

/// The store's duplicate turns, counted the way `SamplePersister.repairDuplicateSamples`
/// would collapse them (#487).
///
/// **Why.** The archive's hourly check compares the archive, which holds one
/// copy of each turn, with the store's hourly rollup, which counts every row.
/// A dedup key the store holds on two rows therefore read as an archive gap,
/// every hour, and each failure set off a full reconcile (69–323 s on a real
/// 1.2M-row store) that cannot remove a store row. Taking `Excess` off the
/// rollup's side counts each turn once, as the copy the repair keeps, so the
/// check reports a duplicate as one and asks for the repair, which can fix it.
///
/// **Which copy is kept** is the repair's: the most output, then the earliest
/// `sampledAt`, then the lowest row id. That is `ParsedUsageEntry.isKept` as
/// far as a stored row can show it: rows carry no completeness flag (no key's
/// finished copy had less than its largest output, see `isComplete`) and no
/// file path, so the row id breaks the last tie.
public enum StoreDuplicates {

    /// The rows the repair would remove, dated before a day, and their tokens.
    public struct Excess: Equatable, Sendable {
        public var rows: Int64 = 0
        public var input: Int64 = 0
        public var output: Int64 = 0
        public var cacheRead: Int64 = 0
        public var cc5m: Int64 = 0
        public var cc1h: Int64 = 0

        public init(rows: Int64 = 0, input: Int64 = 0, output: Int64 = 0,
                    cacheRead: Int64 = 0, cc5m: Int64 = 0, cc1h: Int64 = 0) {
            self.rows = rows
            self.input = input
            self.output = output
            self.cacheRead = cacheRead
            self.cc5m = cc5m
            self.cc1h = cc1h
        }
    }

    /// Every dedup key's extra rows dated before `beforeDate` (`YYYY-MM-DD`),
    /// or nil when the store could not be read.
    ///
    /// A file store is asked in one SQL statement on a read-only connection of
    /// its own, like `RawSampleReader`: the duplicated keys come from the
    /// `dedupKey` index alone, and only their rows are read. An in-memory store
    /// (tests) is walked. A file that can't be read gives nil, never a walk:
    /// the caller runs hourly, and a whole-table walk is seconds a time.
    public static func excess(in container: ModelContainer, beforeDate: String) -> Excess? {
        if let url = RawSampleReader.storeURL(of: container) {
            return excess(storeURL: url, beforeDate: beforeDate)
        }
        return try? walkedExcess(in: container, beforeDate: beforeDate)
    }

    static func excess(storeURL: URL, beforeDate: String) -> Excess? {
        var db: OpaquePointer?
        guard sqlite3_open_v2(storeURL.path, &db, SQLITE_OPEN_READONLY, nil) == SQLITE_OK,
              let db
        else {
            if db != nil { sqlite3_close(db) }
            return nil
        }
        defer { sqlite3_close(db) }
        sqlite3_busy_timeout(db, 1_000)

        // The inner GROUP BY reads only the dedupKey index (it covers the
        // column), and on a healthy store finds nothing, so the window
        // function ranks no rows at all.
        let sql = """
            SELECT COUNT(*),
                   COALESCE(SUM(ZINPUTTOKENS), 0), COALESCE(SUM(ZOUTPUTTOKENS), 0),
                   COALESCE(SUM(ZCACHEREADTOKENS), 0), COALESCE(SUM(ZCACHECREATION5MTOKENS), 0),
                   COALESCE(SUM(ZCACHECREATION1HTOKENS), 0)
            FROM (
                SELECT ZDATE, ZINPUTTOKENS, ZOUTPUTTOKENS, ZCACHEREADTOKENS,
                       ZCACHECREATION5MTOKENS, ZCACHECREATION1HTOKENS,
                       ROW_NUMBER() OVER (PARTITION BY ZDEDUPKEY
                                          ORDER BY ZOUTPUTTOKENS DESC, ZSAMPLEDAT, Z_PK) AS rank
                FROM ZTOKENSAMPLE
                WHERE ZDEDUPKEY IN (
                    SELECT ZDEDUPKEY FROM ZTOKENSAMPLE
                    WHERE ZDEDUPKEY IS NOT NULL AND ZDEDUPKEY <> ''
                    GROUP BY ZDEDUPKEY HAVING COUNT(*) > 1))
            WHERE rank > 1 AND ZDATE < ?1
            """
        var stmt: OpaquePointer?
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK, let stmt else { return nil }
        defer { sqlite3_finalize(stmt) }
        // SQLITE_TRANSIENT: SQLite copies the bytes.
        sqlite3_bind_text(stmt, 1, beforeDate, -1, unsafeBitCast(-1, to: sqlite3_destructor_type.self))
        guard sqlite3_step(stmt) == SQLITE_ROW else { return nil }
        return Excess(
            rows: sqlite3_column_int64(stmt, 0),
            input: sqlite3_column_int64(stmt, 1),
            output: sqlite3_column_int64(stmt, 2),
            cacheRead: sqlite3_column_int64(stmt, 3),
            cc5m: sqlite3_column_int64(stmt, 4),
            cc1h: sqlite3_column_int64(stmt, 5))
    }

    /// The same answer from a walk, in row-id order: each key's best row so
    /// far is held, and every row it beats, or that beats it, is an extra.
    static func walkedExcess(in container: ModelContainer, beforeDate: String) throws -> Excess {
        struct Held {
            var output: Int64
            var sampledAt: Date
            var date: String
            var breakdown: TokenBreakdown
        }
        var best: [String: Held] = [:]
        var excess = Excess()
        func count(_ row: Held) {
            guard row.date < beforeDate else { return }
            excess.rows += 1
            excess.input += row.breakdown.inputTokens
            excess.output += row.breakdown.outputTokens
            excess.cacheRead += row.breakdown.cacheReadTokens
            excess.cc5m += row.breakdown.cacheCreation5mTokens
            excess.cc1h += row.breakdown.cacheCreation1hTokens
        }
        try ModelWalk.forEach(FetchDescriptor<TokenSample>(), in: container) { sample in
            guard let key = sample.dedupKey, !key.isEmpty else { return }
            let row = Held(output: sample.outputTokens, sampledAt: sample.sampledAt,
                           date: sample.date, breakdown: sample.breakdown)
            guard let held = best[key] else {
                best[key] = row
                return
            }
            // Row-id order, so on a full tie the one already held stays.
            let beats = row.output != held.output
                ? row.output > held.output
                : row.sampledAt < held.sampledAt
            if beats {
                count(held)
                best[key] = row
            } else {
                count(row)
            }
        }
        return excess
    }

    /// What `duplicate_repair_version` holds: the repair's generation, then
    /// the local day it last ran, `1|2026-12-01`. The day bounds the re-runs
    /// the archive's check asks for to one a day, across relaunches. A value
    /// with no day is a repair that ran before the day was kept.
    struct RepairStamp: Equatable {
        var version: String?
        var day: String?

        init(version: String?, day: String?) {
            self.version = version
            self.day = day
        }

        init(stored: String?) {
            let parts = stored?.split(separator: "|", maxSplits: 1, omittingEmptySubsequences: false)
            version = parts?.first.map(String.init)
            day = parts.flatMap { $0.count > 1 ? String($0[1]) : nil }
        }

        var stored: String { [version, day].compactMap { $0 }.joined(separator: "|") }
    }
}
