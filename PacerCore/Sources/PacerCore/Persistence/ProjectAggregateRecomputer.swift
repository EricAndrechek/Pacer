import Foundation
import SwiftData

/// Materializes `ProjectDailyAggregate` rows from underlying
/// `TokenSample` rows. Recomputes per `(projectPath, date)` bucket —
/// never the whole table. The `SamplePersister` tracks which buckets
/// got dirtied during a scan and the coordinator hands that set here.
///
/// Counterpart to `AggregateRecomputer`: same bucket-recompute shape,
/// but keyed by project rather than model. Together they keep the
/// view-side rollups instant — Projects view reads
/// `ProjectDailyAggregate` directly, no per-sample iteration.
@ScanActor
public final class ProjectAggregateRecomputer {

    private let container: ModelContainer
    private let context: ModelContext
    private let mode: CostMode
    /// Prices to recompute with; nil = the process-wide `SampleCostCache`.
    /// Tests pin one so a parallel suite installing another ledger can't
    /// change what they compute.
    private let pricing: PricingTable.Snapshot?

    public init(
        container: ModelContainer,
        context: ModelContext,
        mode: CostMode = .auto,
        pricing: PricingTable.Snapshot? = nil
    ) {
        self.container = container
        self.context = context
        self.mode = mode
        self.pricing = pricing
    }

    public struct Stats: Sendable {
        public var pairsRecomputed: Int
        public var aggregatesUpserted: Int
        public var aggregatesDeleted: Int
        /// Mirror of `AggregateRecomputer.Stats.fastPathApplied`. See
        /// that doc for the diagnostic intent.
        public var fastPathApplied: Int = 0
        /// Buckets rebuilt from samples read straight from SQLite
        /// (`RawSampleReader.BucketReader`), not fetched (#653).
        public var rawReads: Int = 0
        /// Of `verifying`, the buckets whose rebuild changed the stored
        /// totals: drift the incremental path had left (#151, #653).
        public var driftFound: Int = 0
        /// Of `verifying`, the buckets rebuilt over a stored row and compared.
        public var driftChecked: Int = 0
    }

    /// Test seam: false sends every rebuild through the SwiftData fetch, the
    /// reference the raw read is held to.
    var readsRaw = true

    /// Above this many dirty pairs we hand off to a background
    /// `@ModelActor` worker so the recompute doesn't block MainActor.
    /// Backfill (always thousands of pairs) takes the bulk path; normal
    /// incremental scans (≤ a couple dozen pairs) stay on the per-pair
    /// main-context path where the predicate-filtered fetches are
    /// cheap and visibility of in-flight inserts is free.
    private static let bulkRecomputeThreshold = 64

    /// Recompute dirty `(projectPath, date)` pairs. `pending` and
    /// `polluted` opt into the incremental fast path — see
    /// `AggregateRecomputer.recompute` for the design. Empty defaults
    /// preserve legacy behavior.
    ///
    /// `verifying`: buckets the live verifier picked and nothing else wrote
    /// this cycle. Their rebuild is compared with the row it replaces, and
    /// `Stats.driftFound` counts the ones that differed.
    @discardableResult
    public func recompute(
        pairs: Set<ProjectDatePair>,
        pending: [ProjectDatePair: [TokenSample]] = [:],
        polluted: Set<ProjectDatePair> = [],
        snapshots: SampleSnapshotCache? = nil,
        verifying: Set<ProjectDatePair> = []
    ) async throws -> Stats {
        var stats = Stats(pairsRecomputed: 0, aggregatesUpserted: 0, aggregatesDeleted: 0)
        if pairs.isEmpty { return stats }
        // One pricing snapshot for every path, per-pair and bulk — see the
        // same comment in `AggregateRecomputer.recompute`.
        let snapshot = pricing ?? SampleCostCache.current()
        if pairs.count >= Self.bulkRecomputeThreshold {
            // See AggregateRecomputer — commit any pending main-context
            // inserts so the background worker's separate context can
            // see them.
            try context.save()
            let worker = ProjectAggregateBulkWorker(modelContainer: container)
            return try await worker.bulkRecompute(
                pairs: pairs, mode: mode, snapshot: snapshot,
                snapshots: snapshots ?? SampleSnapshotCache(container: container))
        }
        var source = ProjectBucketSource(container: container, context: context, enabled: readsRaw)
        for pair in pairs {
            stats.pairsRecomputed += 1
            let pendingForPair = pending[pair] ?? []
            let isPolluted = polluted.contains(pair)
            if !isPolluted, !pendingForPair.isEmpty,
               try fastPathApply(pair: pair, pending: pendingForPair,
                                 snapshot: snapshot, stats: &stats) {
                continue
            }
            try recomputeOne(pair: pair, snapshot: snapshot, source: &source,
                             verifying: verifying.contains(pair), stats: &stats)
        }
        if let failure = source.failure { Self.noteFallback(failure, stats: stats) }
        // No save here — see comment in `AggregateRecomputer.recompute`.
        return stats
    }

