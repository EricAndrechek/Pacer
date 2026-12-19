import Foundation
import SwiftData

/// One `(date, model)` bucket whose `DailyAggregate` needs recomputing
/// because its underlying samples changed. Tracked by `SamplePersister`
/// during a scan and handed to `AggregateRecomputer` afterwards so the
/// rollup pass touches only the dirty rows, never the whole table.
public struct DateModelPair: Hashable, Sendable {
    public let date: String
    public let model: String

    public init(date: String, model: String) {
        self.date = date
        self.model = model
    }
}

/// One `(projectPath, date)` bucket whose `ProjectDailyAggregate` needs
/// recomputing. Same dirty-tracking shape as `DateModelPair` but for
/// the project-dimensional rollup. Samples missing a `projectPath` use
/// `ProjectDailyAggregate.unknownProjectPath` so every sample lands in
/// some bucket.
public struct ProjectDatePair: Hashable, Sendable {
    public let projectPath: String
    public let date: String

    public init(projectPath: String, date: String) {
        self.projectPath = projectPath
        self.date = date
    }
}

/// One `(date, hour, model)` bucket whose `HourlyAggregate` needs
/// recomputing. Hour is the user's local-zone 0–23, matching the
/// `date` column's local-zone semantics on `TokenSample`. Drives
/// `HourlyAggregateRecomputer` — sister of `DateModelPair`, with an
/// extra hour dimension.
public struct DateHourModelTriple: Hashable, Sendable {
    public let date: String
    public let hour: Int
    public let model: String

    public init(date: String, hour: Int, model: String) {
        self.date = date
        self.hour = hour
        self.model = model
    }
}

/// Every rollup bucket the stored samples fill: the samples' half of the
/// integrity check, compared against the rollup tables by
/// `SamplePersister.checkIntegrity(against:)` (#388).
///
/// The daily read also sums each closed day's buckets, and each session whose
/// turns all fall on closed days (#405). Presence alone missed a rollup row
/// that exists but no longer adds up: a quit between a batch save of turns
/// and the save of their rollups leaves an existing bucket short, and a
/// bucket that had closed before that cycle is never rebuilt by the
/// closed-bucket verifier. Today's buckets are left out: they are still being
/// written while the read runs, and the verifier rebuilds them once they
/// close. A dedup rebuild's walk notes presence only.
///
/// Plain values, so the read can run off the scan actor and be handed over.
public struct StoredBuckets: Sendable {
    public var daily: Set<DateModelPair> = []
    public var project: Set<ProjectDatePair> = []
    public var hourly: Set<DateHourModelTriple> = []
    public var sessions: Set<String> = []
    /// Samples read.
    public var rows = 0

    /// One bucket's samples summed: what its rollup row must hold.
    public struct Totals: Equatable, Sendable {
        public var rows = 0
        public var tokens = TokenBreakdown()
        public var costUSD = 0.0

        public init(rows: Int = 0, tokens: TokenBreakdown = TokenBreakdown(), costUSD: Double = 0) {
            self.rows = rows
            self.tokens = tokens
            self.costUSD = costUSD
        }

        mutating func add(_ tokens: TokenBreakdown, costUSD: Double) {
            rows += 1
            self.tokens.add(tokens)
            self.costUSD += costUSD
        }
    }

    /// What the costs were summed with. They are compared only while it is
    /// still what the rollups are priced with: a price change since the read
    /// rebuilds the buckets it touches (`reconcilePriceLedger`), and a
    /// cost-mode change, which takes a relaunch, rebuilds every bucket
    /// (`ClaudeCodeMetaKey.rollupCostMode`).
    public struct CostBasis: Equatable, Sendable {
        public var mode: CostMode
        public var generation: UInt64

        public init(mode: CostMode, generation: UInt64) {
            self.mode = mode
            self.generation = generation
        }
    }

    /// Per-bucket sums for buckets dated before `totalsBefore`; empty when
    /// `totalsBefore` is nil.
    public var dailyTotals: [DateModelPair: Totals] = [:]
    public var projectTotals: [ProjectDatePair: Totals] = [:]
    public var hourlyTotals: [DateHourModelTriple: Totals] = [:]
    /// Sessions whose every turn is dated before `totalsBefore`, summed.
    public var sessionTotals: [String: Totals] = [:]
    /// The project of each summed session's newest turn, which its row names;
    /// nil where turns of that instant disagree, as either may be the one read last.
    public var sessionProjects: [String: (at: Date, path: String?)] = [:]
    /// Sessions with a turn on or after `totalsBefore`: still being written,
    /// so not compared.
    public var openSessions: Set<String> = []
    /// The first day left out of the totals, or nil when nothing was summed.
    public var totalsBefore: String?
    /// nil when costs were not summed, or no longer compare.
    public var costBasis: CostBasis?

    public init() {}

    mutating func note(date: String, model: String, projectPath: String?,
                       sessionId: String?, hour: Int) {
        rows += 1
        daily.insert(DateModelPair(date: date, model: model))
        project.insert(ProjectDatePair(
            projectPath: projectPath ?? ProjectDailyAggregate.unknownProjectPath, date: date))
        hourly.insert(DateHourModelTriple(date: date, hour: hour, model: model))
        if let sessionId, !sessionId.isEmpty { sessions.insert(sessionId) }
    }

    /// `note`, and the sample's tokens and cost into its buckets' totals.
    mutating func note<S: AggregatableSample>(_ sample: S, date: String, hour: Int,
                                              pricing: Pricing?) {
        note(date: date, model: sample.model, projectPath: sample.projectPath,
             sessionId: sample.sessionId, hour: hour)
        guard let totalsBefore else { return }
        let session = sample.sessionId.flatMap { $0.isEmpty ? nil : $0 }
        guard date < totalsBefore else {
            if let session { openSessions.insert(session) }
            return
        }
        let tokens = sample.breakdown
        // The recomputers' own per-sample cost: one function prices every
        // path, so a bucket's cost can't depend on which one built it.
        let cost = pricing.map {
            CostCalculator.sampleCost(sample, mode: $0.mode, snapshot: $0.snapshot).components.total
        } ?? 0
        dailyTotals[DateModelPair(date: date, model: sample.model), default: Totals()]
            .add(tokens, costUSD: cost)
        projectTotals[ProjectDatePair(
            projectPath: sample.projectPath ?? ProjectDailyAggregate.unknownProjectPath, date: date),
                      default: Totals()].add(tokens, costUSD: cost)
        hourlyTotals[DateHourModelTriple(date: date, hour: hour, model: sample.model),
                     default: Totals()].add(tokens, costUSD: cost)
        guard let session else { return }
        sessionTotals[session, default: Totals()].add(tokens, costUSD: cost)
        let newest = sessionProjects[session]
        if newest.map({ sample.sampledAt > $0.at }) ?? true {
            sessionProjects[session] = (sample.sampledAt, sample.projectPath)
        } else if let newest, sample.sampledAt == newest.at, sample.projectPath != newest.path {
            sessionProjects[session] = (newest.at, nil)
        }
    }

    /// The prices to sum each sample's cost with.
    public struct Pricing: Sendable {
        public var mode: CostMode
        public var snapshot: PricingTable.Snapshot
        public var generation: UInt64

        public init(mode: CostMode, snapshot: PricingTable.Snapshot, generation: UInt64) {
            self.mode = mode
            self.snapshot = snapshot
            self.generation = generation
        }
    }

    /// Every saved sample's buckets. Straight from SQLite when the store is a
    /// file — one pass on a connection of its own, so it holds nothing the
    /// main thread's reads wait on — and paged through SwiftData when it
    /// isn't, or when the file surprises the raw reader.
    ///
    /// With `totalsBefore`, buckets dated before it are summed too, their
    /// costs with `pricing` (tokens only without it).
    public static func read(from container: ModelContainer,
                            pageSize: Int = ModelWalk.pageSize,
                            totalsBefore: String? = nil,
                            pricing: Pricing? = nil) throws -> StoredBuckets {
        func empty() -> StoredBuckets {
            var buckets = StoredBuckets()
            buckets.totalsBefore = totalsBefore
            buckets.costBasis = pricing.map { CostBasis(mode: $0.mode, generation: $0.generation) }
            return buckets
        }
        var buckets = empty()
        if let url = RawSampleReader.storeURL(of: container),
           RawSampleReader.forEach(storeURL: url, { row in
               buckets.note(row, date: row.date, hour: row.localHour, pricing: pricing)
           }) {
            return buckets
        }
        // What a read that stopped early noted is real; start over anyway, so
        // `rows` counts each sample once.
        buckets = empty()
        var descriptor = FetchDescriptor<TokenSample>()
        if totalsBefore == nil {
            descriptor.propertiesToFetch = [\.date, \.model, \.projectPath, \.sessionId,
                                            \.sampledAt, \.localHour]
        }
        try ModelWalk.forEach(descriptor, in: container, pageSize: pageSize) { s in
            buckets.note(s, date: s.date,
                         hour: s.localHour >= 0
                            ? s.localHour : Calendar.current.component(.hour, from: s.sampledAt),
                         pricing: pricing)
        }
        return buckets
    }
}

/// Idempotent inserter for `TokenSample` rows. The hot loop in a full
/// historical scan will call `insert(_:)` ~500K times on the user's
/// dataset, so the dedup check has to be O(1). Pre-loads every
/// existing `dedupKey` into an in-memory Set on init, then never touches
/// the DB for dedup again — strictly in-memory comparison.
///
/// `dedupKey == nil` rows (entries lacking either messageId or
/// requestId) bypass the dedup pass and are always inserted. ccusage
/// makes the same call: no key, no dedup, accept the entry. The cost is
/// duplicate counting on the small fraction of pre-`requestId` lines; we
/// accept it because the alternative (matching on timestamp + token
/// counts) creates false-positive collisions.
@ScanActor
public final class SamplePersister {

    private let context: ModelContext
    /// dedupKey → the best `outputTokens` recorded for it so far, across
    /// both the DB at startup and everything inserted this session. Single
    /// source of truth for "have we seen this, and is what we stored the
    /// finished version."
    ///
    /// It maps to a value rather than being a plain `Set` because a repeat
    /// sighting is not necessarily a duplicate to discard. Claude Code
    /// appends the same assistant message to the transcript several times
    /// while it streams, and only the last copy carries the real
    /// `output_tokens` — so a later, larger copy must *upgrade* the row we
    /// already wrote. Keeping first-wins silently discarded 29.5M output
    /// tokens on a 1,697-file corpus (63% of the output actually recorded).
    ///
    /// Comparing on output alone is sufficient, not just convenient: across
    /// that corpus there was no key whose finished copy (`stop_reason` set)
    /// had anything other than the maximum output of its copies, and 6.3% of
    /// keys never get a finished copy at all — so "largest output wins"
    /// decides both cases correctly without persisting a completeness flag.
    ///
    /// Keyed by `DedupIndex.Key` (128-bit SHA-256) rather than the ~57-char
    /// string, so the same map can be written to disk and read back next
    /// launch instead of being rebuilt by walking every row.
    private var bestOutputByKey: [DedupIndex.Key: Int64]
    /// Upgrades discovered this cycle, applied together in `flush()`.
    ///
    /// The obvious implementations are both wrong at scale, and both were
    /// tried: a `FetchDescriptor` per upgraded row pinned a core at 98% and
    /// climbed past 2 GB while repairing a real store, and holding the
    /// `TokenSample` for every key instead — so the upgrade is a dictionary
    /// hit — traded that for **751 MB resident**, because a strong reference
    /// per row stops the context from ever releasing any of them.
    ///
    /// Deferring is what makes both go away: nothing is retained beyond the
    /// entries actually superseded this cycle (a handful on a live scan), and
    /// they resolve in one pass instead of one query each.
    private var pendingUpgrades: [String: ParsedUsageEntry]
    /// What each pending entry was decided as, for `applyIfAhead`, which
    /// checks the decision against the row the store holds.
    private var pendingKinds: [String: PendingKind] = [:]
    private enum PendingKind {
        /// More output than the map held: a later copy of a streamed turn.
        case upgrade
        /// The same output, carrying pricing detail the row lacks (a re-read).
        case patch
        /// An archived copy with more output than the map held (#526).
        case restore
    }
    /// Buckets touched this session — the recomputer's input.
    public private(set) var dirtyPairs: Set<DateModelPair>
    /// `(projectPath, date)` buckets touched this session. Drives
    /// `ProjectAggregateRecomputer`. Same shape and semantics as
    /// `dirtyPairs`, just keyed differently.
    public private(set) var dirtyProjectDates: Set<ProjectDatePair>
    /// `(date, hour, model)` buckets touched this session. Drives
    /// `HourlyAggregateRecomputer`. Hour is the user's local-zone
    /// 0–23 computed from `sample.sampledAt`.
    public private(set) var dirtyHourBuckets: Set<DateHourModelTriple>
    /// Session ids touched this session. Drives `SessionInfoRecomputer`.
    /// Only entries with a non-nil `sessionId` mark this set —
    /// session-less entries (older Claude Code lines) don't get a
    /// SessionInfo row.
    public private(set) var dirtySessionIds: Set<String>

