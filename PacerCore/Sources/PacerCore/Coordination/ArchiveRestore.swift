import Foundation
import SQLite3
import SwiftData

/// Reads the raw archive (`raw-archive.duckdb`) back for a restore (#526).
///
/// Injected, as `BulkTranscriptImporter` is: the one implementation reads
/// DuckDB and lives in the app target, because PacerCore is linked by the
/// widget extension, which must never carry the engine. Tests pass a stub.
///
/// Each call opens the archive read-only, reads, and closes it again. Read-only
/// is the safety argument: a restore can't change the archive, whatever it
/// finds there, and a read of a file this build doesn't understand fails
/// rather than "repairing" it.
public protocol ArchiveRestoreSource: Sendable {
    /// Turns the archive holds per local date (`turn.date`), every row
    /// counted, keyed or not. Empty when there is no archive. The launch
    /// check: a `GROUP BY` over one dictionary-encoded column.
    func dayCounts() throws -> [String: Int]

    /// For the turns on `dates`, the account each was archived under, by
    /// dedup key, where the archive recorded one (rows from before #352 did
    /// not).
    func recordedAccounts(onDates dates: Set<String>) throws -> [String: String]

    /// Every archived turn on `dates`, one copy per dedup key (the copy the
    /// archive's duplicate collapse keeps), handed over one day at a time in
    /// the order given and ascending by time within a day.
    func turns(onDates dates: [String],
               _ body: (_ date: String, _ turns: [RestoredTurn]) throws -> Void) throws
}

/// Why an archive was not read. The app's reader throws these; anything else
/// it throws is an archive that could not be opened or read.
public enum ArchiveRestoreError: Error, Equatable, CustomStringConvertible {
    /// Written by a newer Pacer, at a schema this build doesn't know.
    case newerSchema(found: Int, known: Int)
    /// `turn` has columns this build doesn't know: a newer Pacer's.
    case unknownColumns([String])
    /// This process has the archive open for writing. Never two DuckDB
    /// instances on one file in one process; the next launch reads it first.
    case inUse

    public var description: String {
        switch self {
        case let .newerSchema(found, known):
            return "archive schema \(found) is newer than this build's \(known)"
        case let .unknownColumns(columns):
            return "archive has column(s) this build doesn't know: \(columns.joined(separator: ", "))"
        case .inUse:
            return "archive is open for writing in this process"
        }
    }

    /// The telemetry key's last word.
    var reason: String {
        switch self {
        case .newerSchema: return "newer_schema"
        case .unknownColumns: return "unknown_columns"
        case .inUse: return "in_use"
        }
    }
}

/// One turn as the raw archive holds it: what `ArchiveSync` wrote from a
/// `TokenSample`, field for field.
public struct RestoredTurn: Sendable, Equatable {
    public var sampledAt: Date
    /// The local date and hour stored at the original insert.
    public var date: String
    public var localHour: Int
    public var model: String
    public var breakdown: TokenBreakdown
    public var sourceCostUSD: Double?
    public var dedupKey: String?
    public var sessionId: String?
    /// The raw `cwd`; the project is this canonicalized through today's
    /// aliases (the archive never stores a canonical path).
    public var originalProjectPath: String?
    public var ccVersion: String?
    public var accountId: String?
    public var speed: String?
    public var inferenceGeo: String?
    /// Whether `speed` and `inferenceGeo` were recorded. Rows archived before
    /// #352 read NULL for both, which means "not recorded", never "standard".
    /// Same reading as `ArchivedTurn.Recorded`: a row with an account, or with
    /// either value set, was written with those columns.
    public var detailRecorded: Bool
    /// `TokenSample.thinkingTokens` as archived (#543). Nil is "not reported"
    /// on a row written since, and "not recorded" on one written before: the
    /// store reads both as nil.
    public var thinkingTokens: Int?
    /// The data root the turn's transcript was read under, and the client
    /// that wrote it (#543): what the scan attributes a turn by, archived as
    /// observed. Nil on rows archived before, or without them.
    public var rootPath: String?
    public var entrypoint: String?

