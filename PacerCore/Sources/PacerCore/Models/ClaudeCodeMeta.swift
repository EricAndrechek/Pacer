import Foundation
import SwiftData

/// Generic key/value bag for scan-internal state and debug probes.
/// Used for things that don't justify their own table: parser version,
/// last-full-scan timestamp, last-incremental-scan mtime cutoff, the
/// stats-cache.json mirror values for sanity checks, etc.
///
/// Values are always strings — callers serialize/deserialize as needed.
/// The whole point of this table is "don't migrate the schema for every
/// new tracked-state field," so giving values their own typed columns
/// would defeat that.
@Model
public final class ClaudeCodeMeta {
    @Attribute(.unique) public var key: String
    public var value: String

    public init(key: String, value: String) {
        self.key = key
        self.value = value
    }
}

/// Well-known keys in `ClaudeCodeMeta`. Lives next to the model so
/// adding a key is a one-file change; readers/writers reference the
/// constant rather than typing the string. Anything not on this list
/// is allowed but should be added here when it stabilizes.
public enum ClaudeCodeMetaKey {
    /// Version of the parser+aggregation pipeline that produced the
    /// current `TokenSample`/`DailyAggregate` rows. Bumped when we ship
    /// a parsing change that would re-classify existing data, so the
    /// scan knows to do a full re-scan on first launch after upgrade.
    public static let scanVersion = "scan_version"

    /// ISO-8601 timestamp of the one-time pass that moved every account's
    /// recent rows out of `AccountUsageArchive` and back into the live sample
    /// tables, when those tables became account-aware. Present ⇒ done.
    public static let archiveFoldedIntoLive = "archive_folded_into_live"

    /// ISO-8601 timestamp of the last full historical scan (any root).
    /// Used for diagnostics; the actual decision to do a fresh full
    /// scan keys off `scanVersion`.
    public static let lastFullScanAt = "last_full_scan_at"
    /// When the rollups were last checked against the samples — missing
    /// aggregates, stranded hourly rows — by a dedup rebuild's walk or by the
    /// coordinator's daily read (#388). The check isn't insert-driven, so this
    /// is what keeps it running on a store that ingests nothing for a while,
    /// or keeps a valid dedup index and so never walks.
    public static let lastIntegrityWalkAt = "last_integrity_walk_at"
    /// The start of the hour up to which every closed hour and day bucket
    /// has been rebuilt from its samples after it closed. Persisted so closes
    /// while Pacer was not running are caught up on the next launch. See
    /// `ScanCoordinator.enqueueClosedBuckets`.
    public static let liveBucketsSettledThrough = "live_buckets_settled_through"
    /// Result of the app's own archive-vs-store comparison, written by
    /// `ArchiveSync`. `make verify-data` reads this so it can report on the
    /// archive WITHOUT holding DuckDB's exclusive lock — i.e. without needing
    /// Pacer closed, which is the only way the check runs often enough to
    /// matter. Format: `ok|<unix>|<rows>` or `mismatch|<unix>|<detail>`; an
    /// `ok` that counted store duplicates once adds `store-duplicates=<n>` (#487).
    public static let archiveIntegrity = "archive_integrity"
    /// Which generation of the duplicate-turn repair has run, and the local
    /// day it last ran: `1|2026-12-01` (`StoreDuplicates.RepairStamp`).
    /// See `SamplePersister.repairDuplicateSamples`.
    public static let duplicateRepairVersion = "duplicate_repair_version"
    /// Dates the launch's archive check flagged as short and a restore pass
    /// then found whole by dedup key, each with the archive's turn count
    /// then: `2026-05-01=412,2026-05-02=388` (#526). A date stays listed only
    /// while the check still flags it; see `ArchiveRestore`.
    public static let archiveRestoreChecked = "archive_restore_checked"
    /// JSON array of model names that had usage but no pricing at the last
    /// scan. When one of them gains a price, its history is rebuilt.
    /// See `ScanCoordinator.reconcilePriceLedger`.
    public static let unpricedModels = "unpriced_models"