    /// The fetch is never wrong, only slower (#653), so a raw read that gave
    /// up would otherwise cost time with nothing to say why: one line per
    /// recompute, and a count by stage (`docs/telemetry-plan.md`, "Project-day
    /// raw read").
    nonisolated static func noteFallback(_ failure: RawSampleReader.ReadFailure, stats: Stats) {
        let rebuilt = stats.pairsRecomputed - stats.fastPathApplied
        Log.write("ProjectAggregate", "raw read gave up (\(failure)): \(rebuilt - stats.rawReads) of "
            + "\(rebuilt) bucket rebuild(s) went through the SwiftData fetch")
        TelemetryCounters.add(fallbackCounter(failure.stage))
    }

    nonisolated static func fallbackCounter(_ stage: RawSampleReader.ReadFailure.Stage) -> String {
        "data.project_raw_read.fallback.\(stage.rawValue)"
    }

    /// Incremental fast path for the project rollup. Unlike the
    /// daily/hourly rollups, this one carries denormalized session +
    /// per-model JSON columns, so the fast path has to decode them,
    /// union the pending samples' contributions in memory, and
    /// re-encode. Even with the round-trip, the savings vs fetching
    /// every TokenSample for the pair (~100ms on a populated bucket)
    /// are large — single-ms typical case once decoded.
    ///
    /// Declines (returns false, so the bucket is rebuilt from its samples)
    /// when the global row or any of the touched account rows cannot be
    /// hydrated exactly — see `ProjectRollupValues.init?(hydrating:)`.
    /// Everything is read and checked before anything is written, so a
    /// decline leaves the rows as they were.
    private func fastPathApply(
        pair: ProjectDatePair,
        pending: [TokenSample],
        snapshot: PricingTable.Snapshot,
        stats: inout Stats
    ) throws -> Bool {
        let key = ProjectDailyAggregate.makeKey(
            projectPath: pair.projectPath, date: pair.date)
        let existing = try context.fetch(
            FetchDescriptor<ProjectDailyAggregate>(
                predicate: #Predicate<ProjectDailyAggregate> { $0.projectDateKey == key }
            )
        ).first
        guard let existing else { return false }

        // Hydrate the running totals from the stored row, fold the new
        // samples in, write back. `ProjectRollupValues` owns the
        // decode-merge-encode so the global and per-account rollups share it
        // rather than keeping two copies that can disagree about, say, how a
        // corrupt JSON blob is treated.
        guard var values = ProjectRollupValues(hydrating: existing) else { return false }
        for sample in pending { values.add(sample, mode: mode, snapshot: snapshot) }

        // The same increment, per account. Rows are keyed by account so a
        // bucket's accounts are maintained independently.
        var perAccount: [String: [TokenSample]] = [:]
        for sample in pending {
            perAccount[sample.accountId ?? AccountDailyAggregate.unattributedKey,
                       default: []].append(sample)
        }
        var accountWrites: [(row: AccountProjectDailyAggregate?, accountId: String,
                             values: ProjectRollupValues)] = []
        for (accountId, samples) in perAccount {
            let accountKey = AccountProjectDailyAggregate.makeKey(
                accountId: accountId, projectPath: pair.projectPath, date: pair.date)
            let row = try context.fetch(
                FetchDescriptor<AccountProjectDailyAggregate>(
                    predicate: #Predicate<AccountProjectDailyAggregate> {
                        $0.accountProjectDateKey == accountKey
                    }
                )
            ).first
            var accountValues = ProjectRollupValues()
            if let row {
                guard let hydrated = ProjectRollupValues(hydrating: row) else { return false }
                accountValues = hydrated
            }
            for sample in samples {
                accountValues.add(sample, mode: mode, snapshot: snapshot)
            }
            accountWrites.append((row, accountId, accountValues))
        }