    public init(sampledAt: Date, date: String, localHour: Int, model: String,
                breakdown: TokenBreakdown, sourceCostUSD: Double? = nil,
                dedupKey: String?, sessionId: String? = nil,
                originalProjectPath: String? = nil, ccVersion: String? = nil,
                accountId: String? = nil, speed: String? = nil, inferenceGeo: String? = nil,
                detailRecorded: Bool? = nil, thinkingTokens: Int? = nil,
                rootPath: String? = nil, entrypoint: String? = nil) {
        self.thinkingTokens = thinkingTokens
        self.rootPath = rootPath
        self.entrypoint = entrypoint
        self.sampledAt = sampledAt
        self.date = date
        self.localHour = localHour
        self.model = model
        self.breakdown = breakdown
        self.sourceCostUSD = sourceCostUSD
        self.dedupKey = dedupKey
        self.sessionId = sessionId
        self.originalProjectPath = originalProjectPath
        self.ccVersion = ccVersion
        self.accountId = accountId
        self.speed = speed
        self.inferenceGeo = inferenceGeo
        self.detailRecorded = detailRecorded ?? (accountId != nil || speed != nil || inferenceGeo != nil)
    }
}

/// Puts back any turn the raw archive holds and the store lacks (#526).
///
/// The archive holds every turn Pacer has stored. The store can come to lack
/// some: a store lost or reset (a rebuild then reads only the transcripts
/// still on disk, and Claude Code deletes those after 30 days by default), a
/// store restored from an older backup, a new Mac. A store rebuilt from 30
/// days of transcripts beside an archive holding a year is the common case,
/// and an empty store is its largest instance.
///
/// **The check, every launch.** Turns per local date on each side: the
/// archive's from a `GROUP BY` (12 ms on a real 1.34M-turn archive), the
/// store's from the hourly rollup's `sampleCount` (5 ms warm, 31 ms cold, on a
/// read-only SQLite connection of its own). A date where the archive holds
/// more turns than the store is short. Nothing else is read on a launch that
/// finds none.
///
/// **The restore, for short dates only.** Their archived turns are offered to
/// the persister (`SamplePersister.restore`), which keeps what the store
/// already has by dedup key (rule 1), takes the larger output where the
/// archive's copy beats the stored one (rule 7), and inserts the rest,
/// marking their rollup buckets for the cycle's rebuild like any insert. It
/// runs after the cycle's transcript read, so a turn the transcripts still
/// hold keeps the transcript's copy, field for field (thinking tokens, a
/// Desktop agent's project), unless the archive's has more output.
///
/// **What a count can't see.** A date where the store is missing some turns
/// and holds as many others the archive lacks reads as whole. Past the
/// reconcile's 30-day window every store turn is archived, so the store holds
/// none the archive lacks there; within it, the hourly integrity check
/// compares the two sides' sums.
///
/// **Dates checked and found whole** are remembered with the archive's count
/// then (`ClaudeCodeMetaKey.archiveRestoreChecked`), so a date the count
/// flags for good (a turn the store files under another date than the
/// archive, after a rebuild in another time zone) is diffed once, not every
/// launch. A turn found already stored still has its buckets rebuilt, since
/// the count that flagged its date is the rollup's, and the record is written
/// only by the cycle that rebuilt them, with them. A store reset loses the
/// record with everything else.
@ScanActor
enum ArchiveRestore {

    /// What the launch check found.
    struct Plan: Sendable {
        /// Dates where the archive holds more turns than the store, oldest
        /// first.
        var days: [String]
        /// The archive's count on each of them, recorded once a pass has been
        /// through them.
        var archiveCounts: [String: Int]
        /// Turns on those dates, each side.
        var archiveTurns: Int
        var storeTurns: Int
        /// Dates already checked and found whole, still flagged by the count.
        var stillChecked: [String: Int]
    }