    /// Samples inserted this cycle, bucketed by `(date, model)`. Drives
    /// `AggregateRecomputer`'s incremental fast path: when the bucket
    /// already has a `DailyAggregate` row on disk AND the only thing
    /// that dirtied the pair this cycle is one of these inserts, the
    /// recomputer can sum the small `pendingPairSamples[pair]` list
    /// and add it to the existing aggregate — instead of fetching
    /// every TokenSample for `(date, model)` (typically 500+ on an
    /// active bucket, the source of the 400ms-per-pair scan tick we
    /// measured before this change). Cleared in `clearDirtyPairs()`.
    /// Capped at `fastPathPendingCap` per pair; past the cap the pair
    /// is `polluted` and the recomputer falls back to full recompute
    /// (the bulk path's amortized one-fetch model is faster than a
    /// thousand-sample in-memory walk).
    public private(set) var pendingPairSamples: [DateModelPair: [TokenSample]]
    /// `(date, hour, model)` equivalent of `pendingPairSamples`. Same
    /// fast-path semantics on `HourlyAggregateRecomputer`.
    public private(set) var pendingHourSamples: [DateHourModelTriple: [TokenSample]]
    /// `(projectPath, date)` equivalent. Drives the project rollup's
    /// fast path. The project rollup carries extra columns (session
    /// ids, model breakdown, JSON aggregates), so its fast path
    /// merges in a slightly heavier per-sample loop than daily/hourly
    /// — still O(pending.count) instead of O(all samples for pair).
    public private(set) var pendingProjectSamples: [ProjectDatePair: [TokenSample]]
    /// `sessionId` equivalent. Drives the SessionInfo rollup's fast path,
    /// which adds these to the session's cached totals
    /// (`SessionRollupCache`) instead of re-fetching every sample it has.
    ///
    /// Not capped per session, unlike the day, hour and project lists (#177).
    /// A session's rebuild reads every turn it has ever had, so the delta is
    /// cheaper however many turns one scan adds: an agent wave adds hundreds
    /// to one session in a scan, and each of those scans used to cost a
    /// rebuild of the whole session (median 2.7 s on the scan actor). What is
    /// bounded is the pass as a whole, by `pendingSessionBudget`.
    public private(set) var pendingSessionSamples: [String: [TokenSample]]
    /// Every sample held in `pendingSessionSamples`, by identity: the
    /// budget's count, and how `apply` tells a turn inserted this pass from a
    /// stored one in one lookup rather than a walk of a list that can now be
    /// thousands long. Always exactly the lists' contents; every change to
    /// them goes through `appendPendingSession`, `dropPendingSession` or
    /// `clearPendingSessions`.
    private var pendingSessionMembers: Set<ObjectIdentifier> = []
    /// Streamed messages whose finished copy replaced a stored partial one this
    /// pass, per session: what the partial copy contributed, and the row now
    /// holding the finished counts. The session rollup applies each as a delta
    /// (take the partial copy off, add the finished one) instead of rebuilding
    /// the whole session from its samples, which on a long session cost
    /// 0.7-0.8 s and was 90% of all session rollup time (#177).
    public private(set) var pendingSessionUpgrades: [String: [SessionUpgrade]]

    public struct SessionUpgrade {
        public let old: SampleSnapshot.Row
        public let new: TokenSample
    }
    /// `(date, model)` pairs whose pending list overflowed the per-pair
    /// cap, OR that were marked dirty by something other than an
    /// `insert(_:)` call (recovery drain, `markEverySampleDirty`, alias
    /// migration). For these the partial delta can't be trusted as
    /// representative of "samples since last aggregate write," so the
    /// recomputer must full-recompute. Cleared in `clearDirtyPairs()`.
    public private(set) var pollutedDailyPairs: Set<DateModelPair>
    /// `(date, hour, model)` equivalent of `pollutedDailyPairs`.
    public private(set) var pollutedHourBuckets: Set<DateHourModelTriple>
    /// `(projectPath, date)` equivalent of `pollutedDailyPairs`.
    public private(set) var pollutedProjectPairs: Set<ProjectDatePair>
    /// `sessionId` equivalent of `pollutedDailyPairs`: sessions whose stored
    /// turns changed underneath their totals, or whose totals can't be
    /// trusted, so only a rebuild from the samples is right. Why each one
    /// is here is `SessionPollution`. Polluting a session drops its pending
    /// list (`polluteSession`). Session-recomputer fast path checks this set
    /// first.
    public private(set) var pollutedSessionIds: Set<String>
    /// Cap on per-bucket pending list length for the day, hour and project
    /// rollups. Past this, fast-path gain (skipping the full fetch) is
    /// outweighed by the cost of iterating the pending list in memory — and
    /// on a full historical scan we accumulate thousands of samples per pair
    /// before the cycle's recomputer runs, where the bulk-worker path's "one
    /// fetch grouped in memory" model already wins.
    private static let fastPathPendingCap = 32
    /// Most samples the session pending lists hold in one pass, across every
    /// session. The session rollup has no per-session cap (see
    /// `pendingSessionSamples`); this keeps what the per-bucket cap
    /// protected, a bounded number of rows held from insert to the end of the
    /// cycle. A full read of history inserts every turn it finds, and past
    /// the budget each session it reaches is polluted (`cap`) and holds
    /// nothing: with that many sessions the recomputer takes its bulk path,
    /// which reads the samples itself and ignores the lists. A live scan
    /// stays far below it: an agent wave is hundreds of turns. Tests shrink it.
    var pendingSessionBudget = 4_096
    /// (date, model) pairs that have TokenSamples in the DB but no
    /// matching DailyAggregate at persister-init time. These are
    /// integrity gaps that the dirty-pair tracking will not catch: a
    /// re-scan of historical JSONL hits dedup on every entry and never
    /// marks the pair dirty, so the recomputer never rebuilds the
    /// missing aggregate. ScanCoordinator drains this set on its first
    /// scan cycle and feeds the pairs to the recomputer, fixing the
    /// gap automatically. One-shot: `consumeMissingAggregatePairs()`
    /// returns and clears.
    private var missingAggregatePairs: Set<DateModelPair>
    /// `(projectPath, date)` pairs with TokenSamples but no matching
    /// `ProjectDailyAggregate` at persister-init time. Same recovery
    /// path as `missingAggregatePairs` — drained once on first scan
    /// after the worker is constructed and folded into
    /// `dirtyProjectDates`. This is the bootstrap for users upgrading
    /// from a build that didn't have `ProjectDailyAggregate`.
    private var missingProjectAggregatePairs: Set<ProjectDatePair>
    /// `(date, hour, model)` triples with TokenSamples but no matching
    /// `HourlyAggregate` at persister-init time. Same recovery path as
    /// the other `missing*` sets — bootstraps the hourly rollup for
    /// users upgrading from a build that didn't have it. The
    /// `consumeMissingHourBuckets()` drain is one-shot per persister
    /// lifetime; subsequent scans see no gaps and return empty.
    private var missingHourBuckets: Set<DateHourModelTriple>
    /// `HourlyAggregate` rows whose `(date, hour, model)` no longer matches
    /// any sample — see where this is populated. Drained once per persister
    /// lifetime like the `missing*` sets, but it drives deletion rather than
    /// recompute.
    private var strandedHourBuckets: Set<DateHourModelTriple>
    /// Rollup rows whose totals disagree with their samples (#405): found by
    /// the daily read's sums, drained like the `missing*` sets and marked for
    /// a rebuild from samples, never deleted.
    private var staleAggregatePairs: Set<DateModelPair> = []
    private var staleProjectAggregatePairs: Set<ProjectDatePair> = []
    private var staleHourBuckets: Set<DateHourModelTriple> = []
    private var staleSessionIds: Set<String> = []
    /// Session ids with TokenSamples but no matching `SessionInfo` row
    /// at persister-init time. Same one-shot recovery path as the other
    /// missing-* sets. Bootstrap for users upgrading from a build that
    /// didn't maintain `SessionInfo`.
    private var missingSessionIds: Set<String>
    /// Inserts since last save. Capped to keep WAL size bounded during
    /// long historical scans.
    private var pendingInsertCount: Int
    private let saveBatchSize: Int
    /// Rows per page in every walk of the sample table. Tests shrink it so a
    /// small store crosses page boundaries.
    var walkPageSize = ModelWalk.pageSize
    /// Where the on-disk dedup index lives, or nil to disable it (tests and
    /// in-memory stores, which have no container to write into).
    private let indexURL: URL?
    /// Set when the in-memory map has moved past what's on disk.
    private var indexNeedsWrite = false

    public struct Stats: Sendable {
        public var inserted: Int
        public var skippedAsDuplicate: Int
        /// Rows rewritten because a later copy of the same message carried
        /// its finished token counts. Distinct from `skippedAsDuplicate`
        /// (a genuine replay we correctly ignored) — this one changed
        /// stored numbers, so it's worth seeing in the scan log.
        public var upgradedFromPartial: Int = 0
        /// Stored rows given the pricing detail a re-read found (#218): a
        /// fast-mode or residency marker, or a multi-call response's own
        /// per-call counts.
        public var patchedPricingDetail: Int = 0
        /// Sessions newly marked polluted, by why (`SessionPollution`) — the
        /// scan log's `sPol=`. A polluted session skips the rollup fast path
        /// and re-fetches every sample it has, which on a long session is most
        /// of a cycle's cost, so "which rule did that" has to be answerable
        /// from the log (#177).
        public var sessionPollution: [String: Int] = [:]
        /// Upgrades and patches dropped because the stored row already held
        /// as much (`applyIfAhead`): each is a dedup map found behind the
        /// store. Zero unless an index loaded stale or a walk met duplicates.
        public var keptStoredOverBehindMap: Int = 0
    }

    /// Why a session was marked polluted. The raw values are what the scan
    /// log prints.
    public enum SessionPollution: String, Sendable, CaseIterable {
        /// Its new turns arrived after the pass had `pendingSessionBudget`
        /// held across every session (a read of history). Not a count per
        /// session: until #177 it was more than 32 new turns in one cycle,
        /// which every agent wave hit.
        case cap
        /// Marks left by a pass that died before its save.
        case carry
        /// A session with samples and no `SessionInfo` row.
        case recovery
        /// A duplicate row removed by `repairDuplicateSamples`.
        case repair
        /// Turns moved to another account after the trail was corrected.
        case restamp
        /// Every sample marked, after a cost-recompute version bump.
        case all
        /// Turns whose project path was re-canonicalised.
        case alias
        /// A price it was costed at changed (#217).
        case reprice
        /// Totals that disagree with its samples, found by the daily read (#405).
        case stale
        /// A turn the archive restore found already stored, on a day the
        /// launch check flagged as short in the rollups (#526).
        case restore
    }

    public private(set) var stats: Stats

    public init(context: ModelContext, saveBatchSize: Int = 1_000,
                indexURL: URL? = nil) throws {
        self.context = context
        self.saveBatchSize = saveBatchSize
        self.indexURL = indexURL
        self.bestOutputByKey = [:]
        self.pendingUpgrades = [:]
        self.dirtyPairs = []
        self.dirtyProjectDates = []
        self.dirtyHourBuckets = []
        self.dirtySessionIds = []
        self.pendingPairSamples = [:]
        self.pendingHourSamples = [:]
        self.pendingProjectSamples = [:]
        self.pendingSessionSamples = [:]
        self.pendingSessionUpgrades = [:]
        self.pollutedDailyPairs = []
        self.pollutedHourBuckets = []
        self.pollutedProjectPairs = []
        self.pollutedSessionIds = []
        self.missingAggregatePairs = []
        self.missingProjectAggregatePairs = []
        self.missingHourBuckets = []
        self.strandedHourBuckets = []
        self.missingSessionIds = []
        self.pendingInsertCount = 0
        self.stats = Stats(inserted: 0, skippedAsDuplicate: 0)
    }

    /// Whether the one-time store walk has run for this persister.
    private var preloaded = false

    /// Whether the dedup map is in memory. Until it is, the first insert
    /// loads it from the index, or walks the store to rebuild it; the scan
    /// runs that cycle at utility (`ScanCoordinator.CycleKind.backfill`, #608).
    public var isPreloaded: Bool { preloaded }

    /// Whether the next pass has buckets to rebuild that no new turn asked
    /// for: found missing, stale or stranded by a walk or the integrity check,
    /// or still marked by a pass that died before its save. A rebuild can take
    /// the bulk path over thousands of buckets, so the scan runs that pass at
    /// utility (`ScanCoordinator.CycleKind.backfill`, #608). Reads sets only.
    public var hasPendingRebuild: Bool {
        !missingAggregatePairs.isEmpty || !missingProjectAggregatePairs.isEmpty
            || !missingHourBuckets.isEmpty || !missingSessionIds.isEmpty
            || !strandedHourBuckets.isEmpty
            || !staleAggregatePairs.isEmpty || !staleProjectAggregatePairs.isEmpty
            || !staleHourBuckets.isEmpty || !staleSessionIds.isEmpty
            || !dirtyPairs.isEmpty || !dirtyProjectDates.isEmpty
            || !dirtyHourBuckets.isEmpty || !dirtySessionIds.isEmpty
    }

    /// Run the store walk if it hasn't run yet.
    ///
    /// Deferred rather than done in `init` because the walk costs 9-16 s on a
    /// real store and most launches don't need it: three consecutive startups
    /// in a live log ingested NOTHING and spent 15.4 s, 13.0 s and 9.0 s
    /// respectively finding that out. `insert(_:)` calls this, so the dedup
    /// map is always built before the first row that could need it, and a
    /// cycle with nothing to ingest never pays.
    ///
    /// A walk also checks the rollups against the samples on the way
    /// (`checkIntegrity`) — missing aggregates, stranded hourly rows — which
    /// is NOT insert-driven: it looks for pre-existing damage. A loaded index
    /// checks nothing, so `ScanCoordinator` runs that check on its own
    /// schedule (#388); see `integrityWalkInterval`.
    public func ensurePreloaded() throws {
        guard !preloaded else { return }
        preloaded = true
        if try loadDedupIndex() { return }
        try preloadFromStore()
        indexNeedsWrite = true
    }

