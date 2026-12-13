import Foundation
import SwiftData
import PacerCore

/// Keeps the raw archive current as the scan writes new turns.
///
/// Pull, not push: after a cycle reports new samples, this asks the store for
/// turns newer than the archive's own watermark and appends those. Nothing in
/// PacerCore has to know the archive exists, and a cycle that fails to archive
/// — a crash, a locked file, a bad write — is simply caught by the next one,
/// because the watermark is derived from what's actually in the archive rather
/// than from what we believe we sent.
///
/// The archive is additive and nothing user-visible reads it, so every failure
/// here is logged and swallowed. The alternative — letting an archive problem
/// break the scan — would trade a feature nobody depends on yet for the one
/// they do.
///
/// DuckDB takes an exclusive per-process file lock and its connection is a C
/// handle, so this owns the only one and lives entirely on `ArchiveActor`.
///
/// **Beside the scan, not on it (#527).** This ran on `ScanActor`, and a
/// reconcile is one synchronous stretch: a 30-day pass walks ~370k store rows,
/// a full one the whole store (69–323 s on a real copy). A cycle that had
/// suspended on its transcript read could not resume until it ended. On a
/// starved Mac that held cycles for 73 s to 23 min while they parsed at most
/// 137 entries, and no new turn was stored meanwhile. Now nothing here holds
/// the scan actor, and two rules keep the store moving underneath from
/// changing what a pass finds:
///
/// - **The reconcile ends where the forward path's watermark does.** The
///   forward fetch and the reconcile's walk are separate reads, and a cycle
///   may save between them. A row it saves newer than the watermark is the
///   next forward pass's, so the walk stops at the watermark this pass leaves
///   (`through`) and never rescues it too — an append-only table can't take
///   the second copy back. On the scan actor no row could arrive between the
///   two, so the bound was always true and changes no result.
/// - **The hourly check compares only across a stretch no cycle wrote in**
///   (`ScanCoordinator.quietMark`): from before this pass's forward fetch to
///   after its rollup read. A cycle that saved in between leaves the rollups
///   ahead of the archive, which is not a divergence; the check waits for the
///   next pass instead of recording it.
///
/// Everything else a walk can meet is already safe from another actor. A
/// `TokenSample`'s `sampledAt` is set once, at insert, so no write moves a row
/// along the walk's (`sampledAt`, row id) order and none is visited twice
/// (`ModelWalk`). A row inserted behind the walk is caught by the next
/// reconcile, like any out-of-order arrival; one rewritten in place is read
/// with its old values or its new ones, and the next reconcile sees the new.
///
/// **Only what changed, between daily walks (#527).** Walking the 30-day
/// window every half hour read about 0.5 GB of the store a pass on a heavy
/// store, to find a few dozen turns. The window is now walked whole on a
/// launch's first reconcile and then once a day; the passes between compare
/// each hour's rows and token sums, archive against the store's hourly
/// rollup, and walk only the hours that differ (`changedHours`). See
/// `windowWalkInterval` for what only the daily walk can find.
@ArchiveActor
final class ArchiveSync {

    private let container: ModelContainer
    private let archiveURL: URL
    /// Opened lazily and held: opening per cycle would pay the file lock and
    /// catalog load every few seconds.
    private var archive: RawArchive?
    /// Newest turn known to be archived. Seeded from the archive itself on
    /// first use, then advanced locally.
    private var watermark: Date?
    /// Once true, stop trying. A persistently broken archive should cost one
    /// log line, not one per cycle forever.
    private var disabled = false
    private var appendedTotal = 0
    private var nextLogAt = 1
    private var lastReconcileAt: Date?
    /// When the 30-day window was last walked whole: nil until the first
    /// reconcile of a launch, which does. Between, passes walk only the hours
    /// that changed (#527).
    private var lastWindowWalkAt: Date?
    private var lastVerifyAt: Date?
    /// The clock the reconcile and the check read. Tests move it.
    var clock: () -> Date = { Date() }
    /// Store rows the last reconcile walked, whatever it found: what it read.
    private(set) var lastWalkedRows = 0
    /// Set when the hourly check finds a divergence: the next reconcile pass
    /// drops its window and walks everything. Bounded because it only happens
    /// when something is provably wrong, and it makes convergence independent
    /// of whether the window happened to be wide enough. Never for a store
    /// duplicate alone, which no reconcile can fix (#487).
    private(set) var needsFullReconcile = false
    /// Asks the scan to run the store's duplicate repair (#487). Called on
    /// this actor, so it hands the request on rather than waiting for the
    /// scan's.
    private let requestDuplicateRepair: @Sendable () -> Void
    /// What the scan recorded of each turn's line that the store doesn't
    /// keep (#543): looked up as a row is appended, let go once it is. Nil
    /// archives those columns NULL, "not recorded".
    private let observationLedger: ArchiveObservationLedger?
    private var lastLedgerEvictAt: Date?
    /// The transcript metadata each scan cycle read (#275), drained into the
    /// archive's metadata tables each pass. Nil archives none.
    private let metadataQueue: ArchiveMetadataQueue?
    /// Where a full scan's bulk importer stages its metadata, one parquet
    /// file per import (`ArchiveImporter.metadataStaging`): ingested, then
    /// removed, each pass. Nil looks for none.
    private let metadataStaging: URL?
    /// Once true, the metadata is no longer archived this launch: a broken
    /// metadata table costs one log line, and never the turns.
    private var metadataDisabled = false
    /// Test seam: false leaves a requested bulk metadata pass to an explicit
    /// `runMetadataPassIfRequested()`, so the harness can time it on its own.
    var metadataPassInSync = true
    /// Worker threads for that pass (`ArchiveImporter.metadataThreads`); the
    /// harness varies it to measure.
    var metadataPassThreads = ArchiveImporter.metadataThreads
    /// What the metadata tables gained this launch, for the sparse log line.
    private var metadataAppended: Int64 = 0
    private var nextMetadataLogAt: Int64 = 1
    /// Test seam: runs once the reconcile has read the archive's view and
    /// before it walks the store, which a cycle may write meanwhile. Tests
    /// hold the pass open here. `nil` in the app.
    var beforeReconcileWalk: (@ArchiveActor () -> Void)?
    /// Set when reconciliation re-appended a turn the store has rewritten,
    /// so the archive briefly holds both copies and must collapse to the
    /// store's.
    private var pendingCollapse = false