    /// The check's verdict and what it cost.
    struct Check: Sendable {
        var plan: Plan?
        var archiveDays: Int
        var archiveTurns: Int
        /// The record to keep: every date still flagged and already checked.
        var checked: [String: Int]
        /// The archive's side (open, `GROUP BY`, close) and the store's.
        var archiveMilliseconds: Double
        var storeMilliseconds: Double
    }

    /// The launch check. Throws only what the source throws.
    static func check(source: ArchiveRestoreSource, container: ModelContainer,
                      context: ModelContext, checked: [String: Int]) throws -> Check {
        let started = Date()
        let archive = try source.dayCounts()
        let archiveDone = Date()
        let store = try storeDayCounts(container: container, context: context)
        let storeDone = Date()
        var days: [String] = []
        var counts: [String: Int] = [:]
        var stillChecked: [String: Int] = [:]
        var archiveTurns = 0, storeTurns = 0
        for (date, count) in archive where count > store[date, default: 0] {
            if checked[date] == count {
                stillChecked[date] = count
                continue
            }
            days.append(date)
            counts[date] = count
            archiveTurns += count
            storeTurns += store[date, default: 0]
        }
        days.sort()
        let plan = days.isEmpty ? nil : Plan(
            days: days, archiveCounts: counts, archiveTurns: archiveTurns,
            storeTurns: storeTurns, stillChecked: stillChecked)
        return Check(plan: plan, archiveDays: archive.count,
                     archiveTurns: archive.values.reduce(0, +), checked: stillChecked,
                     archiveMilliseconds: archiveDone.timeIntervalSince(started) * 1000,
                     storeMilliseconds: storeDone.timeIntervalSince(archiveDone) * 1000)
    }

    /// Turns per local date in the store, from the hourly rollup's
    /// `sampleCount`. Read on a connection of its own, as the duplicate count
    /// is (`StoreDuplicates`): a few thousand rollup rows, never the samples.
    /// An in-memory store (tests) is read through the context instead.
    ///
    /// A rollup behind its samples (a quit between a batch save and the
    /// rollup save, a restore's included) reads low: a date flagged that the
    /// restore then finds whole by key. Each turn it finds stored marks its
    /// buckets for the cycle's rebuild, so that rollup is put right where it
    /// was found. It never reads high, so it can't hide a gap.
    static func storeDayCounts(container: ModelContainer, context: ModelContext) throws -> [String: Int] {
        if let url = RawSampleReader.storeURL(of: container), let counts = rawDayCounts(storeURL: url) {
            return counts
        }
        var descriptor = FetchDescriptor<HourlyAggregate>()
        descriptor.propertiesToFetch = [\.date, \.sampleCount]
        var out: [String: Int] = [:]
        for row in try context.fetch(descriptor) { out[row.date, default: 0] += row.sampleCount }
        return out
    }

    static func rawDayCounts(storeURL: URL) -> [String: Int]? {
        var db: OpaquePointer?
        guard sqlite3_open_v2(storeURL.path, &db, SQLITE_OPEN_READONLY, nil) == SQLITE_OK, let db else {
            if db != nil { sqlite3_close(db) }
            return nil
        }
        defer { sqlite3_close(db) }
        sqlite3_busy_timeout(db, 1_000)
        var stmt: OpaquePointer?
        guard sqlite3_prepare_v2(db, "SELECT ZDATE, SUM(ZSAMPLECOUNT) FROM ZHOURLYAGGREGATE GROUP BY ZDATE",
                                 -1, &stmt, nil) == SQLITE_OK, let stmt else { return nil }
        defer { sqlite3_finalize(stmt) }
        var out: [String: Int] = [:]
        while true {
            let step = sqlite3_step(stmt)
            if step == SQLITE_DONE { break }
            guard step == SQLITE_ROW else { return nil }
            guard let text = sqlite3_column_text(stmt, 0) else { continue }
            out[String(cString: text)] = Int(sqlite3_column_int64(stmt, 1))
        }
        return out
    }