        values.write(to: existing)
        for write in accountWrites {
            if let row = write.row {
                write.values.write(to: row)
            } else {
                let fresh = AccountProjectDailyAggregate(
                    accountId: write.accountId, projectPath: pair.projectPath, date: pair.date,
                    inputTokens: 0, outputTokens: 0, cacheReadTokens: 0,
                    cacheCreation5mTokens: 0, cacheCreation1hTokens: 0,
                    totalCostUSD: 0, sessionCount: 0, modelCount: 0,
                    lastActive: .distantPast, sessionIdsJSON: Data(),
                    modelBreakdownJSON: nil)
                write.values.write(to: fresh)
                context.insert(fresh)
            }
        }

        stats.aggregatesUpserted += 1
        stats.fastPathApplied += 1
        return true
    }

    private func recomputeOne(
        pair: ProjectDatePair,
        snapshot: PricingTable.Snapshot,
        source: inout ProjectBucketSource,
        verifying: Bool,
        stats: inout Stats
    ) throws {
        let dateString = pair.date
        let path = pair.projectPath
        let key = ProjectDailyAggregate.makeKey(projectPath: path, date: dateString)
        let existing = try context.fetch(
            FetchDescriptor<ProjectDailyAggregate>(
                predicate: #Predicate<ProjectDailyAggregate> { $0.projectDateKey == key }
            )
        ).first
        // What the row held, for the drift count.
        let before = verifying ? existing?.driftTotals : nil

        if let rows = source.samples(for: pair) {
            stats.rawReads += 1
            Self.applySamples(
                pair: pair, samples: rows, existing: existing, mode: mode, snapshot: snapshot,
                insert: { context.insert($0) }, delete: { context.delete($0) }, stats: &stats)
            try syncAccountProjectRows(
                context: context, projectPath: path, date: dateString,
                samples: rows, mode: mode, snapshot: snapshot)
        } else {
            try recomputeThroughFetch(pair: pair, existing: existing, snapshot: snapshot, stats: &stats)
        }
        if let before, let existing {
            stats.driftChecked += 1
            // Emptied counts: a row with no samples left behind it.
            if existing.isDeleted || before != existing.driftTotals { stats.driftFound += 1 }
        }
    }

    /// The rebuild's read before #653, and still the one for an in-memory
    /// store or a context holding an unsaved change to a stored sample.
    private func recomputeThroughFetch(
        pair: ProjectDatePair,
        existing: ProjectDailyAggregate?,
        snapshot: PricingTable.Snapshot,
        stats: inout Stats
    ) throws {
        let dateString = pair.date
        let path = pair.projectPath
        let unknownPath = ProjectDailyAggregate.unknownProjectPath
        let samples: [TokenSample]
        if path == unknownPath {
            samples = try context.fetch(
                FetchDescriptor<TokenSample>(
                    predicate: #Predicate<TokenSample> {
                        $0.date == dateString && $0.projectPath == nil
                    }
                )
            )
        } else {
            samples = try context.fetch(
                FetchDescriptor<TokenSample>(
                    predicate: #Predicate<TokenSample> {
                        $0.date == dateString && $0.projectPath == path
                    }
                )
            )
        }

        Self.applySamples(
            pair: pair,
            samples: samples,
            existing: existing,
            mode: mode,
            snapshot: snapshot,
            insert: { context.insert($0) },
            delete: { context.delete($0) },
            stats: &stats
        )
        try syncAccountProjectRows(
            context: context, projectPath: path, date: dateString,
            samples: samples, mode: mode, snapshot: snapshot)
    }

    fileprivate nonisolated static func applySamples<S: AggregatableSample>(
        pair: ProjectDatePair,
        samples: [S],
        existing: ProjectDailyAggregate?,
        mode: CostMode,
        snapshot: PricingTable.Snapshot,
        insert: (ProjectDailyAggregate) -> Void,
        delete: (ProjectDailyAggregate) -> Void,
        stats: inout Stats
    ) {
        let path = pair.projectPath
        let dateString = pair.date
        if samples.isEmpty {
            if let existing {
                delete(existing)
                stats.aggregatesDeleted += 1
            }
            return
        }

        var values = ProjectRollupValues()
        for sample in samples { values.add(sample, mode: mode, snapshot: snapshot) }

        if let existing {
            values.write(to: existing)
        } else {
            let row = ProjectDailyAggregate(
                projectPath: path, date: dateString,
                inputTokens: 0, outputTokens: 0, cacheReadTokens: 0,
                cacheCreation5mTokens: 0, cacheCreation1hTokens: 0,
                totalCostUSD: 0, sessionCount: 0, modelCount: 0,
                lastActive: .distantPast, sessionIdsJSON: Data(),
                modelBreakdownJSON: nil)
            values.write(to: row)
            insert(row)
        }
        stats.aggregatesUpserted += 1
    }
}

