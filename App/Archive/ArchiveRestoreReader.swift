import Foundation
import PacerCore

/// The app's raw archive, read back for `ArchiveRestore` (#526).
///
/// Every call opens `raw-archive.duckdb` read-only and closes it before
/// returning (`RawArchive.reading`), so the restore can't change the archive
/// and never holds it beside `ArchiveSync`'s writer. The launch check is one
/// `GROUP BY` (`dayCounts`); the rest runs only for days it finds short.
struct ArchiveRestoreReader: ArchiveRestoreSource {
    let url: URL

    func dayCounts() throws -> [String: Int] {
        try RawArchive.reading(url) { try $0.restoreDayCounts() } ?? [:]
    }

    func recordedAccounts(onDates dates: Set<String>) throws -> [String: String] {
        try RawArchive.reading(url) { try $0.restoreAccounts(onDates: dates) } ?? [:]
    }

    /// One open for the whole pass, a query per day: a day's turns are the
    /// most it holds at once (about 40k on a heavy day).
    func turns(onDates dates: [String],
               _ body: (_ date: String, _ turns: [RestoredTurn]) throws -> Void) throws {
        _ = try RawArchive.reading(url) { archive in
            let columns = try archive.restorableColumns()
            for date in dates {
                try body(date, try archive.restoreTurns(onDate: date, columns: columns))
            }
        }
    }
}