    /// Seed the dedup map from the on-disk index, or report that we can't.
    ///
    /// Returns false — meaning "walk the store instead" — for a missing file,
    /// an unreadable one, or any index that doesn't account for exactly the
    /// rows the store holds. That strictness is the whole safety argument:
    /// the fallback costs seconds, while trusting a stale index double-counts
    /// turns, and this map is what stands between a resumed session and
    /// 2-3x inflated costs.
    ///
    /// Note this seeds ONLY the dedup map. The integrity sets (missing
    /// aggregates, stranded hourly rows) need the samples read, which
    /// `ScanCoordinator` does once a day regardless (#388).
    private func loadDedupIndex() throws -> Bool {
        guard let indexURL, let index = DedupIndex.load(from: indexURL) else { return false }

        // `fetchCount` is a SQL COUNT — it doesn't materialise anything, so
        // validating is cheap even though the thing it guards is expensive.
        let keyed = FetchDescriptor<TokenSample>(
            predicate: #Predicate<TokenSample> { $0.dedupKey != nil })
        let storeCount = try context.fetchCount(keyed)
        guard index.isValid(againstKeyedRowCount: storeCount) else {
            Log.write("SamplePersister",
                      "dedup index covers \(index.rowCount) rows, store has \(storeCount) — rebuilding")
            return false
        }

        bestOutputByKey = index.entries
        loadedDedupIndex = true
        // Rows written after the index was saved are still unaccounted for;
        // pick them up so a merely-behind index is usable rather than binned.
        let since = index.watermark        // predicates can't traverse `index.`
        var tail = FetchDescriptor<TokenSample>(
            predicate: #Predicate<TokenSample> { $0.sampledAt > since })
        tail.propertiesToFetch = [\.dedupKey, \.outputTokens]
        var newest = index.watermark
        var tailCount = 0
        // `enumerate` is fine here, unlike the whole-table walks (#337, #338):
        // an index valid against the exact keyed row count leaves only the
        // rows written since it was saved, two slim columns, read-only.
        try context.enumerate(tail, batchSize: 5_000) { sample in
            tailCount += 1
            if sample.sampledAt > newest { newest = sample.sampledAt }
            guard let key = sample.dedupKey else { return }
            bestOutputByKey[DedupIndex.Key(key)] = sample.outputTokens
        }
        indexWatermark = newest
        if tailCount > 0 { indexNeedsWrite = true }
        Log.write("SamplePersister",
                  "dedup index: \(index.entries.count) entries + \(tailCount) newer row(s)")
        return true
    }

    /// Newest `sampledAt` the in-memory map accounts for.
    private var indexWatermark = Date(timeIntervalSince1970: 0)
    /// Whether the dedup map came from the on-disk index rather than a walk
    /// of the store.
    private(set) var loadedDedupIndex = false

    /// Which account each incoming sample should be attributed to, resolved
    /// by timestamp. Refreshed by `ScanCoordinator` at the top of every
    /// cycle from `AccountTrailRecorder`.
    ///
    /// Empty by default, and an empty trail attributes nothing — so a build
    /// that never sets this writes `accountId == nil` on every row, which is
    /// exactly the honest answer for a Pacer that isn't watching the login.
    public var accountTrail: AccountTrail = .empty

    /// Claude Desktop's own record of which account each of its sessions ran
    /// under. Outranks the trail, which describes the CLI's login; see
    /// `attributedAccount(for:at:hashedKey:)`. Nil attributes every turn by the trail.
    public var desktopSessions: DesktopSessionDirectory?

    /// How long the dedup map must go unchanged before the index is rewritten
    /// (#653). A clean quit writes it whatever this says (`force`, from
    /// `ScanCoordinator.stop`).
    ///
    /// The file is rewritten whole: 37 MB for 1.55M turns. Writing it every
    /// cycle was 90 ms a scan (#174); once an hour while turns arrived was
    /// ~23 writes a day on a busy Mac, about 0.85 GB.
    ///
    /// And a write made while turns keep arriving buys nothing. The index is
    /// read once, at launch, and only if it accounts for exactly the keyed
    /// rows the store holds (`DedupIndex.isValid`); there is no catch-up
    /// from a stale one. A write followed by one more insert is discarded at
    /// the next launch, which walks the store instead. So the only writes
    /// worth making are the ones nothing follows: at a quit, and once the
    /// turns stop. A periodic write during a long busy stretch (that Mac had
    /// one of 41 hours) would be stale within seconds, so there is none.
    ///
    /// Ten minutes, from two weeks of that Mac's turns: pauses of 2 minutes
    /// or more came 63 times a day, of 10 minutes 9.5, of 30 minutes 2.9.
    /// Below ten, ordinary pauses between prompts start writes that the next
    /// turn wastes; above it, few writes are saved and more of the quiet time
    /// (6.2 h a day in pauses of 10 minutes or more) goes unprotected against
    /// a hard kill. Replayed through these rules, ~8 writes a day, ~0.3 GB.
    static let indexQuietInterval: TimeInterval = 10 * 60
    /// When the map last changed in a way the index records: an insert, an
    /// upgrade, a duplicate removed. Nil when nothing has since this persister
    /// loaded or walked the map.
    private var lastIndexChangeAt: Date?
    /// The clock the quiet interval is measured on. Tests move it.
    var indexClock: () -> Date = { Date() }

    /// The map moved past what is on disk.
    private func noteIndexChange() {
        indexNeedsWrite = true
        lastIndexChangeAt = indexClock()
    }

    /// Persist the dedup map so the next launch skips the walk. Called after
    /// every cycle's terminal save, where it writes only once the map has been
    /// unchanged for `indexQuietInterval`, and on shutdown with `force`;
    /// failures are logged and ignored, since the index is only ever an
    /// optimisation.
    ///
    /// What is written is the map as the STORE has it (`committedIndex`), not
    /// as this persister does. The two differ between an insert and the save
    /// that commits it, and the shutdown write lands in that gap whenever a
    /// quit catches a cycle part-way — on a loaded Mac, where a cycle's
    /// rollups can take minutes, that is most quits. Written from the map, the
    /// index then claimed rows the store never got: "dedup index covers
    /// 896242 rows, store has 895856 — rebuilding", and again five days later
    /// with 1016535 against 1016280 (#395). The count check caught those and
    /// paid a rebuild for each. It could not catch an upgrade decided but not
    /// saved: the row count still matched, the index carried the finished
    /// copy's output, the store the partial's, and the finished copy — read
    /// again from the cursor the quit left behind — was then a "duplicate" of
    /// itself. That turn stayed partial for good (rule 7).
    ///
    /// `force` writes whether or not the map has been quiet: used on shutdown,
    /// the one moment a write is certain to be the last.
    public func writeDedupIndexIfNeeded(force: Bool = false) {
        guard indexNeedsWrite, let indexURL, preloaded else { return }
        if !force, let changed = lastIndexChangeAt,
           indexClock().timeIntervalSince(changed) < Self.indexQuietInterval { return }
        do {
            switch try committedIndex() {
            case .tooManyToLookUp(let count):
                Log.write("SamplePersister", "dedup index not written: \(count) unsaved row(s) to look up, "
                          + "over \(Self.committedLookupLimit) — the next launch rebuilds it")
            case .ready(let index, let leftOutUnsaved):
                try index.write(to: indexURL)
                // What it left out is written once it is saved.
                indexNeedsWrite = leftOutUnsaved
                // A handful a day, so each says what it cost and why.
                Log.write("SamplePersister", String(
                    format: "dedup index written: %d entries, %.1f MB (%@)",
                    index.entries.count, Double(32 + index.entries.count * 24) / 1_000_000,
                    force ? "quit" : "quiet"))
            }
        } catch {
            Log.write("SamplePersister", "dedup index write failed (harmless): \(error)")
        }
    }

    /// Most stored rows `committedIndex` looks up one at a time. Live cycles
    /// leave a handful unsaved; a quit in the middle of a full re-read can
    /// leave thousands, and then it writes nothing — the next launch rebuilds,
    /// as it would have anyway.
    static let committedLookupLimit = 2_000

    /// `leftOutUnsaved`: it left something out, which is still owed a write
    /// once saved.
    enum CommittedIndex {
        case ready(DedupIndex, leftOutUnsaved: Bool)
        case tooManyToLookUp(Int)
    }

    /// The dedup map as the store has it committed: what a walk of the store
    /// would build right now (#395).
    ///
    /// The map is ahead of the store by exactly what this persister has done
    /// since the last save: turns inserted (in the context, unsaved), upgrades
    /// applied (changed in the context) or decided (`pendingUpgrades`, not yet
    /// in the context at all), and duplicates deleted. Inserted keys have no
    /// stored row, so they are dropped. Every other key is read back from the
    /// store through a fresh context, which sees only what is saved — the
    /// last row under the key in row-id order, as a walk would leave it. The
    /// count and the watermark come from the store too.
    func committedIndex() throws -> CommittedIndex {
        var inserted: Set<String> = []
        var changed = Set(pendingUpgrades.keys)
        for case let s as TokenSample in context.insertedModelsArray {
            if let key = s.dedupKey { inserted.insert(key) }
        }
        for case let s as TokenSample in context.changedModelsArray {
            if let key = s.dedupKey { changed.insert(key) }
        }
        for case let s as TokenSample in context.deletedModelsArray {
            if let key = s.dedupKey { changed.insert(key) }
        }
        changed.subtract(inserted)

        let store = ModelContext(context.container)
        let keyed = FetchDescriptor<TokenSample>(
            predicate: #Predicate<TokenSample> { $0.dedupKey != nil })
        let rowCount = try store.fetchCount(keyed)
        guard !inserted.isEmpty || !changed.isEmpty else {
            return .ready(DedupIndex(entries: bestOutputByKey, rowCount: rowCount,
                                     watermark: indexWatermark), leftOutUnsaved: false)
        }
        guard changed.count <= Self.committedLookupLimit else { return .tooManyToLookUp(changed.count) }

        var entries = bestOutputByKey
        for key in inserted { entries[DedupIndex.Key(key)] = nil }
        for key in changed {
            let k = key
            var d = FetchDescriptor<TokenSample>(
                predicate: #Predicate<TokenSample> { $0.dedupKey == k },
                sortBy: [SortDescriptor(\.persistentModelID, order: .reverse)])
            d.fetchLimit = 1
            entries[DedupIndex.Key(key)] = try store.fetch(d).first?.outputTokens
        }
        var newest = FetchDescriptor<TokenSample>(
            sortBy: [SortDescriptor(\.sampledAt, order: .reverse)])
        newest.fetchLimit = 1
        let watermark = try store.fetch(newest).first?.sampledAt ?? Date(timeIntervalSince1970: 0)
        return .ready(DedupIndex(entries: entries, rowCount: rowCount, watermark: watermark),
                      leftOutUnsaved: true)
    }

    /// Set for a full re-read of history (a `currentScanVersion` bump): a
    /// duplicate of a stored turn that carries pricing detail the stored
    /// row predates is applied to it, through the same rewrite an upgrade
    /// uses. Off for live cycles, where the first copy already carried it.
    public var backfillsPricingDetail = false {
        // Only a full re-read patches, so its keys are spent when it ends.
        didSet { if !backfillsPricingDetail { patchedKeys = [] } }
    }
    /// Keys patched during this re-read, so a turn is patched at most once.
    /// Hashed, like `bestOutputByKey`: a `String` each kept the importer's
    /// copy of every patched turn's key alive for the life of the app (#337).
    private var patchedKeys: Set<DedupIndex.Key> = []

    /// The last Claude Code version string reported to `FormatDrift`.
    private var lastNotedClaudeCodeVersion: String?

    /// Where the observations of each turn this stores or rewrites go, for
    /// the raw archive (#543): the line fields the store doesn't keep. Nil
    /// (tests, diagnostic runs) records nothing. See `ArchiveObservationLedger`.
    public var observationLedger: ArchiveObservationLedger?

    /// Returns true if the entry was inserted, false if it was a
    /// duplicate. Marks `(date, model)` and `(projectPath, date)` dirty
    /// on insert.
    @discardableResult
    public func insert(_ entry: ParsedUsageEntry) throws -> Bool {
        // Builds the dedup map on the first row that could need it. No-op
        // afterwards, and free on a cycle that inserts nothing.
        try ensurePreloaded()
        if let key = entry.dedupKey {
            let hashed = DedupIndex.Key(key)
            if let bestSoFar = bestOutputByKey[hashed] {
                // Seen before. Only a *larger* output means this is the
                // finished message and what we stored was a mid-stream
                // snapshot; anything else is a true duplicate.
                guard entry.breakdown.outputTokens > bestSoFar else {
                    // The same finished copy (equal output, never a smaller
                    // partial one) carrying detail an old row lacks.
                    if backfillsPricingDetail, entry.carriesPricingDetail,
                       entry.breakdown.outputTokens == bestSoFar,
                       pendingUpgrades[key] == nil, patchedKeys.insert(hashed).inserted {
                        pendingUpgrades[key] = entry
                        pendingKinds[key] = .patch
                        observationLedger?.record(entry)
                        stats.patchedPricingDetail += 1
                    }
                    stats.skippedAsDuplicate += 1
                    return false
                }
                // Recorded now, applied in `flush()`. `bestOutputByKey`
                // updates immediately so a third copy compares against what
                // we've decided to keep, not against what's still on disk.
                pendingUpgrades[key] = entry
                pendingKinds[key] = .upgrade
                upgradesKeepingStoredDetail.remove(key)
                bestOutputByKey[hashed] = entry.breakdown.outputTokens
                // The stored output changes, which the index records: an
                // upgrade with no insert behind it still restarts the quiet
                // interval, or a kill after it would find an index whose
                // count matches and whose value is behind the store.
                noteIndexChange()
                // The copy the row becomes, so the reconcile's re-append of
                // it carries the finished line's observations. An entry of
                // its own: until this cycle saves, a sync beside it still
                // reads the stored copy, which keeps its own (the ledger's
                // `Key`).
                observationLedger?.record(entry)
                stats.upgradedFromPartial += 1
                return false
            }
            bestOutputByKey[hashed] = entry.breakdown.outputTokens
        }
        // A new Claude Code version string, first sighting only: comparing to
        // the last one keeps the common row free of any lock or lookup.
        if let version = entry.claudeCodeVersion, version != lastNotedClaudeCodeVersion {
            lastNotedClaudeCodeVersion = version
            FormatDrift.noteClaudeCodeVersion(version)
        }
        let sample = TokenSample(from: entry)
        // Attribute by *when the turn happened*, not by who is logged in
        // now — a cycle picks up transcript lines written before the last
        // switch, and stamping those with the current account would move
        // usage across the boundary that just occurred.
        //
        // The entry's own root decides, not the default login. A root no
        // activation has claimed falls back to the default-login spans, so
        // the ordinary single-profile case is unaffected — but a session
        // pinned to its own `CLAUDE_CONFIG_DIR` is now separable, which is
        // the whole point: with two accounts live at once the timestamp
        // alone has two answers.
        sample.accountId = attributedAccount(
            for: entry, at: sample.sampledAt,
            hashedKey: entry.dedupKey.map { DedupIndex.Key($0) })
        observationLedger?.record(entry)
        try track(inserted: sample)
        return true
    }

    /// Everything an insert does after the row exists: the dedup index's
    /// bookkeeping, every rollup bucket it dirties, the recomputers' pending
    /// lists, and the batch save. One body for a parsed turn and a restored
    /// one (`restore(_:projectPath:)`), so the two can't mark differently.
    private func track(inserted sample: TokenSample) throws {
        context.insert(sample)
        if sample.sampledAt > indexWatermark { indexWatermark = sample.sampledAt }
        noteIndexChange()
        let pair = DateModelPair(date: sample.date, model: sample.model)
        dirtyPairs.insert(pair)
        let path = sample.projectPath ?? ProjectDailyAggregate.unknownProjectPath
        let projectPair = ProjectDatePair(projectPath: path, date: sample.date)
        dirtyProjectDates.insert(projectPair)
        // Hour bucket uses the same user-local calendar that
        // `TokenSample.date` was formatted under, so a sample at
        // 23:30 local lands in (today, 23) — and the next half-hour's
        // sample, even though wall-clock has rolled to tomorrow, will
        // land correctly under (tomorrow, 0). `Calendar.current` is
        // safe to call here; we're on MainActor.
        let hour = Self.localHour(of: sample)
        let hourBucket = DateHourModelTriple(
            date: sample.date, hour: hour, model: sample.model)
        dirtyHourBuckets.insert(hourBucket)
        if let sid = sample.sessionId, !sid.isEmpty {
            dirtySessionIds.insert(sid)
        }
        // Track the sample for the recomputers' fast path. We append
        // until the pair crosses the per-bucket cap, then mark the
        // pair polluted and drop the pending list so future inserts
        // for the same pair don't keep growing it. Polluted pairs fall
        // through to the existing full-recompute path on flush.
        if !pollutedDailyPairs.contains(pair) {
            var list = pendingPairSamples[pair, default: []]
            list.append(sample)
            if list.count > Self.fastPathPendingCap {
                pollutedDailyPairs.insert(pair)
                pendingPairSamples[pair] = nil
            } else {
                pendingPairSamples[pair] = list
            }
        }
        if !pollutedHourBuckets.contains(hourBucket) {
            var list = pendingHourSamples[hourBucket, default: []]
            list.append(sample)
            if list.count > Self.fastPathPendingCap {
                pollutedHourBuckets.insert(hourBucket)
                pendingHourSamples[hourBucket] = nil
            } else {
                pendingHourSamples[hourBucket] = list
            }
        }
        if !pollutedProjectPairs.contains(projectPair) {
            var list = pendingProjectSamples[projectPair, default: []]
            list.append(sample)
            if list.count > Self.fastPathPendingCap {
                pollutedProjectPairs.insert(projectPair)
                pendingProjectSamples[projectPair] = nil
            } else {
                pendingProjectSamples[projectPair] = list
            }
        }
        // Sessions take every new turn as a delta, however many (#177); only
        // the pass's total is bounded.
        if let sid = sample.sessionId, !sid.isEmpty,
           !pollutedSessionIds.contains(sid) {
            if pendingSessionMembers.count >= pendingSessionBudget {
                polluteSession(sid, .cap)
            } else {
                appendPendingSession(sample, sid)
            }
        }
        pendingInsertCount += 1
        stats.inserted += 1
        if pendingInsertCount >= saveBatchSize {
            try context.save()
            pendingInsertCount = 0
        }
    }

    // MARK: - Restoring from the raw archive (#526)

    /// What `restore(_:projectPath:)` did with one archived turn.
    public enum RestoreOutcome: Sendable, Equatable {
        /// The store lacked it: inserted.
        case inserted
        /// The store holds it, with at least the archived output.
        case alreadyStored
        /// The store holds it with LESS output: the archived copy replaces
        /// the stored one (rule 7), in `flush()`, as any upgrade does.
        case upgraded
    }

    /// Accounts the raw archive recorded, by dedup key, for the turns a
    /// restore is about to bring back (#526). Consulted by
    /// `attributedAccount` only while it is non-empty.
    ///
    /// For a transcript turn the archive also holds, read in the same cycle:
    /// a store rebuilt from transcripts attributes history by a trail that
    /// begins at this launch, so every turn before it would come out
    /// unattributed, where the archive kept the account the store attributed
    /// it to at the time. That recorded answer outranks a trail that never
    /// saw the turn happen. Claude Desktop's own records still come first,
    /// as they do for any turn. It is the account as archived: a correction
    /// the store made later never reached the archive (#547).
    private var archivedAccounts: [DedupIndex.Key: String] = [:]

    /// Hand over the archive's recorded accounts before a cycle that re-reads
    /// history and restores from the archive. Account ids repeat across
    /// hundreds of thousands of turns; each distinct one is stored once.
    public func useArchivedAccounts(_ byKey: [String: String]) {
        var interned: [String: String] = [:]
        var out: [DedupIndex.Key: String] = [:]
        out.reserveCapacity(byKey.count)
        for (key, account) in byKey {
            let shared = interned[account] ?? account
            interned[account] = shared
            out[DedupIndex.Key(key)] = shared
        }
        archivedAccounts = out
    }

    /// Done restoring: turns read after this are new, and the archive has
    /// nothing to say about them.
    public func endRestore() {
        archivedAccounts = [:]
        keylessOffered = [:]
    }

    /// The recorded accounts it holds, for tests that check a cycle let go.
    var archivedAccountCount: Int { archivedAccounts.count }

    /// A keyless turn as the archive identifies it: model, instant to the
    /// microsecond (what `sampled_at` keeps), tokens.
    private struct KeylessIdentity: Hashable {
        let micros: Int64
        let model: String
        let breakdown: TokenBreakdown
    }
    /// Keyless archived turns offered this pass, by identity.
    private var keylessOffered: [KeylessIdentity: Int] = [:]

    /// Keys whose pending upgrade came from an archived copy written before
    /// the archive recorded `speed` and `inference_geo` (#352): NULL there is
    /// "not recorded", so `apply` keeps what the stored row says.
    private var upgradesKeepingStoredDetail: Set<String> = []

    /// Bring one turn back from the raw archive (#526), under the same
    /// rules a parsed turn meets: the dedup map decides (rule 1), and a
    /// stored copy with less output is replaced by the larger (rule 7).
    ///
    /// The row is the archived one, field for field: its own `date` and
    /// `localHour` (stored at the original insert, so a restore on a Mac in
    /// another time zone files the turn where it was filed), its account
    /// when the archive recorded one, its thinking tokens as archived (#543;
    /// nil on a row archived before, which the store reads as "not
    /// reported"), and `projectPath` as the caller worked it out. The
    /// archived root and entrypoint attribute it, as they did the scan's turn,
    /// where the archive recorded no account.
    ///
    /// A turn without a dedup key can't be matched by key. It is matched by
    /// what the archive keeps of it (model, microsecond, tokens), as a count:
    /// the n-th archived copy of one is taken when the store holds fewer than
    /// n. Two keyless turns a millisecond apart with equal tokens are two
    /// turns (a real archive holds such pairs), so the instant is matched
    /// exactly, never within a tolerance.
    @discardableResult
    public func restore(_ turn: RestoredTurn, projectPath: String?) throws -> RestoreOutcome {
        try ensurePreloaded()
        let entry = ParsedUsageEntry(
            timestamp: turn.sampledAt, model: turn.model, breakdown: turn.breakdown,
            storedCostUSD: turn.sourceCostUSD, dedupKey: turn.dedupKey, sessionId: turn.sessionId,
            projectPath: projectPath, originalProjectPath: turn.originalProjectPath,
            claudeCodeVersion: turn.ccVersion, rootPath: turn.rootPath, entrypoint: turn.entrypoint,
            speed: turn.speed, inferenceGeo: turn.inferenceGeo, thinkingTokens: turn.thinkingTokens)
        var hashed: DedupIndex.Key?
        if let key = turn.dedupKey {
            let k = DedupIndex.Key(key)
            hashed = k
            if let bestSoFar = bestOutputByKey[k] {
                guard turn.breakdown.outputTokens > bestSoFar else {
                    markForRebuild(alreadyStored: turn, projectPath: projectPath)
                    return .alreadyStored
                }
                pendingUpgrades[key] = entry
                if turn.detailRecorded {
                    upgradesKeepingStoredDetail.remove(key)
                } else {
                    upgradesKeepingStoredDetail.insert(key)
                }
                bestOutputByKey[k] = turn.breakdown.outputTokens
                pendingKinds[key] = .restore
                noteIndexChange()
                stats.upgradedFromPartial += 1
                return .upgraded
            }
            bestOutputByKey[k] = turn.breakdown.outputTokens
        } else {
            let identity = KeylessIdentity(
                micros: Self.micros(turn.sampledAt), model: turn.model, breakdown: turn.breakdown)
            keylessOffered[identity, default: 0] += 1
            if try storedTwins(of: identity, near: turn.sampledAt) >= keylessOffered[identity, default: 0] {
                markForRebuild(alreadyStored: turn, projectPath: projectPath)
                return .alreadyStored
            }
        }
        let sample = TokenSample(from: entry)
        sample.date = turn.date
        if turn.localHour >= 0 { sample.localHour = turn.localHour }
        sample.accountId = turn.accountId
            ?? attributedAccount(for: entry, at: turn.sampledAt, hashedKey: hashed)
        try track(inserted: sample)
        return .inserted
    }

    /// A turn the store already holds, on a day the launch check flagged:
    /// its buckets are rebuilt from the samples all the same.
    ///
    /// The check counts the store's side from the hourly rollup, so a day it
    /// flags that turns out whole by key has rollups behind its samples by
    /// definition. The real case: a quit part-way through a restore, after
    /// batch saves committed the day's turns and before the cycle built
    /// their rollups. A clean quit then writes the dedup index, so the next
    /// launch loads it and gets no free integrity check, and the daily one
    /// can be most of a day off. Left unmarked, that launch recorded the
    /// day as checked with no rollups at all, History lacked it until the
    /// daily read, and `ArchiveSync`'s hourly check, seeing more archived
    /// turns than rollup rows, asked for a full reconcile every half hour.
    ///
    /// Marked as a recovery drain marks (`addDirty*`): polluted, so each
    /// bucket is rebuilt from its samples rather than added to. Four set
    /// inserts per turn; the rebuild is only the flagged days' buckets. They
    /// are the archived turn's, which are the stored row's whenever a restore
    /// inserted it (the archived date, hour and project). A transcript copy
    /// filed under another date (a rebuild in another time zone) is the one
    /// way they differ, and rebuilding a bucket from its samples is right
    /// whatever it holds.
    private func markForRebuild(alreadyStored turn: RestoredTurn, projectPath: String?) {
        let pair = DateModelPair(date: turn.date, model: turn.model)
        dirtyPairs.insert(pair)
        pollutedDailyPairs.insert(pair)
        let hour = turn.localHour >= 0 ? turn.localHour : Self.localHour(of: turn.sampledAt)
        let hourBucket = DateHourModelTriple(date: turn.date, hour: hour, model: turn.model)
        dirtyHourBuckets.insert(hourBucket)
        pollutedHourBuckets.insert(hourBucket)
        let projectPair = ProjectDatePair(
            projectPath: projectPath ?? ProjectDailyAggregate.unknownProjectPath, date: turn.date)
        dirtyProjectDates.insert(projectPair)
        pollutedProjectPairs.insert(projectPair)
        if let sid = turn.sessionId, !sid.isEmpty {
            dirtySessionIds.insert(sid)
            polluteSession(sid, .restore)
        }
    }

    /// Stored keyless rows with this identity. Looked up on the `sampledAt`
    /// index (a millisecond either side, then matched to the microsecond),
    /// and the context's unsaved rows count, so a copy read from a transcript
    /// earlier in the cycle, or restored earlier in this pass, is found.
    private func storedTwins(of identity: KeylessIdentity, near instant: Date) throws -> Int {
        let low = instant.addingTimeInterval(-0.001)
        let high = instant.addingTimeInterval(0.001)
        let model = identity.model
        let candidates = try context.fetch(FetchDescriptor<TokenSample>(
            predicate: #Predicate<TokenSample> {
                $0.sampledAt >= low && $0.sampledAt <= high && $0.model == model
            }))
        return candidates.filter {
            $0.dedupKey == nil && $0.breakdown == identity.breakdown
                && Self.micros($0.sampledAt) == identity.micros
        }.count
    }

    /// `sampled_at` as the archive keeps it: whole microseconds, truncated
    /// (`ArchiveRow.micros` in the app, which writes it).
    private static func micros(_ date: Date) -> Int64 {
        Int64(date.timeIntervalSince1970 * 1_000_000)
    }

    /// Apply every upgrade collected this cycle in a single pass.
    ///
    /// One fetch, filtered in memory, instead of a query per row — and the
    /// materialized rows are released as soon as this returns, which is the
    /// whole point. `propertiesToFetch` can't help here: applying an upgrade
    /// writes six columns and reads four more for bucket invalidation.
    ///
    /// Every bucket the old numbers fed has to be invalidated too. The rollup
    /// recomputers have a fast path that *adds* pending samples onto the
    /// existing aggregate; that's a delta, and a delta is wrong when a row
    /// already counted changes underneath it. Marking the affected buckets
    /// polluted forces the full-recompute path for exactly those.
    /// Above this many pending upgrades, one full scan beats an indexed
    /// lookup each. Live cycles sit far below it; a repair sits far above.
    private static let bulkUpgradeThreshold = 32

    private func applyPendingUpgrades() throws {
        guard !pendingUpgrades.isEmpty else { return }
        let wanted = pendingUpgrades
        var applied: Set<String> = []

        // Two strategies, because the two call shapes are wildly different —
        // the same lesson `saveCursors` taught. A live cycle upgrades a
        // handful of streamed messages, where an indexed lookup each is
        // ideal. A repair upgrades ~18k, where one scan wins.
        //
        // Scanning unconditionally cost **9,859 ms of a 10,089 ms cycle** on a
        // 191k-row store, because live streaming means almost every cycle has
        // an upgrade pending. Fetching per key unconditionally was the
        // previous bug in the other direction: 98% CPU and >2 GB resident
        // during a repair.
        if wanted.count < Self.bulkUpgradeThreshold {
            for key in wanted.keys {
                let k = key
                var d = FetchDescriptor<TokenSample>(
                    predicate: #Predicate<TokenSample> { $0.dedupKey == k })
                d.fetchLimit = 1
                if let row = try context.fetch(d).first, let entry = wanted[k] {
                    applyIfAhead(entry, to: row, key: k)
                    applied.insert(k)
                }
            }
        } else {
            // The scan. One `fetch` of the whole table held every TokenSample
            // at once, in the scan context — the one that lives as long as the
            // app — to rewrite a fraction of them; on a real-store upgrade the
            // footprint rose ~3 GB during that pass and stayed (#327). Batching
            // it with `enumerate` still peaked at 3.6 GB (#338). Rows
            // inserted this pass aren't on disk yet, so they come from the
            // context first, and `applied` keeps the walk from rewriting any
            // row twice.
            for case let sample as TokenSample in context.insertedModelsArray {
                guard let key = sample.dedupKey, let entry = wanted[key],
                      applied.insert(key).inserted else { continue }
                applyIfAhead(entry, to: sample, key: key)
            }
            // Found with a slim read-only walk, then written through this
            // context, not `ModelWalk.update`: the rollups read an upgraded
            // row back through the instances this context holds — the pending
            // lists, `SessionUpgrade.new`, the `===` test in `apply` — so the
            // write has to land on those, and stay pending until the cycle's
            // save like the rest of it. `model(for:)` returns the instance this
            // context holds where there is one (as `enumerate` here did) and a
            // fault otherwise, so only the rows actually upgraded are ever
            // materialized here: 18,945 upgrades on a 757,909-row copy peaked
            // at 285 MB. Walk order is `enumerate`'s, so the first stored row
            // under a key is still the one upgraded.
            var keyOnly = FetchDescriptor<TokenSample>()
            keyOnly.propertiesToFetch = [\.dedupKey]
            var found: [(key: String, id: PersistentIdentifier)] = []
            try ModelWalk.forEach(keyOnly, in: context.container, pageSize: walkPageSize) { sample in
                guard let key = sample.dedupKey, wanted[key] != nil else { return }
                found.append((key, sample.persistentModelID))
            }
            for (key, id) in found where !applied.contains(key) {
                guard let entry = wanted[key],
                      let sample = context.model(for: id) as? TokenSample else { continue }
                applied.insert(key)
                applyIfAhead(entry, to: sample, key: key)
            }
        }
        pendingUpgrades.removeAll(keepingCapacity: false)
        pendingKinds.removeAll()
        upgradesKeepingStoredDetail.removeAll()
    }

    /// Apply a decided upgrade or patch, unless the row the store holds
    /// already has at least what it would write (#653).
    ///
    /// The decision was taken against `bestOutputByKey`, and the map can be
    /// BEHIND the store. An index written before an upgrade was saved still
    /// loads after a hard kill: an upgrade changes no row count, which is all
    /// `DedupIndex.isValid` can check. A walk over duplicate rows leaves a key
    /// at the last row's output, not the largest. Against a value behind the
    /// store, a later copy with less output than the stored finished one
    /// reads as an upgrade, and applying it would put a mid-stream snapshot
    /// back over the finished turn (rule 7). The row is in hand here, so the
    /// store decides, as a map in step with it would have:
    ///
    /// - an upgrade or a restore with more output than the row stands;
    /// - a patch stands at the row's own output;
    /// - anything else is a duplicate. An upgrade at the row's output is a
    ///   patch where one would have been (`insert`'s rule); a restore of a
    ///   turn the store holds marks its buckets for a rebuild, as `restore`
    ///   does for one it finds stored.
    ///
    /// With the map in step with the store, only the first two occur.
    private func applyIfAhead(_ entry: ParsedUsageEntry, to row: TokenSample, key: String) {
        let output = entry.breakdown.outputTokens
        let stored = row.outputTokens
        let hashed = DedupIndex.Key(key)
        let applies: Bool
        switch pendingKinds[key] ?? .upgrade {
        case .patch:
            applies = output == stored
            if !applies {
                stats.patchedPricingDetail -= 1
                patchedKeys.remove(hashed)
            }
        case .upgrade:
            if output > stored {
                applies = true
            } else {
                stats.upgradedFromPartial -= 1
                if output == stored, backfillsPricingDetail, entry.carriesPricingDetail,
                   patchedKeys.insert(hashed).inserted {
                    stats.patchedPricingDetail += 1
                    applies = true
                } else {
                    stats.skippedAsDuplicate += 1
                    applies = false
                }
            }
        case .restore:
            applies = output > stored
            if !applies {
                stats.upgradedFromPartial -= 1
                markBucketsDirty(for: row)
            }
        }
        guard applies else {
            bestOutputByKey[hashed] = max(bestOutputByKey[hashed] ?? 0, stored)
            upgradesKeepingStoredDetail.remove(key)
            stats.keptStoredOverBehindMap += 1
            return
        }
        apply(entry, to: row)
    }

    /// Overwrite a stored row with the copy that supersedes it, and invalidate
    /// every bucket its old numbers fed. See `applyPendingUpgrades`.
    private func apply(_ entry: ParsedUsageEntry, to sample: TokenSample) {
        // What the partial copy contributed, before it is overwritten.
        let old = SampleSnapshot.Row(
            date: sample.date, model: sample.model, projectPath: sample.projectPath,
            sessionId: sample.sessionId, sampledAt: sample.sampledAt,
            localHour: sample.localHour, ccVersion: sample.ccVersion,
            breakdown: sample.breakdown, sourceCostUSD: sample.sourceCostUSD,
            accountId: sample.accountId, speed: sample.speed,
            inferenceGeo: sample.inferenceGeo)
        sample.inputTokens = entry.breakdown.inputTokens
        sample.outputTokens = entry.breakdown.outputTokens
        sample.cacheReadTokens = entry.breakdown.cacheReadTokens
        sample.cacheCreation5mTokens = entry.breakdown.cacheCreation5mTokens
        sample.cacheCreation1hTokens = entry.breakdown.cacheCreation1hTokens
        sample.sourceCostUSD = entry.storedCostUSD
        // An archived copy from before #352 recorded neither; NULL there is
        // "not recorded", and the stored row's markers stand (#526).
        let keepsStoredDetail = sample.dedupKey
            .map { upgradesKeepingStoredDetail.remove($0) != nil } ?? false
        if !keepsStoredDetail {
            sample.speed = entry.speed
            sample.inferenceGeo = entry.inferenceGeo
        }
        // The finished copy's value replaces the mid-stream one's (rule 7).
        sample.thinkingTokens = entry.thinkingTokens

        let pair = DateModelPair(date: sample.date, model: sample.model)
        dirtyPairs.insert(pair)
        pollutedDailyPairs.insert(pair)
        pendingPairSamples[pair] = nil

        let path = sample.projectPath ?? ProjectDailyAggregate.unknownProjectPath
        let projectPair = ProjectDatePair(projectPath: path, date: sample.date)
        dirtyProjectDates.insert(projectPair)
        pollutedProjectPairs.insert(projectPair)
        pendingProjectSamples[projectPair] = nil

        let hourBucket = DateHourModelTriple(
            date: sample.date, hour: Self.localHour(of: sample), model: sample.model)
        dirtyHourBuckets.insert(hourBucket)
        pollutedHourBuckets.insert(hourBucket)
        pendingHourSamples[hourBucket] = nil

        // The session takes the upgrade as a delta. The day, hour and
        // project buckets above are still rebuilt: one turn's bucket is
        // tens of milliseconds, where a long session is most of a second.
        if let sid = sample.sessionId, !sid.isEmpty {
            dirtySessionIds.insert(sid)
            if pollutedSessionIds.contains(sid) {
                // Rebuilt from its samples anyway.
            } else if pendingSessionMembers.contains(ObjectIdentifier(sample)) {
                // Inserted this pass: the pending add already reads the
                // finished counts off the same object, so a delta too
                // would count the upgrade twice.
            } else {
                pendingSessionUpgrades[sid, default: []]
                    .append(SessionUpgrade(old: old, new: sample))
            }
        }
    }

    /// Hourly rows with no samples behind them, drained once. The caller
    /// marks them for rebuild (`addDirtyHourBuckets`): the hourly recomputer
    /// deletes a bucket it finds empty, per-account rows included, and
    /// rebuilds one that has gained a sample since it was found. Left alone
    /// they make every hourly total read high.
    public func consumeStrandedHourBuckets() -> Set<DateHourModelTriple> {
        let out = strandedHourBuckets
        strandedHourBuckets = []
        return out
    }

    /// Rollup rows that exist but whose totals disagree with their samples,
    /// drained once per check (#405). The caller marks them for a rebuild.
    public func consumeStaleBuckets() -> (daily: Set<DateModelPair>, project: Set<ProjectDatePair>,
                                         hourly: Set<DateHourModelTriple>, sessions: Set<String>) {
        defer {
            staleAggregatePairs = []
            staleProjectAggregatePairs = []
            staleHourBuckets = []
            staleSessionIds = []
        }
        return (staleAggregatePairs, staleProjectAggregatePairs, staleHourBuckets, staleSessionIds)
    }

    /// Whether a rollup row holds `totals`: tokens and, where the row counts
    /// them, samples exactly; cost to within float summation. The rollup's
    /// cost is the same per-sample costs added in another order (the fast
    /// path adds each new turn to the stored total), so it can differ in the
    /// last bits; a turn the row lacks moves it by far more.
    static func rollup(tokens: TokenBreakdown, costUSD: Double, sampleCount: Int?,
                       matches totals: StoredBuckets.Totals, compareCost: Bool) -> Bool {
        guard tokens == totals.tokens else { return false }
        if let sampleCount, sampleCount != totals.rows { return false }
        guard compareCost else { return true }
        return abs(costUSD - totals.costUSD)
            <= 1e-6 + 1e-9 * max(abs(costUSD), abs(totals.costUSD))
    }

    /// Set when the daily check ran — `checkIntegrity` against the daily
    /// read's sums — and the coordinator hasn't been told yet. It records the
    /// check as done when it drains this. A dedup rebuild's walk fills the
    /// presence sets only and leaves it unset, so the read still runs (#405).
    public private(set) var integrityCheckUnreported = false

    public func consumeIntegrityCheck() -> Bool {
        defer { integrityCheckUnreported = false }
        return integrityCheckUnreported
    }

    /// Reset the batching counter. The coordinator calls this after the
    /// scan loop emits its last entry — it's the signal that pending
    /// inserts will be committed by the cycle's terminal save (or by
    /// the recomputer pass that follows). Within a single ModelContext,
    /// fetches already see uncommitted inserts, so the recomputers
    /// don't need a save here to read them.
    ///
    /// Without the reset, `pendingInsertCount` would accumulate across
    /// cycles (the terminal save lives in the coordinator, not here)
    /// and start tripping the saveBatchSize threshold mid-insert on
    /// every cycle, defeating the "one save per cycle" goal.
    public func flush() throws {
        try applyPendingUpgrades()
        pendingInsertCount = 0
    }

    /// Reset the dirty-pair tracking once a recompute pass has COMMITTED.
    /// Doesn't touch `seenDedupKeys` — those persist across the persister's
    /// lifetime so subsequent inserts in the same session stay
    /// idempotent.
    ///
    /// Also clears the per-cycle pending-sample dictionaries + their
    /// polluted-pair shadow sets. The recomputers read these during
    /// the cycle's tail to decide between the incremental fast path
    /// and a full recompute; once the cycle's terminal save lands,
    /// they've served their purpose.
    ///
    /// Call it only after that save. Clearing at the START of a pass is what
    /// used to lose marks: a cycle that died before its save left buckets
    /// marked and unbuilt, and the next cycle's opening clear threw the
    /// marks away with nothing left to rebuild those buckets, ever. See
    /// `carryOverUnfinishedMarks`, which is what a pass opens with instead.
    public func clearDirtyPairs() {
        dirtyPairs.removeAll()
        dirtyProjectDates.removeAll()
        dirtyHourBuckets.removeAll()
        dirtySessionIds.removeAll()
        pendingPairSamples.removeAll()
        pendingHourSamples.removeAll()
        pendingProjectSamples.removeAll()
        clearPendingSessions()
        pollutedDailyPairs.removeAll()
        pollutedHourBuckets.removeAll()
        pollutedProjectPairs.removeAll()
        pollutedSessionIds.removeAll()
    }

    /// The alias migration's half of `clearDirtyPairs`: it rebuilds only the
    /// project and session rollups (re-canonicalizing never moves a sample's
    /// date, hour or model), so those are the only marks it may clear. Any
    /// daily or hourly marks a failed cycle left behind stay for the next
    /// cycle to rebuild.
    public func clearDirtyProjectAndSessionMarks() {
        dirtyProjectDates.removeAll()
        dirtySessionIds.removeAll()
        pendingProjectSamples.removeAll()
        clearPendingSessions()
        pollutedProjectPairs.removeAll()
        pollutedSessionIds.removeAll()
    }

    /// Mark one session polluted, counting why the first time it is marked
    /// in this pass. Its pending turns and upgrades go: the recomputer
    /// rebuilds it from its samples, which include them, and they no longer
    /// count against `pendingSessionBudget`.
    private func polluteSession(_ sid: String, _ reason: SessionPollution) {
        if pollutedSessionIds.insert(sid).inserted {
            stats.sessionPollution[reason.rawValue, default: 0] += 1
        }
        dropPendingSession(sid)
    }

    private func appendPendingSession(_ sample: TokenSample, _ sid: String) {
        pendingSessionSamples[sid, default: []].append(sample)
        pendingSessionMembers.insert(ObjectIdentifier(sample))
    }

    /// The members go with the list. An identity left behind could outlive
    /// its sample, and a stored row given the same address would then pass
    /// `apply` as a turn inserted this pass, and lose its upgrade's delta.
    private func dropPendingSession(_ sid: String) {
        if let dropped = pendingSessionSamples.removeValue(forKey: sid) {
            for sample in dropped { pendingSessionMembers.remove(ObjectIdentifier(sample)) }
        }
        pendingSessionUpgrades[sid] = nil
    }

    private func clearPendingSessions() {
        pendingSessionSamples.removeAll()
        pendingSessionMembers.removeAll()
        pendingSessionUpgrades.removeAll()
    }

    /// Open a pass over the dirty sets (a scan cycle or an alias migration).
    ///
    /// Marks are cleared only once the pass that rebuilt them has committed,
    /// so anything still marked here was left by a pass that died before its
    /// save landed. Those buckets are kept, and polluted: the dead pass may
    /// already have added its pending samples to a rollup row in the unsaved
    /// context, so the incremental path would count them twice. Only a
    /// rebuild from the samples is safe. The pending lists go for the same
    /// reason.
    ///
    /// Returns how many marks were carried over, for the scan log.
    @discardableResult
    public func carryOverUnfinishedMarks() -> Int {
        let carried = dirtyPairs.count + dirtyHourBuckets.count
            + dirtyProjectDates.count + dirtySessionIds.count
        guard carried > 0 else { return 0 }
        pollutedDailyPairs.formUnion(dirtyPairs)
        pollutedHourBuckets.formUnion(dirtyHourBuckets)
        pollutedProjectPairs.formUnion(dirtyProjectDates)
        for sid in dirtySessionIds { polluteSession(sid, .carry) }
        pendingPairSamples.removeAll()
        pendingHourSamples.removeAll()
        pendingProjectSamples.removeAll()
        clearPendingSessions()
        return carried
    }

    /// Drain and return the (date, model) pairs that have TokenSamples
    /// but no DailyAggregate. ScanCoordinator calls this once per
    /// persister lifetime and folds the pairs into `dirtyPairs` so the
    /// recomputer rebuilds them. Subsequent calls return an empty set.
    public func consumeMissingAggregatePairs() -> Set<DateModelPair> {
        let pairs = missingAggregatePairs
        missingAggregatePairs.removeAll()
        return pairs
    }

    /// Drain and return the (project, date) pairs missing
    /// `ProjectDailyAggregate` rows at persister-init time. Same one-
    /// shot semantics as `consumeMissingAggregatePairs()`. The
    /// non-empty case fires on first scan after the schema is
    /// extended; subsequent scans see no gaps and return empty.
    public func consumeMissingProjectAggregatePairs() -> Set<ProjectDatePair> {
        let pairs = missingProjectAggregatePairs
        missingProjectAggregatePairs.removeAll()
        return pairs
    }

    /// Drain and return the (date, hour, model) triples missing
    /// `HourlyAggregate` rows at persister-init time. Same one-shot
    /// semantics as the other `consumeMissing*` drains. Non-empty on
    /// first scan after the schema is extended (bootstrap of the new
    /// rollup); empty on subsequent scans.
    public func consumeMissingHourBuckets() -> Set<DateHourModelTriple> {
        let triples = missingHourBuckets
        missingHourBuckets.removeAll()
        return triples
    }

    /// Drain and return session ids with TokenSamples but no
    /// `SessionInfo` row at persister-init time. Same one-shot semantics
    /// as the other missing-* drains. The non-empty case fires on first
    /// scan after the SessionInfo recomputer is wired in; subsequent
    /// scans see no gaps and return empty.
    public func consumeMissingSessionIds() -> Set<String> {
        let ids = missingSessionIds
        missingSessionIds.removeAll()
        return ids
    }

    /// Merge external pairs into the dirty set. Only used to fold
    /// `missingAggregatePairs` into `dirtyPairs` from ScanCoordinator;
    /// in normal operation pairs are added by `insert(_:)`.
    ///
    /// Pollutes each pair so the recomputer's incremental fast path
    /// won't apply — these pairs need a full re-aggregation because
    /// either there's no `DailyAggregate` row yet (recovery drain) or
    /// the existing row's cost numbers were computed under buggy logic
    /// (`markEverySampleDirty` after a cost-version bump). The pending
    /// sample list from a co-occurring `insert(_:)` is partial in both
    /// cases and would land the wrong total if added blindly.
    public func addDirtyPairs(_ pairs: Set<DateModelPair>) {
        dirtyPairs.formUnion(pairs)
        pollutedDailyPairs.formUnion(pairs)
    }

    /// Merge external project-date pairs into the dirty set. Symmetric
    /// to `addDirtyPairs(_:)` for the project rollup path. Pollutes
    /// each pair so the project recomputer's fast path won't apply —
    /// same reasoning as `addDirtyPairs(_:)`.
    public func addDirtyProjectDates(_ pairs: Set<ProjectDatePair>) {
        dirtyProjectDates.formUnion(pairs)
        pollutedProjectPairs.formUnion(pairs)
    }

    /// Merge external hour-bucket triples into the dirty set. Symmetric
    /// to `addDirtyPairs(_:)` for the hourly rollup path. Used to fold
    /// `missingHourBuckets` into `dirtyHourBuckets` from ScanCoordinator.
    /// Pollutes each triple — same reasoning as `addDirtyPairs(_:)`.
    public func addDirtyHourBuckets(_ triples: Set<DateHourModelTriple>) {
        dirtyHourBuckets.formUnion(triples)
        pollutedHourBuckets.formUnion(triples)
    }

    /// Merge external session ids into the dirty set. Symmetric to
    /// `addDirtyPairs(_:)` for the SessionInfo rollup path. Pollutes
    /// each session id so the recomputer's fast path won't apply —
    /// the existing `SessionInfo` row's `topModel` / cumulative
    /// columns can't be trusted under recovery semantics.
    public func addDirtySessionIds(_ ids: Set<String>, reason: SessionPollution = .recovery) {
        dirtySessionIds.formUnion(ids)
        for sid in ids { polluteSession(sid, reason) }
    }

    /// Collapse turns that got stored more than once.
    ///
    /// A `dedupKey` identifies one billable turn, so two rows carrying the
    /// same one means the same turn was counted twice — inflating tokens and
    /// cost for whatever day it lands on. The dedup guard exists to make this
    /// impossible, and it does now; what's left is residue from before it was
    /// right. Found on a real store as **126 byte-identical pairs** from
    /// 2026-05-06/07, reported by `make verify-data`.
    ///
    /// This is the ONE place Pacer removes raw rows, and it is not retention:
    /// nothing observed is lost, because the row kept and the rows dropped
    /// describe the same turn, and the raw archive, which it never touches,
    /// keeps its one copy of it. Which one is kept is the copy
    /// `ParsedUsageEntry.isKept` picks (rule 7), as far as a stored row can
    /// show it: the most output (no row stores the completeness flag
    /// `supersedes` prefers first, and a partial streamed copy is by
    /// definition the one with less output), then the earliest, then the
    /// lowest row id, where `isKept` compares file paths no row stores. So
    /// this is correct even for pairs that aren't identical, such as a partial
    /// streamed copy that survived alongside its finished one.
    /// `StoreDuplicates` and the archive's reconcile follow the same copy.
    ///
    /// Deliberately NOT predicate-driven: an `IN` over the duplicated keys is
    /// the shape that crashes SwiftData's expression compiler (AGENTS.md
    /// bug list), so both passes walk and filter in memory. It runs once per
    /// meta version, and again at most once a day while the archive's hourly
    /// check finds a duplicate (#487), so on a healthy store the two walks
    /// cost nothing ongoing.
    ///
    /// `stopIf` is asked every few hundred rows of both walks, and a yes
    /// throws `RepairStopped` with nothing deleted: the walks take about a
    /// minute on a real 1.26M-row store, all of it on the scan actor, which
    /// a quit would otherwise wait out.
    @discardableResult
    public func repairDuplicateSamples(stopIf shouldStop: () -> Bool = { false }) throws -> Int {
        // Pass 1: which keys appear more than once. Two Sets rather than a
        // dictionary of rows — the table doesn't fit in memory twice.
        var seen: Set<String> = []
        var duplicated: Set<String> = []
        var keyOnly = FetchDescriptor<TokenSample>()
        keyOnly.propertiesToFetch = [\.dedupKey]
        // Every 256 rows, the first included: a few milliseconds of walking.
        var walked = 0
        func checkStop() throws {
            defer { walked += 1 }
            if walked & 255 == 0, shouldStop() { throw RepairStopped() }
        }
        // Read-only, so paged through throwaway contexts (#337); the turns
        // this cycle hasn't saved yet are in the context, not the store.
        func note(_ sample: TokenSample) {
            guard let key = sample.dedupKey, !key.isEmpty else { return }
            if !seen.insert(key).inserted { duplicated.insert(key) }
        }
        try ModelWalk.forEach(keyOnly, in: context.container, pageSize: walkPageSize) { sample in
            try checkStop()
            note(sample)
        }
        for case let sample as TokenSample in context.insertedModelsArray { note(sample) }
        guard !duplicated.isEmpty else { return 0 }

        // Pass 2: gather only the offending rows, keep the best of each.
        //
        // Found by the same kind of read-only walk (#338) and resolved here,
        // so the deletes stay pending in this context with the rest of the
        // cycle — committed by its save, together with the repair's version
        // mark — and nothing is deleted while a walk is still paging. With
        // `enumerate` this pass peaked at 3.7 GB on a 773k-row copy holding
        // 15k duplicates; found this way, 292 MB. Each
        // key's rows keep `enumerate`'s order, which breaks the keeper's ties.
        // Like `enumerate`, this sees saved rows only: an unsaved copy is not
        // gathered, though pass 1 counts it.
        var ids: [String: [PersistentIdentifier]] = [:]
        try ModelWalk.forEach(keyOnly, in: context.container, pageSize: walkPageSize) { sample in
            try checkStop()
            guard let key = sample.dedupKey, duplicated.contains(key) else { return }
            ids[key, default: []].append(sample.persistentModelID)
        }
        var groups: [String: [TokenSample]] = [:]
        for (key, rows) in ids {
            groups[key] = rows.compactMap { context.model(for: $0) as? TokenSample }
        }

        var removed = 0
        for (_, rows) in groups where rows.count > 1 {
            // Largest output wins, then the earliest row so the choice is
            // deterministic across runs. `TokenSample` doesn't store the
            // completeness flag `ParsedUsageEntry.supersedes` prefers — it
            // isn't needed here, because a partial streamed copy is by
            // definition the one with FEWER output tokens.
            let keeper = rows.dropFirst().reduce(rows[0]) { best, row in
                if row.outputTokens != best.outputTokens {
                    return row.outputTokens > best.outputTokens ? row : best
                }
                return best.sampledAt <= row.sampledAt ? best : row
            }
            for row in rows where row !== keeper {
                markBucketsDirty(for: row)
                context.delete(row)
                removed += 1
            }
            markBucketsDirty(for: keeper)
            // The walk left the map at the last row's output, which may be a
            // partial copy's; the keeper is what the store holds now.
            if let key = keeper.dedupKey {
                let k = DedupIndex.Key(key)
                bestOutputByKey[k] = max(bestOutputByKey[k] ?? 0, keeper.outputTokens)
            }
        }
        // Counted turns are gone: the per-account totals count again. And the
        // keyed row count moved, so the index on disk no longer loads.
        if removed > 0 {
            AccountTotalsStore.shared.invalidate()
            noteIndexChange()
        }
        return removed
    }

    /// `repairDuplicateSamples` was told to stop part-way.
    public struct RepairStopped: Error {}

    /// Fold one sample's four rollup buckets into the dirty+polluted sets.
    /// Shared so the repair can't mark a different set than the walk does.
    private func markBucketsDirty(for sample: TokenSample) {
        let pair = DateModelPair(date: sample.date, model: sample.model)
        dirtyPairs.insert(pair)
        pollutedDailyPairs.insert(pair)
        let path = sample.projectPath ?? ProjectDailyAggregate.unknownProjectPath
        let projectPair = ProjectDatePair(projectPath: path, date: sample.date)
        dirtyProjectDates.insert(projectPair)
        pollutedProjectPairs.insert(projectPair)
        let hourBucket = DateHourModelTriple(
            date: sample.date, hour: Self.localHour(of: sample), model: sample.model)
        dirtyHourBuckets.insert(hourBucket)
        pollutedHourBuckets.insert(hourBucket)
        if let sid = sample.sessionId, !sid.isEmpty {
            dirtySessionIds.insert(sid)
            polluteSession(sid, .repair)
        }
    }

    /// Mark every sample-driven aggregate as needing recompute.
    /// Used on startup when ScanCoordinator detects a `costRecomputeVersion`
    /// mismatch — the on-disk aggregates are correct topologically but
    /// were computed with the buggy `sourceCostUSD ?? 0` path, so we
    /// have to rebuild every (date, model), (project, date), and
    /// session bucket from the underlying TokenSamples. Re-uses the
    /// same one-pass scan we already do at preload, just without
    /// subtracting the existing aggregate set.
    /// Force a full rebuild of every bucket these samples touch.
    ///
    /// For edits to rows already stored — an account re-stamp after the trail
    /// is corrected. The buckets are marked *polluted* as well as dirty, for
    /// the same reason `markEverySampleDirty` does: the existing rollup rows
    /// hold the old split, so the fast path's incremental add would compound
    /// it rather than replace it.
    /// The account a new turn belongs to.
    ///
    /// A session Claude Desktop recorded belongs to the account Desktop
    /// recorded, whatever the trail says: the trail follows the CLI's login,
    /// and Desktop bills its own (#244). Older Desktop lines carry no
    /// `entrypoint`, so the record is consulted for every turn, not only for
    /// the marked ones.
    ///
    /// A turn marked as Desktop's with no record is left unattributed rather
    /// than handed to the trail. The trail's answer is the CLI's account, which
    /// is exactly the wrong one, and an unattributed row is visibly incomplete
    /// where a misattributed one is invisibly false. If the record turns up
    /// later, the coordinator re-stamps the session.
    ///
    /// A turn read from one of Desktop's agent-mode roots belongs to the org
    /// that root sits under (#250), before anything else is asked: the root is
    /// as decisive as a pinned profile's, and unlike a session record it
    /// cannot be missing for a transcript that exists.
    ///
    /// While a restore runs, the account the raw archive recorded for the turn
    /// comes next (`archivedAccounts`, #526), ahead of the trail.
    private func attributedAccount(for entry: ParsedUsageEntry, at instant: Date,
                                   hashedKey: DedupIndex.Key?) -> String? {
        if let desktopSessions {
            if let org = desktopSessions.account(forAgentRoot: entry.rootPath) { return org }
            if entry.isFromDesktop {
                return desktopSessions.accountForDesktopSession(entry.sessionId)
            }
            if let recorded = desktopSessions.recordedAccount(forSession: entry.sessionId) {
                return recorded
            }
        } else if entry.isFromDesktop {
            return nil
        }
        if !archivedAccounts.isEmpty, let hashedKey, let archived = archivedAccounts[hashedKey] {
            return archived
        }
        return accountTrail.accountId(at: instant, rootPath: entry.rootPath)
    }

    public func markSamplesForRebuild(_ samples: [TokenSample]) {
        for sample in samples {
            let pair = DateModelPair(date: sample.date, model: sample.model)
            dirtyPairs.insert(pair)
            pollutedDailyPairs.insert(pair)
            pendingPairSamples[pair] = nil
            let path = sample.projectPath ?? ProjectDailyAggregate.unknownProjectPath
            let projectPair = ProjectDatePair(projectPath: path, date: sample.date)
            dirtyProjectDates.insert(projectPair)
            pollutedProjectPairs.insert(projectPair)
            pendingProjectSamples[projectPair] = nil
            let hourBucket = DateHourModelTriple(
                date: sample.date, hour: Self.localHour(of: sample), model: sample.model)
            dirtyHourBuckets.insert(hourBucket)
            pollutedHourBuckets.insert(hourBucket)
            pendingHourSamples[hourBucket] = nil
            if let sid = sample.sessionId, !sid.isEmpty {
                dirtySessionIds.insert(sid)
                polluteSession(sid, .restamp)
            }
        }
    }

    public func markEverySampleDirty() throws {
        var descriptor = FetchDescriptor<TokenSample>()
        // sampledAt is needed here too — hour bucket derives from it.
        // Cheap to fetch alongside the existing slim columns and worth
        // the cost; without it the hourly rollup would not rebuild on
        // a cost-recompute version bump and every HourlyAggregate
        // would silently keep its pre-bump cost numbers.
        descriptor.propertiesToFetch = [\.date, \.model, \.projectPath, \.sessionId, \.sampledAt, \.localHour]
        // Straight from SQLite when the store is a file (#335): the saved rows
        // the walk below reads, without a model object per row — on a 744k-row
        // store this walk was most of a rebuild's ~15 s prep, read again by
        // the snapshot moments later. Any surprise in the file and it walks
        // instead; a read that stopped early has marked only real buckets,
        // and the walk marks the rest.
        let readRaw = RawSampleReader.storeURL(of: context.container).map { url in
            RawSampleReader.forEach(storeURL: url) { row in
                markForRebuild(date: row.date, model: row.model, projectPath: row.projectPath,
                               sessionId: row.sessionId, hour: row.localHour)
            }
        } ?? false
        if !readRaw {
            // Paged through throwaway contexts, for the same reason the preload
            // is (#337): marking only reads.
            try ModelWalk.forEach(descriptor, in: context.container, pageSize: walkPageSize) { markForRebuild($0) }
        }
        // The turns this cycle hasn't saved yet aren't in the store, so they
        // are marked from the context.
        for case let sample as TokenSample in context.insertedModelsArray { markForRebuild(sample) }

        // Backfill the stored hour on rows written before the field existed:
        // they carry -1 and would keep deriving — and drifting — otherwise.
        // On a store that has been through this once there is nothing left
        // to match, and the COUNT says so without saving anything.
        var unstamped = FetchDescriptor<TokenSample>(predicate: #Predicate { $0.localHour < 0 })
        guard try context.fetchCount(unstamped) > 0 else { return }
        unstamped.propertiesToFetch = [\.sampledAt, \.localHour]
        // Paged and saved a page at a time (#338): on a store older than the
        // field that is every row, and `enumerate` here kept every one of
        // them pending in this context until the cycle's save (7.3 GB on a
        // 757,909-row copy; 239 MB paged). Stamping takes a row out of the
        // predicate, which the walk's row-id paging doesn't mind (#394).
        // Saved first, as `update` requires. The stamp is the value
        // `localHour(of:)` already derives for a -1 row, so committing it
        // ahead of the rebuild changes no bucket.
        if context.hasChanges { try context.save() }
        try ModelWalk.update(unstamped, in: context.container, owner: context,
                             pageSize: walkPageSize) { sample in
            sample.localHour = Self.localHour(of: sample.sampledAt)
        }
    }

    /// Mark every bucket `sample` feeds dirty AND polluted — see
    /// `markEverySampleDirty`.
    private func markForRebuild(_ sample: TokenSample) {
        markForRebuild(date: sample.date, model: sample.model, projectPath: sample.projectPath,
                       sessionId: sample.sessionId, hour: Self.localHour(of: sample))
    }

    /// `hour` is the stored one, or derived where the row predates it, as
    /// `localHour(of:)` and `SampleSnapshot.Row.localHour` both do.
    private func markForRebuild(date: String, model: String, projectPath: String?,
                                sessionId: String?, hour: Int) {
        let pair = DateModelPair(date: date, model: model)
        dirtyPairs.insert(pair)
        // Pollute so any concurrent insert(_:) in the same cycle
        // doesn't trip the recomputer's fast path. The whole reason
        // this method runs is that the existing aggregate rows
        // have wrong cost — incrementally ADDING to them would
        // compound the error. Full recompute is mandatory.
        pollutedDailyPairs.insert(pair)
        let path = projectPath ?? ProjectDailyAggregate.unknownProjectPath
        let projectPair = ProjectDatePair(projectPath: path, date: date)
        dirtyProjectDates.insert(projectPair)
        pollutedProjectPairs.insert(projectPair)
        let hourBucket = DateHourModelTriple(date: date, hour: hour, model: model)
        dirtyHourBuckets.insert(hourBucket)
        pollutedHourBuckets.insert(hourBucket)
        if let sid = sessionId, !sid.isEmpty {
            dirtySessionIds.insert(sid)
            polluteSession(sid, .all)
        }
    }

    /// Migration: re-canonicalize every existing TokenSample's
    /// `projectPath`. Used on startup when ScanCoordinator detects a
    /// `pathCanonicalizationVersion` mismatch.
    ///
    /// Why this is needed even after a full re-scan: SamplePersister.
    /// insert() de-dupes on `dedupKey` and never updates existing rows
    /// — so a parse-time canonicalizer change doesn't reach
    /// already-stored samples through the normal scan path. We have
    /// to mutate in place.
    ///
    /// Both the OLD and the NEW projectPath are added to dirty
    /// project-date pairs so the recomputer can deletes the old
    /// `agent-…` rollup row and inserts under the canonicalized
    /// parent path. Caller is responsible for triggering the
    /// recomputer.
    @discardableResult
    public func canonicalizeProjectPaths(aliases: [String: String] = [:]) throws -> Int {
        // Paged and saved a page at a time (#338): the first run backfills
        // `originalProjectPath` on every row, and `enumerate` here kept every
        // changed row pending in this context until the cycle's save — the
        // whole table, 7.6 GB on a 757,909-row copy.
        //
        // Saved first, as `update` requires: a page sees only saved rows, and
        // a row this context held pending would be written under it. The
        // coordinator saves straight after this migration anyway, so no commit
        // moves past anything but the walk itself.
        if context.hasChanges { try context.save() }
        var changedCount = 0
        // `continue` becomes `return` — the body is a per-row closure now.
        try ModelWalk.update(FetchDescriptor<TokenSample>(), in: context.container,
                             owner: context, pageSize: walkPageSize) { sample in
            guard let pre = sample.projectPath else { return }
            // Backfill `originalProjectPath` whenever it's nil. The
            // pre-migration `projectPath` is the best historical
            // value we have for this row — for samples inserted
            // before the field existed it IS the original cwd
            // (because canonicalization wasn't applied yet, or was
            // applied identically), and for samples that have
            // already been canonicalized it's the canonical form,
            // which is at least correct as a fallback the
            // drill-down can group by.
            if sample.originalProjectPath == nil {
                sample.originalProjectPath = pre
            }
            let canonical = ProjectPathCanonicalizer.canonicalize(pre, aliases: aliases)
            guard canonical != pre else { return }
            sample.projectPath = canonical
            // Both ends of the change need recompute: the old bucket
            // emptied (so the recomputer deletes it) and the new
            // bucket gets the migrated samples. Both also pollute the
            // project pair — the underlying TokenSample rows shifted
            // buckets, so the existing aggregate's totals no longer
            // reflect what's actually in the new bucket.
            markMoved(sample, from: pre, to: canonical)
            changedCount += 1
        }
        return changedCount
    }

    /// Scoped variant of `canonicalizeProjectPaths` — only touches
    /// samples whose current `projectPath` matches one of the
    /// alias source paths.
    ///
    /// Why both exist: the full walk is needed on
    /// `pathCanonicalizationVersion` bumps (the canonicalizer code
    /// itself changed; every sample needs re-evaluation). For an
    /// alias-fingerprint mismatch driven by a user merge or the
    /// auto-aliaser, only the new sources' samples can have
    /// changed mapping — fetching by predicate on the indexed
    /// `projectPath` column is orders of magnitude faster than
    /// materializing every TokenSample row.
    ///
    /// Does NOT backfill `originalProjectPath` — that's a one-shot
    /// migration handled by the full walk on the version bump.
    @discardableResult
    public func canonicalizeAffectedSamples(aliases: [String: String]) throws -> Int {
        guard !aliases.isEmpty else { return 0 }
        // The aliases dict is keyed by post-worktree-strip source
        // paths. Samples whose `projectPath` matches one of those
        // strings exactly are the only ones that could resolve to a
        // new canonical now.
        //
        // We fetch per-source instead of a single `IN`. SwiftData's
        // SQL generator rejects `sources.contains(sample.projectPath ?? "")`
        // as `bad LHS` — it wraps the optional column in TERNARY and
        // can't put TERNARY on the left of IN. The per-source shape
        // `$0.projectPath == source` is the same predicate used in
        // `ProjectAggregateRecomputer` and uses the projectPath
        // index; with typical alias-dict sizes (dozens of entries)
        // the round-trip cost is negligible.
        var samples: [TokenSample] = []
        for source in aliases.keys {
            let s = source
            // A merge cut short leaves these rows: its turns are saved before
            // their days and sessions are rebuilt.
            for day in try context.fetch(FetchDescriptor<ProjectDailyAggregate>(
                predicate: #Predicate<ProjectDailyAggregate> { $0.projectPath == s })) {
                let canonical = ProjectPathCanonicalizer.canonicalize(s, aliases: aliases)
                addDirtyProjectDates([ProjectDatePair(projectPath: s, date: day.date),
                                      ProjectDatePair(projectPath: canonical, date: day.date)])
            }
            addDirtySessionIds(Set(try context.fetch(FetchDescriptor<SessionInfo>(
                predicate: #Predicate<SessionInfo> { $0.projectPath == s })).map(\.sessionId)), reason: .alias)
            let descriptor = FetchDescriptor<TokenSample>(
                predicate: #Predicate<TokenSample> { $0.projectPath == s }
            )
            samples.append(contentsOf: try context.fetch(descriptor))
        }
        var changedCount = 0
        for sample in samples {
            guard let pre = sample.projectPath else { continue }
            let canonical = ProjectPathCanonicalizer.canonicalize(pre, aliases: aliases)
            guard canonical != pre else { continue }
            sample.projectPath = canonical
            // Same pollution semantics as the full-walk variant —
            // samples are shifting buckets so neither end's existing
            // aggregate represents the post-migration state.
            markMoved(sample, from: pre, to: canonical)
            changedCount += 1
        }
        return changedCount
    }

    /// The way back from an alias: gives the turns merged under a deleted one
    /// to the project they came from, named by the folder each was recorded in.
    ///
    /// `removed` are the deleted aliases, `aliases` the ones left. A turn moves
    /// only if the deleted aliases are why it is where it is, so it stays when
    /// its own folder is the merged project, when its folder was never kept
    /// (`originalProjectPath` holds a merged path on rows older than that
    /// column), and when its project was not its folder (Claude Desktop).
    ///
    /// Paged and saved a page at a time, as `canonicalizeProjectPaths` is: the
    /// project merged into may hold most of the table. A pass cut short between
    /// pages leaves turns moved whose days and sessions nobody rebuilt, so the
    /// turns already back where they belong are marked too. The first time
    /// through there are none.
    @discardableResult
    public func separateSamples(removed: [String: String], aliases: [String: String]) throws -> Int {
        let before = aliases.merging(removed) { _, deleted in deleted }
        let mergedInto = Set(removed.keys.map { ProjectPathCanonicalizer.canonicalize($0, aliases: before) })
        if context.hasChanges { try context.save() }
        var changedCount = 0
        for own in Set(removed.keys.map({ ProjectPathCanonicalizer.canonicalize($0, aliases: aliases) })) {
            var cameFrom: [String: String] = [:]
            var moved = FetchDescriptor<TokenSample>(predicate: #Predicate<TokenSample> { $0.projectPath == own })
            moved.propertiesToFetch = [\.date, \.sessionId, \.originalProjectPath]
            try ModelWalk.forEach(moved, in: context.container, pageSize: walkPageSize) { sample in
                guard let folder = sample.originalProjectPath else { return }
                let merged = cameFrom[folder] ?? ProjectPathCanonicalizer.canonicalize(folder, aliases: before)
                cameFrom[folder] = merged
                if merged != own, mergedInto.contains(merged) { markMoved(sample, from: merged, to: own) }
            }
        }
        for merged in mergedInto {
            // Folders repeat on every turn, and each answer takes a regex.
            var ownProject: [String: String] = [:]
            try ModelWalk.update(
                FetchDescriptor<TokenSample>(predicate: #Predicate<TokenSample> { $0.projectPath == merged }),
                in: context.container, owner: context, pageSize: walkPageSize
            ) { sample in
                guard let folder = sample.originalProjectPath else { return }
                let own: String
                if let known = ownProject[folder] {
                    own = known
                } else {
                    let wasMerged = ProjectPathCanonicalizer.canonicalize(folder, aliases: before) == merged
                    own = wasMerged ? ProjectPathCanonicalizer.canonicalize(folder, aliases: aliases) : merged
                    ownProject[folder] = own
                }
                guard own != merged else { return }
                sample.projectPath = own
                markMoved(sample, from: merged, to: own)
                changedCount += 1
            }
        }
        return changedCount
    }

    /// A stored turn changed project: both projects' days, and its session,
    /// are rebuilt from the samples.
    private func markMoved(_ sample: TokenSample, from old: String, to new: String) {
        for path in [old, new] {
            let pair = ProjectDatePair(projectPath: path, date: sample.date)
            dirtyProjectDates.insert(pair)
            pollutedProjectPairs.insert(pair)
        }
        if let sid = sample.sessionId, !sid.isEmpty {
            dirtySessionIds.insert(sid)
            polluteSession(sid, .alias)
        }
    }

    /// User-local 0–23 hour-of-day for a `sampledAt` instant. Matches
    /// the local-zone semantics of `TokenSample.date` so a (date,
    /// hour) pair always agrees with the row it came from.
    /// `Calendar.current` is cheap on MainActor.
    fileprivate static func localHour(of date: Date) -> Int {
        Calendar.current.component(.hour, from: date)
    }

    /// A sample's local hour, preferring the value stored at insert.
    ///
    /// Deriving it fresh is what let historical buckets drift: the derivation
    /// depends on the calendar in effect at read time, so a DST or timezone
    /// change re-buckets old samples. `-1` marks rows written before the field
    /// existed; those still derive, and the `costRecomputeVersion` walk
    /// backfills them.
    fileprivate static func localHour(of sample: TokenSample) -> Int {
        sample.localHour >= 0 ? sample.localHour : localHour(of: sample.sampledAt)
    }

    private func preloadFromStore() throws {
        // SwiftData materializes every row in a `FetchDescriptor`
        // result as a full `@Model` object by default. With ~500K
        // TokenSample rows on a power user's DB, that's 500K object
        // allocations + 500K Foundation/Core-Data property
        // resolutions just to read five attributes — the dominant
        // cost of the first scan cycle's setup. macOS 14+'s
        // `propertiesToFetch` tells SwiftData to faulting-skip all
        // attributes EXCEPT the listed ones, so reading the un-fetched
        // ones triggers a fault (none of the loops below touch any
        // unlisted attribute).
        //
        // We collect (date, model) and (projectPath, date) pairs in
        // the same pass — free given we already have the row in hand,
        // and it lets us detect missing-aggregate gaps for both
        // rollup tables below.
        var sampleDescriptor = FetchDescriptor<TokenSample>()
        // sampledAt joins the slim column list so we can compute the
        // hour-bucket triple in the same one-pass scan that builds the
        // other dirty/missing sets. Without it the hourly rollup would
        // need a second full fetch — costly during preload for power
        // users with ~500K rows.
        sampleDescriptor.propertiesToFetch = [
            // outputTokens rides along so `bestOutputByKey` knows whether a
            // stored row is a finished message or a mid-stream snapshot
            // that a later scan can still upgrade.
            \.dedupKey, \.date, \.model, \.projectPath, \.sessionId, \.sampledAt, \.outputTokens,
            \.localHour
        ]
        // Fetched through a throwaway context, NOT the persister's own.
        //
        // This walks every TokenSample to build the dedup map and the
        // dirty/missing bucket sets — all plain values. Fetching it through
        // the long-lived context registers all of them there permanently,
        // and SwiftData charges roughly 890 bytes of bookkeeping per row on
        // top of the row itself (backing data, _ModelMetadata, a property
        // snapshot array, an observation registrar, a weak-ref slot). Heap-
        // profiled on a real 189k-row store that was ~500 MB resident at
        // idle, for objects nothing ever reads again.
        //
        // A scratch context frees the lot when it goes out of scope — and
        // `ModelWalk` takes a fresh one per page, because a single context
        // `enumerate`d over the table still peaked at 3.3 GB on a 746k-row
        // store; paged, a whole rebuild peaked at 317 MB (#337).
        var stored = StoredBuckets()
        // The walk covers everything currently stored, so its newest row
        // becomes the index watermark.
        var maxSampledAt = Date(timeIntervalSince1970: 0)
        let tWalk = Date()
        // Paged, not one `fetch`. Instrumented on a real 189k-row store, the
        // eager fetch was **11,564 ms of a 12,545 ms startup** — pure
        // materialization; the loop below is only 853 ms of it and the
        // aggregate-gap queries 128 ms. Each page is released before the next
        // is pulled, so the whole table never exists as objects at once.
        func note(dedupKey: String?, date: String, model: String, projectPath: String?,
                  sessionId: String?, sampledAt: Date, outputTokens: Int64, hour: Int) {
            if sampledAt > maxSampledAt { maxSampledAt = sampledAt }
            if let dedupKey {
                // Seed with what's stored so a finished copy arriving in a
                // later session can still recognise a partial row and
                // upgrade it, not just skip it as a duplicate.
                bestOutputByKey[DedupIndex.Key(dedupKey)] = outputTokens
            }
            stored.note(date: date, model: model, projectPath: projectPath,
                        sessionId: sessionId, hour: hour)
        }
        // Straight from SQLite when the store is a file: one pass over the
        // table on a connection of its own, with no model object per row and
        // no fetch on the coordinator the main thread's reads share. Any
        // surprise in the file and it walks instead; what a read that stopped
        // early noted is real, and the walk notes it again to the same values.
        let readRaw = RawSampleReader.storeURL(of: context.container).map { url in
            RawSampleReader.forEachDedupRow(storeURL: url) { row in
                note(dedupKey: row.dedupKey, date: row.date, model: row.model, projectPath: row.projectPath,
                     sessionId: row.sessionId, sampledAt: row.sampledAt, outputTokens: row.outputTokens,
                     hour: row.localHour)
            }
        } ?? false
        if !readRaw {
            stored = StoredBuckets()
            try ModelWalk.forEach(sampleDescriptor, in: context.container, pageSize: walkPageSize) { sample in
                note(dedupKey: sample.dedupKey, date: sample.date, model: sample.model,
                     projectPath: sample.projectPath, sessionId: sample.sessionId, sampledAt: sample.sampledAt,
                     outputTokens: sample.outputTokens, hour: Self.localHour(of: sample))
            }
        }
        // Computed for this and then never stored, so an index written after
        // a walk with no insert behind it claimed nothing: the next launch
        // read every row back as "newer than the index" through `enumerate`
        // — 880k rows, a 4.4 GB footprint and 86 s on a real store copy.
        if maxSampledAt > indexWatermark { indexWatermark = maxSampledAt }

        let walkMs = Date().timeIntervalSince(tWalk) * 1000
        let tGaps = Date()
        defer {
            // Startup's `prep` phase is the largest cost on a warm store;
            // splitting it means the next person tuning this doesn't guess.
            Log.write("SamplePersister", String(
                format: "preload: %d rows — walk %.0fms · gaps %.0fms",
                stored.rows, walkMs, Date().timeIntervalSince(tGaps) * 1000))
        }
        // Free here: the walk has every sample's buckets in hand.
        try checkIntegrity(against: stored)
    }

    /// Compare the buckets the samples fill against the rollup tables, and
    /// hold what disagrees for the coordinator's drains (`consumeMissing*`,
    /// `consumeStrandedHourBuckets`), which mark it all for a rebuild from
    /// samples (#388).
    ///
    /// `stored` may be older than the rollups it is compared with: the
    /// coordinator reads it off the scan actor while cycles go on writing.
    /// That is safe because nothing here deletes or writes a row. A bucket
    /// that only looks missing or stranded because of the gap is rebuilt from
    /// whatever samples it has by then, and comes out as it was.
    public func checkIntegrity(against stored: StoredBuckets) throws {

        // Pairs that have aggregate rows already are *not* gaps; only
        // the difference needs recompute. Aggregate counts are small
        // (per (date, model) and per (project, date)) but still slim
        // the fetch — `DailyAggregate` carries 10+ numeric columns
        // we don't need here.
        //
        // Where the read summed a bucket (closed days, the daily read only),
        // the row's totals are compared too (#405). A closed day's daily or
        // project row with no samples behind it at all (a quit after an alias
        // rewrite moved them away, before the old row was rebuilt) is stale
        // as well: marked for a rebuild, which removes the empty bucket
        // through the recomputer. Hourly rows with no samples are stranded,
        // below, on every day.
        let compareCost = stored.costBasis != nil
        let closedBefore = stored.totalsBefore
        let sums = closedBefore != nil
        func stale(_ tokens: TokenBreakdown, _ cost: Double, _ count: Int?,
                   _ totals: StoredBuckets.Totals?, date: String?) -> Bool {
            guard let totals else {
                guard let date, let closedBefore else { return false }
                return date < closedBefore
            }
            return !Self.rollup(tokens: tokens, costUSD: cost, sampleCount: count,
                                matches: totals, compareCost: compareCost)
        }
        var aggDesc = FetchDescriptor<DailyAggregate>()
        aggDesc.propertiesToFetch = sums
            ? [\.date, \.model, \.inputTokens, \.outputTokens, \.cacheReadTokens,
               \.cacheCreation5mTokens, \.cacheCreation1hTokens, \.totalCostUSD]
            : [\.date, \.model]
        var aggregatePairs: Set<DateModelPair> = []
        for agg in try context.fetch(aggDesc) {
            let pair = DateModelPair(date: agg.date, model: agg.model)
            aggregatePairs.insert(pair)
            if sums, stale(agg.tokens, agg.totalCostUSD, nil, stored.dailyTotals[pair], date: agg.date) {
                staleAggregatePairs.insert(pair)
            }
        }
        missingAggregatePairs.formUnion(stored.daily.subtracting(aggregatePairs))

        var projAggDesc = FetchDescriptor<ProjectDailyAggregate>()
        projAggDesc.propertiesToFetch = sums
            ? [\.projectPath, \.date, \.inputTokens, \.outputTokens, \.cacheReadTokens,
               \.cacheCreation5mTokens, \.cacheCreation1hTokens, \.totalCostUSD]
            : [\.projectPath, \.date]
        var projectAggregatePairs: Set<ProjectDatePair> = []
        for agg in try context.fetch(projAggDesc) {
            let pair = ProjectDatePair(projectPath: agg.projectPath, date: agg.date)
            projectAggregatePairs.insert(pair)
            if sums, stale(agg.tokens, agg.totalCostUSD, nil, stored.projectTotals[pair], date: agg.date) {
                staleProjectAggregatePairs.insert(pair)
            }
        }
        missingProjectAggregatePairs.formUnion(stored.project.subtracting(projectAggregatePairs))

        var hourAggDesc = FetchDescriptor<HourlyAggregate>()
        hourAggDesc.propertiesToFetch = sums
            ? [\.date, \.hour, \.model, \.inputTokens, \.outputTokens, \.cacheReadTokens,
               \.cacheCreation5mTokens, \.cacheCreation1hTokens, \.totalCostUSD, \.sampleCount]
            : [\.date, \.hour, \.model]
        var hourAggregateTriples: Set<DateHourModelTriple> = []
        for agg in try context.fetch(hourAggDesc) {
            let triple = DateHourModelTriple(date: agg.date, hour: agg.hour, model: agg.model)
            hourAggregateTriples.insert(triple)
            if sums, stale(agg.tokens, agg.totalCostUSD, agg.sampleCount, stored.hourlyTotals[triple],
                           date: nil) {
                staleHourBuckets.insert(triple)
            }
        }
        missingHourBuckets.formUnion(stored.hourly.subtracting(hourAggregateTriples))
        // …and the other direction: hourly rows with no samples behind them.
        //
        // Unlike `date`, which `TokenSample` stores at insert, the hour is
        // DERIVED from `sampledAt` through the current calendar. Anything that
        // shifts that derivation by an hour — a DST boundary, a timezone
        // change, an older build computing it differently — re-buckets a
        // sample and strands the row it used to live in. The recomputer can't
        // clean those up: it only deletes a bucket that is in its dirty set,
        // and a bucket with no samples never gets marked dirty by an insert.
        //
        // Found on a real store as 34 stranded rows carrying 1,915,526 output
        // tokens — the hourly rollup reading ~1% high while the daily rollup,
        // which buckets on the stored `date`, matched the samples exactly.
        // Each stranded row held the sample count belonging to the hour after
        // it, which is the one-hour-shift signature.
        //
        // Only the hourly rollup needs this, and the reason is worth keeping:
        // daily buckets on stored `date`+`model` and SessionInfo on stored
        // `sessionId`, none of which can move. The project rollup DOES bucket
        // on a mutable column, but `canonicalizeProjectPaths` folds the old
        // AND new pair into the dirty set on every rewrite, so its emptied
        // bucket gets deleted the normal way. Hourly was the one key derived
        // at read time with nothing tracking the move. Verified on a real
        // store: 0 stranded daily, 0 project, 0 session.
        //
        // Both sets are already in hand here, so detecting them is free.
        strandedHourBuckets.formUnion(hourAggregateTriples.subtracting(stored.hourly))

        // Sessions are saved in the same cycle as the other rollups, so the
        // same quit leaves them short. One whose rows and samples all end
        // before the summed days do is compared; one still being written is
        // not, by either side (a turn the read saw today, or a row that says
        // it was seen today). A closed row with no samples left is stale.
        var sessDesc = FetchDescriptor<SessionInfo>()
        sessDesc.propertiesToFetch = sums
            ? [\.sessionId, \.lastSeenAt, \.projectPath, \.cumulativeInputTokens, \.cumulativeOutputTokens,
               \.cumulativeCacheReadTokens, \.cumulativeCacheCreation5mTokens,
               \.cumulativeCacheCreation1hTokens, \.cumulativeCostUSD]
            : [\.sessionId]
        var sessionRowIds: Set<String> = []
        for s in try context.fetch(sessDesc) {
            sessionRowIds.insert(s.sessionId)
            guard let closedBefore, !stored.openSessions.contains(s.sessionId) else { continue }
            let lastSeen = TokenSample.formatDate(s.lastSeenAt)
            guard lastSeen < closedBefore else { continue }
            let tokens = TokenBreakdown(
                inputTokens: s.cumulativeInputTokens, outputTokens: s.cumulativeOutputTokens,
                cacheReadTokens: s.cumulativeCacheReadTokens,
                cacheCreation5mTokens: s.cumulativeCacheCreation5mTokens,
                cacheCreation1hTokens: s.cumulativeCacheCreation1hTokens)
            // Its project too: a merge or its undoing moves turns between
            // projects and changes no total.
            let project = stored.sessionProjects[s.sessionId]?.path
            if stale(tokens, s.cumulativeCostUSD, nil, stored.sessionTotals[s.sessionId], date: lastSeen)
                || (project != nil && project != s.projectPath) {
                staleSessionIds.insert(s.sessionId)
            }
        }
        missingSessionIds.formUnion(stored.sessions.subtracting(sessionRowIds))
        // Only a check that compared totals is the daily one: a dedup
        // rebuild's walk compares presence only, and must leave the daily
        // read due, or the totals would wait another day (#405).
        if sums { integrityCheckUnreported = true }
    }
}