/// Where a project-day rebuild reads its samples (#653): straight from SQLite
/// (`RawSampleReader.BucketReader`) plus the scan context's unsaved inserts,
/// or nil, which sends the rebuild through the SwiftData fetch.
///
/// The fetch sees the context as it stands: the store's rows, this cycle's
/// unsaved inserts, and this cycle's unsaved changes to stored rows (an
/// upgrade, a restamp, a path re-canonicalised) and deletions (a duplicate
/// repaired). The raw read sees the store. Inserts are added here; a change
/// or a deletion can't be, since it would have to replace the stored row it
/// changed, which SwiftData does not name in SQLite's terms, so any such
/// change in the context sends every bucket of this recompute to the fetch.
/// Live cycles hold none: 2,107 incremental cycles on a busy Mac's log had no
/// upgrade.
struct ProjectBucketSource {
    private let storeURL: URL?
    private var reader: RawSampleReader.BucketReader?
    /// Why the raw read gave up; every later bucket of the recompute then
    /// goes through the fetch. nil while it holds, or when it was never
    /// tried (an in-memory store, an unsaved change to a stored sample).
    private(set) var failure: RawSampleReader.ReadFailure?
    /// The context's unsaved samples, by bucket.
    private let inserted: [ProjectDatePair: [SampleSnapshot.Row]]

    init(container: ModelContainer, context: ModelContext, enabled: Bool) {
        let changesStored = context.changedModelsArray.contains { $0 is TokenSample }
            || context.deletedModelsArray.contains { $0 is TokenSample }
        storeURL = enabled && !changesStored ? RawSampleReader.storeURL(of: container) : nil
        var inserted: [ProjectDatePair: [SampleSnapshot.Row]] = [:]
        if storeURL != nil {
            for case let sample as TokenSample in context.insertedModelsArray {
                let pair = ProjectDatePair(
                    projectPath: sample.projectPath ?? ProjectDailyAggregate.unknownProjectPath,
                    date: sample.date)
                inserted[pair, default: []].append(SampleSnapshot.Row(sample))
            }
        }
        self.inserted = inserted
    }

    /// Test seam: read `storeURL` with nothing unsaved beside it.
    init(storeURL: URL?) {
        self.storeURL = storeURL
        self.inserted = [:]
    }

    mutating func samples(for pair: ProjectDatePair) -> [SampleSnapshot.Row]? {
        guard let storeURL, failure == nil else { return nil }
        if reader == nil { reader = RawSampleReader.BucketReader(storeURL: storeURL) }
        guard let reader else {
            failure = RawSampleReader.ReadFailure(stage: .open, code: nil)
            return nil
        }
        // Match the fetch: the unknown bucket is the samples with no path.
        let path = pair.projectPath == ProjectDailyAggregate.unknownProjectPath ? nil : pair.projectPath
        guard let stored = reader.projectDay(date: pair.date, projectPath: path) else {
            failure = reader.failure ?? RawSampleReader.ReadFailure(stage: .step, code: nil)
            return nil
        }
        // After the stored rows, as a fetch lists unsaved inserts.
        return stored + (inserted[pair] ?? [])
    }
}