    /// What one reconcile pass found, by `ArchivedTurn.Verdict`. Counts only.
    struct ReconcileCounts: Equatable {
        /// In the store, not archived at all.
        var missing = 0
        var upgraded = 0
        var patched = 0
        /// Turns, not rows: archived with more output than any store row.
        var ahead = 0
        /// Later store rows of a turn already compared (store duplicates).
        var superseded = 0
        var reappended: Int { upgraded + patched }
    }
    /// The last pass's counts, for the archive tests compiled beside this file.
    private(set) var lastReconcile: ReconcileCounts?

    /// How often the trailing window is reconciled rather than trusted.
    private static let reconcileInterval: TimeInterval = 30 * 60
    /// How often the archive is compared against the store. Hourly: often
    /// enough that a divergence is caught the same day, rare enough that six
    /// aggregate scans of each side cost nothing.
    private static let verifyInterval: TimeInterval = 60 * 60
    /// How far back reconciliation looks. Replay reach-back was measured on a
    /// real corpus at p99 6.07 days and max 7.15; 30 days is ~4x the observed
    /// worst case, and `--resume` can always target something older, which is
    /// what `make verify-data` is for.
    private static let reconcileWindow: TimeInterval = 30 * 86_400
    /// How often the window is walked whole rather than by changed hour
    /// (#527). A pass every 30 minutes walked ~370k store rows on a heavy
    /// store, about 0.5 GB read, to find a few dozen turns. Hourly sums
    /// find every turn added, upgraded or rewritten with different tokens;
    /// what they cannot see is a row rewritten at equal tokens (its source
    /// cost, speed or region alone, which only a full re-read writes), and a
    /// changed-hours pass leaves alone a rewrite of a turn the store holds
    /// twice (see `reconcile`). The whole walk finds both within a day, where
    /// it found them within half an hour.
    static let windowWalkInterval: TimeInterval = 86_400
    /// How far around a changed hour the archive's view reaches. A store
    /// duplicate's other copy (#487) is seconds from it, and may be the one
    /// archived: the view must hold it, or the walk takes the row for one
    /// never archived and appends the turn a second time.
    static let viewMargin: TimeInterval = 86_400

    /// `requestDuplicateRepair` is called when the hourly check finds the
    /// store holding a turn on more than one row: the app passes
    /// `ScanCoordinator.requestDuplicateRepair`.
    init(container: ModelContainer, archiveURL: URL,
         requestDuplicateRepair: @escaping @Sendable () -> Void = {},
         observationLedger: ArchiveObservationLedger? = nil,
         metadataQueue: ArchiveMetadataQueue? = nil,
         metadataStaging: URL? = nil) {
        self.container = container
        self.archiveURL = archiveURL
        self.requestDuplicateRepair = requestDuplicateRepair
        self.observationLedger = observationLedger
        self.metadataQueue = metadataQueue
        self.metadataStaging = metadataStaging
    }

    /// Append anything the store has that the archive doesn't.
    func syncNewTurns() {
        // A broken archive takes no metadata either: let it go rather than
        // hold it to the queue's bound.
        guard !disabled else { _ = metadataQueue?.drain(); return }
        // Before anything reads the store: the hourly check below trusts its
        // comparison only if no cycle started since this (#527).
        let quiet = ScanCoordinator.quietMark(on: container)
        do {
            let archive = try openIfNeeded()
            if watermark == nil { watermark = try archive.watermark() }

            let context = ModelContext(container)
            var descriptor = FetchDescriptor<TokenSample>()
            if let watermark {
                descriptor.predicate = #Predicate<TokenSample> { $0.sampledAt > watermark }
            }
            var rows: [ArchiveRow] = []
            var newest = watermark
            // Paged, not `enumerate`d: that held every row it visited (3.3 GB
            // for a whole 746k-row table, #337), and the reconcile below walks
            // thirty days of turns every half hour.
            try ModelWalk.forEach(descriptor, orderedBy: \.sampledAt, in: container) { sample in
                if newest == nil || sample.sampledAt > newest! { newest = sample.sampledAt }
                rows.append(row(from: sample))
            }
            // Out-of-order arrivals are the hole in a forward-only watermark:
            // a resumed session backfills turns whose `sampledAt` predates the
            // newest thing already archived, and `> watermark` skips them
            // FOREVER. Measured on the real store as 32 turns missing out of
            // 191,421 — found by `make verify-data`, not by anything here.
            //
            // So the fast path stays forward-only, and a trailing window is
            // reconciled on a throttle: ask the archive which dedup keys it
            // already holds for that window and append the store rows it
            // doesn't. Bounded work, and self-correcting.
            //
            // The reconcile appends what it finds itself, in batches.
            let reconciled = try reconcileIfDue(
                archive: archive,
                // Already staged by the forward path above and NOT yet in the
                // archive, so reconciliation would otherwise "rescue" them a
                // second time. An append-only table can't take that back —
                // caught only because the check counted one row too many.
                pending: Set(rows.compactMap(\.dedupKey)),
                // And nothing newer than the watermark this pass leaves: a
                // cycle may have saved turns since the fetch above, and the
                // next forward pass appends those (#527).
                through: newest)

            if !rows.isEmpty {
                try archive.append(rows)
                consumeObservations(of: rows)
            }
            evictObservationsIfDue()
            if pendingCollapse {
                pendingCollapse = false
                if let removed = try? archive.collapseDuplicates(), removed > 0 {
                    Log.write("ArchiveSync", "collapsed \(removed) superseded copy/copies")
                    TelemetryCounters.add("data.archive_superseded_collapsed", Int(removed))
                }
            }
            // Advanced only after the append succeeded, so a failed write is
            // retried rather than skipped.
            if !rows.isEmpty { watermark = newest }
            archiveMetadata(archive)
            if metadataPassInSync { runMetadataPassIfRequested(archive) }
            appendedTotal += rows.count + reconciled
            // Logged sparsely — every cycle would be noise, but silence made
            // it impossible to tell "working" from "never ran".
            if rows.count + reconciled > 0, appendedTotal >= nextLogAt {
                Log.write("ArchiveSync", "archived \(appendedTotal) turn(s) this session")
                nextLogAt = appendedTotal + 500
            }

            // Verify from inside the app, because from outside it can't be:
            // DuckDB's exclusive lock means `make verify-data` can only check
            // the archive with Pacer closed, which in practice means almost
            // never. A second copy that is never compared is just a second
            // chance to be wrong — and this archive had already lost 32 turns
            // before anything compared them.
            try verifyIfDue(archive: archive, context: context, quietSince: quiet)
        } catch {
            Log.write("ArchiveSync", "disabled after error: \(error)")
            disabled = true
            archive = nil
        }
    }