    /// ISO-8601 timestamp of the last successful incremental scan.
    /// Passed to `JSONLScanner` as the `mtimeAfter` cutoff so files
    /// untouched since aren't re-opened.
    public static let lastIncrementalScanAt = "last_incremental_scan_at"

    // MARK: - Stats-cache mirror (debug only — never feeds aggregates)
    //
    // These three are populated by `StatsCacheProbe` purely so a debug
    // view can render "what does Claude Code's own cache think today's
    // numbers are?" alongside our JSONL-derived totals. Read paths must
    // never touch them.

    public static let statsCacheVersion = "stats_cache_version"
    public static let statsCacheLastComputedDate = "stats_cache_last_computed_date"
    public static let statsCacheTotalMessages = "stats_cache_total_messages"

    /// Version of the cost-aggregation logic. Bumped when we ship a fix
    /// that requires rebuilding `ProjectDailyAggregate` /
    /// `SessionInfo` / `DailyAggregate` totals from existing
    /// TokenSamples — without this, users on the buggy version stay
    /// stuck with $0 project costs even after upgrading, because the
    /// scan only touches "dirty" buckets.
    public static let costRecomputeVersion = "cost_recompute_version"
    /// The cost mode the rollups were last built under (`CostMode.rawValue`).
    /// A launch under another mode rebuilds every rollup, as a
    /// `costRecomputeVersion` bump does (#405). See
    /// `ScanCoordinator.runScanCycle`.
    public static let rollupCostMode = "rollup_cost_mode"

    /// Version of the project-path canonicalization rules applied to
    /// existing TokenSample rows. When this mismatches the running
    /// build's `currentPathCanonicalizationVersion`, ScanCoordinator
    /// walks every TokenSample and re-applies
    /// `ProjectPathCanonicalizer.canonicalize` in place. We need a
    /// separate version key from `scanVersion` because the
    /// dedup-skip path during a full re-scan never updates existing
    /// rows — re-parsing produces new ParsedUsageEntry values that
    /// the SamplePersister discards as duplicates by `dedupKey`.
    public static let pathCanonicalizationVersion = "path_canonicalization_version"

    /// Version of the alias origin-classification backfill. When this
    /// mismatches the running build's
    /// `currentAliasOriginClassificationVersion`, ScanCoordinator runs a
    /// one-time pass that walks every `ProjectPathAlias` and sets
    /// `isAutoGenerated` from `ProjectPathProbe` data — so aliases
    /// written before that field existed land in the right group
    /// (auto-detected vs manual) in the Projects-tab alias manager.
    /// Independent of `pathCanonicalizationVersion` because it only
    /// touches a UI-facing flag, never re-attributes samples.
    public static let aliasOriginClassificationVersion = "alias_origin_classification_version"
    /// Which generation of the one-time account backfill has run. Only
    /// ever does anything for a store with exactly one known account, where
    /// "every unattributed turn is that account's" is a fact rather than a
    /// guess. See `AccountBackfill.backfillIfUnambiguous`.
    public static let accountBackfillVersion = "account_backfill_version"

    /// Bumped to force a one-time backfill that records a stable color
    /// seed (`ProjectMeta.colorSeed`) for every existing project.
    public static let colorSeedVersion = "color_seed_version"

    /// Which `GitRemoteAddress` rules the stored git remotes were rewritten
    /// under. See `StoredGitRemotes`.
    public static let gitRemoteVersion = "git_remote_version"

    /// Followed by the source of an alias someone deleted or pointed elsewhere,
    /// a newline and the path it was merged into, which is the value too. One
    /// row per pair, deleted once the scan coordinator has moved its turns out
    /// (`SamplePersister.separateSamples`) and rebuilt their days and sessions.
    public static let separatedProjectPrefix = "separated_project:"

    /// Followed by the path a merge (or its undoing) moved a budget to; the
    /// value is the path of the project it was set for.
    public static let budgetHomePrefix = "budget_home:"
}