/// Bring `AccountProjectDailyAggregate` for one (project, date) bucket in line
/// with its samples.
///
/// Folds through the same `ProjectRollupValues` the global rollup uses, once
/// per account, so the only difference between the two is which samples went
/// in. Note that a *session* spanning an account switch legitimately appears
/// in both accounts' sets and once in the global one — so account session
/// counts do not have to sum to the global count, and `verify-data` checks
/// tokens and cost rather than counts.
func syncAccountProjectRows<S: AggregatableSample>(
    context: ModelContext,
    projectPath: String,
    date: String,
    samples: [S],
    mode: CostMode,
    snapshot: PricingTable.Snapshot
) throws {
    var byAccount: [String: ProjectRollupValues] = [:]
    for sample in samples {
        let key = sample.accountId ?? AccountDailyAggregate.unattributedKey
        var values = byAccount[key] ?? ProjectRollupValues()
        values.add(sample, mode: mode, snapshot: snapshot)
        byAccount[key] = values
    }

    let existing = try context.fetch(
        FetchDescriptor<AccountProjectDailyAggregate>(
            predicate: #Predicate<AccountProjectDailyAggregate> {
                $0.projectPath == projectPath && $0.date == date
            }
        )
    )
    var rows: [String: AccountProjectDailyAggregate] = [:]
    for row in existing { rows[row.accountId] = row }

    for (accountId, values) in byAccount {
        if let row = rows.removeValue(forKey: accountId) {
            values.write(to: row)
        } else {
            let row = AccountProjectDailyAggregate(
                accountId: accountId, projectPath: projectPath, date: date,
                inputTokens: 0, outputTokens: 0, cacheReadTokens: 0,
                cacheCreation5mTokens: 0, cacheCreation1hTokens: 0,
                totalCostUSD: 0, sessionCount: 0, modelCount: 0,
                lastActive: .distantPast, sessionIdsJSON: Data(),
                modelBreakdownJSON: nil)
            values.write(to: row)
            context.insert(row)
        }
    }
    for orphan in rows.values { context.delete(orphan) }
}

/// Off-main bulk recompute path. Owns its own `ModelContext` via
/// `@ModelActor`, fetches every TokenSample once, groups by
/// `(project, date)`, upserts each dirty pair, then saves. SwiftData
/// fans the committed changes out to MainActor `@Query` subscribers
/// so Projects/ProjectDetail refresh once the worker finishes.
@ModelActor
actor ProjectAggregateBulkWorker {

    private static let yieldInterval = 32

    func bulkRecompute(
        pairs: Set<ProjectDatePair>,
        mode: CostMode,
        snapshot: PricingTable.Snapshot,
        snapshots: SampleSnapshotCache
    ) async throws -> ProjectAggregateRecomputer.Stats {
        var stats = ProjectAggregateRecomputer.Stats(
            pairsRecomputed: 0, aggregatesUpserted: 0, aggregatesDeleted: 0)

        // Shared with the daily and hourly workers — see SampleSnapshot.
        let table = try snapshots.snapshot()
        let grouped = table.positions(of: pairs) {
            ProjectDatePair(projectPath: $0.projectPath ?? ProjectDailyAggregate.unknownProjectPath,
                            date: $0.date)
        }
        let existingAll = try modelContext.fetch(FetchDescriptor<ProjectDailyAggregate>())
        var existingByKey: [String: ProjectDailyAggregate] = [:]
        for agg in existingAll { existingByKey[agg.projectDateKey] = agg }

        var processed = 0
        for pair in pairs {
            stats.pairsRecomputed += 1
            let key = ProjectDailyAggregate.makeKey(projectPath: pair.projectPath, date: pair.date)
            let existing = existingByKey[key]
            let samples = table.rows(at: grouped[pair])
            ProjectAggregateRecomputer.applySamples(
                pair: pair,
                samples: samples,
                existing: existing,
                mode: mode,
                snapshot: snapshot,
                insert: { modelContext.insert($0) },
                delete: { modelContext.delete($0) },
                stats: &stats
            )
            try syncAccountProjectRows(
                context: modelContext, projectPath: pair.projectPath,
                date: pair.date, samples: samples, mode: mode, snapshot: snapshot)
            processed += 1
            if processed.isMultiple(of: Self.yieldInterval) {
                await Task.yield()
            }
        }

        try modelContext.save()
        return stats
    }
}