    /// Store turns inside the trailing window that the archive doesn't have,
    /// or holds otherwise than the store now does, appended again.
    ///
    /// Keyed on `dedupKey` because that's the identity the rest of the app
    /// already agrees on. Turns without one (no message id and no request id)
    /// can't be matched and are left to the forward path — they're rare, and
    /// guessing at identity here would risk archiving the same turn twice,
    /// which an append-only table can't take back.
    ///
    /// Returns how many rows it appended.
    private func reconcileIfDue(archive: RawArchive, pending: Set<String>,
                                through: Date?) throws -> Int {
        let now = clock()
        if let last = lastReconcileAt,
           now.timeIntervalSince(last) < Self.reconcileInterval { return 0 }
        lastReconcileAt = now

        let full = needsFullReconcile
        needsFullReconcile = false
        let cutoff = now.addingTimeInterval(-Self.reconcileWindow)
        let scope: Scope
        if full {
            scope = .since(nil)
        } else if let last = lastWindowWalkAt, now.timeIntervalSince(last) < Self.windowWalkInterval {
            scope = .spans(try changedHours(archive: archive, sinceDate: TokenSample.formatDate(cutoff)))
        } else {
            scope = .since(cutoff)
        }
        if case .since = scope { lastWindowWalkAt = now }
        let appended = try reconcile(archive: archive, scope: scope, through: through, pending: pending)
        // A full pass held a map of every archived turn (1.2M on a real
        // archive) and walked the whole store: hand the freed pages back, as
        // the other heavy passes do (AGENTS.md, memory rules).
        if full { MemoryHygiene.relieve() }
        return appended
    }

    /// Rows re-appended or rescued are staged and appended this many at a
    /// time, as `ArchiveBackfill` does. The first pass after an upgrade can
    /// find hundreds of thousands of turns rewritten since they were
    /// archived; holding them all for one append is a row value each, where
    /// the walk itself holds one page. Batched rather than capped per pass:
    /// the walk dominates a pass (69-323 s for a full one on a real 1.2M-row
    /// copy) and costs the same whatever it finds, so a cap would repeat it
    /// once per cap, 30 minutes apart. The collapse still runs once, after
    /// the pass: 500k superseded copies took 2.9 s with this archive's
    /// settings (one thread, 256 MB; measured with the DuckDB CLI).
    static let appendBatchRows = 5_000

    /// What a reconcile pass reads.
    enum Scope: Equatable {
        /// Every store row from this instant on: nil is the whole store (a
        /// full pass), the window's cutoff the daily walk.
        case since(Date?)
        /// The store rows inside these spans, ascending and apart: the hours
        /// whose sums changed. Empty when none did.
        case spans([DateInterval])
    }