    /// What a pass did.
    struct Outcome: Sendable {
        var read = 0
        var inserted = 0
        var alreadyStored = 0
        var upgraded = 0
        var seconds = 0.0
    }

    /// Offer every archived turn on the plan's dates to the persister.
    /// `shouldStop` is asked between dates: a quit ends the pass with what
    /// it has inserted saved in batches, and the next launch's check finds
    /// what is still short.
    static func run(plan: Plan, source: ArchiveRestoreSource, persister: SamplePersister,
                    aliases: [String: String], shouldStop: () -> Bool) throws -> Outcome {
        let started = Date()
        var outcome = Outcome()
        var projects: [String: String] = [:]
        // A Claude Desktop agent-mode turn counts under one fixed project, by
        // the root its transcript was read under (#543): the scan's rule
        // (`ResolvedRoot.fixedProjectPath`), applied to the archived root.
        let agentProject = ProjectPathCanonicalizer.canonicalize(
            DesktopSessionDirectory.agentProjectPath, aliases: aliases)
        var agentRoots: [String: Bool] = [:]
        try source.turns(onDates: plan.days) { _, turns in
            if shouldStop() { throw ScanCoordinator.ScanStopped() }
            for turn in turns {
                // Rule 2, again: the archive is written from the store, which
                // never holds one, but a restore can't be the way one gets in.
                guard turn.model != "<synthetic>" else { continue }
                outcome.read += 1
                let isAgent = turn.rootPath.map { root in
                    if let known = agentRoots[root] { return known }
                    let answer = DesktopSessionDirectory.isAgentSessionRoot(root)
                    agentRoots[root] = answer
                    return answer
                } ?? false
                // One canonicalization per distinct cwd, not per turn.
                let project = isAgent ? agentProject : turn.originalProjectPath.map { cwd in
                    if let known = projects[cwd] { return known }
                    let canonical = ProjectPathCanonicalizer.canonicalize(cwd, aliases: aliases)
                    projects[cwd] = canonical
                    return canonical
                }
                let result: SamplePersister.RestoreOutcome
                do {
                    result = try persister.restore(turn, projectPath: project)
                } catch {
                    throw StoreWriteFailed(underlying: error)
                }
                switch result {
                case .inserted: outcome.inserted += 1
                case .alreadyStored: outcome.alreadyStored += 1
                case .upgraded: outcome.upgraded += 1
                }
            }
        }
        outcome.seconds = Date().timeIntervalSince(started)
        return outcome
    }

    /// The store, not the archive, failed: the cycle fails as it would on
    /// any insert, where an archive that fails only costs the restore.
    struct StoreWriteFailed: Error {
        let underlying: Error
    }

    /// Which restore wrote a record. A record says a pass found the date
    /// whole BY THE RULES OF THAT PASS, so a change to what counts as
    /// already stored (the keyless match, say) bumps this, and an older
    /// record, or one with none, is dropped: its dates are read again.
    nonisolated static let checkedRecordVersion = "1"

    /// `ClaudeCodeMetaKey.archiveRestoreChecked`, read: `1;date=count,…`.
    nonisolated static func decodeChecked(_ stored: String?) -> [String: Int] {
        var out: [String: Int] = [:]
        let prefix = checkedRecordVersion + ";"
        guard let stored, stored.hasPrefix(prefix) else { return [:] }
        for pair in stored.dropFirst(prefix.count).split(separator: ",") {
            let parts = pair.split(separator: "=")
            guard parts.count == 2, let n = Int(parts[1]) else { continue }
            out[String(parts[0])] = n
        }
        return out
    }

    nonisolated static func encodeChecked(_ checked: [String: Int]) -> String {
        guard !checked.isEmpty else { return "" }
        return checkedRecordVersion + ";"
            + checked.keys.sorted().map { "\($0)=\(checked[$0]!)" }.joined(separator: ",")
    }
}