    /// The hours from `sinceDate` on whose archived rows and token sums
    /// differ from the store's hourly rollup, as the instants they cover,
    /// adjacent ones merged (#527).
    ///
    /// Both sides are cheap where the walk is not: a columnar scan of the
    /// archive, and a few thousand `HourlyAggregate` rows. They agree on every
    /// settled hour (the hourly check holds them to it), so a turn missing
    /// from the archive, archived mid-stream, or rewritten with other tokens
    /// moves its hour's sums apart. So does the current hour, whose newest
    /// turns are the forward path's; that hour is walked every pass, and
    /// costs an hour of rows. An hour stored and archived in another time zone
    /// may map to an instant the walk doesn't cover: it differs every pass
    /// until the daily walk, which does not go by hour, settles it.
    private func changedHours(archive: RawArchive, sinceDate: String) throws -> [DateInterval] {
        let archived = try archive.hourlyTotals(sinceDate: sinceDate)
        var stored: [RawArchive.HourKey: RawArchive.Totals] = [:]
        let context = ModelContext(container)
        for bucket in try context.fetch(FetchDescriptor<HourlyAggregate>(
            predicate: #Predicate<HourlyAggregate> { $0.date >= sinceDate })) {
            var t = stored[RawArchive.HourKey(date: bucket.date, hour: bucket.hour)] ?? RawArchive.Totals()
            t.rows += Int64(bucket.sampleCount)
            t.input += bucket.inputTokens
            t.output += bucket.outputTokens
            t.cacheRead += bucket.cacheReadTokens
            t.cc5m += bucket.cacheCreation5mTokens
            t.cc1h += bucket.cacheCreation1hTokens
            stored[RawArchive.HourKey(date: bucket.date, hour: bucket.hour)] = t
        }
        // The keys are Gregorian days: read their year, month and day as such,
        // in the zone they were cut in (#650).
        let calendar = Calendar.pacerGregorian
        let spans = Set(archived.keys).union(stored.keys)
            .filter { (archived[$0] ?? RawArchive.Totals()) != (stored[$0] ?? RawArchive.Totals()) }
            .compactMap { key -> DateInterval? in
                let parts = key.date.split(separator: "-").compactMap { Int($0) }
                guard parts.count == 3,
                      let start = calendar.date(from: DateComponents(
                        year: parts[0], month: parts[1], day: parts[2], hour: key.hour)),
                      let end = calendar.date(byAdding: .hour, value: 1, to: start)
                else { return nil }
                return DateInterval(start: start, end: end)
            }
        return Self.merged(spans)
    }

    /// `spans` ascending, with any that touch or overlap made one.
    static func merged(_ spans: [DateInterval]) -> [DateInterval] {
        var out: [DateInterval] = []
        for span in spans.sorted(by: { $0.start < $1.start }) {
            if let last = out.last, span.start <= last.end {
                out[out.count - 1] = DateInterval(start: last.start, end: max(last.end, span.end))
            } else {
                out.append(span)
            }
        }
        return out
    }

    /// `through` is the forward path's watermark after this pass: newer rows
    /// are its to append, never the walk's (see the type's doc). nil when
    /// neither side held a turn at the forward fetch, which leaves nothing to
    /// walk.
    private func reconcile(archive: RawArchive, scope: Scope, through: Date?,
                           pending: Set<String>) throws -> Int {
        // Values, not just presence. A streamed message is archived PARTIAL
        // and then upgraded in place in the store when its finished copy
        // arrives; the archive can't see that mutation, so a key can be
        // present and still be wrong.
        //
        // Six days of soak measured this precisely: 466 turns where the
        // archive held less output than the store, ZERO where it held more,
        // 2,351,397 output tokens missing. Presence-only reconciliation
        // called every one of them fine.
        //
        // And every value, not just output (#433). Since 0.8.0 a full
        // re-read also rewrites a stored row at EQUAL output when it brings
        // pricing detail the row predates (fast mode, `inference_geo`, a
        // response split into several calls): input and cache change. An
        // output-only comparison never saw that, so one Mac's hourly check
        // failed on input or cache from 0.8.2 on, and the full reconcile each
        // failure triggers never converged.
        //
        // `var`: the walk marks each turn it visits, in place.
        var archived: [String: ArchivedTurn]
        // Each walk is a span of `sampledAt` (lower bound included, upper
        // excluded, nil for open), in ascending order and apart, so the walks
        // together visit rows in the order one walk would.
        let walks: [(from: Date?, to: Date?)]
        switch scope {
        case .since(let since):
            archived = try archive.reconcileView(since: since)
            walks = [(since, nil)]
        case .spans(let spans):
            archived = try archive.reconcileView(spans: Self.merged(spans.map {
                DateInterval(start: $0.start.addingTimeInterval(-Self.viewMargin),
                             end: $0.end.addingTimeInterval(Self.viewMargin))
            }))
            walks = spans.map { ($0.start, $0.end) }
        }
        beforeReconcileWalk?()

        // `distantPast` for "nothing": no store row is that old, and the walk
        // keeps one predicate shape.
        let upper = through ?? .distantPast
        var counts = ReconcileCounts()
        var batch: [ArchiveRow] = []
        // Rows in `batch` re-appended at equal output whose observations the
        // ledger doesn't hold: they take the archived copy's (#543).
        var carryOver: [Int] = []
        var appended = 0
        func appendBatch() throws {
            guard !batch.isEmpty else { return }
            if !carryOver.isEmpty {
                let found = try archive.recordedObservations(
                    forKeys: carryOver.compactMap { batch[$0].dedupKey })
                for index in carryOver {
                    if let key = batch[index].dedupKey { batch[index].observations = found[key] }
                }
                carryOver.removeAll(keepingCapacity: true)
            }
            try archive.append(batch)
            consumeObservations(of: batch)
            appended += batch.count
            batch.removeAll(keepingCapacity: true)
        }
        /// `sameLine`: the store's copy is the archived copy's own finished
        /// line (equal output), so an observation it recorded still holds.
        func stage(_ value: ArchiveRow, sameLine: Bool = false) throws {
            if sameLine, value.observations == nil { carryOver.append(batch.count) }
            batch.append(value)
            guard batch.count >= Self.appendBatchRows else { return }
            try appendBatch()
        }
        // A pass over changed hours sees a turn's store rows only inside
        // them. At equal output the reconcile follows the first store row in
        // the walk's order (see `ArchivedTurn.visit`), and when the store holds
        // the turn twice (#487) the first may sit in an hour this pass skips.
        // So a rewrite found there is acted on only if the store holds the
        // turn once, which one indexed read after the walk settles; a
        // duplicated turn waits for the daily walk, which sees every row.
        let partial: Bool
        if case .spans = scope { partial = true } else { partial = false }
        var patchesToConfirm: [(key: String, row: ArchiveRow)] = []
        var walked = 0
        func visit(_ sample: TokenSample) throws {
            walked += 1
            guard let key = sample.dedupKey, !pending.contains(key) else { return }
            guard let index = archived.index(forKey: key) else {
                try stage(row(from: sample))   // never archived
                counts.missing += 1
                return
            }
            // Hashed only at equal output, which is almost every row: the
            // store side is plain field reads off the row the walk already
            // holds. `turn` is a copy for the hash, so the mark below writes
            // the map in place without overlapping it.
            let turn = archived.values[index]
            let verdict = archived.values[index].visit(storeOutput: sample.outputTokens) {
                turn.storeFingerprint(
                    input: sample.inputTokens, cacheRead: sample.cacheReadTokens,
                    cc5m: sample.cacheCreation5mTokens, cc1h: sample.cacheCreation1hTokens,
                    sourceCostUSD: sample.sourceCostUSD, sampledAt: sample.sampledAt,
                    speed: sample.speed, inferenceGeo: sample.inferenceGeo)
            }
            switch verdict {
            case .same:
                break
            // Archived, but not as the store now holds it: captured
            // mid-stream (`upgraded`), or rewritten since at equal output
            // (`patched`). Re-append the store's copy; the duplicate collapse
            // below keeps it. For a streamed message that is the fuller copy,
            // the rule `ParsedUsageEntry.supersedes` applies on the live
            // path; at equal output it is the later append
            // (`RawArchive.collapseOrder`).
            case .upgraded:
                try stage(row(from: sample))
                counts.upgraded += 1
            case .patched where partial:
                patchesToConfirm.append((key, row(from: sample)))
            case .patched:
                try stage(row(from: sample), sameLine: true)
                counts.patched += 1
            case .superseded:
                counts.superseded += 1
            case .ahead:
                break   // counted per turn below
            }
        }
        // Thirty days is ~370k turns on a heavy store, fifteen pages: each
        // seeks the `sampledAt` index to where the last ended (#394).
        for walk in walks {
            let lower = walk.from ?? .distantPast
            let descriptor = FetchDescriptor<TokenSample>(predicate: walk.to.map { end in
                #Predicate<TokenSample> { $0.sampledAt >= lower && $0.sampledAt < end && $0.sampledAt <= upper }
            } ?? #Predicate<TokenSample> { $0.sampledAt >= lower && $0.sampledAt <= upper })
            try ModelWalk.forEach(descriptor, orderedBy: \.sampledAt, in: container, visit)
        }
        lastWalkedRows = walked
        if !patchesToConfirm.isEmpty {
            let rows = try storeRows(of: Set(patchesToConfirm.map(\.key)))
            for patch in patchesToConfirm where rows[patch.key] == 1 {
                try stage(patch.row, sameLine: true)
                counts.patched += 1
            }
        }
        try appendBatch()
        counts.ahead = archived.values.reduce(0) { $0 + ($1.isAhead ? 1 : 0) }
        if appended > 0 || counts.ahead > 0 || counts.superseded > 0 {
            let kind: String
            switch scope {
            case .since(nil): kind = " (full)"
            case .since: kind = ""
            case .spans(let spans): kind = " (\(spans.count) changed span(s), \(walked) row(s))"
            }
            Log.write("ArchiveSync",
                      "reconcile\(kind): \(counts.missing) skipped, "
                      + "\(counts.upgraded) upgraded, \(counts.patched) patched since archiving"
                      + (counts.ahead > 0 ? ", \(counts.ahead) archived with more output than the store" : "")
                      + (counts.superseded > 0 ? ", \(counts.superseded) store duplicate(s) not compared" : ""))
        }
        lastReconcile = counts
        pendingCollapse = counts.reappended > 0
        return appended
    }

    /// How many store rows hold each of `keys`: an indexed read of each key's
    /// rows, a few hundred keys a fetch. For the handful of rewrites a pass
    /// over changed hours finds; never for a whole walk.
    private func storeRows(of keys: Set<String>) throws -> [String: Int] {
        var out: [String: Int] = [:]
        let context = ModelContext(container)
        let all = Array(keys)
        for start in stride(from: 0, to: all.count, by: 500) {
            let chunk: [String?] = all[start..<min(start + 500, all.count)].map { $0 }
            var descriptor = FetchDescriptor<TokenSample>(
                predicate: #Predicate<TokenSample> { chunk.contains($0.dedupKey) })
            descriptor.propertiesToFetch = [\.dedupKey]
            for sample in try context.fetch(descriptor) {
                if let key = sample.dedupKey { out[key, default: 0] += 1 }
            }
        }
        return out
    }

    /// Compare the archive against the store over a settled window and record
    /// the verdict where `make verify-data` can read it without the lock.
    ///
    /// The window is whole days ending before today, because the guarantee is
    /// eventual, not instantaneous — comparing right up to the newest turn
    /// reports ordinary sync lag as corruption, which is the false alarm that
    /// made the first version of this check useless.
    ///
    /// `quietSince` is the scan's mark from before this pass read the store
    /// (#527). The archive holds what the store held then; a cycle that saves
    /// after it can put rows before today into the rollups that the archive
    /// gets only on a later pass (a late turn, or one the reconcile's walk
    /// had passed). That is lag, not a divergence. On the scan actor no cycle
    /// could save mid-pass; from here the check runs only if none started
    /// meanwhile, and otherwise waits for the next pass. Nothing is recorded
    /// for a check that waits: the hour it is due from stays where it was.
    private func verifyIfDue(archive: RawArchive, context: ModelContext,
                             quietSince: UInt64?) throws {
        let now = clock()
        if let last = lastVerifyAt, now.timeIntervalSince(last) < Self.verifyInterval { return }
        // A cycle was part-way when this pass began: its rollups may already
        // lag the samples the forward path read.
        guard let quietSince else { return }

        // Whole days only, ending before today. Two reasons: today is still
        // being written on both sides, and comparing at a day boundary lets
        // the store side be answered from `DailyAggregate` — ~200 rows — where
        // summing the samples themselves means materializing all 190k, which
        // measured ~10.9 s. An integrity check that costs ten seconds an hour
        // on the scan actor is a regression, not a safeguard.
        //
        // Chaining through the rollup is sound because `make verify-data`
        // already proves hourly == samples; this adds archive == hourly.
        let today = TokenSample.formatDate(now)
        let archived = try archive.totals(beforeDate: today)

        // Hourly rather than daily purely because it carries `sampleCount`,
        // so the row count is checked too and not just the token sums. ~1,500
        // rows against ~190,000.
        var stored = RawArchive.Totals()
        let days = try context.fetch(FetchDescriptor<HourlyAggregate>(
            predicate: #Predicate<HourlyAggregate> { $0.date < today }))
        for day in days {
            stored.rows += Int64(day.sampleCount)
            stored.input += day.inputTokens
            stored.output += day.outputTokens
            stored.cacheRead += day.cacheReadTokens
            stored.cc5m += day.cacheCreation5mTokens
            stored.cc1h += day.cacheCreation1hTokens
        }

        // Store duplicates, counted as themselves (#487). The archive holds one
        // copy of each turn and the rollup counts every store row, so a key the
        // store held twice read here as an archive gap, every hour, and each
        // failure set `needsFullReconcile`: a full pass (69–323 s on a real
        // 1.2M-row store) that cannot remove a store row. Each key now counts
        // once, as the copy `repairDuplicateSamples` keeps, and the scan is
        // asked for that repair, which can. Looked for only when the sums
        // disagree: a duplicate always shows there, as the rollup's extra
        // row, and the look reads the store's whole `dedupKey` index, which a
        // passing check has no reason to pay for.
        let excess = archived != stored
            ? StoreDuplicates.excess(in: container, beforeDate: today) : nil

        // Every read of the store is done. If a cycle started since this pass
        // began, the two sides may straddle its save: try again next pass.
        guard ScanCoordinator.quietMark(on: container) == quietSince else { return }
        lastVerifyAt = now

        var storeDuplicates: Int64 = 0
        if let excess, excess.rows > 0 {
            storeDuplicates = excess.rows
            stored.rows -= excess.rows
            stored.input -= excess.input
            stored.output -= excess.output
            stored.cacheRead -= excess.cacheRead
            stored.cc5m -= excess.cc5m
            stored.cc1h -= excess.cc1h
            TelemetryCounters.add("data.archive_integrity.store_duplicates")
            requestDuplicateRepair()
        }

        // Carry counters forward rather than just the latest verdict. One
        // overwritten row answers "is it OK right now", which is the wrong
        // question — the question is "has it EVER disagreed", and a failure
        // that self-corrects before anyone looks would otherwise leave no
        // trace at all.
        let previous = try fetchMeta(ClaudeCodeMetaKey.archiveIntegrity, context: context)
        var checks = 0, mismatches = 0, worst = ""
        for field in (previous ?? "").split(separator: "|") {
            if field.hasPrefix("checks=") { checks = Int(field.dropFirst(7)) ?? 0 }
            if field.hasPrefix("mismatches=") { mismatches = Int(field.dropFirst(11)) ?? 0 }
            if field.hasPrefix("first=") { worst = String(field) }
        }
        checks += 1

        let stamp = Int(now.timeIntervalSince1970)
        var verdict: String
        if archived == stored {
            verdict = "ok|\(stamp)|\(archived.rows)"
            if storeDuplicates > 0 { verdict += "|store-duplicates=\(storeDuplicates)" }
        } else {
            mismatches += 1
            // The store's samples for the same days, counted, so a rollup
            // that disagrees with its own samples can be told from an archive
            // that is off (#433). A COUNT on the (date, model) index walks
            // every row before today: O(rows), 0.24 s of CPU for 1.17M rows
            // on a store copy, once per failing hourly check. Skipped while a
            // scan cycle is under way on this store (one may have started
            // since the comparison), when the rollups may still be catching up
            // with samples it already saved. nil if the count fails, which
            // must not stop the check.
            let midScan = ScanCoordinator.quietMark(on: container) == nil
            // Less the duplicates, as the rollup's count now is.
            let sampleRows = midScan ? nil : (try? context.fetchCount(FetchDescriptor<TokenSample>(
                predicate: #Predicate<TokenSample> { $0.date < today }))).map { Int64($0) - storeDuplicates }
            var detail = "rows \(archived.rows)/\(stored.rows) out \(archived.output)/\(stored.output)"
            // The other token fields only where they differ, so the line in
            // the log (and in `make verify-data`) names the field (#433).
            for (name, a, s) in [("in", archived.input, stored.input),
                                 ("cacheRead", archived.cacheRead, stored.cacheRead),
                                 ("cc5m", archived.cc5m, stored.cc5m),
                                 ("cc1h", archived.cc1h, stored.cc1h)] where a != s {
                detail += " \(name) \(a)/\(s)"
            }
            if let sampleRows { detail += " samples \(sampleRows)" }
            if storeDuplicates > 0 { detail += " store-duplicates \(storeDuplicates)" }
            if midScan { detail += " mid-scan" }
            // Direction and order of magnitude only, per field: what the
            // check-in sends.
            for key in ArchiveIntegrityGap.counterKeys(
                archived: Self.sums(archived), stored: Self.sums(stored),
                sampleRows: sampleRows, midScan: midScan) {
                TelemetryCounters.add(key)
            }
            verdict = "mismatch|\(stamp)|\(detail)"
            // Widen the next reconcile pass to everything. Convergence then
            // doesn't depend on the window having been wide enough, which is
            // the assumption that let this run for six days.
            needsFullReconcile = true
            // Only the FIRST divergence is kept: it's the one with diagnostic
            // value. Later ones are usually the same fault still present.
            if worst.isEmpty { worst = "first=\(stamp):\(detail)" }
            Log.write("ArchiveSync", "INTEGRITY: archive disagrees with the store — \(detail)")
        }
        verdict += "|checks=\(checks)|mismatches=\(mismatches)"
        if !worst.isEmpty { verdict += "|" + worst }
        // Integrity checks run on the sync's own slow cadence, so one tally
        // add each; the check-in sends ok vs mismatch.
        TelemetryCounters.add(archived == stored ? "data.archive_integrity.ok" : "data.archive_integrity.mismatch")
        // Logged every time, not only on failure: a soak needs to distinguish
        // "clean for two days" from "never ran".
        Log.write("ArchiveSync",
                  "integrity check \(checks): \(archived == stored ? "ok" : "MISMATCH") "
                  + "(\(archived.rows) turns, \(mismatches) mismatch(es) all-time"
                  + (storeDuplicates > 0
                     ? "; \(storeDuplicates) store duplicate row(s) counted once, repair requested)" : ")"))
        try writeMeta(ClaudeCodeMetaKey.archiveIntegrity, value: verdict, context: context)
    }

    private static func sums(_ t: RawArchive.Totals) -> ArchiveIntegrityGap.Sums {
        .init(rows: t.rows, input: t.input, output: t.output,
              cacheRead: t.cacheRead, cc5m: t.cc5m, cc1h: t.cc1h)
    }

    private func fetchMeta(_ key: String, context: ModelContext) throws -> String? {
        try context.fetch(FetchDescriptor<ClaudeCodeMeta>(
            predicate: #Predicate<ClaudeCodeMeta> { $0.key == key })).first?.value
    }

    private func writeMeta(_ key: String, value: String, context: ModelContext) throws {
        let existing = try context.fetch(FetchDescriptor<ClaudeCodeMeta>(
            predicate: #Predicate<ClaudeCodeMeta> { $0.key == key })).first
        if let existing { existing.value = value }
        else { context.insert(ClaudeCodeMeta(key: key, value: value)) }
        try context.save()
    }

    /// Append the transcript metadata waiting for the archive (#275): any file
    /// a full scan staged, then whatever the scan's cycles queued. Each
    /// table keeps one row per identity, so rows that arrive twice (a file
    /// staged twice, a line read again) add nothing.
    ///
    /// Its own failures are its own: a staged file that can't be read is
    /// logged and removed (keeping it would fail every pass), and a failed
    /// append stops the metadata for this launch, never the turns above.
    private func archiveMetadata(_ archive: RawArchive) {
        guard !metadataDisabled else {
            _ = metadataQueue?.drain()
            return
        }
        var added = ingestStagedFiles(archive)
        if let metadataQueue {
            let batch = metadataQueue.drain()
            if !batch.isEmpty {
                do {
                    let counts = try archive.appendMetadata(batch)
                    added.turnStarts += counts.turnStarts
                    added.toolUses += counts.toolUses
                    added.toolResults += counts.toolResults
                    added.agents += counts.agents
                } catch {
                    Log.write("ArchiveSync", "metadata disabled after error: \(error)")
                    metadataDisabled = true
                }
            }
        }
        noteMetadataAppended(added)
    }

    private func noteMetadataAppended(_ added: RawArchive.MetadataCounts) {
        metadataAppended += added.total
        if added.total > 0, metadataAppended >= nextMetadataLogAt {
            Log.write("ArchiveSync", "archived \(metadataAppended) metadata row(s) this session")
            nextMetadataLogAt = metadataAppended + 5_000
        }
    }

    /// Ingest, then remove, every staged parquet file.
    private func ingestStagedFiles(_ archive: RawArchive) -> RawArchive.MetadataCounts {
        var added = RawArchive.MetadataCounts()
        for file in stagedMetadataFiles() {
            do {
                let counts = try archive.ingestStagedMetadata(parquet: file)
                added.turnStarts += counts.turnStarts
                added.toolUses += counts.toolUses
                added.toolResults += counts.toolResults
                Log.write("ArchiveSync", "metadata from a full scan: \(counts.turnStarts) turn start(s), "
                          + "\(counts.toolUses) tool use(s), \(counts.toolResults) result(s) new")
            } catch {
                Log.write("ArchiveSync", "metadata staged in \(file.lastPathComponent) not archived: \(error)")
            }
            try? FileManager.default.removeItem(at: file)
        }
        return added
    }

    /// The bulk metadata pass a full scan asked for (#275): every transcript
    /// read by `ArchiveImporter.metadataSQL` into a staged parquet file, which
    /// is ingested here, and every subagent's meta. Here, after the scan's
    /// cycle has committed, never in it: a full scan is a new user's first
    /// launch, and this took as long again as the usage import. On the
    /// archive's own actor at utility, so nothing in a scan cycle waits on
    /// it, and nothing a view or an alert reads comes from these tables. The
    /// importer's database is closed by now, and the scan has given its
    /// memory back (`MemoryHygiene.relieve`), so its peak is its own.
    ///
    /// A quit or a crash cuts a pass short with nothing half done that
    /// matters: the request stays, with the attempt counted before the pass
    /// began; rows already appended are kept, and the retry adds only the
    /// rest (each table keeps one row per identity). A second attempt that
    /// does not finish drops the request (`maxMetadataPassAttempts`), logged:
    /// the live scan still fills the tables going forward, and the next full
    /// scan asks again.
    func runMetadataPassIfRequested() {
        guard !disabled, let archive = try? openIfNeeded() else { return }
        runMetadataPassIfRequested(archive)
    }

    private func runMetadataPassIfRequested(_ archive: RawArchive) {
        guard !metadataDisabled, let staging = metadataStaging,
              var request = ArchiveImporter.metadataPassRequest(in: staging) else { return }
        guard request.attempts < ArchiveImporter.maxMetadataPassAttempts else {
            Log.write("ArchiveSync", "metadata pass dropped after \(request.attempts) attempt(s) that did not finish")
            ArchiveImporter.clearMetadataPass(in: staging)
            return
        }
        request.attempts += 1
        do {
            try ArchiveImporter.writeMetadataPass(request, in: staging)
        } catch {
            Log.write("ArchiveSync", "metadata pass not started: \(error)")
            return
        }
        // A file a cut-short pass was writing: never ingested, and redone.
        for name in (try? FileManager.default.contentsOfDirectory(atPath: staging.path)) ?? []
        where name.hasSuffix(".partial") {
            try? FileManager.default.removeItem(at: staging.appendingPathComponent(name))
        }
        let started = clock()
        let spill = FileManager.default.temporaryDirectory
            .appendingPathComponent("pacer-metadata-\(ProcessInfo.processInfo.processIdentifier)-\(UUID().uuidString)")
        defer {
            try? FileManager.default.removeItem(at: spill)
            MemoryHygiene.relieve()
        }
        do {
            let roots = request.directories.map {
                ClaudePathResolver.ResolvedRoot(
                    root: URL(fileURLWithPath: $0, isDirectory: true).deletingLastPathComponent(),
                    projectsDirectory: URL(fileURLWithPath: $0, isDirectory: true))
            }
            let agents = try ArchiveImporter.stageMetadata(spill: spill, roots: roots, into: staging,
                                                           threads: metadataPassThreads)
            var added = ingestStagedFiles(archive)
            added.agents += try archive.appendMetadata(agents).agents
            ArchiveImporter.clearMetadataPass(in: staging)
            noteMetadataAppended(added)
            Log.write("ArchiveSync", String(
                format: "metadata pass: %lld turn start(s), %lld tool use(s), %lld result(s), %lld agent(s) new "
                    + "in %.1f s (attempt %d)",
                added.turnStarts, added.toolUses, added.toolResults, added.agents,
                clock().timeIntervalSince(started), request.attempts))
        } catch {
            Log.write("ArchiveSync", "metadata pass failed (attempt \(request.attempts)): \(error)")
        }
    }

    /// Staged parquet files, oldest first. `ArchiveImporter` writes each under
    /// a temporary name and renames it when whole, so a file listed here is
    /// complete.
    private func stagedMetadataFiles() -> [URL] {
        guard let metadataStaging,
              let names = try? FileManager.default.contentsOfDirectory(
                at: metadataStaging, includingPropertiesForKeys: [.contentModificationDateKey])
        else { return [] }
        return names.filter { $0.pathExtension == "parquet" }.sorted {
            let a = (try? $0.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
            let b = (try? $1.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
            return a < b
        }
    }

    /// Rows in each metadata table (#275), for diagnostics.
    func metadataRowCounts() -> RawArchive.MetadataCounts? {
        guard !disabled else { return nil }
        return try? openIfNeeded().metadataRowCounts()
    }

    /// Turns currently archived — for `make verify-data` and diagnostics.
    func archivedTurnCount() -> Int64? {
        guard !disabled, let count = try? openIfNeeded().totals().rows else { return nil }
        return count
    }

    /// One place both the forward path and reconciliation build a row, so the
    /// two can't drift on something like which project path gets recorded.
    ///
    /// The line's observations come from the ledger the scan filled as it
    /// stored or rewrote the turn (#543): the store doesn't keep them. Looked
    /// up by the copy the row holds (its output tokens), never by the turn
    /// alone: the scan records a copy before its cycle saves it, so the ledger
    /// may already hold the finished copy of a turn whose partial row this
    /// is, and that copy's values are not this row's. A row the ledger has
    /// nothing for archives them NULL, "not recorded" (a turn stored before
    /// this launch, or before #543), except a re-append at equal output,
    /// which takes the archived copy's (`reconcile`).
    private func row(from sample: TokenSample) -> ArchiveRow {
        let observations = observationLedger?.observations(for: ArchiveObservationLedger.key(
            dedupKey: sample.dedupKey, sampledAt: sample.sampledAt, model: sample.model,
            breakdown: sample.breakdown))
        return ArchiveRow(
            sampledAt: sample.sampledAt,
            date: sample.date,
            localHour: sample.localHour >= 0
                ? sample.localHour
                : Calendar.current.component(.hour, from: sample.sampledAt),
            model: sample.model,
            breakdown: sample.breakdown,
            sourceCostUSD: sample.sourceCostUSD,
            dedupKey: sample.dedupKey,
            sessionId: sample.sessionId,
            // The RAW cwd — canonicalization is a view over the alias graph,
            // and the graph changes. Never bake it in here.
            originalProjectPath: sample.originalProjectPath ?? sample.projectPath,
            ccVersion: sample.ccVersion,
            accountId: sample.accountId,
            speed: sample.speed,
            inferenceGeo: sample.inferenceGeo,
            thinkingTokens: sample.thinkingTokens,
            observations: observations)
    }

    /// The ledger lets go of what these rows archived: each row's own copy's
    /// entry, and only while it holds the values written. A row archived
    /// NULL took nothing, so whatever was recorded for its copy since stays.
    private func consumeObservations(of rows: [ArchiveRow]) {
        guard let observationLedger, observationLedger.count > 0 else { return }
        observationLedger.consume(rows.compactMap { row in
            row.observations.map {
                (ArchiveObservationLedger.key(dedupKey: row.dedupKey, sampledAt: row.sampledAt,
                                              model: row.model, breakdown: row.breakdown), $0)
            }
        })
    }

    /// Hourly, drop ledger entries no append has taken in
    /// `ArchiveObservationLedger.retention`: turns the archive already held
    /// (a rebuild re-reads them), or a row the reconcile never re-appended.
    private func evictObservationsIfDue() {
        guard let observationLedger else { return }
        let now = clock()
        if let last = lastLedgerEvictAt, now.timeIntervalSince(last) < 3600 { return }
        lastLedgerEvictAt = now
        let dropped = observationLedger.evict(
            recordedBefore: now.addingTimeInterval(-ArchiveObservationLedger.retention))
        if dropped > 0 { Log.write("ArchiveSync", "observation ledger: dropped \(dropped) unclaimed") }
    }

    private func openIfNeeded() throws -> RawArchive {
        if let archive { return archive }
        let opened = try RawArchive(url: archiveURL)
        // Once per launch, and a no-op unless something is actually wrong.
        // The store's own duplicate repair removes rows the archive already
        // holds; without this the two would disagree forever and
        // `make verify-data` would fail on every run from then on.
        if let removed = try? opened.collapseDuplicates(), removed > 0 {
            Log.write("ArchiveSync", "collapsed \(removed) duplicate turn(s) in the archive")
            TelemetryCounters.add("data.archive_duplicates_collapsed", Int(removed))
        }
        archive = opened
        return opened
    }
}

/// Where the raw archive's DuckDB connection lives, and everything that uses
/// it (#527).
///
/// Not `ScanActor`: an archive pass is minutes of synchronous DuckDB and store
/// reads on a starved Mac, and a scan cycle that suspended on its transcript
/// read waited behind all of it to resume. Serial, so the one connection is
/// never used from two threads at once and two passes never interleave.
///
/// On a dispatch queue of its own rather than the cooperative pool: a pass
/// blocks its thread for as long as it runs, and the pool has one thread per
/// core for everything else Pacer awaits. Utility, as the scan loop runs.
@globalActor
actor ArchiveActor {
    static let shared = ArchiveActor()

    private let queue = DispatchSerialQueue(label: "com.ericandrechek.pacer.archive", qos: .utility)

    nonisolated var unownedExecutor: UnownedSerialExecutor {
        queue.asUnownedSerialExecutor()
    }
}
