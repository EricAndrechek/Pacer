import Foundation
import SwiftData
import Synchronization

/// Orchestrates one scan cycle and (in `runForever`) keeps cycling on
/// FSEvents triggers. Owns no parsing logic — just glues together the
/// resolver, scanner, persister, recomputer, probe, and watcher.
///
/// **Cursor + persister hoisting:** Each cycle loads per-file byte-offset
/// cursors from the SwiftData store, hands them to the scanner, and
/// persists the updates afterwards. The `SamplePersister` is constructed
/// once per coordinator lifetime — its in-memory dedup Set is the
/// performance-critical state and rebuilding it every cycle (the original
/// design) was loading every `TokenSample` from disk on every FSEvent.
///
/// The full-vs-incremental decision keys off `ClaudeCodeMetaKey.scanVersion`:
/// when the on-disk version doesn't match this binary's
/// `currentScanVersion`, we wipe cursors so every JSONL gets re-read
/// (the persister still rejects existing rows by dedupKey).
@ScanActor
public final class ScanCoordinator {

    /// Bump this constant when a parser/aggregation change requires
    /// re-reading historical JSONL. The daemon will detect the version
    /// drift on next launch and wipe cursors so every file is re-read.
    /// Bump when a parsing change should reprocess every JSONL line.
    /// The scan compares this to the stored value in
    /// `ClaudeCodeMeta.scanVersion`; on mismatch it forces a full
    /// re-scan (every cursor reset to byte offset 0) so all samples
    /// re-parse with the new logic.
    ///
    /// History:
    /// - "1" — initial release.
    /// - "2" — `JSONLParser` now runs `cwd` through
    ///         `ProjectPathCanonicalizer` so worktree-spawned agents
    ///         attribute back to the parent project. Forced re-scan
    ///         updates `TokenSample.projectPath` on the existing
    ///         rows, then the cost-recompute pass on the same cycle
    ///         rebuilds `ProjectDailyAggregate` rows under the new
    ///         project keys.
    /// - "3" — dedup keeps the *finished* copy of a streamed message
    ///         instead of the first one. Existing stores hold the
    ///         mid-stream snapshot for any message Claude Code wrote
    ///         more than once — on the maintainer's own store that was
    ///         29.5M output tokens, 63% of the output recorded. The
    ///         forced re-read is what repairs them: the persister now
    ///         upgrades a stored row when a larger-output copy arrives
    ///         rather than skipping it as a duplicate, so simply
    ///         re-reading every transcript corrects history in place.
    ///         Rows whose transcripts Claude Code has since rotated
    ///         away keep their old values — we never delete a sample we
    ///         can no longer re-derive.
    /// - "4" — `usage.speed`, `usage.inference_geo` and `usage.iterations[]`
    ///         are parsed (#218). The re-read gives stored fast-mode and
    ///         US-residency turns their marker, so the v17 cost rebuild can
    ///         price them at their premium, and splits multi-call responses
    ///         into one row per call (`SamplePersister.backfillsPricingDetail`).
    /// - "5" — the bulk importer recorded each file's cursor *after* reading
    ///         it, at the file's size then, so lines a live session appended
    ///         during the import were skipped for good. The fix takes the
    ///         cursor first, at the last whole line. Re-reading every
    ///         transcript recovers the turns an earlier import skipped (the
    ///         persister's dedup makes the rest no-ops). A store coming from
    ///         "3" re-reads once either way; this only adds a pass for stores
    ///         already at "4".
    public static let currentScanVersion = "5"

    /// The priority the app runs the scan loop at (`AppBackgroundService`),
    /// and everything it hangs off the loop's results. The cycles that rebuild
    /// history run at it; ordinary incremental cycles do not (#608, below).
    ///
    /// Utility, not the user-initiated priority a bare `Task {}` started from
    /// the main thread inherits. The first cycle after a `currentScanVersion`
    /// or `costRecomputeVersion` bump re-reads every transcript and rebuilds
    /// every rollup — minutes of CPU — and at user-initiated it competed on
    /// equal terms with whatever the user was doing (#326). Utility is the
    /// class for long-running work the user isn't waiting on; the engine
    /// refit and the history prune already run there.
    ///
    /// **Not for every cycle (#608).** An incremental cycle is tens of
    /// milliseconds, but at utility (thread priority 20) it loses to every
    /// default-QoS thread (31): on a Mac held at a load of 40–500 by builds and
    /// simulators, cycles took 18 s to 514 s and the store fell 13 minutes
    /// behind the transcripts. The live meter only counts turns that are in
    /// the store, so it sat still. `incrementalPriority` is what those cycles
    /// run at; `priority(for:)` decides, per cycle. Don't flatten the two back
    /// into one: one priority either starves ingest or lets an upgrade's
    /// minutes of CPU compete with the user.
    public nonisolated static let loopPriority: TaskPriority = .utility

    /// Bumped when a code change requires recomputing the cost columns
    /// on existing aggregates.
    ///
    /// "5" — `TokenSample.localHour` is now stored at insert instead of
    /// derived on every read. Existing rows carry the `-1` sentinel and their
    /// `HourlyAggregate` rows were computed under whatever calendar was
    /// current at the time, so a DST/timezone shift left 64 of 1,440 buckets
    /// holding another hour's numbers (one 289k output too low while its
    /// neighbour ran 253k high). The bump drives the whole-table walk that
    /// backfills the field and rebuilds every aggregate from it. ScanCoordinator detects a mismatch on
    /// startup and folds every known sample's (date,model),
    /// (project,date), and sessionId into the persister's dirty set
    /// — the recomputers then rebuild every aggregate row from the
    /// underlying TokenSamples.
    ///
    /// History:
    /// - "1" — initial release.
    /// - "2" — fixed `ProjectAggregateRecomputer` and
    ///         `SessionInfoRecomputer` to honor cost mode + pricing
    ///         (previously they collapsed to `sourceCostUSD ?? 0`
    ///         and showed $0 for every CC line without a stored cost).
    /// - "3" — `AnthropicFallbackPricing` added for Fable 5 / Mythos 5
    ///         (LiteLLM had no entries at their 2026-06-09 launch, so
    ///         their samples aggregated at $0) and zero-priced LiteLLM
    ///         placeholder rows are now dropped at decode. Rebuild so
    ///         historical Fable/Mythos usage picks up real pricing.
    /// - "4" — Mythos Preview gained real rates ($25/$125 per MTok,
    ///         previously $0 via LiteLLM's zero placeholder) and
    ///         pricing refresh now gap-fills from models.dev, which
    ///         can price models LiteLLM lacked at earlier scans.
    /// - "6" — recomputes could run before `SampleCostCache` was warm,
    ///         and an unwarm cache prices everything at $0. Any bucket
    ///         rebuilt in that window kept the zero permanently, because
    ///         a rollup can't distinguish "cost $0" from "not priced".
    ///         Measured as project rollups sitting $663 under the daily
    ///         rollup for one day — the entire `claude-fable-5` share.
    ///         The scan now warms pricing before recomputing anything;
    ///         this rebuild clears the zeros already written.
    /// - "7" — the embedded snapshot had gone two months stale, so models
    ///         released since (claude-opus-5, claude-fable-5-1) were absent
    ///         from it entirely and priced at $0 until the network refresh
    ///         landed. Buckets rebuilt inside that window kept the zero.
    ///         Same shape as "6" — a warm-up race — but the cause was the
    ///         *contents* of the snapshot rather than the timing of the
    ///         cache, so warming it earlier could not have helped.
    ///         Surfaced as `make verify-data` reporting hourly $4.78 above
    ///         daily for one day, entirely `claude-fable-5-1`: identical
    ///         tokens, two different prices, because the two rollups were
    ///         computed either side of the refresh. The snapshot is now
    ///         regenerated (2,931 → 3,518 models) and gap-filled from a
    ///         third catalog; this rebuild re-prices what was written blind.
    /// - "8" — `AccountDailyAggregate` arrived. It is written by the same
    ///         pass that writes `DailyAggregate`, so it only exists for
    ///         buckets recomputed since; an existing store needs one rebuild
    ///         to populate it or the per-account view would show a store's
    ///         whole history as belonging to nobody.
    /// - "9" — the incremental fast path (`fastPathApply`) adds a sample to an
    ///         existing `DailyAggregate` rather than rebuilding the bucket,
    ///         so it never reached `syncAccountRows` and every
    ///         incrementally-applied sample landed in the global total and
    ///         nowhere else. Caught within minutes by the cross-rollup check
    ///         added with "8" — one bucket and $0.99 apart — which is the
    ///         entire argument for checking two views of one source against
    ///         each other rather than trusting them.
    /// - "10" — `AccountHourlyAggregate` arrived, written by the same passes
    ///          that write `HourlyAggregate`. Existing stores need one
    ///          rebuild to populate it, exactly as "8" did for the daily
    ///          rollup.
    /// - "11" — `AccountProjectDailyAggregate` arrived. Same reason as "8"
    ///          and "10": the rows only exist for buckets recomputed since.
    /// - "13" — `AccountSessionInfo` arrived, completing the per-account
    ///          rollups. Version 12 shipped it with a session fast path that
    ///          re-derived account rows from a fetch that could not see the
    ///          cycle's pending inserts, leaving them one batch behind; this
    ///          rebuild repairs those rows.
    /// - "14" — and 13 shipped with `recomputeOne` never calling
    ///          `syncAccountSessionRows` at all, so only the bulk path
    ///          maintained the session account rows. This rebuild repairs
    ///          them.
    /// - "15" — `AccountHourlyAggregate` gained `sampleCount`. The global
    ///          hourly rollup always carried it and the per-account one did
    ///          not, on the reasoning that nothing user-facing read it — but
    ///          the dashboard's Now tile gates its entire contents on it, so
    ///          under any per-account scope it read "Nothing running." however
    ///          hard you were working. Existing rows carry 0 until rebuilt.
    /// - "16" — 15 shipped with the field added and *nothing writing it*: an
    ///          edit to both hourly write paths was staged in a script that
    ///          aborted on an unrelated assertion, so the rebuild produced
    ///          1,936 account rows with real tokens and a zero count. The
    ///          check in `make verify-data` is what caught it, one bump late.
    /// - "17" — pricing epic, part 1 (#279). Every bucket is re-priced at the
    ///          rate in effect when each request was made (the dated
    ///          `PriceRecord` ledger, #296) instead of at the one current rate
    ///          per model, and gains its cost split into five component
    ///          columns (`costInput` … `costCacheWrite1h`), which sum to its
    ///          total. Exact price matching (#216) changes which price a
    ///          model gets where the old substring search guessed a sibling:
    ///          on a real store, Sonnet 5.5's first week priced at Sonnet 5's
    ///          cache-read rate. Tiers are priced per request on the whole
    ///          prompt (#297): Haiku 5.5 over 100k, and the old Sonnet 4/4.5
    ///          200k tier, which used to split each category at 200k. The
    ///          rebuild also fills the global rollups' `pricedByRecordIds`
    ///          (#217), from which later price changes rebuild only what they
    ///          touch. One bump for all of it, so the store is rebuilt once.
    /// - "18" — PR #340: a stored cost (Claude Code's `costUSD`) is split
    ///          into the five parts by the ledger's own weights in `.display`
    ///          mode too, as `.auto` already did, and an unpriced model's
    ///          split uses list-price ratios rather than token counts. Only
    ///          the per-part columns move; every total is unchanged.
    /// - "19" — 2026-10-22: the project rollups (global and per account)
    ///          store every model's five token parts and the cost of each
    ///          (`modelBreakdownJSON`), replacing a per-model input + output
    ///          count and a per-model cost total, so a project's By model
    ///          card can show what its models really used. Session rows'
    ///          `topModel` is re-picked by all five parts rather than by
    ///          input + output (#215). Existing rows carry no split until
    ///          rebuilt — the incremental path declines such a row and
    ///          rebuilds it, but only this pass reaches buckets nothing
    ///          writes to again. Every column total is unchanged. The same
    ///          pass re-keys unattributed rows to `~unattributed`: the old
    ///          U+0000-prefixed sentinel was cut short by SQLite, which
    ///          collapsed each account rollup's unattributed rows into one.
    ///          Each rebuilt bucket deletes the old row as an orphan.
    public static let currentCostRecomputeVersion = "19"

    /// Generation of the duplicate-turn repair.
    ///
    /// - "1" — collapse turns stored more than once under one `dedupKey`.
    ///         Found on a real store as 126 byte-identical pairs from
    ///         2026-05-06/07, inflating those two days. The dedup guard makes
    ///         this impossible now; this clears what predates it.
    public static let currentDuplicateRepairVersion = "1"

    /// Version of the project-path canonicalization rules. Bumped when
    /// a parsing/canonicalization change requires updating in-place
    /// the `projectPath` field on every existing TokenSample row —
    /// because the dedup-skip path during a full re-scan otherwise
    /// never reaches the field. Triggers a one-pass migration on
    /// first cycle of every persister lifetime where the stored
    /// version doesn't match.
    ///
    /// History:
    /// - "1" — strip `/.claude/worktrees/<id>` and `/.worktrees/<id>`
    ///         segments so subagent worktrees attribute back to the
    ///         parent project.
    /// - "2" — `ProjectPathCanonicalizer` now consults a user-defined
    ///         `ProjectPathAlias` table after the worktree-strip pass.
    ///         Forced migration re-canonicalizes every existing
    ///         TokenSample with the current alias map and rebuilds
    ///         affected `ProjectDailyAggregate` rows under the new
    ///         keys.
    /// - "3" — `TokenSample.originalProjectPath` added. The migration
    ///         also backfills `originalProjectPath` for every row
    ///         where it's nil (copies from `projectPath`) so the
    ///         sub-project drill-down has SOMETHING to bucket on
    ///         even for historical rows. New rows after this set the
    ///         field at insert time, with the true pre-canonical cwd.
    /// - "4" — Sibling-worktree merge now prefers the **main** worktree
    ///         (`.git/` is a directory) over secondary worktrees
    ///         (`.git` is a file pointing at
    ///         `<main>/.git/worktrees/<name>`), regardless of which
    ///         worktree the user touched most recently. The previous
    ///         "most-recently-active wins" rule was producing the
    ///         wrong direction for layouts like
    ///         `~/Code/repo` + `~/Code/repo.issue-160` (the main repo
    ///         got aliased into the worktree, so Projects showed the
    ///         feature-branch name instead of the repo name). The
    ///         migration calls `ProjectGitRootAutoAliaser.
    ///         reconcileSiblingMergeAliases()` once on this bump to
    ///         delete existing aliases that point at a non-main
    ///         sibling; the regular `run()` then re-creates them in
    ///         the corrected direction.
    public static let currentPathCanonicalizationVersion = "4"

    /// Bumped to run the one-time alias origin-classification backfill —
    /// see `ClaudeCodeMetaKey.aliasOriginClassificationVersion` and
    /// `ProjectGitRootAutoAliaser.backfillOriginClassification`. "1" is
    /// the initial pass that classifies pre-existing aliases (written
    /// before the `isAutoGenerated` field) as auto vs manual.
    public static let currentAliasOriginClassificationVersion = "1"
    /// Bump to re-run the one-time single-account backfill.
    public static let currentAccountBackfillVersion = "1"

    /// Bumped to backfill a stable `ProjectMeta.colorSeed` for every
    /// existing project (donut/legend colors are derived from it). "1" is
    /// the initial pass.
    public static let currentColorSeedVersion = "1"

    /// Meta key for the aliases-table fingerprint. The fingerprint is
    /// `sha-of(sourcePath→canonicalPath rows, sorted)`; on mismatch
    /// the next scan re-canonicalizes every TokenSample with the new
    /// alias map. This is what makes "user adds/removes an alias"
    /// trigger an automatic data migration on the next scan cycle —
    /// `pathCanonicalizationVersion` only covers code-driven changes.
    private static let aliasesFingerprintMetaKey = "aliases_fingerprint"

    public struct Configuration: Sendable {
        public var costMode: CostMode
        public var watcherMode: JSONLWatcher.Mode
        public var probeStatsCache: Bool
        public var saveBatchSize: Int
        /// Cadence/jitter/backoff knobs for OAuth polling. The poller
        /// only runs when `oauthClient` is non-nil at coordinator
        /// init; passing a configuration here without a client is a
        /// no-op (matches the test default — no network calls).
        public var oauthPolling: OAuthPoller.Configuration
        /// Optional faster path for **full** scans only — first launch and
        /// parser-version re-derivations. `nil` (the default, and what the
        /// widget extension and tests use) keeps every scan on
        /// `JSONLScanner`. See `BulkTranscriptImporter`.
        public var bulkImporter: BulkTranscriptImporter?
        /// The raw archive, read back on launch for any turn it holds that
        /// the store lacks (#526). `nil` (the default: tests, the widget,
        /// diagnostic runs) never reads it. See `ArchiveRestore`.
        public var archiveRestore: ArchiveRestoreSource?
        /// Claude Desktop's Claude Code session records, which say which
        /// account each Desktop session billed (#244). The process's shared
        /// reader by default, which reads nothing in tests; nil leaves
        /// Desktop's turns unattributed. See `DesktopSessionDirectory`.
        public var desktopSessions: DesktopSessionDirectory?
        /// Writes the default login down for the `pacer` command line (#343),
        /// so `pacer status` can tell a verdict gated before a login switch.
        /// The user's own app only by default; tests and diagnostic runs
        /// get one that writes nothing. See `DefaultLoginMarker`.
        public var loginMarker: DefaultLoginMarkerPublisher
        /// Called once, when the loop's first cycle has ended, however it
        /// ended, any rebuild in it included: what launch work that should not
        /// compete with the first cycle waits for (`ArenaStartGate`).
        public var onFirstCycleEnded: (@Sendable () -> Void)?
        /// Told the models with usage and no price (`UnpricedModels.State`)
        /// after the first cycle's save and after any cycle that changed
        /// them: `UnpricedModels.publish` (the "price pending" mark, the
        /// hourly price checks, the Sentry report) unless a test passes its
        /// own.
        public var onUnpricedModels: @Sendable (UnpricedModels.State) -> Void
        /// Where each stored turn's archive-only observations go, for the
        /// raw archive's writer to pick up (#543). The app passes
        /// `ArchiveObservationLedger.shared`, which `ArchiveSync` reads; nil
        /// (tests, the widget, diagnostic runs) records nothing.
        public var observationLedger: ArchiveObservationLedger?
        /// Where the transcript metadata each cycle reads goes, for the raw
        /// archive's writer to pick up (#275): what started each turn, each
        /// tool call and its result's size, each subagent's spawn settings.
        /// The app passes `ArchiveMetadataQueue.shared`, which `ArchiveSync`
        /// drains; nil (tests, the widget, diagnostic runs) reads no user
        /// record at all, so the scan costs what it did before.
        public var metadataQueue: ArchiveMetadataQueue?
        /// Held for the length of each scan cycle, so a Pacer macOS has
        /// napped behind a locked screen still records (#598). The process's
        /// own, which does nothing until the app turns it on; a test passes
        /// one it can read.
        public var dataPathActivity: DataPathActivity
        /// Where the watcher reports how long transcript changes wait to be
        /// ingested (#608), for the local API's `pacer_ingest_lag_seconds`.
        /// The app passes `IngestBacklog.shared`, which the API reads; nil
        /// (tests, diagnostic runs) gives the watcher one nothing reads.
        public var ingestBacklog: IngestBacklog?

        public init(
            costMode: CostMode = .auto,
            watcherMode: JSONLWatcher.Mode = .live(latencySeconds: 0.5, backstopInterval: 60),
            probeStatsCache: Bool = true,
            saveBatchSize: Int = 1_000,
            oauthPolling: OAuthPoller.Configuration = OAuthPoller.Configuration(),
            bulkImporter: BulkTranscriptImporter? = nil,
            archiveRestore: ArchiveRestoreSource? = nil,
            desktopSessions: DesktopSessionDirectory? = .shared,
            loginMarker: DefaultLoginMarkerPublisher = DefaultLoginMarkerPublisher(),
            onFirstCycleEnded: (@Sendable () -> Void)? = nil,
            onUnpricedModels: @escaping @Sendable (UnpricedModels.State) -> Void = { UnpricedModels.publish($0) },
            observationLedger: ArchiveObservationLedger? = nil,
            metadataQueue: ArchiveMetadataQueue? = nil,
            dataPathActivity: DataPathActivity = .shared,
            ingestBacklog: IngestBacklog? = nil
        ) {
            self.ingestBacklog = ingestBacklog
            self.observationLedger = observationLedger
            self.metadataQueue = metadataQueue
            self.dataPathActivity = dataPathActivity
            self.costMode = costMode
            self.watcherMode = watcherMode
            self.probeStatsCache = probeStatsCache
            self.saveBatchSize = saveBatchSize
            self.oauthPolling = oauthPolling
            self.bulkImporter = bulkImporter
            self.archiveRestore = archiveRestore
            self.desktopSessions = desktopSessions
            self.loginMarker = loginMarker
            self.onFirstCycleEnded = onFirstCycleEnded
            self.onUnpricedModels = onUnpricedModels
        }
    }

    public struct ScanReport: Sendable {
        public let wasFullScan: Bool
        public let scanProgress: JSONLScanner.ScanProgress
        public let persisterStats: SamplePersister.Stats
        public let recomputeStats: AggregateRecomputer.Stats
        public let hourlyRecomputeStats: HourlyAggregateRecomputer.Stats
        public let projectRecomputeStats: ProjectAggregateRecomputer.Stats
        public let sessionRecomputeStats: SessionInfoRecomputer.Stats
        public let probeResult: StatsCacheProbe.ProbeResult?
        public let durationSeconds: Double
        public let phaseTimings: PhaseTimings
        /// Seconds from the newest turn this cycle inserted to its commit:
        /// how far ingest ran behind the transcripts (#608), the scan line's
        /// `lag=`. nil when the cycle inserted nothing, so an idle stretch
        /// never reads as lag.
        public let ingestLagSeconds: Double?
    }

    /// Per-phase wall-clock breakdown of one scan cycle. Captured by
    /// `runScanCycle`; logged inline so a `scan: ...` line in the log
    /// shows exactly which sub-step ate the cycle's budget.
    ///
    /// All values are milliseconds (Double for sub-ms precision in
    /// tests/CI; the log line rounds to Int). Phases are recorded in
    /// the order they execute inside `runScanCycle` — keep the
    /// `formatReport` ordering aligned so the log line reads top-to-
    /// bottom through the cycle.
    public struct PhaseTimings: Sendable {
        /// Auto-aliaser pass: probe distinct project paths for nearby
        /// `.git`, write aliases. Includes optional sibling-merge
        /// reconciliation that fires on a `pathCanonicalizationVersion`
        /// bump. Cheap in steady state (most paths already probed).
        public var autoAliasMs: Double = 0
        /// Alias + meta + cursor setup: `loadAliases`, the four
        /// `fetchMeta(...)` reads (scanVersion, costRecomputeVersion,
        /// pathCanonicalizationVersion, aliasesFingerprint),
        /// `loadCursors`/`deleteAllCursors`, persister construction +
        /// `clearDirtyPairs`, and the four `consumeMissing*` recovery
        /// drains. Cheap on a warm DB; first scan after a schema bump
        /// can be 100s of ms because `markEverySampleDirty` walks
        /// every TokenSample.
        public var metaPrepMs: Double = 0
        /// In-place path canonicalization migration: only non-zero when
        /// the code-level `pathCanonicalizationVersion` or the user's
        /// alias-table fingerprint changed. Walks every TokenSample so
        /// can be significant on a large store.
        public var migrationMs: Double = 0
        /// JSONL file walk: stat every known cursor file, open + read
        /// from cursor offset on changed files, parse each new line,
        /// emit to the InsertSink. On steady-state writes this is the
        /// `887-file stat sweep + 1-line parse` cost.
        public var scanMs: Double = 0
        /// The raw archive's launch check and restore (#526): the check, the
        /// read of the dates it found short, and their inserts. Zero on every
        /// cycle but a launch's first.
        public var archiveRestoreMs: Double = 0
        /// `await watcher.consumeChangedPaths()` — drain the FSEvents
        /// path hints buffered on the watcher actor since the last
        /// cycle. Separated from `scanMs` because the cost is an actor
        /// hop, not file I/O — if this number is high while `scanMs`
        /// stays small, the watcher actor is contended (typically by
        /// FSEvents bursts during heavy Claude Code writes).
        public var consumeChangedPathsMs: Double = 0
        /// `SamplePersister.flush` — currently O(1) (just resets the
        /// pending-insert counter). Kept separate so a future change
        /// that adds work here is visible.
        public var flushMs: Double = 0
        /// `saveCursors`: update or insert one `JSONLFileCursor` row
        /// per file changed this cycle. No save here — the terminal
        /// `context.save()` commits them.
        public var saveCursorsMs: Double = 0
        /// `AggregateRecomputer.recompute` — daily (date, model) rollup.
        /// Per-pair fetch + upsert on the main context for ≤64 pairs,
        /// background `@ModelActor` worker above that threshold.
        public var dailyRecomputeMs: Double = 0
        /// `HourlyAggregateRecomputer.recompute` — (date, hour, model)
        /// rollup. Same dispatch shape as `dailyRecomputeMs`.
        public var hourlyRecomputeMs: Double = 0
        /// `ProjectAggregateRecomputer.recompute` — (projectPath, date)
        /// rollup. Same dispatch shape as `dailyRecomputeMs`.
        public var projectRecomputeMs: Double = 0
        /// `SessionInfoRecomputer.recompute` — per-session rollup. Same
        /// dispatch shape as `dailyRecomputeMs`.
        public var sessionRecomputeMs: Double = 0
        /// `StatsCacheProbe.probeAndStore`: reads `~/.claude/stats-cache.json`
        /// and stashes the result. Cheap; nil-probe path is zero.
        public var probeMs: Double = 0
        /// Terminal commit: the five `writeMeta(...)` updates (only
        /// when `cycleDidWork || isFullScan`) plus the one
        /// `context.save()`. The save is the @Query-fanout
        /// trigger — every visible card refetches when this commits.
        public var saveMs: Double = 0
        /// `postScanCycleSummary`: NotificationCenter post for widgets
        /// + other out-of-process consumers. Sub-ms.
        public var notifMs: Double = 0
    }

    private let container: ModelContainer
    /// Scan-loop context, lazily created on first `@ScanActor` access.
    /// `ModelContext` is thread-affine, so it must be born on the same
    /// executor that uses it — deferring creation past the (nonisolated)
    /// init guarantees it's created on `ScanActor`, not on whatever
    /// thread happened to call the initializer.
    private var _context: ModelContext?
    private var context: ModelContext {
        if let _context { return _context }
        let c = ModelContext(container)
        _context = c
        return c
    }
    private let configuration: Configuration
    private let scanner: JSONLScanner
    private let watcher: JSONLWatcher
    private let resolver: ClaudePathResolver
    private let probe: StatsCacheProbe?
    /// nil disables OAuth polling. Tests leave this nil so no network
    /// or keychain access happens; the app constructs a default
    /// `OAuthClient()` to enable Tier 3 rate-limit windowing.
    private let oauthPoller: OAuthPoller?

    private var resolvedRoots: [ClaudePathResolver.ResolvedRoot] = []
    /// Watches which account is logged in and records the activation
    /// trail that gives every `TokenSample` its `accountId`. Lazily built
    /// because it needs the scan context, which is born on `@ScanActor`.
    private var accountTrailRecorder: AccountTrailRecorder?
    /// Claude Desktop's session records, read on first use and then only when
    /// a Desktop turn names a session not seen yet.
    private var desktopSessions: DesktopSessionDirectory? { configuration.desktopSessions }
    /// The login this process last saw, so account-following reacts to a
    /// change rather than re-asserting the same answer every cycle.
    private var lastObservedLoginAccount: String?
    /// `Account` rows this cycle created and has not yet saved; the cycle's
    /// save says so (`AccountWriteSignal`). Survives a cycle that throws
    /// before its save, so the next save still says it.
    private var accountRowsUnannounced = false
    /// The keychain credential's account, published by the poller and read
    /// by the attribution trail. Shared by reference so the scan never hops
    /// onto the poller's actor to read it.
    private let signedInCredential = SignedInCredentialMonitor()
    /// When the trail last asked the poller to re-read the keychain.
    private var lastCredentialCheckAt: Date?
    /// Minimum gap between those requests. Below the trail's verification
    /// timeout, so a held observation always gets a fresh read before it
    /// would be accepted unverified.
    private static let credentialCheckInterval: TimeInterval = 30
    /// The same gap for a login pass a watcher woke (#192). Much shorter,
    /// because the watcher already filtered for a real identity change; long
    /// enough that a stale session flip-flopping the config cannot turn into
    /// a keychain read per rewrite.
    private let loginPassCredentialCheckInterval: TimeInterval

    /// The last identity a *full* keychain read rejected as a stale config
    /// write, with the keychain item's stamp taken right after that read
    /// (#243). Only `runLoginPass` sets it, only after it did the full read.
    private var rememberedRejection: (key: String, stamp: String)?
    /// Where the keychain item's stamp comes from. Injectable so tests can
    /// move it; the default is nil in a test process (`KeychainItemStamp`),
    /// and a nil stamp disables the fast reject.
    private let keychainStamp: @Sendable () -> String?
    /// How long after a fast reject the stamp is checked again.
    private let fastRejectRecheckDelay: TimeInterval
    private let fastRejectLateRecheckDelay: TimeInterval
    /// The one pending follow-up check, so a flip storm schedules one, not
    /// one per flip.
    private var fastRejectFollowUp: Task<Void, Never>?
    /// Home directory the login lives under. The real one in the app; a
    /// temporary one in tests, so nothing reads the developer's own login.
    private let homeDirectory: URL
    /// Watches the files a login change moves (#192). Started by
    /// `runForever` in live mode only; tests drive `followLoginChange`
    /// directly.
    private var loginWatcher: LoginChangeWatcher?
    /// A login pass queued behind a cycle, and whether any signal folded into
    /// it was the keychain's. A burst of signals is one pass.
    private var loginPassQueued = false
    private var loginPassKeychainMoved = false
    private var loginPassSeenAt: Date?
    private var scanInFlight = false
    /// Set for the startup cycle, which must walk every file — it is what
    /// catches up on whatever changed while Pacer wasn't running — even
    /// though the watcher is already running and may have heard a write.
    private var walkEveryFileNextCycle = false
    /// Set once a cycle has committed (#608). Until then the launch's own
    /// work (a version bump's re-read or rebuild, the archive restore) may
    /// still be owed: the cycle that ran it may have failed before its save,
    /// so the next one repeats it, and runs at `loopPriority`.
    private var launchWorkSettled = false
    /// What the last cycle `runForever` ran was taken to be (#608). Read by
    /// tests, and so a run of hand-offs of one kind logs once.
    private(set) var lastCycleKind: CycleKind?
    /// Increments on every `HistoryRebuildStatus` publish, so the main actor
    /// applies them in order.
    private var rebuildStatusGeneration: UInt64 = 0
    /// This coordinator's key in `HistoryRebuildStatus`.
    nonisolated let rebuildStatusSource = UUID()
    /// Cycles on each store, by container: how many are under way and how many
    /// have started. A cycle saves its samples before its bulk rollup workers
    /// catch up (#433), and the raw archive's sync runs on an actor of its own,
    /// beside the scan (#527), so the archive's hourly check reads these to
    /// compare only across a stretch no cycle wrote in.
    private nonisolated static let cycleLedger = Mutex<[ObjectIdentifier: CycleCount]>([:])
    private struct CycleCount {
        var inFlight = 0
        var started: UInt64 = 0
    }
    /// nil while a cycle is under way on `container`'s store, else how many
    /// have started on it. Two equal marks mean no cycle wrote the store
    /// between them. Keyed by container, not process-wide: tests run cycles
    /// on stores of their own in parallel.
    public nonisolated static func quietMark(on container: ModelContainer) -> UInt64? {
        cycleLedger.withLock { ledger in
            let count = ledger[ObjectIdentifier(container), default: CycleCount()]
            return count.inFlight == 0 ? count.started : nil
        }
    }
    /// Long-lived persister so its in-memory dedup Set is built once.
    /// Lazily constructed on the first scan cycle so tests that never
    /// scan don't pay the preload cost.
    private var persister: SamplePersister?
    /// Whether this coordinator (this launch) has run the archive check
    /// (#526). Once: the archive is appended to from the store all along, so
    /// what it can hold that the store lacks is decided by then.
    private var archiveRestoreCheckDone = false
    /// Last time we emitted a routine "incremental scan" log line.
    /// Used to throttle logging — without it, a chatty Claude Code
    /// session generates ~1 log entry per second, multi-MB log files
    /// per day. Unusual scans (slow, with dups, with errors) bypass
    /// this throttle and always log.
    private var lastRoutineLogAt: Date?
    /// Cycles run since the last routine log line. The log is throttled to
    /// one line a minute, which made the cycle RATE invisible — a cost of
    /// 200 ms/cycle reads as harmless until you learn cycles fire twice a
    /// second under continuous transcript writes. Reported so the rate can
    /// never hide behind the throttle again.
    private var cyclesSinceRoutineLog = 0
    /// Minimum gap between routine log lines. Unusual scans always
    /// log regardless.
    private static let routineLogInterval: TimeInterval = 60

    /// Last time we ran `StatsCacheProbe`. Used to throttle the probe
    /// to once per `statsCacheProbeInterval` instead of every cycle —
    /// the probe is a debug-view-only sanity check (never feeds
    /// user-facing aggregates per StatsCacheProbe.swift's doc), and on
    /// the live machine it's occasionally taken 278 ms when the
    /// stats-cache.json was being written concurrently by Claude
    /// Code. No reason to pay that cost every scan.
    private var lastStatsCacheProbeAt: Date?

    /// Minimum gap between StatsCacheProbe runs. 60 s matches the
    /// other periodic-not-time-critical bookkeeping. Probe file
    /// updates are lazy in Claude Code (lags by hours per its own
    /// doc) so daily-granularity freshness is more than enough.
    private static let statsCacheProbeInterval: TimeInterval = 60

    /// In-memory cache of `JSONLFileCursor` state, keyed by path.
    /// Populated lazily on first cycle via `loadCursorsCached()`, kept
    /// up-to-date by `saveCursors` (which writes through to disk).
    /// Eliminates the per-cycle full-table fetch (~1 K rows on a
    /// populated install) that `prep` phase was paying every cycle.
    /// Cleared on full re-scan (`deleteAllCursors`) so the next cycle
    /// re-reads from a fresh disk state.
    private var cursorsCache: [String: JSONLScanner.CursorState]?

    /// Outlives each cycle's `SessionInfoRecomputer` so its fast path works
    /// on long, multi-model, multi-account sessions — see `SessionRollupCache`.
    let sessionRollupCache = SessionRollupCache()

    /// Test seam: runs once the cycle has marked its buckets and inserted its
    /// samples, before any rollup is rebuilt — the window in which a merge
    /// used to wipe the marks, and in which a failure used to lose them.
    /// Tests hold the cycle open here, or throw. `nil` in the app.
    var beforeRecomputeHook: (@ScanActor () async throws -> Void)?

    /// Test seam: runs once the cycle has read its transcripts, before the
    /// archive restore (#526). Tests throw here. `nil` in the app.
    var afterTranscriptReadHook: (@ScanActor () async throws -> Void)?

    /// Test seam (#630): stands in for a cycle's whole body, so a test of which
    /// priority the loop starts a cycle at records `Task.currentPriority` here
    /// and never waits for real utility-priority work, which a loaded Mac holds
    /// back on purpose. Counts as a committed cycle (`launchWorkSettled`). `nil`
    /// in the app.
    var cycleBodyForTesting: (@ScanActor () async throws -> Void)?

    /// Test seam (#630): the outlook `nextCycleOutlook()` answers with, so a
    /// test picks the next cycle's kind rather than reaching it through real
    /// cycles. `nil` in the app.
    var outlookForTesting: CycleOutlook?

    var persisterForTesting: SamplePersister? { persister }

    /// Test seam: runs at the start of the startup stale-cursor prune. The
    /// OAuth poller must already be reading by then (#463). `nil` in the app.
    var beforeStartupPruneHook: (@ScanActor () async throws -> Void)?
    /// Test seam: runs right after the prune, before the first cycle (whose
    /// cost-recompute rebuild may clear every cursor anyway). `nil` in the app.
    var afterStartupPruneHook: (@ScanActor () async throws -> Void)?

    /// Whether a scan cycle or an alias migration currently owns the
    /// persister's dirty sets, and who is queued behind it.
    private var markPassInFlight = false
    private var markPassWaiters: [CheckedContinuation<Void, Never>] = []
    /// Passes waiting for the dirty sets or holding them, and `stop()`
    /// waiting for there to be none (#475).
    private var passesEntered = 0
    private var passEndWaiters: [CheckedContinuation<Void, Never>] = []

    /// Run `body` with the persister's dirty sets to itself.
    ///
    /// Both passes that use those sets — the scan cycle and the alias
    /// migration a project merge triggers — are on this actor, and both
    /// suspend part-way (the scan, the bulk rollup workers). Actor isolation
    /// doesn't stop the other one running in that gap, and it did: a merge
    /// landing while a cold-start cycle was suspended reset the cycle's
    /// marks, and the cycle went on to record its cost and path migrations
    /// as done. Those rollups stayed wrong permanently. So each pass waits
    /// for the one in flight rather than interleaving with it.
    private func withMarksToItself<T>(
        _ body: @ScanActor () async throws -> T
    ) async rethrows -> T {
        passesEntered += 1
        while markPassInFlight {
            await withCheckedContinuation { markPassWaiters.append($0) }
        }
        markPassInFlight = true
        defer {
            markPassInFlight = false
            passesEntered -= 1
            if !markPassWaiters.isEmpty { markPassWaiters.removeFirst().resume() }
            if passesEntered == 0, !passEndWaiters.isEmpty {
                let waiters = passEndWaiters
                passEndWaiters = []
                for waiter in waiters { waiter.resume() }
            }
        }
        return try await body()
    }

    /// Returns once no pass (scan cycle, login pass, alias migration) is
    /// running or waiting to. Every pass that starts after `stop()` returns
    /// at its first line, so once this returns after a stop, none will save.
    private func untilNoPass() async {
        while passesEntered > 0 {
            await withCheckedContinuation { passEndWaiters.append($0) }
        }
    }

    /// A pass's first line: once `stop()` has begun, it does nothing (#475).
    private func throwIfStopped() throws {
        if stopRequested { throw ScanStopped() }
    }

    /// The error a pass that starts after `stop()` throws instead of running.
    public struct ScanStopped: Error, CustomStringConvertible {
        public var description: String { "stopped: Pacer is quitting" }
    }

    /// Last time we ran the auto-aliaser pass. Under heavy Claude
    /// Code activity the per-cycle SwiftData fetches inside
    /// `ProjectGitRootAutoAliaser.run` started landing in 1500-2000ms
    /// territory because MainActor was contended by view refreshes
    /// (autoA's own fetches queue behind the @Query refresh storm
    /// each save triggers). Auto-aliasing isn't time-critical — a
    /// newly-seen project picks up its alias within a minute either
    /// way — so we throttle to a periodic pass instead of every cycle.
    /// First scan after launch always runs (cache empty).
    private var lastAutoAliasAt: Date?
    /// Hash of the candidate-path set last fed to the auto-aliaser.
    /// If a cycle's candidate set differs from this, we run
    /// auto-aliaser immediately regardless of `lastAutoAliasAt` —
    /// otherwise a fresh project path could wait up to the throttle
    /// interval before getting an alias entry. FNV-1a, stable, sub-µs.
    private var lastAutoAliasCandidateHash: String?
    /// Minimum gap between auto-aliaser runs when the candidate set
    /// is unchanged. 60 s matches the routine-log throttle and the
    /// backstop scan interval.
    private static let autoAliasInterval: TimeInterval = 60
    /// Rows the previous cycle inserted. Cheap stand-in for "a new project
    /// might exist" — see the auto-alias throttle.
    private var lastCycleInsertedCount = 0

    /// Nonisolated so the driver (`AppBackgroundService`, on MainActor)
    /// can construct the coordinator without an `await` hop. The
    /// `ModelContext` is intentionally NOT created here — it's lazily
    /// born on `ScanActor` on first use (see `context`).
    public nonisolated init(
        container: ModelContainer,
        configuration: Configuration = Configuration(),
        statsCacheURL: URL? = nil,
        resolver: ClaudePathResolver = ClaudePathResolver(),
        oauthClient: OAuthClient? = nil,
        oauthPoolStore: TokenPoolStoring = EphemeralTokenPoolStore(),
        homeDirectory: URL = FileManager.default.homeDirectoryForCurrentUser,
        keychainStamp: @escaping @Sendable () -> String? = { KeychainItemStamp.current() },
        fastRejectRecheckDelay: TimeInterval = 2,
        fastRejectLateRecheckDelay: TimeInterval = 10,
        loginPassCredentialCheckInterval: TimeInterval = 2
    ) {
        self.loginPassCredentialCheckInterval = loginPassCredentialCheckInterval
        self.container = container
        self.configuration = configuration
        self.homeDirectory = homeDirectory
        self.profileSessionDirectories = ExternalAccountDirectory.profileSessionDirectories(
            homeDirectory: homeDirectory)
        self.keychainStamp = keychainStamp
        self.fastRejectRecheckDelay = fastRejectRecheckDelay
        self.fastRejectLateRecheckDelay = fastRejectLateRecheckDelay
        self.scanner = JSONLScanner()
        self.watcher = JSONLWatcher(mode: configuration.watcherMode,
                                    backlog: configuration.ingestBacklog ?? IngestBacklog())
        self.resolver = resolver
        if configuration.probeStatsCache {
            self.probe = StatsCacheProbe(fileURL: statsCacheURL ?? StatsCacheProbe.defaultLocation())
        } else {
            self.probe = nil
        }
        if let oauthClient {
            let switcherURL = SwitcherUsageCache.defaultURL(homeDirectory: homeDirectory)
            // A test process never reads the developer's own cswap cache — its
            // roster would land in the test's store as accounts. A test that
            // wants one passes a home of its own.
            let readsMachine = PacerPreferences.isTestProcess
                && homeDirectory.standardizedFileURL
                    == FileManager.default.homeDirectoryForCurrentUser.standardizedFileURL
            self.oauthPoller = OAuthPoller(
                client: oauthClient,
                container: container,
                configuration: configuration.oauthPolling,
                poolStore: oauthPoolStore,
                switcherCache: { readsMachine ? .empty : SwitcherUsageCache.read(at: switcherURL) },
                signedInCredential: signedInCredential,
                dataPathActivity: configuration.dataPathActivity
            )
        } else {
            self.oauthPoller = nil
        }
    }

    /// Resolve paths, run one scan, recompute, probe. Used by tests
    /// and the once-and-exit CLI mode.
    @discardableResult
    public func runOnce() async throws -> ScanReport {
        if resolvedRoots.isEmpty {
            resolvedRoots = try resolveAllRoots()
        }
        return try await runScanCycle()
    }

    /// Outcome summary for `runAliasMigrationOnly`. Smaller than the
    /// full `ScanReport` because the fast-path doesn't touch JSONLs
    /// or the cost-recompute meta — just alias-driven re-attribution.
    public struct AliasMigrationReport: Sendable {
        public let aliasesChanged: Bool
        public let samplesRecanonicalized: Int
        public let projectAggregatesUpserted: Int
        public let sessionsUpserted: Int
        public let durationSeconds: TimeInterval
    }

    /// Fast-path migration triggered by a user merge action (the
    /// `.pacerRequestImmediateScan` notification). Re-runs the
    /// alias-fingerprint check, re-canonicalizes only the affected
    /// samples (via `SamplePersister.canonicalizeAffectedSamples`),
    /// and recomputes the dirty project / session rollups.
    ///
    /// **Doesn't** scan JSONLs, walk FSEvents, or do auto-aliasing.
    /// Those happen on the next regular cycle. The trade-off: any
    /// brand-new JSONL lines written between the merge and the next
    /// cycle won't be visible until that cycle, but the user's
    /// merge becomes visible immediately without the multi-second
    /// scan-cycle block we used to pay.
    @discardableResult
    public func runAliasMigrationOnly() async throws -> AliasMigrationReport {
        // Includes the fingerprint check: a cycle in flight may itself migrate
        // this alias, and then there is nothing left to do here.
        try await withMarksToItself {
            try throwIfStopped()
            return try await runAliasMigrationUnserialized()
        }
    }

    private func runAliasMigrationUnserialized() async throws -> AliasMigrationReport {
        let started = Date()
        let aliases = try loadAliases()
        let aliasesFingerprint = Self.fingerprint(aliases: aliases)
        let storedAliasFingerprint = try fetchMeta(Self.aliasesFingerprintMetaKey)
        guard storedAliasFingerprint != aliasesFingerprint else {
            // Nothing actually changed — possible if the user did
            // multiple notification-posters in quick succession.
            return AliasMigrationReport(
                aliasesChanged: false,
                samplesRecanonicalized: 0,
                projectAggregatesUpserted: 0,
                sessionsUpserted: 0,
                durationSeconds: Date().timeIntervalSince(started)
            )
        }
        do {
            return try await applyAliasMigration(
                aliases: aliases, fingerprint: aliasesFingerprint, started: started)
        } catch {
            // Same reasoning as the scan loop's catch sites: a migration that
            // died part-way may have advanced the cache past what the store
            // holds; start every session afresh.
            sessionRollupCache.forgetAll()
            throw error
        }
    }

    private func applyAliasMigration(
        aliases: [String: String], fingerprint aliasesFingerprint: String, started: Date
    ) async throws -> AliasMigrationReport {
        let activePersister = try persister ?? makePersister()
        if persister == nil { persister = activePersister }
        logCarriedOverMarks(activePersister.carryOverUnfinishedMarks())
        let separated = try separateDeletedAliases(aliases: aliases, persister: activePersister)
        let changed = try separated.moved + activePersister.canonicalizeAffectedSamples(aliases: aliases)
        try reattributeUserRows(aliases: aliases)
        // Both already fold every re-mapped
        // sample's session id into `dirtySessionIds`, so the SessionInfo
        // rollup below recomputes exactly the sessions that moved. The
        // previous `markSessionsDirtyForAliasChange()` marked *every*
        // session dirty — an O(all-sessions) rebuild (~6 s for ~450
        // sessions on a live store) to "catch" sessions whose samples
        // never changed, which by definition don't need rebuilding.
        let projectRecomputer = ProjectAggregateRecomputer(
            container: container, context: context, mode: configuration.costMode)
        let projectStats = try await projectRecomputer.recompute(
            pairs: activePersister.dirtyProjectDates)
        forgetSessionRollupsIfPricingChanged()
        let sessionRecomputer = SessionInfoRecomputer(
            container: container, context: context, mode: configuration.costMode,
            cache: sessionRollupCache)
        let sessionStats = try await sessionRecomputer.recompute(
            sessionIds: activePersister.dirtySessionIds)
        try writeMeta(Self.aliasesFingerprintMetaKey, value: aliasesFingerprint)
        for note in separated.notes { context.delete(note) }
        if context.hasChanges {
            try context.save()
        }
        activePersister.clearDirtyProjectAndSessionMarks()
        // Project-attribution shifted (samples re-bucketed under new
        // project paths) — kick widgets whose display keys off project
        // (TopProjects, LiveSession's project name). No new samples,
        // so `samplesChanged` stays false; widgets that key off totals
        // / sessions still re-pull via `projectAttributionChanged`.
        if changed > 0 {
            // Fire-and-forget onto main: the post must run on the main
            // thread (observers register on `.main`), but the scan cycle
            // shouldn't block waiting for a free main-thread moment just
            // to hand off a UI-refresh hint.
            let summary = ScanCycleSummary(projectAttributionChanged: true)
            Task { @MainActor in postScanCycleSummary(summary) }
        }
        let report = AliasMigrationReport(
            aliasesChanged: true,
            samplesRecanonicalized: changed,
            projectAggregatesUpserted: projectStats.aggregatesUpserted,
            sessionsUpserted: sessionStats.sessionsUpserted,
            durationSeconds: Date().timeIntervalSince(started)
        )
        log("alias-migration: changed=\(changed) proj=\(projectStats.aggregatesUpserted) sess=\(sessionStats.sessionsUpserted) in \(String(format: "%.0f", report.durationSeconds * 1000))ms")
        return report
    }

    /// Session-profile roots found by the last resolution or re-listing, kept
    /// so the trail recorder can bind each to its account without re-walking
    /// the disk.
    private var sessionProfileRoots: [ClaudePathResolver.ResolvedRoot] = []
    /// The roots the environment names (`resolver.resolve()`), kept so a
    /// re-listing of session profiles can leave out one that is also a
    /// primary root without resolving the environment again.
    private var primaryRoots: [ClaudePathResolver.ResolvedRoot] = []

    /// Every root worth scanning: the environment's, plus any per-account
    /// session profile an external switcher has created.
    ///
    /// Those profiles are outside `~/.claude` and Pacer never has
    /// `CLAUDE_CONFIG_DIR` set, so `resolve()` structurally cannot find them
    /// — a second account running in a pinned terminal was invisible, its
    /// tokens and cost simply missing rather than misattributed. Discovery is
    /// best-effort and additive: a switcher that is not installed contributes
    /// nothing, and a path that fails validation is dropped rather than
    /// breaking the scan. Profiles created later are picked up while running
    /// (`refreshProfileRootsIfNeeded`, #322).
    private func resolveAllRoots() throws -> [ClaudePathResolver.ResolvedRoot] {
        primaryRoots = try resolver.resolve()
        // Both spellings of each folder: FSEvents reports resolved paths.
        profileSessionPrefixes = Array(Set(profileSessionDirectories.flatMap {
            [$0.path + "/", $0.resolvingSymlinksInPath().path + "/"]
        }))
        sessionProfileRoots = discoverSessionProfileRoots()
        lastProfileRootRefresh = rootsClock()
        if !sessionProfileRoots.isEmpty {
            log("roots: +\(sessionProfileRoots.count) session profile(s)")
        }
        let known = Set((primaryRoots + sessionProfileRoots).map(\.root.path))
        desktopRoots = (desktopSessions?.scanRoots ?? []).filter { !known.contains($0.root.path) }
        desktopInstallIds = (desktopSessions?.installs ?? []).map(\.id)
        if !desktopRoots.isEmpty {
            log("roots: +\(desktopRoots.count) from \(desktopInstallIds.count) Claude Desktop install(s)")
        }
        lastDesktopRootRefresh = rootsClock()
        return primaryRoots + sessionProfileRoots + desktopRoots
    }

    /// The switcher's session profiles on disk now, minus any that is also a
    /// primary root (a probe pointed at a profile with `CLAUDE_CONFIG_DIR`),
    /// which would otherwise be scanned twice and bound as pinned. Compared by
    /// path: a listed directory and a hand-built one can disagree as `URL`s.
    private func discoverSessionProfileRoots() -> [ClaudePathResolver.ResolvedRoot] {
        let primary = Set(primaryRoots.map(\.root.path))
        // This coordinator's home, not the process's: a test or probe that
        // gives it a home of its own must not scan the machine's profiles.
        return resolver.resolveAdditional(
            ExternalAccountDirectory.discoverProfileRoots(homeDirectory: homeDirectory)
        ).filter { !primary.contains($0.root.path) }
    }

    /// Where the switcher keeps its profiles (`ExternalAccountDirectory`),
    /// existing or not. Fixed by the home directory.
    private let profileSessionDirectories: [URL]
    /// Those folders as path prefixes, as written and as resolved.
    private var profileSessionPrefixes: [String] = []
    private var lastProfileRootRefresh: Date?
    /// How often a full-walk cycle lists the switcher's folders again. A new
    /// profile's first write also asks (see `refreshProfileRootsIfNeeded`), so
    /// this is only the backstop, at Desktop's cadence for the same reason.
    private static let profileRootRefreshInterval: TimeInterval = 60
    /// Re-listings since launch. A test seam: a cycle that changed nothing
    /// must not list.
    private(set) var profileRootRelistsForTesting = 0
    /// The clock the minute's re-listings (session profiles and Desktop's)
    /// are timed by. Tests pin it: "inside the minute" read the wall clock,
    /// and on a loaded Mac two cycles a test ran back to back were more than
    /// a minute apart (#431).
    var rootsClock: () -> Date = { Date() }

    /// Pick up session profiles created since the roots were resolved (#322).
    ///
    /// A `cswap run` (or any terminal pinning `CLAUDE_CONFIG_DIR` to a new
    /// profile) while Pacer ran stayed unscanned until the next launch: its
    /// turns missing from every total, with nothing to say so.
    ///
    /// The same two triggers as Desktop's agent-mode sessions, for the same
    /// reason. The switcher's folders are watched (`extraWatchPaths`), so a
    /// new profile's first transcript write arrives as a hint no root claims,
    /// and is listed at once; a full walk (`hinted == nil`) lists once a
    /// minute, the backstop for a dropped event or folders that appeared after
    /// launch. Any other cycle costs a prefix check per hint and no disk.
    ///
    /// Not on cswap's state files, though the login watcher already watches
    /// its usage cache: that is rewritten on every poll of every account and
    /// says nothing about sessions, and a profile only becomes a root once
    /// Claude Code has written a transcript into it — `projects/` is what
    /// makes it one — which is after anything `cswap run` itself writes. The
    /// transcript write is the event that matters, so that is what is heard.
    ///
    /// A profile that has gone stays a root until the next launch. Walking a
    /// missing folder costs nothing, whereas dropping one on a listing that
    /// failed for a moment would leave its next live writes claimed by no
    /// root — read as the default login's, the one account they are known not
    /// to be.
    ///
    /// Returns the hint with any path no root can claim dropped, and the
    /// profiles added. When any were, `hinted` is nil: this cycle walks every
    /// root, so a new profile is read from its first line.
    private func refreshProfileRootsIfNeeded(
        hinted: Set<String>?
    ) -> (hinted: Set<String>?, added: [ClaudePathResolver.ResolvedRoot]) {
        let unclaimed = (hinted ?? []).filter {
            isUnderProfileSessions($0) && !Self.isClaimed($0, by: resolvedRoots)
        }
        let now = rootsClock()
        let due = hinted == nil && (lastProfileRootRefresh.map {
            now.timeIntervalSince($0) >= Self.profileRootRefreshInterval } ?? true)
        guard !unclaimed.isEmpty || due else { return (hinted, []) }
        lastProfileRootRefresh = now
        profileRootRelistsForTesting += 1
        // A folder that appeared since launch (the switcher installed while
        // Pacer ran) is watched from now on.
        if extraWatchPaths != watchedExtraPaths { watchNeedsUpdate = true }
        let known = Set(sessionProfileRoots.map(\.root.path))
        let added = discoverSessionProfileRoots().filter { !known.contains($0.root.path) }
        if !added.isEmpty {
            log("roots: +\(added.count) session profile(s) while running "
                + "(\(known.count + added.count) in all)")
            sessionProfileRoots += added
            // A profile outranks a Desktop root at the same path, as at launch.
            let addedPaths = Set(added.map(\.root.path))
            desktopRoots = desktopRoots.filter { !addedPaths.contains($0.root.path) }
            resolvedRoots = primaryRoots + sessionProfileRoots + desktopRoots
            watchNeedsUpdate = true
        }
        // A file under the switcher's folders that no profile claims even now
        // (no `projects/` around it) must not reach the scanner, which would
        // stamp it with no root: the default login's account, for a turn known
        // to be some profile's.
        guard added.isEmpty else { return (nil, added) }
        return (hinted.map { $0.subtracting(unclaimed) }, [])
    }

    private func isUnderProfileSessions(_ path: String) -> Bool {
        profileSessionPrefixes.contains { path.hasPrefix($0) }
    }

    /// Whether some root claims `path` the way the scanner decides it: by the
    /// root's `projects/` as written, then as resolved, since FSEvents reports
    /// resolved paths (`JSONLScanner.collectHintedCandidates`). The resolved
    /// pass runs only for a path the first one could not place.
    private static func isClaimed(_ path: String, by roots: [ClaudePathResolver.ResolvedRoot]) -> Bool {
        if ClaudePathResolver.ResolvedRoot.root(forFile: path, among: roots) != nil { return true }
        let resolved = roots.map {
            ClaudePathResolver.ResolvedRoot(
                root: $0.root, projectsDirectory: $0.projectsDirectory.resolvingSymlinksInPath(),
                fixedProjectPath: $0.fixedProjectPath)
        }
        return ClaudePathResolver.ResolvedRoot.root(forFile: path, among: resolved) != nil
    }

    /// Test seams for the roots and folders a cycle works from.
    var resolvedRootsForTesting: [ClaudePathResolver.ResolvedRoot] { resolvedRoots }
    /// The extra folders the watcher was last handed.
    var watchedExtraPathsForTesting: [String] { watchedExtraPaths }

    /// The roots Claude Desktop adds: one per agent-mode (Cowork) session
    /// (#250), and each install's own `CLAUDE_CONFIG_DIR` (#295). Kept apart
    /// from `sessionProfileRoots` because the trail does not bind them:
    /// `DesktopSessionDirectory` answers their accounts directly.
    private var desktopRoots: [ClaudePathResolver.ResolvedRoot] = []
    /// The installs those came from, to notice one appearing or going.
    private var desktopInstallIds: [String] = []
    private var lastDesktopRootRefresh: Date?
    /// How often a full-walk cycle lists Desktop's agent-mode folders again
    /// for sessions started since. A new session's first write also asks
    /// (see `refreshDesktopRootsIfNeeded`), so this is only the backstop.
    private static let desktopRootRefreshInterval: TimeInterval = 60

    /// The folders the watcher covers besides the scan roots: Desktop's
    /// agent-mode folders (#250) and the switcher's session-profile folders
    /// (#322), so a Cowork session or a `cswap run` profile that starts after
    /// launch is heard on its first write rather than at the next restart.
    /// Only folders that exist; one that appears later is added by the next
    /// re-listing.
    ///
    /// Watching a sessions folder rather than each profile's `projects/` also
    /// delivers its config rewrites, `history.jsonl` and the like. The watcher
    /// drops those before they can wake a cycle (`JSONLWatcher.isTranscript`):
    /// they cost it a string check per event, batched at its latency, and
    /// never a scan.
    private var extraWatchPaths: [String] {
        let fm = FileManager.default
        return (desktopSessions?.agentSessionDirectories ?? []).map(\.path)
            + profileSessionDirectories.filter { dir in
                var isDirectory: ObjCBool = false
                return fm.fileExists(atPath: dir.path, isDirectory: &isDirectory)
                    && isDirectory.boolValue
            }.map(\.path)
    }
    /// What the watcher was last handed, so a re-listing that changed nothing
    /// it watches restarts nothing.
    private var watchedExtraPaths: [String] = []
    /// Set by a re-listing that changed what should be watched; acted on once
    /// per cycle by `rewatchIfNeeded`, so the watcher gets one up-to-date
    /// request rather than one per refresher, possibly out of order.
    private var watchNeedsUpdate = false

    private func rewatchIfNeeded() {
        guard watchNeedsUpdate else { return }
        watchNeedsUpdate = false
        let watcher = self.watcher, roots = resolvedRoots, extra = extraWatchPaths
        watchedExtraPaths = extra
        // Not awaited: the watcher restarts its stream only when the paths
        // differ, and the cycle should not wait on its actor for that.
        Task { await watcher.updateWatchedPaths(roots: roots, extraPaths: extra) }
    }

    /// Pick up agent-mode sessions started since the roots were resolved.
    ///
    /// Asked on every cycle, and cheap when there is nothing to do: a hinted
    /// transcript under an agent-mode folder that no root claims is a new
    /// session, and a full walk (`hinted == nil`) re-lists once a minute.
    /// Returns the hint with any path no root can claim dropped, plus whether
    /// the roots changed, in which case this cycle walks every root so the
    /// new session is read from its first line.
    private func refreshDesktopRootsIfNeeded(
        hinted: Set<String>?
    ) -> (hinted: Set<String>?, rootsChanged: Bool) {
        guard let desktopSessions else { return (hinted, false) }
        let unclaimed = (hinted ?? []).filter {
            desktopSessions.isUnderAgentSessions($0)
                && ClaudePathResolver.ResolvedRoot.root(forFile: $0, among: resolvedRoots) == nil
        }
        let now = rootsClock()
        let due = hinted == nil && (lastDesktopRootRefresh.map {
            now.timeIntervalSince($0) >= Self.desktopRootRefreshInterval } ?? true)
        guard !unclaimed.isEmpty || due else { return (hinted, false) }
        lastDesktopRootRefresh = now
        desktopSessions.refresh()
        let others = Set(resolvedRoots.filter { !desktopRoots.contains($0) }.map(\.root.path))
        let fresh = desktopSessions.scanRoots.filter { !others.contains($0.root.path) }
        let installIds = desktopSessions.installs.map(\.id)
        // An agent-mode file outside every root (Cowork's own `audit.jsonl`)
        // is not a transcript; it must not reach the scanner, which would
        // read it as the default login's.
        let cleaned = hinted.map { paths in
            paths.subtracting(unclaimed.filter {
                ClaudePathResolver.ResolvedRoot.root(forFile: $0, among: fresh) == nil
            })
        }
        guard fresh != desktopRoots || installIds != desktopInstallIds else { return (cleaned, false) }
        log("roots: Claude Desktop \(desktopRoots.count) → \(fresh.count) from \(installIds.count) install(s)")
        resolvedRoots = resolvedRoots.filter { !desktopRoots.contains($0) } + fresh
        desktopRoots = fresh
        if installIds != desktopInstallIds {
            // A new install brings a folder to watch; one gone takes its own.
            desktopInstallIds = installIds
            watchNeedsUpdate = true
        }
        return (nil, true)
    }

    /// Runs the initial scan, then blocks watching for change events.
    /// Returns when the watcher stream ends (typically on `stop()`).
    ///
    /// A `stop()` that lands during startup is honoured: each step below
    /// checks for it (`abandonIfStopped`) once its `await` returns. Since #328
    /// the poller, the watcher and a main-actor hop all come before the first
    /// cycle, and a `stop()` running in any of those gaps used to be undone by
    /// the steps after it — the poller or watcher started after it was
    /// stopped and ran on; and a `stop()` before `triggers()` left the loop
    /// waiting on a stream nothing would end, so `runForever` never returned.
    /// The app's quit can come that early, and `stop()` arrives at a higher
    /// priority than the loop's `loopPriority`, so its actor hops can
    /// overtake a startup step still queued behind them.
    public func runForever() async throws {
        guard !stopRequested else { return }
        // What changed while Pacer was not running is unread from here (#608).
        let launchedAt = Date()
        resolvedRoots = try resolveAllRoots()
        let stream = await watcher.triggers()
        if await abandonIfStopped() { return }
        // The poller and the watcher start BEFORE the first cycle (#328).
        // Neither needs it: the poller owns its own context and cadence, and
        // the watcher only records which transcripts changed. Started after
        // it, an upgrade's minutes-long first cycle stopped rate-limit
        // sampling for its whole length — a gap in every pace chart, and no
        // alert could fire. The poller goes first of all, ahead of the main
        // thread hop below, which waits on a busy main thread at launch.
        //
        // OAuth poller runs independently from the JSONL watcher loop.
        // Each subsystem owns its own cadence; if the network is down
        // the JSONL pipeline keeps working, and if the user has no
        // Claude Code login the poller silently sleeps without
        // disturbing scans. Both shut down via `stop()`.
        if let oauthPoller {
            await oauthPoller.start()
            if await abandonIfStopped() { return }
            log("oauth poller started")
        }
        // What the watcher hears during the first cycle can't double-count:
        // that cycle walks every file whatever was heard
        // (`walkEveryFileNextCycle`), its trigger waits in the one-deep
        // buffer, and the cycle after resumes from the cursors this one
        // saved — the persister rejects anything read twice by its key.
        walkEveryFileNextCycle = true
        watchedExtraPaths = extraWatchPaths
        await watcher.start(roots: resolvedRoots, extraPaths: watchedExtraPaths)
        // The transcripts written while Pacer was down count as waiting from
        // launch until the cold start below commits them (#608): no FSEvent
        // reports them, and without this `pacer_ingest_lag_seconds` read 0
        // through a catch-up that takes minutes on a loaded Mac.
        watcher.noteUnreadSince(launchedAt)
        if await abandonIfStopped() { return }
        // Apply whatever visibility state we already have at startup —
        // a login-at-launch invocation has no window, so this widens
        // the watcher's FSEvent latency immediately and saves wakeups
        // until the user actually opens the dashboard.
        let initialVisible = await MainActor.run { PacerWindowVisibility.shared.isMainWindowVisible }
        if await abandonIfStopped() { return }
        applyVisibilityCadence(visible: initialVisible)
        installVisibilityObserver()
        // A login switch is accepted by the next cycle, and the next cycle
        // waited for a transcript to change: ~40 s on a busy machine when it
        // was measured, up to the 5-minute backstop on a quiet one (#184).
        let watcher = self.watcher
        signedInCredential.setOnAccountChange {
            // At the incremental cycles' priority: it is their trigger (#608).
            Task(priority: ScanCoordinator.incrementalPriority) { await watcher.requestScan() }
        }
        // And the login itself, pushed rather than found (#192). A change
        // seen during the first cycle queues behind it (`followLoginChange`).
        startLoginWatcher()

        // Last, after the poller and LoginWatch (#463): the prune is a full-table
        // fetch plus a stat of every path, milliseconds on an idle Mac and ~37 s
        // on a starved `.utility` actor, and with it ahead of them the first
        // usage reading came 46 s after launch. Same rows pruned, same log line.
        // One-shot stale-cursor prune: walk the JSONLFileCursor table
        // and drop rows whose paths no longer exist on disk. On the
        // live machine the table had drifted to 1072 cursors vs ~900
        // real JSONL files — 170+ stale rows that the cache (kept
        // hot per-cycle) was paying memory + iteration cost on. Disk
        // failures (e.g. transient network home dir) won't drop
        // active cursors because Claude Code's `~/.claude` is a local
        // path; the next genuine FSEvent for a path we deleted will
        // simply re-create the cursor at offset 0 (correct: we'd be
        // seeing a new file).
        // The prune saves, and the startup cycle after it is a pass: neither
        // may start once `stop()` has (#475).
        if await abandonIfStopped() { return }
        do {
            try await beforeStartupPruneHook?()
            let pruned = try pruneStaleCursors()
            if pruned > 0 {
                log("startup: pruned \(pruned) stale JSONLFileCursor row(s)")
            }
            try await afterStartupPruneHook?()
        } catch {
            log("startup: stale-cursor prune failed: \(error)")
        }
        // The launch's first cycle is a cold start, run here at the loop's
        // own priority (`loopPriority`, #326): it walks every file, checks
        // the archive and carries any version bump's re-read or rebuild.
        lastCycleKind = .coldStart
        do {
            if let report = try await runScanCycleOrStub() {
                log("startup: \(formatReport(report))")
            }
        } catch {
            log("startup scan failed: \(error)")
            sessionRollupCache.forgetAll()
        }
        configuration.onFirstCycleEnded?()

        // Every later cycle, at the priority its kind gets (#608). Triggers
        // are read by a task at `incrementalPriority`, which runs incremental
        // cycles itself and keeps reading. A cycle of any other kind ends it,
        // and this task, still at `loopPriority`, runs that cycle and starts
        // another reader.
        //
        // Why a reader of its own, rather than each cycle as a child task of
        // this loop: a child task runs at its parent's priority whatever
        // priority it is given (measured, Swift 6.4), and this loop's own
        // turn on a starved Mac — waking on each trigger, at utility — would
        // be the same wait #608 is about. And why the heavy cycles run here
        // and not in a utility task the reader awaits: awaiting a task raises
        // it to the waiter's priority, which would take #326's rebuilds back
        // up to default. Raising this loop (the quit does, to wait for the
        // pass in flight) reaches the reader through its await, and the
        // cycle in it.
        while !stopRequested {
            guard case .cycle(let kind) = await readTriggersAtIncrementalPriority(stream) else { break }
            // Once per run of one kind: until the first turn after launch
            // loads the dedup map, every backstop tick on an idle Mac is a
            // backfill, and a line a minute would say nothing new.
            if kind != lastCycleKind {
                log("cycle: \(kind.rawValue) - at utility")
            }
            lastCycleKind = kind
            await runLoopCycle()
        }
    }

    /// What `readTriggersAtIncrementalPriority` hands back to the loop.
    private enum TriggerReaderEnd: Sendable {
        /// A trigger for a cycle that does not run at `incrementalPriority`.
        case cycle(CycleKind)
        /// The stream ended, or `stop()` was asked for.
        case finished
    }

    /// Read triggers at `incrementalPriority` and run each incremental cycle
    /// at it, until a trigger needs a cycle of another kind (#608).
    ///
    /// An unstructured task, awaited with its cancellation forwarded, so it
    /// gets the priority it is given (a child task would not) and is still
    /// cancelled and raised with the loop. It reads the same stream the loop
    /// did: one reader at a time, the next started only after this one ends.
    private func readTriggersAtIncrementalPriority(_ stream: AsyncStream<Date>) async -> TriggerReaderEnd {
        let reader = Task(priority: Self.incrementalPriority) { @ScanActor [self] () -> TriggerReaderEnd in
            for await _ in stream {
                // A finished stream still hands over the trigger it buffered
                // before `stop()`; that is not a cycle to run.
                if stopRequested { return .finished }
                // Skip if a scan is already underway. The watcher fires
                // both on FSEvents (debounced 500ms) and the 60s backstop
                // — they CAN overlap during a long scan. Skipping is
                // correct: anything new since the in-flight scan started
                // will be picked up by the next trigger.
                if scanInFlight {
                    continue
                }
                let kind = Self.cycleKind(nextCycleOutlook())
                guard Self.priority(for: kind) == Self.incrementalPriority else { return .cycle(kind) }
                lastCycleKind = kind
                await runLoopCycle()
            }
            return .finished
        }
        return await withTaskCancellationHandler {
            await reader.value
        } onCancel: {
            reader.cancel()
        }
    }

    /// One cycle after the startup one, logged as the loop always has.
    private func runLoopCycle() async {
        do {
            if let report = try await runScanCycleOrStub() { logIfInteresting(report) }
        } catch {
            log("incremental scan failed: \(error)")
            // A cycle that died part-way may have advanced the cache
            // past what the store holds; start every session afresh.
            sessionRollupCache.forgetAll()
        }
    }

    /// The state `cycleKind(_:)` decides the next cycle from (#608).
    ///
    /// Read from memory once a cycle has committed, so deciding costs the
    /// trigger nothing: the reader runs this before every cycle, and a store
    /// read here would be one more wait in the path it exists to keep short.
    /// Before that — the launch's first cycle failed — the three version
    /// records are read, and whatever they say, the cycle runs at utility.
    func nextCycleOutlook() -> CycleOutlook {
        if let outlookForTesting { return outlookForTesting }
        var outlook = CycleOutlook()
        outlook.launchWorkSettled = launchWorkSettled
        if !launchWorkSettled {
            // Read as the cycle reads them. A read that fails, like a store
            // that never recorded one, counts as a bump: the safe side.
            func differs(_ key: String, from current: String) -> Bool {
                (try? fetchMeta(key)) != current
            }
            outlook.rereadsHistory = differs(ClaudeCodeMetaKey.scanVersion, from: Self.currentScanVersion)
            let storedMode = try? fetchMeta(ClaudeCodeMetaKey.rollupCostMode)
            outlook.repricesHistory =
                differs(ClaudeCodeMetaKey.costRecomputeVersion, from: Self.currentCostRecomputeVersion)
                || differs(ClaudeCodeMetaKey.pathCanonicalizationVersion,
                           from: Self.currentPathCanonicalizationVersion)
                || (storedMode.map { $0 != configuration.costMode.rawValue } ?? false)
        }
        // The first cycle that inserts a turn loads the dedup map, or walks
        // the store to rebuild it (9–16 s on a real one) when the saved index
        // does not match.
        outlook.dedupMapLoaded = persister?.isPreloaded ?? false
        // Buckets to rebuild that no new turn asked for: the daily integrity
        // read's result waiting to be compared, and what a walk or a check
        // found missing, stale or stranded, or a dead pass left marked.
        outlook.rebuildPending = integrityReadResult != nil || (persister?.hasPendingRebuild ?? false)
        // Two full walks of the sample table once it runs (#487).
        outlook.duplicateRepairDue = duplicateRepairRequested
            && (firstRepairCheckAt.map {
                repairClock().timeIntervalSince($0) >= Self.duplicateRepairWarmUp
            } ?? false)
        return outlook
    }

    /// Stop, and wait for the pass in flight to finish: for at most
    /// `stopDrainBound`. Returns whether it did, and with it the promise that
    /// nothing from this coordinator saves after this returns (#475).
    ///
    /// **Why it waits.** It used to return with a scan cycle still running.
    /// That cycle saved when it finished, after the quit had replied, and
    /// by then a new Pacer could already have the store open. Now
    /// every pass checks the stop first thing and does nothing if it was
    /// asked for, and this waits for the one already running.
    ///
    /// **Why it lets that pass finish, rather than stopping it part-way.** A
    /// cycle commits in pieces: the scan saves its turns in batches, and the
    /// rollups and cursors commit after. Cursors never commit ahead of their
    /// turns, so a cycle cut short loses nothing: the next launch rereads
    /// from the old cursors and the dedup index (rebuilt when it disagrees
    /// with the store) turns away what is already stored. But a turn saved
    /// whose rollups did not commit is not marked again on the reread, and
    /// its day, hour, project and session rows stay short until something
    /// else marks them. Running to the end is what avoids that. Past the
    /// bound the pass is left running. Then the quit's exit guard ends the
    /// process under it (`QuitExitGuard`), which is that same crash case.
    ///
    /// **Not covered, on purpose.** A few writes run outside the passes:
    /// the fire-and-forget poller tasks a cycle starts
    /// (`oauthPoller.refreshSignedInCredential`, `.setActiveAccount`), and
    /// `followLoginChange(.switcher)`, which ingests the switcher's cache
    /// without a pass. They can still save after this returns. Each is
    /// a small transaction of its own, which SQLite's WAL keeps atomic
    /// beside another process's writes, and each repeats harmlessly at the
    /// next launch. Bringing them under the wait is out of scope for #475.
    @discardableResult
    public nonisolated func stop() async -> Bool {
        // First, before waiting for this actor: `runForever` reads it after
        // each startup step, every pass reads it first thing, so whatever
        // this call can't reach yet is not started, and the duplicate repair
        // reads it between rows. That repair holds the actor for its whole
        // walk (62 s on a real 1.26M-row store, #487), so a flag set only
        // once the actor was free would reach it after it had finished.
        raiseStopFlag()
        return await stopOnActor()
    }

    /// `stop()`'s first step, on its own: what a pass holding the actor sees
    /// of a quit before `stop()` can run there. Tests raise it from inside
    /// such a pass, where waiting on a task that calls `stop()` could starve.
    nonisolated func raiseStopFlag() {
        stopSignal.withLock { $0 = true }
    }

    private func stopOnActor() async -> Bool {
        signedInCredential.setOnAccountChange(nil)
        loginWatcher?.stop()
        loginWatcher = nil
        fastRejectFollowUp?.cancel()
        fastRejectFollowUp = nil
        await stopRunningParts()
        let waitStarted = ContinuousClock.now
        var drained = true
        if passesEntered > 0 {
            drained = await BoundedWait.atMost(stopDrainBoundForTesting ?? Self.stopDrainBound) { [self] in
                await self.untilNoPass()
            }
        }
        let waited = Int((ContinuousClock.now - waitStarted) / .milliseconds(1))
        if !drained {
            log("stop: a scan pass is still running after \(waited) ms; not waiting for it")
        } else if waited >= 100 {
            log("stop: waited \(waited) ms for the scan pass in flight to finish")
        }
        // Flush the dedup index unconditionally on the way out: writes are
        // throttled during normal operation, so without this a clean quit
        // could still leave several minutes of rows to re-walk next launch.
        // After the wait, so it covers the last cycle's turns; what is
        // written is what the store holds, never turns inserted and not yet
        // saved (#395).
        persister?.writeDedupIndexIfNeeded(force: true)
        return drained
    }

    /// The longest `stop()` waits for the pass in flight (#475). A cycle's
    /// commit takes well under a second on an idle Mac and seconds on a
    /// loaded one. Its worst phase on record was minutes (a 241 s session
    /// rebuild in a launch's first cycle at load ~225), and a quit must end
    /// in bounded time (#446). The install script allows 60 s for the whole quit.
    public static let stopDrainBound: Duration = .seconds(20)
    /// Test seam: a shorter bound, so a test can see the wait give up.
    var stopDrainBoundForTesting: Duration?

    /// Run a cycle now, for a change no transcript shows: new prices, which
    /// the next cycle syncs into the ledger and reprices history with. On a
    /// quiet machine the next cycle is otherwise the backstop's. Buffered
    /// like a login switch's (`JSONLWatcher.requestScan`); a no-op before
    /// `runForever` has started the watcher.
    public func requestScan() async {
        await watcher.requestScan()
    }

    /// Ask a cycle to run the duplicate repair again (#487).
    ///
    /// The archive's hourly check calls this when the store holds a dedup key
    /// on more than one row. A cycle runs the repair if it has not run today
    /// (`repairClock`'s local day), and drops the request otherwise: the
    /// check asks again within the hour, and tomorrow's ask runs it. Not
    /// before `duplicateRepairWarmUp` after this coordinator's first cycle,
    /// so a launch and a quick quit never meet its minute of walking. The
    /// request stays until the cycle that settles it has saved, so a cycle
    /// that throws or is stopped part-way leaves it for the next one; across
    /// a relaunch the archive's first check asks again.
    public func requestDuplicateRepair() {
        duplicateRepairRequested = true
        duplicateRepairRequests += 1
    }
    private(set) var duplicateRepairRequested = false
    /// Counts requests, so a cycle clears only the one it read: another may
    /// arrive while the cycle is suspended, and must outlive its clear.
    private var duplicateRepairRequests = 0
    /// How long after the first cycle a requested re-run waits.
    nonisolated static let duplicateRepairWarmUp: TimeInterval = 5 * 60
    /// When this coordinator's first cycle reached the repair, by `repairClock`.
    private var firstRepairCheckAt: Date?
    /// The clock the duplicate repair's day and warm-up read. Tests move it.
    var repairClock: () -> Date = { Date() }
    /// Duplicate repairs this coordinator has run to the end, for tests.
    private(set) var duplicateRepairRuns = 0
    /// Called each time the repair checks for a stop. Tests stop it there.
    var duplicateRepairStopCheckHook: (() -> Void)?

    /// Set by `stop()`, and never cleared: a stopped coordinator stays
    /// stopped, and `runForever` on one returns at once. Readable off this
    /// actor, so `stop()` can set it while a pass holds the actor.
    private nonisolated let stopSignal = Mutex(false)
    nonisolated var stopRequested: Bool { stopSignal.withLock { $0 } }

    /// What `stop()` shuts down that `runForever` starts. Idempotent, so
    /// `stop()` and a startup that finds it was stopped can both run it.
    private func stopRunningParts() async {
        await watcher.stop()
        if let oauthPoller {
            await oauthPoller.stop()
        }
        visibilityObservationTask?.cancel()
        visibilityObservationTask = nil
    }

    /// `runForever`'s check after each startup step. When `stop()` has run,
    /// stop again whatever this startup has begun since — `stop()` may have
    /// reached the watcher or the poller before the step that starts it did
    /// — and tell the caller to return.
    private func abandonIfStopped() async -> Bool {
        guard stopRequested else { return false }
        await stopRunningParts()
        log("startup: stopped before the first cycle")
        return true
    }

    // MARK: - Following the login

    /// The attribution trail's recorder, built on first use because it needs
    /// the scan context, which is born on `@ScanActor`. Reads the config the
    /// resolver says names the default login (`loginConfigRoot`).
    /// Test seam: the poller this coordinator owns.
    var oauthPollerForTesting: OAuthPoller? { oauthPoller }
    /// Test seam: the watcher this coordinator owns.
    var watcherForTesting: JSONLWatcher { watcher }
    /// Test seam: whether the next cycle walks every file.
    var walkEveryFileNextCycleForTesting: Bool { walkEveryFileNextCycle }

    private func trailRecorder() -> AccountTrailRecorder {
        if let accountTrailRecorder { return accountTrailRecorder }
        let made = AccountTrailRecorder(
            context: context, homeDirectory: homeDirectory,
            defaultRoot: resolver.loginConfigRoot)
        accountTrailRecorder = made
        return made
    }

    /// Follow the login. Pacer's headline numbers should describe the
    /// account the user's NEXT message will be billed to, and until now
    /// nothing connected the two: `setActiveAccount` was reachable only
    /// from the Tokens settings switcher, so a login change outside the
    /// app left Pacer reporting an account that had stopped serving
    /// requests — a 100% weekly window belonging to an account that was
    /// no longer in use, which is worse than no number at all.
    ///
    /// Returns the activation to run, or nil when the login has not moved;
    /// the scan cycle fires it and forgets, because it is not work for the
    /// scan's budget, and a login pass awaits it, because finishing the
    /// switch is that pass's whole job.
    ///
    /// Carries a seed for the account (#241): the login just accepted may be
    /// one Pacer has never polled, and `setActiveAccount` creates its row
    /// from this before activating it, so the switch lands on every surface
    /// before the first reading does.
    private func loginTransition(
        _ observedAccount: String?, recorder: AccountTrailRecorder
    ) -> (id: String, seed: Account.Seed)? {
        guard let observedAccount, observedAccount != lastObservedLoginAccount else { return nil }
        let previous = lastObservedLoginAccount
        lastObservedLoginAccount = observedAccount
        // Only on a *transition*. Following the steady state instead would
        // make the Tokens settings switcher useless — a manual pick would
        // be silently reverted on the next cycle, roughly every twenty
        // seconds. Pacer should follow the login when the login moves, and
        // otherwise respect what the user asked to look at.
        //
        // `previous == nil` is the first observation of this process, not
        // a switch. That used to mean "do nothing", to avoid overriding a
        // deliberate choice made before the last restart — and it left the
        // poller pointed at whatever account it had persisted, forever.
        //
        // Which is a much worse failure. Restart Pacer while signed into a
        // different account than the one it last saved (any `make install`
        // does this) and the poller keeps treating the *other* account as
        // primary: the signed-in account's token drops to the slow
        // secondary sweep, its readings are recorded as a non-active
        // account's, and nothing ever corrects it, because a transition
        // never happens again. Measured on 2026-09-09: the signed-in
        // account went 18 minutes without a reading while it climbed from
        // 82% to 97%, and Pacer spent 19 of the 21 polls in that window on
        // the account the user was not using.
        //
        // So reconcile on the first observation too. Claude Code's own
        // record of who is signed in outranks a pick made before a
        // restart, and `setActiveAccount` no-ops when it already agrees.
        guard oauthPoller != nil else { return nil }
        if previous == nil {
            Log.write("ScanCoordinator", "reconciling active account with the observed login")
        }
        // The config's own label when the observation is of this account;
        // otherwise (a span the credential opened) all that is known is the id.
        let seed = recorder.lastDefaultObservation
            .flatMap { $0.accountKey == observedAccount ? Account.Seed($0) : nil }
            ?? Account.Seed(
                id: observedAccount,
                organizationId: observedAccount == Account.defaultKey ? nil : observedAccount)
        return (observedAccount, seed)
    }

    /// A watcher saw the login move (#192): settle it now instead of on the
    /// next scan cycle, which on a quiet machine could be minutes away.
    ///
    /// cswap's cache is ingested straight away — roster and readings — and
    /// needs nothing else. A config or keychain change runs a *login pass*:
    /// the trail's half of a scan cycle and nothing more — no transcript
    /// walk, no rollups — so following a switch costs a config parse and at
    /// most one keychain read, not the ~1 s full walk a requested cycle
    /// would do. Passes queue behind a cycle in flight (they share the
    /// trail and the scan context), and a burst of signals while one is
    /// queued folds into it.
    public func followLoginChange(_ signal: LoginChangeWatcher.Signal, seenAt: Date = Date()) async {
        if signal == .switcher {
            await oauthPoller?.ingestSwitcherCacheNow(seenAt: seenAt)
            return
        }
        if signal == .keychain { loginPassKeychainMoved = true }
        loginPassSeenAt = min(loginPassSeenAt ?? seenAt, seenAt)
        guard !loginPassQueued else { return }
        loginPassQueued = true
        await withMarksToItself {
            loginPassQueued = false
            // Quitting (#475): a login pass saves, and none may after `stop()`.
            guard !stopRequested else { return }
            let keychainMoved = loginPassKeychainMoved
            let seen = loginPassSeenAt ?? seenAt
            loginPassKeychainMoved = false
            loginPassSeenAt = nil
            await runLoginPass(keychainMoved: keychainMoved, seenAt: seen)
        }
    }

    /// The trail's half of a scan cycle — see `followLoginChange`.
    ///
    /// The stale-config veto is the trail's and runs unchanged: a config
    /// naming another account is held until the keychain has been read after
    /// the file first named it, then accepted if the token is that account's
    /// or unresolved, rejected if it resolves to anyone else. All this pass
    /// changes is that the read happens now, awaited, instead of on a later
    /// cycle.
    private func runLoginPass(keychainMoved: Bool, seenAt: Date) async {
        let recorder = trailRecorder()
        // Whether this pass read the keychain in full, so a rejection it
        // produces is one a full read stands behind (#243).
        var fullRead = false
        if keychainMoved, let oauthPoller {
            // The keychain moved, so whatever was remembered about it is void.
            rememberedRejection = nil
            // The credential moved. Read it before judging anything, and judge
            // the config again even though the file may not have changed: a
            // switch whose keychain write landed after its config write was
            // rejected against the old token, and the file will not be
            // re-read until Claude Code next rewrites it.
            await oauthPoller.refreshSignedInCredential()
            fullRead = true
            lastCredentialCheckAt = Date()
            recorder.rejudgeDefaultLogin()
        }
        var polled = recorder.poll(
            credential: signedInCredential.current, credentialExpected: oauthPoller != nil)
        if recorder.needsCredentialCheck, let oauthPoller {
            if fastRejects(recorder) {
                // Answered without a discovery; nothing more to do for it.
            } else {
                let now = Date()
                let wait = lastCredentialCheckAt.map {
                    loginPassCredentialCheckInterval - now.timeIntervalSince($0)
                } ?? 0
                if wait <= 0 {
                    lastCredentialCheckAt = now
                    await oauthPoller.refreshSignedInCredential()
                    fullRead = true
                    // Unchanged file, so this re-decides the held observation
                    // against the reading just taken.
                    polled = recorder.poll(credential: signedInCredential.current, credentialExpected: true)
                } else {
                    // A read went out moments ago, before this write. Come back
                    // when the throttle allows one rather than leave the
                    // observation waiting for a cycle.
                    Task { [weak self] in
                        try? await Task.sleep(nanoseconds: UInt64(wait * 1_000_000_000))
                        await self?.followLoginChange(.config, seenAt: seenAt)
                    }
                }
            }
        }
        if recorder.acceptedThisPoll != nil {
            rememberedRejection = nil
        } else if fullRead, let rejected = recorder.rejectedThisPoll {
            // Read right after the full read, so it describes the keychain the
            // rejection was judged against. A nil stamp remembers nothing.
            rememberedRejection = keychainStamp().map { (rejected, $0) }
        }
        if let credential = signedInCredential.current { recorder.reconcile(with: credential) }
        let observedAccount = polled.map { recorder.trail().currentDefaultLogin?.accountId ?? $0 }
        persister?.accountTrail = recorder.trail()
        publishClients(trail: recorder.trail())
        // The activation now, not at the next cycle's terminal save: the
        // session lookup (`/v1/session`'s `currentAccountId`) reads the trail
        // from the store. Nothing else is pending — passes run between cycles.
        if context.hasChanges {
            do { try context.save() } catch { log("login pass: save failed: \(error)") }
        }
        if let accepted = recorder.acceptedThisPoll {
            log("login pass: trail accepted \(accepted.prefix(4)) "
                + "(+\(Int(Date().timeIntervalSince(seenAt) * 1000)) ms since seen)")
        }
        if let transition = loginTransition(observedAccount, recorder: recorder), let oauthPoller {
            await oauthPoller.setActiveAccount(id: transition.id, seed: transition.seed, seenAt: seenAt)
        }
        // Last: the trail is saved and the poller has moved, so a `pacer`
        // that reads the new login here and re-gates finds it everywhere.
        configuration.loginMarker.publish(recorder.trail().currentDefaultLogin)
    }

    /// Reject a held config identity without a keychain discovery, when a full
    /// read already rejected this same identity and the keychain has not moved
    /// since (#243).
    ///
    /// Cause: a stale Claude Code process (typically Desktop's embedded one)
    /// rewrites a different `oauthAccount` into the shared config every few
    /// seconds. Each flip back is a fresh observation the trail holds until
    /// the keychain has been read since the write, and that read is a full
    /// token discovery (the `security -w` item, parked logins, Desktop's cache
    /// decrypt), up to every 2 s, always to reach the same rejection.
    ///
    /// All of these must hold, else the full path runs unchanged:
    /// the config names exactly the remembered identity; a stamp read *now* is
    /// non-nil and equals the remembered one; and the credential's account is
    /// known and differs from that identity. A nil stamp (unreadable, or a
    /// test process) disables this entirely, and an identity no full read
    /// rejected is never fast-rejected.
    ///
    /// The stamp is re-read here rather than taken from the watcher's cached
    /// one because of the race: a real switch can write the config *before*
    /// the keychain item, and the watcher's stamp lags the item by its event
    /// latency, so a cached stamp would call a switch "unchanged" exactly when
    /// it is half-done. A fresh read can still precede the keychain write by
    /// milliseconds, which is what the follow-up check below closes.
    private func fastRejects(_ recorder: AccountTrailRecorder) -> Bool {
        guard let remembered = rememberedRejection,
              recorder.pendingAccountKey == remembered.key,
              let stamp = keychainStamp()
        else { return false }
        guard stamp == remembered.stamp else {
            // The keychain item moved since the rejection: it no longer holds.
            rememberedRejection = nil
            return false
        }
        guard let signedIn = signedInCredential.current?.accountKey,
              signedIn != remembered.key
        else { return false }
        recorder.rejectPendingAsStale()
        scheduleFastRejectFollowUp()
        return true
    }

    /// Stamp checks shortly after a fast reject: one at `fastRejectRecheckDelay`
    /// and, if the stamp still has not moved, one more at
    /// `fastRejectLateRecheckDelay`. At most one pending at a time.
    ///
    /// Config-first switch: the config changed to the remembered identity
    /// first, the fast reject saw an unchanged stamp, and the keychain write
    /// lands a moment later. Normally the keychain watcher's event runs the
    /// full path; these are the guarantee for when that event is late or never
    /// comes, so a real switch is never left stuck waiting on the 30 s scan
    /// path or the 30-minute discovery. The second check covers a keychain
    /// write that trails the config by more than the first delay. Each is one
    /// attributes-only `security` call (~40 ms), not a discovery.
    private func scheduleFastRejectFollowUp(stage: Int = 0) {
        guard fastRejectFollowUp == nil else { return }
        let delay = stage == 0 ? fastRejectRecheckDelay : fastRejectLateRecheckDelay
        fastRejectFollowUp = Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(max(0, delay) * 1_000_000_000))
            guard !Task.isCancelled else { return }
            await self?.runFastRejectFollowUp(stage: stage)
        }
    }

    /// The check itself. Moved, or unreadable: forget the rejection and run
    /// the full path as a keychain move, which re-judges the default login
    /// against a fresh read. Unchanged: after the first check, schedule the
    /// late one; after the late one, nothing more.
    func runFastRejectFollowUp(stage: Int = 0) async {
        fastRejectFollowUp = nil
        guard let remembered = rememberedRejection else { return }
        if let stamp = keychainStamp(), stamp == remembered.stamp {
            if stage == 0 { scheduleFastRejectFollowUp(stage: 1) }
            return
        }
        rememberedRejection = nil
        await followLoginChange(.keychain)
    }

    /// Test seams for the fast reject.
    var rememberedRejectionForTesting: String? { rememberedRejection?.key }
    var fastRejectFollowUpPendingForTesting: Bool { fastRejectFollowUp != nil }

    /// Arm the login watcher (#192). Live mode only: tests drive
    /// `followLoginChange` themselves and must never watch the developer's
    /// real config or keychain.
    private func startLoginWatcher() {
        guard case .live = configuration.watcherMode, loginWatcher == nil else { return }
        let recorder = trailRecorder()
        let candidates = ActiveAccountObserver().configCandidates(
            forRoot: recorder.defaultRoot, homeDirectory: homeDirectory)
        // Without the poller there is no credential to confirm against and no
        // cswap ingest to run, so only the config is worth watching.
        let polling = oauthPoller != nil
        let watcher = LoginChangeWatcher(
            configCandidates: candidates,
            keychainFile: polling ? LoginChangeWatcher.defaultKeychainFile(homeDirectory: homeDirectory) : nil,
            switcherCache: polling ? SwitcherUsageCache.defaultURL(homeDirectory: homeDirectory) : nil,
            onSignal: { [weak self, oauthPoller] signal, seenAt in
                // cswap's cache goes straight to the poller, as
                // `followLoginChange` sends it, without a hop onto this actor:
                // a default-priority job queued there would raise whatever
                // utility rebuild was running on it (#608).
                if signal == .switcher {
                    Task(priority: ScanCoordinator.incrementalPriority) {
                        await oauthPoller?.ingestSwitcherCacheNow(seenAt: seenAt)
                    }
                    return
                }
                // At the incremental cycles' priority, not the watcher
                // queue's utility (#608): a cycle waits for a login pass in
                // flight (`withMarksToItself`) on a continuation, which raises
                // nothing, so a utility pass would hold a cycle at utility.
                Task(priority: ScanCoordinator.incrementalPriority) {
                    await self?.followLoginChange(signal, seenAt: seenAt)
                }
            })
        loginWatcher = watcher
        watcher.start()
    }

    // MARK: - Visibility-aware cadence

    /// Tracks `PacerWindowVisibility.shared.isMainWindowVisible` and
    /// drives the watcher's latency + backstop knobs accordingly.
    /// Cancelled in `stop()`.
    private var visibilityObservationTask: Task<Void, Never>?

    /// FSEvent latency (live coalesce) and backstop interval applied
    /// when the user has a main window open. 2 s coalesce is the
    /// trade-off point where bursty Claude Code activity stops
    /// thrashing SwiftData saves: a typical assistant turn writes
    /// 3-8 JSONL lines within a 1-2 s window, and bundling them
    /// into one scan + one save was measured (sample(1) on a busy
    /// machine) to cut SwiftData background-thread CPU
    /// proportionally — each save triggers a chain of
    /// `NSPersistentStoreCoordinator` work, WAL writes, and
    /// `@Query` refresh fan-out that no single 100-200 ms scan
    /// cycle can amortize. The user-visible cost is ≤2 s lag on
    /// dashboard updates, which is well within "live usage tracker"
    /// expectations.
    ///
    /// Backstop widened from 60 s to 300 s after p50 cycle-latency
    /// analysis showed ~70 % of cycles during a 30-min idle window
    /// were `files=0 skipped=928 scan~1000 ms` — 928-file full walks
    /// for zero new data. The shouldSkipBackstop gate handles active
    /// FSEvents periods (skips when an `.jsonl` event fired within
    /// the backstop window), but quiet stretches >backstop expire
    /// the gate and fire the safety walk. Modern macOS FSEvents is
    /// reliable enough that 5-min safety-net cadence is sufficient;
    /// in the rare case FSEvents drops an event, the user sees the
    /// data appear within 5 min of the drop.
    private static let visibleLatency: CFTimeInterval = 2.0
    private static let visibleBackstop: TimeInterval = 300

    /// Same knobs when there's no visible main window. Latency widens
    /// so burst writes during an active Claude Code session don't wake
    /// the scan loop every half-second; backstop widens to a 5-minute
    /// sweep that's enough to keep aggregates fresh-ish for the
    /// menu-bar item without spinning the CPU.
    ///
    /// Menu-bar chips (today cost, 5h%, 7d%, active model) update on
    /// scan completion, so at 5-minute cadence they may lag by up to
    /// 5 minutes when no window is open — acceptable for a glance
    /// summary, and the moment the user re-opens the dashboard we
    /// snap back to live cadence and re-render.
    private static let hiddenLatency: CFTimeInterval = 5.0
    private static let hiddenBackstop: TimeInterval = 300

    private func installVisibilityObserver() {
        // Observation framework's `withObservationTracking` re-fires
        // once per write; we wrap in a loop so the observation
        // persists across changes. The body reads
        // `isMainWindowVisible` to register the dependency.
        visibilityObservationTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                let visible = withObservationTracking {
                    PacerWindowVisibility.shared.isMainWindowVisible
                } onChange: {
                    // No body — the loop re-enters and re-reads.
                }
                await self?.applyVisibilityCadence(visible: visible)
                // Suspend until the next change. We use a small
                // continuation-style park by awaiting a one-shot Task
                // that completes when the observation onChange fires.
                // Simpler approach: poll on a short Task.sleep — but
                // that defeats the purpose. Instead, recreate the
                // observation: `withObservationTracking` registers
                // once and onChange fires once. We need a primitive
                // that yields the next value; use AsyncStream.
                await Self.nextVisibilityChange()
            }
        }
    }

    /// Bridges the `Observation` API's one-shot `onChange` into an
    /// awaitable. Returns when the next mutation to
    /// `isMainWindowVisible` lands, or when the task is cancelled — without
    /// that, `stop()` cancelled the observer and it stayed parked here until
    /// the window next opened or closed, one per coordinator ever run.
    @MainActor
    private static func nextVisibilityChange() async {
        let wake = OneShotWake()
        await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                wake.arm(continuation)
                withObservationTracking {
                    _ = PacerWindowVisibility.shared.isMainWindowVisible
                } onChange: {
                    wake.fire()
                }
            }
        } onCancel: {
            wake.fire()
        }
    }

    private func applyVisibilityCadence(visible: Bool) {
        let latency = visible ? Self.visibleLatency : Self.hiddenLatency
        let backstop = visible ? Self.visibleBackstop : Self.hiddenBackstop
        Task { [watcher] in
            await watcher.updateLiveCadence(
                latencySeconds: latency,
                backstopInterval: backstop
            )
        }
        log("watcher cadence: window \(visible ? "visible" : "hidden") → latency=\(latency)s backstop=\(Int(backstop))s")
    }

    // MARK: - Internal

    /// `runScanCycle`, or the test seam's stand-in for it (nil report).
    private func runScanCycleOrStub() async throws -> ScanReport? {
        guard let body = cycleBodyForTesting else { return try await runScanCycle() }
        try throwIfStopped()
        try await body()
        launchWorkSettled = true
        return nil
    }

    private func runScanCycle() async throws -> ScanReport {
        // For the cycle and no longer: napped behind a locked screen, a cycle
        // on a loaded Mac otherwise takes minutes to get a core (#598).
        let activity = configuration.dataPathActivity
        let hold = activity.begin(.scan)
        defer { activity.end(hold) }
        let report = try await withMarksToItself {
            try throwIfStopped()
            return try await runScanCycleUnserialized()
        }
        // Its save carried the version records and the launch's checks, so
        // nothing the launch owed is left for the next cycle (#608).
        launchWorkSettled = true
        // After the cycle's locals are gone, so what is reported is what the
        // rebuild left behind: the floor the app then sits on for hours (#337).
        if lastCycleRebuilt {
            lastCycleRebuilt = false
            MemoryHygiene.relieve()
            MemoryHygiene.report("after history rebuild")
        }
        return report
    }

    /// Set by a cycle that re-read history or rebuilt rollups wholesale.
    private var lastCycleRebuilt = false

    /// A pass that finds marks nobody committed means one died before its
    /// save. Worth a line: it's otherwise invisible, and it's the only sign
    /// a rebuild is happening for that reason.
    private func logCarriedOverMarks(_ carried: Int) {
        guard carried > 0 else { return }
        log("integrity: \(carried) rollup mark(s) left by a pass that didn't finish - rebuilding from samples")
    }

    private func runScanCycleUnserialized() async throws -> ScanReport {
        scanInFlight = true
        // Entries are never removed, so a mark taken before a cycle is still
        // comparable after it. One per container a coordinator ever scanned.
        let store = ObjectIdentifier(container)
        Self.cycleLedger.withLock {
            $0[store, default: CycleCount()].inFlight += 1
            $0[store, default: CycleCount()].started += 1
        }
        defer {
            scanInFlight = false
            Self.cycleLedger.withLock { $0[store, default: CycleCount()].inFlight -= 1 }
        }
        let started = Date()
        var phase = PhaseTimings()
        // Mutable so the closure can advance it after each phase.
        // `Date()` is the same clock the cycle's `durationSeconds` uses,
        // so the phase sum and the total agree within rounding.
        var lastTick = started
        func tickMs() -> Double {
            let now = Date()
            let delta = now.timeIntervalSince(lastTick) * 1000
            lastTick = now
            return delta
        }

        // Auto-aliasing pass: walk up from each known project path
        // looking for the nearest `.git`, and write the resulting
        // `path → repoRoot` rows into the alias table. The
        // `ProjectPathProbe` table tracks "already considered" so we
        // don't re-walk on every cycle, and user deletions of
        // auto-generated aliases stick across launches. Runs BEFORE
        // alias loading so the new rows participate in the
        // fingerprint check (and the migration that follows).
        let autoAliaser = ProjectGitRootAutoAliaser(context: context)

        // One-time: git remotes stored as they were written, credentials
        // included (#681). First, because everything below compares them.
        // Saved here with its version, so a pass that fails further on
        // neither keeps the credentials nor loses the record.
        if try fetchMeta(ClaudeCodeMetaKey.gitRemoteVersion) != StoredGitRemotes.currentVersion {
            let rewritten = try StoredGitRemotes.rewrite(in: context)
            try writeMeta(ClaudeCodeMetaKey.gitRemoteVersion, value: StoredGitRemotes.currentVersion)
            try context.save()
            if rewritten != .init() {
                log("git remotes: normalised \(rewritten.origins) address(es), \(rewritten.seeds) color seed(s)")
            }
        }

        // One-shot reconciliation when the canonicalization rule has
        // changed. Today's "4" bump flips the sibling-merge canonical
        // selector from "most-recently-active" to "main worktree
        // first" — see `currentPathCanonicalizationVersion` history.
        // Without this pass, aliases already written under the old
        // rule survive forever because the regular sibling-merge pass
        // filters out already-aliased paths.
        //
        // Cheap on a fresh DB (no aliases to walk). On an upgraded DB
        // it walks the alias table once, deletes the wrong-direction
        // rows, and lets `run()` below re-create them under the new
        // rule. Sample re-attribution happens later in the same cycle
        // when `canonicalizeProjectPaths` notices the alias
        // fingerprint changed.
        let storedPathVersionPreRun = try fetchMeta(ClaudeCodeMetaKey.pathCanonicalizationVersion)
        if storedPathVersionPreRun != Self.currentPathCanonicalizationVersion {
            let reconciled = try autoAliaser.reconcileSiblingMergeAliases()
            if reconciled > 0 {
                log("auto-alias: reconciled \(reconciled) sibling-merge alias(es) under rule v\(Self.currentPathCanonicalizationVersion)")
            }
        }

        // One-time backfill: classify pre-existing aliases (written
        // before the `isAutoGenerated` flag) as auto vs manual from probe
        // data, so the Projects-tab alias manager can fold the
        // auto-detected ones behind a disclosure. Runs before `run()` so
        // rows it creates this cycle are written already-classified. The
        // version write is immediate (not deferred to the terminal meta
        // block) because the backfill only touches a UI flag — it doesn't
        // bump the alias fingerprint, so it wouldn't otherwise mark the
        // cycle as "did work" and the gate would re-fire every cycle.
        let storedAliasOriginVersion = try fetchMeta(ClaudeCodeMetaKey.aliasOriginClassificationVersion)
        if storedAliasOriginVersion != Self.currentAliasOriginClassificationVersion {
            let classified = try autoAliaser.backfillOriginClassification()
            if classified > 0 {
                log("auto-alias: classified \(classified) pre-existing alias(es) as auto/manual")
            }
            try writeMeta(
                ClaudeCodeMetaKey.aliasOriginClassificationVersion,
                value: Self.currentAliasOriginClassificationVersion
            )
        }

        // Throttle the auto-aliaser unless the candidate set changed
        // since we last ran it — see `lastAutoAliasAt` for the why.
        // The hash is over distinct project paths; new projects bypass
        // the timer gate (we want their alias detection to be fresh,
        // not 60 s stale), while unchanged sets fall through.
        let now = Date()
        let throttleExpired: Bool = {
            guard let last = lastAutoAliasAt else { return true }
            return now.timeIntervalSince(last) >= Self.autoAliasInterval
        }()
        // Computing the candidate hash is not free — it materialises every
        // ProjectDailyAggregate row (387 here, ~40 ms) — and it ran on EVERY
        // cycle, including idle ones, purely to decide whether to skip the
        // work it guards. That's half the budget of an 80 ms cycle spent
        // proving there was nothing to do.
        //
        // A genuinely new project can only arrive on the back of a new
        // sample, so "did the previous cycle insert anything?" is a sound and
        // nearly-free proxy for "the candidate set might have moved". A first
        // sample lands during the scan, which runs AFTER this, so detection
        // slips by one cycle — cycles are seconds apart and alias detection
        // has never been latency-sensitive.
        var candidatePaths: [String]?
        var candidateHash: String?
        var candidatesChanged = false
        // A new probe row changes a project's git badge on the Projects tab,
        // which reads on this cycle's summary rather than a `@Query` (#573),
        // so a cycle that wrote one says so even when it wrote no turn.
        var probesAdded = false
        if throttleExpired || lastCycleInsertedCount > 0 {
            let paths = try fetchDistinctProjectPaths()
            let hash = Self.fnv1aHex(paths.sorted().joined(separator: "\u{001F}"))
            candidatePaths = paths
            candidateHash = hash
            candidatesChanged = lastAutoAliasCandidateHash != hash
        }
        // Entering here implies the block above ran (both conditions require
        // it), so the paths are always in hand.
        if let candidatePaths, candidatesChanged || throttleExpired {
            let autoAliasResult = try await autoAliaser.run(candidatePaths: candidatePaths)
            probesAdded = autoAliasResult.probesAdded > 0
            if autoAliasResult.aliasesAdded > 0 {
                log("auto-alias: probed \(autoAliasResult.pathsProbed) path(s), added \(autoAliasResult.aliasesAdded) alias(es)")
            }
            lastAutoAliasAt = now
            lastAutoAliasCandidateHash = candidateHash ?? lastAutoAliasCandidateHash
        }
        phase.autoAliasMs = tickMs()

        // Load user-defined project-path aliases once per cycle. Cheap
        // (small table, ~tens of rows max), and folding the load into
        // the cycle keeps the canonicalizer stateless. The fingerprint
        // is checked further down against the on-disk value to decide
        // whether to trigger a migration pass.
        let aliases = try loadAliases()
        let aliasesFingerprint = Self.fingerprint(aliases: aliases)

        let lastVersion = try fetchMeta(ClaudeCodeMetaKey.scanVersion)
        let isFullScan = (lastVersion != Self.currentScanVersion)
        // A full re-read or a full rollup rebuild is minutes on a large
        // history; say so while it runs (#328). Cleared however the cycle
        // ends, so a failed one doesn't leave the pill saying it forever.
        var rebuilding = false
        func rebuildStep(_ step: HistoryRebuildStatus.Step?) {
            guard rebuilding else { return }
            rebuildStatusGeneration &+= 1
            HistoryRebuildStatus.publish(step, source: rebuildStatusSource,
                                         generation: rebuildStatusGeneration)
        }
        defer { rebuildStep(nil) }
        if isFullScan {
            rebuilding = true
            rebuildStep(.preparing)
        }

        // On a full re-scan we wipe all cursors so every JSONL is
        // read from offset 0. The hoisted persister still rejects
        // pre-existing rows by dedupKey, so the DB ends up
        // effectively re-validated without inflating row counts.
        let cursors: [String: JSONLScanner.CursorState]
        if isFullScan {
            try deleteAllCursors()
            cursors = [:]
        } else {
            cursors = try loadCursorsCached()
        }

        let activePersister = try persister ?? makePersister()
        if persister == nil { persister = activePersister }
        activePersister.backfillsPricingDetail = isFullScan
        // Taken before anything this cycle can pollute a session: re-stamps,
        // carried-over marks and recovery all run before `beforeStats` below.
        let pollutionBefore = activePersister.stats.sessionPollution

        // Notice a login change before anything is inserted, so samples
        // parsed this cycle are attributed against an up-to-date trail.
        // Costs one `stat` when the config hasn't been rewritten.
        let recorder = trailRecorder()
        // Bind each session profile to its account before anything under it
        // is attributed. Runs first so a profile discovered this cycle is
        // already in the trail when its transcripts are parsed below —
        // otherwise its first batch of turns would come out unattributed.
        recorder.pollPinnedRoots(sessionProfileRoots.map(\.root))
        // The keychain credential is what Claude Code bills, so it outranks
        // `oauthAccount` in the config file, which any Claude Code process
        // sharing the root can rewrite with a stale identity. `poll` holds
        // back a disagreeing observation until the keychain has been read
        // since the file changed; `reconcile` repairs any span the credential
        // contradicts. See `SignedInCredentialReading`.
        let credential = signedInCredential.current
        let polledAccount = recorder.poll(
            credential: credential, credentialExpected: oauthPoller != nil)
        if recorder.acceptedThisPoll != nil { rememberedRejection = nil }
        if let credential { recorder.reconcile(with: credential) }
        if recorder.needsCredentialCheck, let oauthPoller {
            let now = Date()
            if lastCredentialCheckAt.map({ now.timeIntervalSince($0) >= Self.credentialCheckInterval }) ?? true {
                lastCredentialCheckAt = now
                Task { await oauthPoller.refreshSignedInCredential() }
            }
        }
        // A maintainer-supplied history repair, if one has been dropped beside
        // the store. One `stat` when there is none.
        let reassign = applyReassignRequest(recorder: recorder)
        let reassignURL = reassign?.url
        let trailCorrections = recorder.drainCorrections() + (reassign?.corrections ?? [])
        let observedAccount = polledAccount.map { recorder.trail().currentDefaultLogin?.accountId ?? $0 }
        activePersister.accountTrail = recorder.trail()
        // Claude Desktop's sessions bill Desktop's login, not the CLI's, and
        // Desktop records which one (#244). Sessions recorded since the last
        // cycle (every session, on the first) have their stored turns moved
        // below; their accounts exist from now on, like any login seen.
        activePersister.desktopSessions = desktopSessions
        let desktopRecorded = desktopSessions?.drainDiscovered() ?? [:]
        ensureDesktopAccounts(Set(desktopRecorded.values))
        publishClients(trail: recorder.trail())

        if let transition = loginTransition(observedAccount, recorder: recorder), let oauthPoller {
            Task { await oauthPoller.setActiveAccount(id: transition.id, seed: transition.seed, seenAt: nil) }
        }

        // One-time, and only for the unambiguous case: a store that has
        // only ever seen one account can attribute its whole history to it
        // without guessing. Anyone with two accounts gets nothing here —
        // their history stays unattributed until they say which range was
        // which, because for them there is no sound inference to make.
        let storedAccountBackfill = try fetchMeta(ClaudeCodeMetaKey.accountBackfillVersion)
        if storedAccountBackfill != Self.currentAccountBackfillVersion {
            if let filled = try AccountBackfill.backfillIfUnambiguous(context: context) {
                log("accounts: backfilled \(filled.samplesAttributed) sample(s) to the only known account")
                recorder.invalidate()
                activePersister.accountTrail = recorder.trail()
            }
            try writeMeta(ClaudeCodeMetaKey.accountBackfillVersion,
                          value: Self.currentAccountBackfillVersion)
        }

        // The recomputers should only touch buckets this cycle changed, so a
        // cycle normally opens with the dirty sets empty — the last one
        // cleared them after its save. Anything still marked was left by a
        // pass that died first. It is rebuilt, not dropped: those samples are
        // already in the context and the dedup set, so no later scan would
        // re-read them and mark their buckets again.
        logCarriedOverMarks(activePersister.carryOverUnfinishedMarks())
        // After the carry-over, so its count is only what a dead pass left.
        if !desktopRecorded.isEmpty {
            try restampDesktopSessions(desktopRecorded, persister: activePersister)
        }
        if !trailCorrections.isEmpty {
            let moved = try restampAccounts(
                trailCorrections, trail: recorder.trail(), persister: activePersister)
            if let reassignURL {
                // Recorded beside the request so whoever asked can see it
                // landed, without reading the log.
                finishReassignRequest(at: reassignURL, outcome: "applied: \(moved) turn(s) moved")
            }
        } else if let reassignURL {
            finishReassignRequest(at: reassignURL, outcome: "applied: nothing matched")
        }
        // Integrity recovery: fold any bucket whose rollup row is out of step
        // with its samples into the dirty set — (date, model) pairs with
        // samples and no DailyAggregate, and so on below. Insert-driven marks
        // never find these: a re-scan hits dedup on every entry and marks
        // nothing, so a missing aggregate would stay missing forever, and a
        // bucket with no samples left is never marked at all. Real cases: a
        // quit that caught a cycle part-way, its turns committed by a batch
        // save and their rollups by nothing (4 hourly buckets on one real
        // launch), and 34 hourly rows an hour shift stranded.
        //
        // Checked once a day (#388). A dedup map rebuilt from the store checks
        // on the way, for free; one loaded from the index checks nothing,
        // which is how, on a Mac that kept a good index, the daily check never
        // ran at all. Then the samples are read in the background — one pass
        // on a SQLite connection of its own, off this actor, so no cycle waits
        // for it — and compared with the rollups at the top of a later cycle.
        if var stored = integrityReadResult {
            integrityReadResult = nil
            // Costs compare only if the rollups are still priced as the read
            // priced the samples; tokens and counts compare regardless.
            if stored.costBasis != StoredBuckets.CostBasis(
                mode: configuration.costMode, generation: SampleCostCache.generation) {
                stored.costBasis = nil
            }
            try activePersister.checkIntegrity(against: stored)
            log("integrity: checked \(stored.rows) sample(s) against the rollups")
        } else if integrityRead == nil,
                  integrityReadRetryAt.map({ Date() >= $0 }) ?? true,
                  try integrityWalkIsDue() {
            try activePersister.ensurePreloaded()
            if !activePersister.integrityCheckUnreported {
                startIntegrityRead(pageSize: activePersister.walkPageSize)
            }
        }
        if activePersister.consumeIntegrityCheck() {
            try writeMeta(ClaudeCodeMetaKey.lastIntegrityWalkAt,
                          value: String(Date().timeIntervalSince1970))
        }

        // Rows that exist but no longer add up (#405): turns a batch save
        // committed before a quit, whose rollups never were. Rebuilt from
        // samples, as a missing bucket is; a bucket that gained turns since
        // the read is rebuilt to what it holds now.
        let stale = activePersister.consumeStaleBuckets()
        let staleCount = stale.daily.count + stale.project.count + stale.hourly.count + stale.sessions.count
        if staleCount > 0 {
            activePersister.addDirtyPairs(stale.daily)
            activePersister.addDirtyProjectDates(stale.project)
            activePersister.addDirtyHourBuckets(stale.hourly)
            activePersister.addDirtySessionIds(stale.sessions, reason: .stale)
            TelemetryCounters.add("data.stale_rollups_rebuilt", staleCount)
            log("integrity: \(stale.daily.count) daily, \(stale.project.count) project, "
                + "\(stale.hourly.count) hourly, \(stale.sessions.count) session bucket(s) "
                + "disagree with their samples - rebuilding")
        }

        let recoveryPairs = activePersister.consumeMissingAggregatePairs()
        if !recoveryPairs.isEmpty {
            activePersister.addDirtyPairs(recoveryPairs)
            log("integrity: \(recoveryPairs.count) (date,model) bucket(s) missing aggregates - rebuilding")
        }
        // Same recovery path for ProjectDailyAggregate. This is what
        // backfills the new project rollup table for users upgrading
        // from a build that didn't have it: every existing
        // (project, date) bucket lands in the dirty set on first scan,
        // recomputed once, and from then on incremental scans only
        // touch the buckets they actually wrote into.
        let recoveryProjectPairs = activePersister.consumeMissingProjectAggregatePairs()
        if !recoveryProjectPairs.isEmpty {
            activePersister.addDirtyProjectDates(recoveryProjectPairs)
            log("integrity: \(recoveryProjectPairs.count) (project,date) bucket(s) missing project aggregates - rebuilding")
        }
        // Same recovery path for HourlyAggregate. Bootstraps the hourly
        // rollup for users upgrading from a build that didn't have it
        // (`TodayTimelineCard` and `NowStrip` migrated off raw
        // TokenSample walks onto this rollup). Empty after the first
        // post-upgrade cycle.
        let recoveryHourBuckets = activePersister.consumeMissingHourBuckets()
        if !recoveryHourBuckets.isEmpty {
            activePersister.addDirtyHourBuckets(recoveryHourBuckets)
            log("integrity: \(recoveryHourBuckets.count) (date,hour,model) bucket(s) missing hourly aggregates - rebuilding")
        }
        // The inverse repair: hourly rows whose bucket no longer matches any
        // sample. The hour is derived from `sampledAt` rather than stored the
        // way `date` is, so a DST boundary or timezone change re-buckets a
        // sample and strands the row it used to occupy — and nothing else
        // cleans those up, because the recomputer only deletes buckets that
        // are in its dirty set and an empty bucket is never dirtied by an
        // insert. Left alone they make every hourly total read high.
        //
        // Rebuilt from samples rather than deleted here: the recomputer
        // deletes a bucket it finds empty, and its per-account rows with it,
        // which a direct delete left behind; and a bucket that gained a sample
        // after it was found — the samples are read in the background — is
        // rebuilt instead of lost. The counter keeps its name; it counts the
        // buckets sent to that rebuild.
        let stranded = activePersister.consumeStrandedHourBuckets()
        if !stranded.isEmpty {
            activePersister.addDirtyHourBuckets(stranded)
            TelemetryCounters.add("data.stranded_hourly_deleted", stranded.count)
            log("integrity: \(stranded.count) hourly aggregate(s) with no samples - rebuilding")
        }

        // Same recovery path for SessionInfo. Bootstraps the rollup
        // table for users upgrading from a build that didn't maintain
        // it; afterwards incremental scans only touch the sessions
        // they actually wrote into.
        let recoverySessionIds = activePersister.consumeMissingSessionIds()
        if !recoverySessionIds.isEmpty {
            activePersister.addDirtySessionIds(recoverySessionIds)
            log("integrity: \(recoverySessionIds.count) session(s) missing SessionInfo rows - rebuilding")
        }
        // Cost-recompute version bump: existing aggregate rows are
        // present but were computed with a buggy cost path. Mark every
        // sample-driven aggregate dirty so the recomputers rebuild
        // them. After the cycle's terminal save we write the new
        // version to ClaudeCodeMeta so this only fires once per bump.
        //
        // A cost-mode change takes the same path (#405). The mode is read once
        // at launch, so the rollups built before a change stay priced the old
        // way until a rebuild; the daily integrity check then found most
        // closed buckets "stale" at once. The mode the rollups were built
        // under is recorded beside the version, and a different one at launch
        // rebuilds everything here, deliberately. A store that predates the
        // record takes the current mode as its own, rebuilding nothing.
        let storedCostVersion = try fetchMeta(ClaudeCodeMetaKey.costRecomputeVersion)
        let storedCostMode = try fetchMeta(ClaudeCodeMetaKey.rollupCostMode)
        let costModeChanged = storedCostMode.map { $0 != configuration.costMode.rawValue } ?? false
        let needsCostRebuild = (storedCostVersion != Self.currentCostRecomputeVersion) || costModeChanged
        if needsCostRebuild {
            if !rebuilding {
                rebuilding = true
                rebuildStep(.preparing)
            }
            try activePersister.markEverySampleDirty()
            if costModeChanged, let storedCostMode {
                log("integrity: cost mode changed from \(storedCostMode) to \(configuration.costMode.rawValue) — rebuilding every aggregate")
            } else {
                log("integrity: cost recompute version bumped to \(Self.currentCostRecomputeVersion) — rebuilding every aggregate")
            }
        }

        // Duplicate turns: the same billable turn stored under one dedup key
        // more than once, inflating whatever day it lands on. Runs once per
        // repair version, and again when the archive's hourly check finds a
        // key stored twice (#487): a duplicate that survived the one run, or
        // came after it, otherwise stayed for good. At most once a local day,
        // kept beside the version so a relaunch keeps the bound: it costs two
        // full walks, and the check asks every hour while a duplicate lasts.
        let repairStamp = StoreDuplicates.RepairStamp(
            stored: try fetchMeta(ClaudeCodeMetaKey.duplicateRepairVersion))
        let repairNow = repairClock()
        let repairDay = TokenSample.formatDate(repairNow)
        let launchedAt = firstRepairCheckAt ?? repairNow
        firstRepairCheckAt = launchedAt
        let rerunAsked = duplicateRepairRequested
        let requestsRead = duplicateRepairRequests
        let ranToday = repairStamp.day == repairDay
        let warmedUp = repairNow.timeIntervalSince(launchedAt) >= Self.duplicateRepairWarmUp
        let versionDue = repairStamp.version != Self.currentDuplicateRepairVersion
        // Cleared after the terminal save: a request is settled once a run
        // and its stamp are committed, or when today's run already is.
        var settlesRepairRequest = rerunAsked && ranToday
        if versionDue || (rerunAsked && !ranToday && warmedUp) {
            let removed: Int
            do {
                // Between rows, a stop or a cancelled loop ends it: nothing is
                // deleted before both walks finish, the day goes unstamped,
                // and the request stays.
                removed = try activePersister.repairDuplicateSamples(stopIf: {
                    duplicateRepairStopCheckHook?()
                    return stopRequested || Task.isCancelled
                })
            } catch is SamplePersister.RepairStopped {
                log("integrity: duplicate repair stopped part-way for a quit; it runs again when next asked")
                throw ScanStopped()
            }
            settlesRepairRequest = rerunAsked
            // Two walks' worth of key sets, just freed.
            MemoryHygiene.relieve()
            duplicateRepairRuns += 1
            TelemetryCounters.add("data.duplicate_repair_run")
            TelemetryCounters.add("data.duplicate_repair_removed", removed)
            if !versionDue {
                log("integrity: the archive check found turns stored twice - re-ran the duplicate repair, "
                    + "collapsed \(removed) duplicate turn(s); no further re-run today")
            } else if removed > 0 {
                log("integrity: collapsed \(removed) duplicate turn(s) — rebuilding affected buckets")
            }
            try writeMeta(ClaudeCodeMetaKey.duplicateRepairVersion,
                          value: StoreDuplicates.RepairStamp(
                            version: Self.currentDuplicateRepairVersion, day: repairDay).stored)
        }

        // Path-canonicalization migration. Walks every TokenSample,
        // re-applies the worktree-stripping canonicalizer (plus the
        // user's current alias map) in place, and folds both the old
        // and new (project, date) pairs into dirtyProjectDates so the
        // project-aggregate recomputer moves the rollup over. We need
        // this in addition to the scanVersion-driven full re-scan
        // because the scan's dedup-skip path bypasses field updates on
        // existing rows.
        //
        // Two triggers fire this pass:
        //   1. Code-driven canonicalization rule change
        //      (`pathCanonicalizationVersion` mismatch).
        //   2. User-driven alias change (`aliasesFingerprint`
        //      mismatch). The fingerprint check is what makes
        //      adding, changing or deleting an alias re-attribute existing
        //      samples on the next scan without any per-row UI plumbing.
        let storedPathVersion = try fetchMeta(ClaudeCodeMetaKey.pathCanonicalizationVersion)
        let storedAliasFingerprint = try fetchMeta(Self.aliasesFingerprintMetaKey)
        let needsPathMigration = (
            storedPathVersion != Self.currentPathCanonicalizationVersion
            || storedAliasFingerprint != aliasesFingerprint
        )
        // metaPrep covers loadAliases + 4 fetchMeta reads + cursor
        // load + persister setup + recovery drains + the cost-rebuild
        // markEverySampleDirty walk. The migration timing below
        // separates the (usually-zero) canonicalization pass so the
        // metaPrep number is a steady-state floor we can target.
        phase.metaPrepMs = tickMs()

        var separationNotes: [ClaudeCodeMeta] = []
        if needsPathMigration {
            let separated = try separateDeletedAliases(aliases: aliases, persister: activePersister)
            separationNotes = separated.notes
            if separated.moved > 0 {
                log("integrity: \(separated.moved) sample(s) back to the project they came from — alias deleted")
            }
            let changed: Int
            if storedPathVersion != Self.currentPathCanonicalizationVersion {
                // Code-level canonicalization rule changed: every
                // TokenSample must be re-evaluated, and the full walk
                // also backfills `originalProjectPath`. This fires once
                // per version bump, so the all-rows cost is acceptable.
                changed = try activePersister.canonicalizeProjectPaths(aliases: aliases)
            } else {
                // Alias-fingerprint-only change — the steady-state case,
                // fired every time the auto-aliaser adds a row (and on
                // any alias edit that didn't route through
                // `runAliasMigrationOnly`). Only samples currently under
                // an alias *source* can re-map, so fetch those by the
                // indexed `projectPath` column instead of materializing
                // every TokenSample. This is what turns the recurring
                // "auto-alias added 1 row" cycle from a ~12 s full-table
                // walk — a multi-second MainActor freeze the user sees as
                // a scroll beachball — into a handful of indexed lookups.
                changed = try activePersister.canonicalizeAffectedSamples(aliases: aliases)
            }
            if changed > 0 {
                log("integrity: canonicalized \(changed) sample(s) — worktree+alias mapping updated")
            }
            // Both canonicalize passes fold every re-mapped sample's
            // session id into `dirtySessionIds`, so the SessionInfo
            // rollup catches up for exactly the sessions that moved. The
            // previous belt-and-braces `markSessionsDirtyForAliasChange()`
            // marked *every* session dirty — an O(all-sessions) rebuild
            // (~6 s for ~450 sessions on MainActor) to catch sessions
            // whose samples never changed, which by definition don't need
            // rebuilding.

            // Path-keyed USER rows (ProjectMeta color seed, ProjectBudget)
            // aren't rebuilt from samples like aggregates are, so an alias
            // merge would orphan them at the pre-merge path. Re-key them
            // through the same canonicalizer. Also closes a pre-existing
            // bug: a merged project's budget was silently orphaned.
            try reattributeUserRows(aliases: aliases)
            // Commit the re-keying now so the later color-seed pass sees
            // the moved rows — SwiftData's fetch doesn't reflect a pending
            // unique-key change within the same cycle, which would
            // otherwise let the color pass insert a duplicate that
            // collides on the terminal save. Migration cycles are rare
            // (only on an alias change), so the extra save is cheap.
            if context.hasChanges { try context.save() }
        }
        phase.migrationMs = tickMs()
        let beforeStats = activePersister.stats

        // Any turn the raw archive holds and the store lacks comes back
        // (#526): a store lost, reset or restored from an old backup, rebuilt
        // from whatever transcripts Claude Code has not deleted yet. Checked
        // once a launch by counting turns per day on each side; only a day
        // the archive holds more of is read, after the transcripts below, so
        // a turn both hold keeps the transcript's copy unless the archive's
        // has more output (rule 7).
        var restorePlan: ArchiveRestore.Plan?
        // The check can hand the persister the archive's recorded accounts
        // (up to ~1.3M keys on a real archive). The restore lets go of them
        // when it ends; this covers a cycle that throws before it runs (a
        // transcript read that fails), which otherwise left them on the
        // long-lived persister, attributing every later re-read by them.
        defer { if restorePlan != nil { activePersister.endRestore() } }
        // Written only once this cycle has rebuilt the restored days' rollups.
        var archiveRestoreRecord: [String: Int]?
        if !archiveRestoreCheckDone, let source = configuration.archiveRestore {
            restorePlan = checkArchiveRestore(source: source, persister: activePersister,
                                              rereadsHistory: isFullScan)
            if restorePlan != nil {
                if !rebuilding { rebuilding = true }
                rebuildStep(.restoringFromArchive)
            }
            phase.archiveRestoreMs = tickMs()
        }

        // The scanner's emit closure is @Sendable but we need to hop
        // back into MainActor land to touch SwiftData. The InsertSink
        // wraps this hop and surfaces the first error so we don't
        // silently swallow disk-full / migration-failed conditions.
        let sink = InsertSink(persister: activePersister)
        // Drain the watcher's per-cycle changed-path set BEFORE we
        // start scanning. FSEvents writes paths in here as they
        // arrive; on a cycle driven by a debounced FSEvent burst the
        // set contains exactly the JSONLs that changed, and the
        // scanner stats just those (single-digit ms) instead of
        // walking all 800+ cursored files (~300ms floor). Empty set
        // means a backstop tick, the first cycle after startup, or
        // a manual trigger — scanner falls back to the full walk so
        // we never miss a file FSEvents didn't tell us about.
        //
        // On a full re-scan (parser version bump → `isFullScan`) we
        // ignore the hint and force a full walk: cursor wipes only
        // help if we actually visit every file, and a hint from one
        // recent write would otherwise leave the other 700+ files
        // unscanned until their next individual FSEvent.
        var hintedPaths: Set<String>?
        // From here the watcher's hints are this cycle's. One that fails
        // before committing used to drop them: the next cycle read only what
        // was heard after, and a transcript hinted here waited for its next
        // write or the backstop, while the next commit told
        // `pacer_ingest_lag_seconds` it was read (#608). The cycle after a
        // failure walks every file instead.
        var drainCommitted = false
        defer { if !drainCommitted { walkEveryFileNextCycle = true } }
        if isFullScan || walkEveryFileNextCycle {
            _ = watcher.consumeChangedPaths()  // drain anyway
            hintedPaths = nil
            walkEveryFileNextCycle = false
        } else {
            let paths = watcher.consumeChangedPaths()
            hintedPaths = paths.isEmpty ? nil : paths
        }
        // A switcher's session profiles (#322) and Claude Desktop's agent-mode
        // sessions (#250) come and go while Pacer runs. A new one's first
        // write arrives as a hint no root claims.
        let profileRoots = refreshProfileRootsIfNeeded(hinted: hintedPaths)
        hintedPaths = profileRoots.hinted
        if !profileRoots.added.isEmpty {
            // Bound to their accounts before the walk below reads a line of
            // them, as launch-time profiles are at the top of the cycle: a
            // profile's turns must never be read as the default login's.
            recorder.pollPinnedRoots(profileRoots.added.map(\.root))
            activePersister.accountTrail = recorder.trail()
        }
        let desktopRoots = refreshDesktopRootsIfNeeded(hinted: hintedPaths)
        hintedPaths = desktopRoots.hinted
        rewatchIfNeeded()
        if hintedPaths?.isEmpty == true { hintedPaths = nil }
        let consumeMs = tickMs()
        // A full scan means "read every transcript from byte zero" — a first
        // launch, or a `currentScanVersion` bump re-deriving history under
        // new parsing rules. That's the one shape a bulk importer is better
        // at (74.8 s → 12.4 s on a 1,697-file corpus), and the one time
        // re-reading whole files costs nothing extra, since we were going to
        // read them all anyway.
        //
        // Incremental cycles never come here: they resume from byte offsets
        // and touch only what changed, which no bulk reader can match.
        if isFullScan { rebuildStep(.readingTranscripts) }
        var bulkResult: JSONLScanner.ScanResult?
        if isFullScan, let importer = configuration.bulkImporter {
            do {
                bulkResult = try bulkScan(importer: importer,
                                          roots: resolvedRoots,
                                          aliases: aliases, sink: sink)
            } catch {
                // Degrade to slow, never to broken: the line parser is always
                // able to do this job, so an importer failure costs time and
                // a log line rather than a launch.
                log("bulk import failed (\(error)) — falling back to the line parser")
            }
        }
        let result: JSONLScanner.ScanResult
        if let bulkResult {
            result = bulkResult
        } else {
            result = try await scanner.scan(
                roots: resolvedRoots,
                cursors: cursors,
                aliases: aliases,
                hintedPaths: hintedPaths,
                collectMetadata: configuration.metadataQueue != nil,
                emit: { entry in sink.consume(entry) }
            )
        }
        // Handed over as read: the archive keeps one row per identity, so a
        // cycle that throws below and reads these lines again adds nothing.
        configuration.metadataQueue?.enqueue(result.metadata)
        // Bulk-insert everything the scanner collected. One MainActor
        // pass over the entries; see `InsertSink` doc for the rationale.
        try sink.flush()
        // The import's DuckDB working set and every parsed turn are freed by
        // now: the largest transient allocation Pacer makes (#337).
        if bulkResult != nil { MemoryHygiene.relieve() }
        // scanMs is the inner work (scanner actor + file I/O + emit
        // hops). consumeMs is the watcher-actor hop to drain hinted
        // paths. The two are reported separately in PhaseTimings but
        // tickMs() advances `lastTick` either way, so the sum is the
        // total wall-clock budget of the JSONL pipeline this cycle.
        phase.consumeChangedPathsMs = consumeMs
        phase.scanMs = tickMs()
        if let afterTranscriptReadHook { try await afterTranscriptReadHook() }
        if let plan = restorePlan, let source = configuration.archiveRestore {
            rebuildStep(.restoringFromArchive)
            archiveRestoreRecord = try restoreFromArchive(
                plan, source: source, persister: activePersister, aliases: aliases)
            phase.archiveRestoreMs += tickMs()
        }
        try activePersister.flush()
        phase.flushMs = tickMs()
        // Pricing must be warm BEFORE anything recomputes a bucket. The
        // recomputers price from `SampleCostCache`, whose empty default
        // computes every cost as $0 — and a rollup can't tell a real zero
        // from an unpriced one, so the zero sticks. The app warms the cache
        // in an un-awaited `Task` at launch, which the first scan cycle
        // routinely beats. One await, only while cold; afterwards `isWarm`
        // is true and this costs nothing.
        if configuration.costMode != .display, !SampleCostCache.isWarm {
            await SampleCostCache.reload()
        }
        if configuration.costMode != .display {
            rebuildStep(.updatingPrices)
            try await reconcilePriceLedger(persister: activePersister)
        } else {
            // Display mode shows Claude Code's own cost and prices nothing,
            // so no cost is waiting on a price.
            unpricedToPublish = UnpricedModels.State.empty
        }
        try saveCursors(result.updatedCursors)
        phase.saveCursorsMs = tickMs()

        // Per-account lifetime totals. Throttled hard inside the store (a
        // full projection of TokenSample), and only ever worth computing when
        // there is more than one account to compare — a single-account user
        // already has this number on every other card.

        // Every field, as a delta. `upgradedFromPartial` used to be left out,
        // so it defaulted to 0 and the scan log's `upg=` read 0 whatever
        // happened. #149 ruled streamed upgrades out on that reading (#177).
        let cycleStats = SamplePersister.Stats(
            inserted: activePersister.stats.inserted - beforeStats.inserted,
            skippedAsDuplicate: activePersister.stats.skippedAsDuplicate - beforeStats.skippedAsDuplicate,
            upgradedFromPartial: activePersister.stats.upgradedFromPartial
                - beforeStats.upgradedFromPartial,
            sessionPollution: activePersister.stats.sessionPollution
                .reduce(into: [:]) { out, entry in
                    let n = entry.value - (pollutionBefore[entry.key] ?? 0)
                    if n > 0 { out[entry.key] = n }
                },
            keptStoredOverBehindMap: activePersister.stats.keptStoredOverBehindMap
                - beforeStats.keptStoredOverBehindMap
        )
        lastCycleInsertedCount = cycleStats.inserted

        // Two gates, both necessary. The TTL alone would re-project the whole
        // sample table every few minutes on an idle machine to produce a
        // byte-identical answer — the shape of background work that turned
        // into a quarter of a core the last time it went unmeasured. Gating
        // on inserts alone would never refresh the very first time, when the
        // cache is empty and nothing has arrived yet.
        let accountCount = try context.fetchCount(FetchDescriptor<Account>())
        let totalsWorthComputing = accountCount > 1
            && (cycleStats.inserted > 0 || AccountTotalsStore.shared.hasNeverComputed)
        if totalsWorthComputing,
           AccountTotalsStore.shared.refreshIfNeeded(container: container) {
            let totals = AccountTotalsStore.shared.snapshot()
            Task { @MainActor in AccountTotalsStatus.shared.publish(totals) }
        }

        // Open buckets drift; settled ones can't.
        //
        // The incremental fast path adds a new sample's tokens AND its cost
        // to the open bucket in one step. If those two ever fall out of step
        // — a cost computed before pricing finished loading, an upgrade that
        // reached one rollup and not another, a cycle that died between the
        // write and the save — the bucket carries the error, and nothing
        // marks it dirty again. When the hour rolls over, the error freezes
        // there permanently.
        //
        // That isn't hypothetical. Hour 10 of 2026-08-04 held tokens that
        // matched its 125 samples exactly, to the token, while its cost sat
        // $0.6971 low against those same tokens at a price vector that
        // explained every other bucket that day to four decimal places. It
        // was found by `make verify-data`, not by the app, and it would have
        // stayed wrong forever.
        //
        // So buckets are rebuilt from their samples: soon after a write,
        // once after they close (including closes while Pacer was not
        // running), and on a slow sweep. Here, after everything this cycle
        // marks for recompute is marked, so the writes are known. See
        // `verifyLiveBuckets`.
        try verifyLiveBuckets(persister: activePersister, now: liveClock())

        if let beforeRecomputeHook { try await beforeRecomputeHook() }

        let recomputer = AggregateRecomputer(
            container: container, context: context, mode: configuration.costMode)
        // Pass the persister's cycle-local pending-sample dicts so the
        // recomputer can take the incremental fast path on un-polluted
        // pairs whose `DailyAggregate` row already exists. Brand-new
        // pairs (no existing row) AND polluted pairs (recovery /
        // markEverySampleDirty / canonicalize) fall through to the
        // full recompute path — same code as before this change.
        // One projection of the sample table for every rollup this cycle.
        // Each bulk worker used to fetch the whole table into its own context;
        // on a cold start all three fire and that was ~3 s apiece re-reading
        // rows the previous worker had just read. Built lazily, so a normal
        // incremental cycle — every worker on its fast path — never touches it.
        let sampleSnapshots = SampleSnapshotCache(container: container)
        rebuildStep(.rebuildingDaily)
        let verifyOnly = liveVerifyOnly
        liveVerifyOnly = ([], [], [])
        let recomputeStats = try await recomputer.recompute(
            pairs: activePersister.dirtyPairs,
            pending: activePersister.pendingPairSamples,
            polluted: activePersister.pollutedDailyPairs,
            snapshots: sampleSnapshots,
            verifying: verifyOnly.daily
        )
        phase.dailyRecomputeMs = tickMs()
        logRepriceOutcome()

        // Hourly rollup feeds TodayTimelineCard (24-bar hour-of-day
        // chart) and NowStrip (last-hour burn rate). Order
        // doesn't matter relative to the daily/project/session
        // recomputers — they all read from the same TokenSample
        // snapshot, the dirty sets don't overlap, and the cycle's
        // terminal save commits them together.
        let hourlyRecomputer = HourlyAggregateRecomputer(
            container: container,
            context: context,
            mode: configuration.costMode
        )
        rebuildStep(.rebuildingHourly)
        let hourlyRecomputeStats = try await hourlyRecomputer.recompute(
            buckets: activePersister.dirtyHourBuckets,
            pending: activePersister.pendingHourSamples,
            polluted: activePersister.pollutedHourBuckets,
            snapshots: sampleSnapshots,
            verifying: verifyOnly.hourly
        )
        phase.hourlyRecomputeMs = tickMs()

        // Both recomputers below previously ignored cost mode entirely
        // — they summed `sample.sourceCostUSD ?? 0`, which silently
        // recorded $0 for every Claude Code line that didn't carry a
        // stored cost. Threading the same cost mode + pricing table
        // that AggregateRecomputer uses fixes the Projects view's
        // $0.00 columns and the LiveActivity card's last-hour cost.
        // Capture the project paths touched THIS cycle before the
        // recompute consumes the persister's dirty set — a brand-new
        // project's aggregate isn't queryable in this context yet, so this
        // is how the color pass learns about first-scan projects.
        let dirtyProjectPathsThisCycle = Set(
            activePersister.dirtyProjectDates.map(\.projectPath)
        )
        let projectRecomputer = ProjectAggregateRecomputer(
            container: container,
            context: context,
            mode: configuration.costMode
        )
        rebuildStep(.rebuildingProjects)
        let projectRecomputeStats = try await projectRecomputer.recompute(
            pairs: activePersister.dirtyProjectDates,
            pending: activePersister.pendingProjectSamples,
            polluted: activePersister.pollutedProjectPairs,
            snapshots: sampleSnapshots,
            verifying: verifyOnly.project
        )
        phase.projectRecomputeMs = tickMs()
        logLiveDrift(daily: (recomputeStats.driftFound, recomputeStats.driftChecked),
                     project: (projectRecomputeStats.driftFound, projectRecomputeStats.driftChecked),
                     hourly: (hourlyRecomputeStats.driftFound, hourlyRecomputeStats.driftChecked))

        // Record a stable color seed per project (git remote else path),
        // frozen in ProjectMeta so donut/legend colors survive renames and
        // rank shuffles. Idempotent (only seeds projects without one); runs
        // on a version-bump backfill, when new project aggregates landed,
        // or after an alias migration re-keyed rows.
        let storedColorSeedVersion = try fetchMeta(ClaudeCodeMetaKey.colorSeedVersion)
        let didAssignColors: Bool
        if storedColorSeedVersion != Self.currentColorSeedVersion
            || projectRecomputeStats.aggregatesUpserted > 0
            || needsPathMigration {
            // Committed rollups plus this cycle's freshly-seen project
            // paths (a brand-new project's aggregate isn't queryable in
            // this context until the terminal save). Canonicalize the whole
            // set through the current aliases: the committed rollup and the
            // dirty set both still carry the *pre*-merge path for anything
            // being aliased away this cycle (their rollup delete isn't
            // committed mid-cycle), which must not be re-seeded.
            var rawPaths = Set(try fetchDistinctProjectPaths())
            rawPaths.formUnion(dirtyProjectPathsThisCycle)
            var seedPaths = Set(
                rawPaths.map { ProjectPathCanonicalizer.canonicalize($0, aliases: aliases) }
            )
            seedPaths.remove(ProjectDailyAggregate.unknownProjectPath)
            didAssignColors = try assignProjectColorSeeds(paths: Array(seedPaths))
        } else {
            didAssignColors = false
        }

        forgetSessionRollupsIfPricingChanged()
        let sessionRecomputer = SessionInfoRecomputer(
            container: container,
            context: context,
            mode: configuration.costMode,
            cache: sessionRollupCache
        )
        rebuildStep(.rebuildingSessions)
        let sessionRecomputeStats = try await sessionRecomputer.recompute(
            sessionIds: activePersister.dirtySessionIds,
            snapshots: sampleSnapshots,
            pending: activePersister.pendingSessionSamples,
            polluted: activePersister.pollutedSessionIds,
            upgrades: activePersister.pendingSessionUpgrades
        )
        phase.sessionRecomputeMs = tickMs()
        // The last reader. On a rebuild it holds every sample (#337).
        sampleSnapshots.release()
        // The days the restore went through are recorded as checked only now
        // that this cycle has rebuilt their rollups, and the save below
        // commits the record with them. Written during the restore, it went
        // out with the first save after it (a bulk rollup commits this
        // context before it starts), so a quit before the rollups landed
        // recorded days whose rollups never came, and no launch read them
        // again.
        if let archiveRestoreRecord {
            try writeMeta(ClaudeCodeMetaKey.archiveRestoreChecked,
                          value: ArchiveRestore.encodeChecked(archiveRestoreRecord))
        }

        var probeResult: StatsCacheProbe.ProbeResult?
        let probeNow = Date()
        let probeThrottleExpired: Bool = {
            guard let last = lastStatsCacheProbeAt else { return true }
            return probeNow.timeIntervalSince(last) >= Self.statsCacheProbeInterval
        }()
        if let probe, probeThrottleExpired {
            do {
                probeResult = try probe.probeAndStore(in: context)
                lastStatsCacheProbeAt = probeNow
            } catch StatsCacheProbe.ProbeError.fileMissing {
                // Not an error — fresh installs and Claude Code 1.x
                // stats-cache absence both land here. Mark as
                // attempted so we don't spin retries on every cycle.
                lastStatsCacheProbeAt = probeNow
            } catch {
                log("stats-cache probe failed: \(error)")
                lastStatsCacheProbeAt = probeNow
            }
        }
        phase.probeMs = tickMs()

        // Bookkeeping. Always write incremental cursor (even on full
        // scan, so the next run is incremental). scanVersion gates
        // future full re-scans on parser changes.
        //
        // **Save-skip optimization** — if nothing in this cycle
        // actually mutated user data (no inserts, no recomputed
        // aggregates, no recomputed sessions, no migration), skip the
        // meta-writes-and-save entirely. Each `context.save()` fires
        // SwiftData change notifications which cause every visible
        // `@Query` to refetch — even when there's nothing new to
        // show. Backstop ticks during idle periods were the worst
        // offenders here: a 60s backstop with zero file changes still
        // triggered a full chart refresh storm.
        //
        // `wroteMeta` is set only when we actually wrote something
        // user-visible; cursor updates are persisted unconditionally
        // because they're bounded (one file = one cursor row) and
        // never trigger view refetches (no view binds to
        // `JSONLFileCursor`).
        let cycleDidWork =
            cycleStats.inserted > 0
            || recomputeStats.aggregatesUpserted > 0
            || hourlyRecomputeStats.aggregatesUpserted > 0
            || projectRecomputeStats.aggregatesUpserted > 0
            || sessionRecomputeStats.sessionsUpserted > 0
            || needsCostRebuild
            || needsPathMigration
            || didAssignColors
            || probesAdded
        if cycleDidWork || isFullScan {
            try writeMeta(ClaudeCodeMetaKey.scanVersion, value: Self.currentScanVersion)
            try writeMeta(
                ClaudeCodeMetaKey.costRecomputeVersion,
                value: Self.currentCostRecomputeVersion
            )
            try writeMeta(
                ClaudeCodeMetaKey.pathCanonicalizationVersion,
                value: Self.currentPathCanonicalizationVersion
            )
            try writeMeta(
                Self.aliasesFingerprintMetaKey,
                value: aliasesFingerprint
            )
            try writeMeta(
                ClaudeCodeMetaKey.colorSeedVersion,
                value: Self.currentColorSeedVersion
            )
            try writeMeta(
                ClaudeCodeMetaKey.lastIncrementalScanAt,
                value: ISO8601DateFormatter.shared.string(from: started)
            )
            if isFullScan {
                try writeMeta(
                    ClaudeCodeMetaKey.lastFullScanAt,
                    value: ISO8601DateFormatter.shared.string(from: started)
                )
            }
        }
        // With the version, and on a cycle that did no other work too: a store
        // that predates the record gets it on its first cycle.
        if storedCostMode != configuration.costMode.rawValue {
            try writeMeta(ClaudeCodeMetaKey.rollupCostMode, value: configuration.costMode.rawValue)
        }
        for note in separationNotes { context.delete(note) }
        // SwiftData's save still fires notifications even when we
        // didn't write any meta keys (cursor updates also dirty the
        // context). Skip when nothing's pending so views bound to
        // anything in the schema don't get woken up.
        if context.hasChanges {
            try context.save()
        }
        if accountRowsUnannounced {
            accountRowsUnannounced = false
            AccountWriteSignal.post(from: self)
        }
        // After the save, so the login the marker names is in the store (#343).
        configuration.loginMarker.publish(recorder.trail().currentDefaultLogin)
        // After the save too: a model that gained its price had its buckets
        // rebuilt this cycle, and its mark must not go before they commit.
        if let state = unpricedToPublish {
            unpricedToPublish = nil
            publishUnpriced(state)
        }
        // Only now: the rebuilt rollups are committed, so the marks are spent.
        // A throw anywhere above leaves them for the next cycle.
        activePersister.clearDirtyPairs()
        // The transcript changes this cycle took from the watcher are in the
        // store now: `pacer_ingest_lag_seconds` stops counting them (#608).
        // Measured here too, against the commit, for the scan line's `lag=`.
        watcher.ingestCommitted()
        drainCommitted = true
        let ingestLag = sink.newestInserted.map { max(0, Date().timeIntervalSince($0)) }
        // And the duplicate repair's request, now that its stamp is saved (#487).
        if settlesRepairRequest, duplicateRepairRequests == requestsRead {
            duplicateRepairRequested = false
        }
        // After the save, so the index describes rows the store has (#395).
        // It used to be written before the rollups, from rows still pending,
        // and a quit while those rollups ran (minutes, on a loaded Mac) left
        // it claiming turns the store never got. Throttled inside, and
        // failure-tolerant — it's a cache. Its cost lands in `save=`;
        // unthrottled it once read as "cursor saving got 90x slower".
        activePersister.writeDedupIndexIfNeeded()
        // saveMs covers the (up to five) `writeMeta` upserts plus the
        // terminal `context.save()`. The save is what fans @Query
        // refreshes out to every visible view — when this number is
        // big AND `cycleDidWork == true`, the UI is paying for it.
        phase.saveMs = tickMs()

        // Tell out-of-process consumers (WidgetKit, mainly — it doesn't
        // observe SwiftData @Query) that user-visible data shifted.
        // Gated on `cycleDidWork` so cursor-only saves don't burn the
        // widget reload budget, and on `needsPathMigration` so an
        // alias-driven re-attribution refreshes the project columns
        // even when no new TokenSamples landed.
        if cycleDidWork {
            // Fire-and-forget onto main (see `runAliasMigrationOnly`):
            // the post must run on main, but the cycle shouldn't wait on
            // main-thread availability to deliver a refresh hint.
            let summary = ScanCycleSummary(
                samplesChanged: true,
                projectAttributionChanged: needsPathMigration
            )
            Task { @MainActor in postScanCycleSummary(summary) }
            // Poll-on-wake: fresh Claude usage just landed, so nudge the
            // OAuth poller to re-evaluate its cadence — an idle→active
            // transition polls promptly instead of waiting out the idle
            // interval. The scheduler still enforces the per-token floor,
            // so this can never cause an over-poll.
            if let oauthPoller {
                Task { await oauthPoller.notifyActivity() }
            }
        }
        phase.notifMs = tickMs()
        lastCycleRebuilt = rebuilding

        let report = ScanReport(
            wasFullScan: isFullScan,
            scanProgress: result.progress,
            persisterStats: cycleStats,
            recomputeStats: recomputeStats,
            hourlyRecomputeStats: hourlyRecomputeStats,
            projectRecomputeStats: projectRecomputeStats,
            sessionRecomputeStats: sessionRecomputeStats,
            probeResult: probeResult,
            durationSeconds: Date().timeIntervalSince(started),
            phaseTimings: phase,
            ingestLagSeconds: ingestLag
        )
        reportCycleTelemetry(
            report, started: started,
            rebuild: .init(
                fromScanVersion: lastVersion, fromCostVersion: storedCostVersion,
                fullScan: isFullScan, costRebuild: needsCostRebuild, pathMigration: needsPathMigration,
                rollupBootstraps: recoveryPairs.count + recoveryProjectPairs.count
                    + recoveryHourBuckets.count + recoverySessionIds.count,
                gaps: [("daily", recoveryPairs.count), ("project", recoveryProjectPairs.count),
                       ("hourly", recoveryHourBuckets.count), ("session", recoverySessionIds.count)]))
        return report
    }

    /// What made a cycle a rebuild, for the one span a post-update rebuild
    /// reports.
    struct RebuildCauses {
        var fromScanVersion: String?
        var fromCostVersion: String?
        var fullScan: Bool
        var costRebuild: Bool
        var pathMigration: Bool
        var rollupBootstraps: Int
        /// Missing-rollup buckets found this cycle, by rollup.
        var gaps: [(String, Int)]
        var repriced = false
        var any: Bool { fullScan || costRebuild || rollupBootstraps > 0 || repriced }
    }

    /// Telemetry for the cycle, only for the rare or slow ones: a rebuild
    /// (once per update) or a cycle over a second (capped per Mac per day, as
    /// a bad day could otherwise send hundreds). The common cycle, which
    /// runs up to twice a second, adds a handful of in-memory tallies and
    /// nothing else (AGENTS.md → Performance).
    private func reportCycleTelemetry(_ r: ScanReport, started: Date, rebuild causes: RebuildCauses) {
        var rebuild = causes
        rebuild.repriced = cycleRepriced
        cycleRepriced = false
        let p = r.phaseTimings
        let phases: [(String, TimeInterval)] = [
            ("auto_alias", p.autoAliasMs), ("meta_prep", p.metaPrepMs), ("migration", p.migrationMs),
            ("consume_paths", p.consumeChangedPathsMs), ("scan", p.scanMs),
            ("archive_restore", p.archiveRestoreMs), ("flush", p.flushMs),
            ("save_cursors", p.saveCursorsMs), ("daily_rollup", p.dailyRecomputeMs),
            ("hourly_rollup", p.hourlyRecomputeMs), ("project_rollup", p.projectRecomputeMs),
            ("session_rollup", p.sessionRecomputeMs), ("probe", p.probeMs), ("save", p.saveMs),
            ("notify", p.notifMs),
        ].map { ($0.0, $0.1 / 1000) }
        if rebuild.any {
            Telemetry.span(.sequential(
                op: "history.rebuild", name: "rebuild", start: started, phases: phases,
                attributes: [
                    "from_scan_version": .string(rebuild.fromScanVersion ?? "none"),
                    "to_scan_version": .string(Self.currentScanVersion),
                    "from_cost_version": .string(rebuild.fromCostVersion ?? "none"),
                    "to_cost_version": .string(Self.currentCostRecomputeVersion),
                    "full_scan": .bool(rebuild.fullScan), "cost_rebuild": .bool(rebuild.costRebuild),
                    "path_migration": .bool(rebuild.pathMigration),
                    "rollup_bootstraps": .bool(rebuild.rollupBootstraps > 0),
                    "repriced": .bool(rebuild.repriced),
                    "entries": .int(r.scanProgress.entriesParsed),
                    "files": .int(r.scanProgress.filesScanned),
                    "total_ms": .int(Int(r.durationSeconds * 1000))]))
        } else if r.durationSeconds > 1.0, TelemetryBudget.shared.take(.slowScan) {
            Telemetry.span(.sequential(
                op: "scan.cycle", name: r.wasFullScan ? "full" : "incremental", start: started, phases: phases,
                attributes: ["entries": .int(r.scanProgress.entriesParsed),
                             "files": .int(r.scanProgress.filesScanned),
                             "total_ms": .int(Int(r.durationSeconds * 1000))]))
        }
        reportDataHealth(r, rebuild: rebuild)
    }

    /// Data-health tallies for the daily check-in. In memory only, and a
    /// zero adds nothing, so a quiet cycle costs a few comparisons.
    private func reportDataHealth(_ r: ScanReport, rebuild: RebuildCauses) {
        TelemetryCounters.add("data.streamed_supersede", r.persisterStats.upgradedFromPartial)
        for (rollup, n) in rebuild.gaps { TelemetryCounters.add("data.rollup_gap.\(rollup)", n) }
    }

    /// Move turns already stored against a refuted account onto the one the
    /// corrected trail names, and queue every bucket they touch for rebuild so
    /// the per-account rollups (and `AccountSessionInfo`, which the session
    /// API and the "sessions drawing on it" count read) follow.
    ///
    @discardableResult
    private func restampAccounts(
        _ corrections: [AccountTrailRecorder.Correction],
        trail: AccountTrail,
        persister: SamplePersister
    ) throws -> Int {
        let moved = try AccountBackfill.restamp(
            corrections, trail: trail, desktopSessions: desktopSessions?.accounts ?? [:],
            context: context)
        guard !moved.isEmpty else { return 0 }
        persister.markSamplesForRebuild(moved)
        log("accounts: re-attributed \(moved.count) turn(s) after the trail was corrected")
        return moved.count
    }

    /// Move the stored turns of sessions Claude Desktop has just been found to
    /// have recorded onto the account it recorded, and rebuild what they feed.
    /// On the first cycle that is every Desktop session, which repairs history
    /// stamped with the CLI's account before #244.
    private func restampDesktopSessions(
        _ sessions: [String: String],
        persister: SamplePersister
    ) throws {
        let moved = try AccountBackfill.restampDesktopSessions(sessions, context: context)
        guard !moved.isEmpty else { return }
        persister.markSamplesForRebuild(moved)
        let sessionCount = Set(moved.compactMap(\.sessionId)).count
        log("accounts: re-attributed \(moved.count) Claude Desktop turn(s) in "
            + "\(sessionCount) session(s) to the account Desktop recorded")
    }

    /// Give every account a Desktop session ran under a row, so the turns
    /// attributed to it have somewhere to show. Create-only (`Account.ensure`).
    /// Which clients are on which account now (#245), for the views and the
    /// HTTP API. Cheap: the trail is in memory, Desktop's records are listed
    /// at most every 30 s, and a profile's newest write comes from the cursor
    /// cache. Posts to the main actor only when something changed.
    private func publishClients(trail: AccountTrail) {
        desktopSessions?.refreshIfDue()
        let installs = desktopSessions?.installs ?? []
        let pinned = trail.openPinnedRoots
        var profileActivity: [String: Date] = [:]
        if !pinned.isEmpty, let cursors = cursorsCache {
            let prefixes = pinned.keys.map {
                ($0, URL(fileURLWithPath: $0).appendingPathComponent("projects").path + "/")
            }
            for (path, state) in cursors {
                for (root, prefix) in prefixes where path.hasPrefix(prefix)
                    && state.lastSeenMtime > (profileActivity[root] ?? .distantPast) {
                    profileActivity[root] = state.lastSeenMtime
                }
            }
        }
        let login = trail.currentDefaultLogin
        let clients = AccountClients.build(
            cliAccount: login?.accountId, cliSince: login?.startedAt,
            desktop: desktopSessions?.activity ?? [:],
            installLabels: DesktopInstall.labels(for: installs),
            profiles: pinned, profileActivity: profileActivity)
        guard AccountClientsStore.publish(clients) else { return }
        Task { @MainActor in AccountClientsMonitor.shared.update(clients) }
        // A client now active on an account the poller is backing off for a
        // refusal on every lane ends that backoff at once (#482).
        if let oauthPoller { Task { await oauthPoller.activeAccountsChanged() } }
    }

    private func ensureDesktopAccounts(_ accountIds: Set<String>) {
        for id in accountIds {
            let seed = Account.Seed(id: Account.key(forOrg: id), organizationId: id)
            if Account.ensure(seed, in: context).created {
                accountRowsUnannounced = true
                log("accounts: \(id.prefix(4)) first seen as Claude Desktop's account")
            }
        }
    }

    /// Apply `account-reassign.json` if it exists beside this store. Returns
    /// the request's URL when one was applied, so the cycle can record the
    /// outcome once the re-stamp has run. A request that fails validation is
    /// set aside with the reason and never retried.
    ///
    /// The request's whole range is also returned as a correction, not just
    /// the spans rewritten this time. If a cycle dies between the trail edit
    /// (saved at once) and the re-stamp, the retry finds no span left to
    /// rewrite; the range still re-stamps, and `restamp` only moves turns the
    /// corrected trail now gives to the right account.
    private func applyReassignRequest(
        recorder: AccountTrailRecorder
    ) -> (url: URL, corrections: [AccountTrailRecorder.Correction])? {
        let storeConfig = container.configurations.first
        guard storeConfig?.isStoredInMemoryOnly == false,
              let url = AccountReassignRequest.url(storeURL: storeConfig?.url),
              FileManager.default.fileExists(atPath: url.path) else { return nil }
        do {
            let known = Set(try context.fetch(FetchDescriptor<Account>()).map(\.id))
            let requests = try AccountReassignRequest.parse(
                try Data(contentsOf: url), knownAccounts: known)
            for r in requests {
                let made = recorder.reassign(
                    from: r.from, to: r.to, wrongAccount: r.wrongAccount,
                    rightAccount: r.rightAccount,
                    evidence: "reassigned by the maintainer via \(AccountReassignRequest.fileName)")
                log("accounts: reassign \(r.wrongAccount.prefix(8))→\(r.rightAccount.prefix(8)) "
                    + "[\(r.from) … \(r.to)): \(made.count) trail span(s) rewritten")
            }
            return (url, requests.map {
                AccountTrailRecorder.Correction(
                    from: $0.from, to: $0.to,
                    wrongAccount: $0.wrongAccount, rightAccount: $0.rightAccount)
            })
        } catch {
            log("accounts: reassign request rejected (\(error))")
            finishReassignRequest(at: url, outcome: "rejected: \(error)")
            return nil
        }
    }

    /// Move a processed request aside so it runs exactly once, keeping it and
    /// its outcome for inspection.
    private func finishReassignRequest(at url: URL, outcome: String) {
        let stamp = ISO8601DateFormatter().string(from: Date())
        let done = url.deletingPathExtension()
            .appendingPathExtension("done-\(stamp.replacingOccurrences(of: ":", with: "")).json")
        try? FileManager.default.moveItem(at: url, to: done)
        try? outcome.write(to: done.appendingPathExtension("result"), atomically: true, encoding: .utf8)
    }

    // MARK: - Restoring from the raw archive (#526)

    /// The launch's archive check. Returns what to restore, or nil: nothing
    /// short, no archive, or one this build must not read (logged, and the
    /// transcripts alone feed the store, as before the archive existed).
    ///
    /// `rereadsHistory`: this cycle reads every transcript again (a first
    /// launch, a scan-version bump). Their turns are attributed then, and the
    /// archive's recorded accounts are handed over first for the short days,
    /// so a turn read back from a transcript keeps the account the store had
    /// given it (`SamplePersister.useArchivedAccounts`).
    private func checkArchiveRestore(source: ArchiveRestoreSource, persister: SamplePersister,
                                     rereadsHistory: Bool) -> ArchiveRestore.Plan? {
        archiveRestoreCheckDone = true
        let stored = try? fetchMeta(ClaudeCodeMetaKey.archiveRestoreChecked)
        let check: ArchiveRestore.Check
        do {
            check = try ArchiveRestore.check(
                source: source, container: container, context: context,
                checked: ArchiveRestore.decodeChecked(stored))
        } catch {
            logArchiveRestoreRefusal(error)
            return nil
        }
        guard let plan = check.plan else {
            // Dates no longer flagged leave the record.
            let record = ArchiveRestore.encodeChecked(check.checked)
            if (stored ?? "") != record { try? writeMeta(ClaudeCodeMetaKey.archiveRestoreChecked, value: record) }
            if check.archiveDays > 0 {
                log(String(format: "archive restore: the store holds every archived day "
                           + "(%d day(s), %d turn(s) archived); checked in %.0f ms (archive %.0f, store %.0f)",
                           check.archiveDays, check.archiveTurns,
                           check.archiveMilliseconds + check.storeMilliseconds,
                           check.archiveMilliseconds, check.storeMilliseconds))
            }
            return nil
        }
        log(String(format: "archive restore: %d day(s) short of the archive (%d turn(s) archived, "
                   + "%d stored on them; checked in %.0f ms) - restoring them after the transcripts",
                   plan.days.count, plan.archiveTurns, plan.storeTurns,
                   check.archiveMilliseconds + check.storeMilliseconds))
        if rereadsHistory {
            do {
                persister.useArchivedAccounts(try source.recordedAccounts(onDates: Set(plan.days)))
            } catch {
                // The turns are still worth reading; the transcripts' turns
                // just keep what the trail gives them.
                log("archive restore: recorded accounts unreadable (\(error)); restoring without them")
            }
        }
        return plan
    }

    /// Put back the plan's days. A quit stops it between days with what it
    /// inserted saved in batches; the next launch's check finds the rest. An
    /// archive that fails part-way keeps what it gave: every row read was
    /// whole, and the next launch checks again.
    ///
    /// Returns the record of days checked when the pass went through every
    /// day, for the cycle to write once their rollups are rebuilt; nil when
    /// the archive failed part-way.
    private func restoreFromArchive(_ plan: ArchiveRestore.Plan, source: ArchiveRestoreSource,
                                    persister: SamplePersister,
                                    aliases: [String: String]) throws -> [String: Int]? {
        defer {
            persister.endRestore()
            // Account totals are counted incrementally by row id: inserts are
            // folded in, but an upgrade rewrites a row already counted, and a
            // part-way stop leaves no outcome to tell. Count every row again.
            AccountTotalsStore.shared.invalidate()
        }
        do {
            let outcome = try ArchiveRestore.run(
                plan: plan, source: source, persister: persister, aliases: aliases,
                shouldStop: { stopRequested || Task.isCancelled })
            log(String(format: "archive restore: read %d archived turn(s) on %d day(s) in %.1f s: "
                       + "%d restored, %d already stored, %d upgraded (more output than the store's copy)",
                       outcome.read, plan.days.count, outcome.seconds,
                       outcome.inserted, outcome.alreadyStored, outcome.upgraded))
            TelemetryCounters.add("data.archive_restore.run")
            TelemetryCounters.add("data.archive_restore.restored", outcome.inserted)
            // Every day the pass went through now holds each of its archived
            // turns by key, and has each one's buckets marked for this
            // cycle's rebuild. One still flagged by the count once they are
            // built is flagged for something a key diff doesn't change; it
            // isn't read again while the archive's count for it stands.
            var record = plan.stillChecked
            for (date, count) in plan.archiveCounts { record[date] = count }
            return record
        } catch let failure as ArchiveRestore.StoreWriteFailed {
            throw failure.underlying
        } catch is ScanStopped {
            log("archive restore: stopped part-way for a quit; the next launch restores what is still short")
            throw ScanStopped()
        } catch {
            logArchiveRestoreRefusal(error, partWay: true)
            return nil
        }
    }

    private func logArchiveRestoreRefusal(_ error: Error, partWay: Bool = false) {
        if let refusal = error as? ArchiveRestoreError {
            log("archive restore: not reading the archive: \(refusal)")
            TelemetryCounters.add("data.archive_restore.refused.\(refusal.reason)")
        } else {
            log("archive restore: archive unreadable\(partWay ? " part-way; kept what it gave" : "") "
                + "(\(error)); the transcripts feed the store")
            TelemetryCounters.add("data.archive_restore.refused.unreadable")
        }
    }

    private func makePersister() throws -> SamplePersister {
        // Derive the index location from THIS container's own store file,
        // never from the shared app-group path. Asking for the shared one
        // makes every in-memory container — tests, the screenshot harness —
        // read and overwrite the real user's index, which a test caught by
        // failing on duplicate rows. An in-memory store gets no index and
        // simply pays the walk.
        let storeConfig = container.configurations.first
        let indexURL: URL? = (storeConfig?.isStoredInMemoryOnly ?? true)
            ? nil
            : storeConfig?.url.deletingLastPathComponent().appending(
                path: DedupIndex.fileName)
        let persister = try SamplePersister(context: context,
                                            saveBatchSize: configuration.saveBatchSize,
                                            indexURL: indexURL)
        persister.observationLedger = configuration.observationLedger
        return persister
    }

    /// How often the samples are read for the integrity check. Daily: the
    /// damage it looks for is rare (34 stranded hourly rows once; 4 hourly
    /// buckets missing their rows after a quit mid-cycle) and never urgent,
    /// so a day's latency costs nothing, while the read is a pass over the
    /// whole sample table.
    private static let integrityWalkInterval: TimeInterval = 24 * 60 * 60

    /// The integrity check's read of the samples, while it runs off this
    /// actor (#388).
    private var integrityRead: Task<Void, Never>?
    /// What it read, for the next cycle to compare with the rollups.
    private var integrityReadResult: StoredBuckets?
    /// After a read that failed, not before this: a store that can't be read
    /// once a day is not one to read once a cycle.
    private var integrityReadRetryAt: Date?

    /// Read every sample's buckets in the background. A pass over the whole
    /// table, so it runs detached, at utility priority, on its own SQLite
    /// connection (SwiftData pages only if that fails), and hands back plain
    /// values.
    private func startIntegrityRead(pageSize: Int) {
        let container = container
        // Closed days are summed (#405); today's buckets are still being
        // written. The generation first: a price change between the two
        // reads then leaves the costs uncompared, never wrongly compared.
        let totalsBefore = TokenSample.formatDate(Date())
        let generation = SampleCostCache.generation
        let pricing = StoredBuckets.Pricing(
            mode: configuration.costMode, snapshot: SampleCostCache.current(), generation: generation)
        integrityRead = Task.detached(priority: .utility) { [weak self] in
            let started = Date()
            let stored = try? StoredBuckets.read(
                from: container, pageSize: pageSize, totalsBefore: totalsBefore, pricing: pricing)
            // The pass allocates and frees a row at a time; hand the pages back.
            MemoryHygiene.relieve()
            await self?.integrityReadFinished(stored, ms: Date().timeIntervalSince(started) * 1000)
        }
    }

    private func integrityReadFinished(_ stored: StoredBuckets?, ms: Double) {
        integrityRead = nil
        guard let stored else {
            integrityReadRetryAt = Date().addingTimeInterval(60 * 60)
            log(String(format: "integrity: reading the samples failed after %.0f ms — trying again in an hour", ms))
            return
        }
        integrityReadResult = stored
        log(String(format: "integrity: read %d sample(s) in %.0f ms, off the scan", stored.rows, ms))
    }

    /// Tests: wait for an integrity read in flight to hand its result over.
    func awaitIntegrityRead() async {
        await integrityRead?.value
    }

    /// The `SampleCostCache.catalogGeneration` the ledger was last synced
    /// from, in this process. nil until the first sync, which therefore runs
    /// on the first cycle after launch.
    private var ledgerSyncedAtCatalogGeneration: UInt64?
    /// Whether that sync took the price list as stale (`forLedger`).
    private var ledgerSyncedWithStaleList: Bool?
    /// Price changes whose buckets this cycle is rebuilding, logged with
    /// their new cost once the daily rollup has been recomputed.
    private var pendingReprice: [RepriceScope.Line] = []

    /// Keep the dated price ledger (`PriceRecord`) in step with the catalogs
    /// and the curated file, and install it for pricing (#296).
    ///
    /// Runs before anything is recomputed, every cycle, but only does work
    /// when its inputs moved: on the first cycle after launch, and after a
    /// catalog refresh or a curated-file refresh. A sync that finds nothing
    /// new writes nothing.
    ///
    /// A model Pacer sees before any pricing source lists it aggregates at
    /// $0 — there is nothing to multiply by, and $0 is a legal total, so the
    /// rollup never revisits it. That happened at every model launch
    /// (`costRecomputeVersion` "3" was Fable 5 and Mythos 5, "4" was Mythos
    /// Preview). So the set of models with usage but no price is carried
    /// across cycles, and a model that leaves it takes its history with it.
    private func reconcilePriceLedger(persister: SamplePersister) async throws {
        var models = FetchDescriptor<DailyAggregate>()
        // Date and cost for `UnpricedModels.State` (first day, $0 or not),
        // read only for unpriced models' rows.
        models.propertiesToFetch = [\.model, \.date, \.totalCostUSD]
        let rows = try context.fetch(models)
        let used = Set(rows.map(\.model))

        let generation = SampleCostCache.catalogGeneration
        // The price list turning stale (or fresh again) changes what the
        // ledger takes from it (`CuratedPriceHistory.forLedger`) with no new
        // download, so it is an input of its own.
        let now = Date()
        let listStale = SampleCostCache.curated().listIsStale(at: now)
        if ledgerSyncedAtCatalogGeneration != generation || ledgerSyncedWithStaleList != listStale
            || !SampleCostCache.hasLedgerFromStore {
            do {
                if listStale != ledgerSyncedWithStaleList, ledgerSyncedWithStaleList != nil {
                    log(listStale
                        ? "pricing: the price list has not been confirmed for over \(Int(PriceSources.listStaleAfter / 86_400)) days — "
                          + "the catalogs this Mac fetches price what comes after it"
                        : "pricing: the price list is confirmed again")
                }
                let result = try PriceLedgerStore.sync(
                    context: context,
                    catalog: SampleCostCache.current().pricingByModel,
                    curated: SampleCostCache.curated().forLedger(at: now),
                    usedModels: used,
                    now: now)
                await SampleCostCache.installLedger(result.ledger)
                ledgerSyncedAtCatalogGeneration = generation
                ledgerSyncedWithStaleList = listStale
                if result.changed {
                    log("pricing: ledger \(result.ledger.records.count) record(s) — "
                        + "\(result.opened.count) opened, \(result.closed.count) closed, "
                        + "\(result.curatedChanged) curated, \(result.listChanged) price-list change(s)")
                    try rebuildRepricedBuckets(
                        result.ledger.changes(since: result.previous), persister: persister)
                }
            } catch {
                // Keep pricing with what is installed; the next cycle retries.
                log("pricing: ledger sync failed (\(error)) — keeping the current ledger")
            }
        }

        noteModelsOutsidePriceList(used: used, generation: generation)

        guard !used.isEmpty else {
            unpricedToPublish = UnpricedModels.State.empty
            return
        }
        let ledger = SampleCostCache.current().ledger
        let unpriced = used.filter { !ledger.isPriced($0) }
        let previously = UnpricedModels.decode(try fetchMeta(ClaudeCodeMetaKey.unpricedModels))
        unpricedToPublish = UnpricedModels.State(
            unpriced: unpriced, rows: rows.lazy.map { (model: $0.model, date: $0.date, cost: $0.totalCostUSD) })

        // Left the unpriced set => gained a price. Its buckets carry a
        // `none|…` token, so the ledger change above already queued exactly
        // those for a rebuild.
        let nowPriced = previously.subtracting(unpriced)
        if !nowPriced.isEmpty {
            log("pricing: \(nowPriced.sorted().joined(separator: ", ")) gained pricing")
        }
        if unpriced != previously,
           let encoded = try? JSONEncoder().encode(unpriced),
           let json = String(data: encoded, encoding: .utf8) {
            try writeMeta(ClaudeCodeMetaKey.unpricedModels, value: json)
            if !unpriced.subtracting(previously).isEmpty {
                // Newly unpriced only (the persisted set makes this once per
                // model): the silent-$0 class, and a new model id to learn of.
                TelemetryCounters.add("data.unpriced_model", unpriced.subtracting(previously).count)
                for model in unpriced.subtracting(previously) { FormatDrift.noteUnknownModel(model) }
                log("pricing: no price yet for \(unpriced.sorted().joined(separator: ", ")) — cost reads low until there is")
            }
        }
    }

    /// The state last handed to `configuration.onUnpricedModels`; nil until
    /// the first cycle of this coordinator, which always hands it over (a
    /// launch starts with nothing published).
    private var publishedUnpriced: UnpricedModels.State?
    /// What this cycle's reconcile found, handed on after the cycle's save.
    private var unpricedToPublish: UnpricedModels.State?

    /// Hand the state on when it differs from the last one handed on: a
    /// comparison per cycle, and a call only when a model loses or gains its
    /// price (or its cost).
    private func publishUnpriced(_ state: UnpricedModels.State) {
        guard publishedUnpriced != state else { return }
        publishedUnpriced = state
        configuration.onUnpricedModels(state)
    }

    /// The inputs `noteModelsOutsidePriceList` last worked from.
    private var priceListCoverageInputs: (generation: UInt64, used: Set<String>)?

    /// Record which used models the curated history and the price list
    /// together do not price (#469), for the refresh loop: while any is, it
    /// keeps fetching the catalogs directly (`PriceSources`), so a model the
    /// list does not carry (another backend, a launch the job has not seen)
    /// still gets a price. Worked out only when the models or the prices
    /// moved; a handful of `isPriced` lookups when they do.
    private func noteModelsOutsidePriceList(used: Set<String>, generation: UInt64) {
        if let last = priceListCoverageInputs, last.generation == generation, last.used == used { return }
        priceListCoverageInputs = (generation, used)
        let list = SampleCostCache.curated()
        let covering = PriceLedger(records: list.records + list.catalog)
        let outside = used.filter { !covering.isPriced($0) }
        if PriceSources.recordModelsOutsideList(outside) {
            log(outside.isEmpty
                ? "pricing: the price list covers every model in use"
                : "pricing: the price list does not cover \(outside.sorted().joined(separator: ", ")) — "
                  + "the catalogs stay a direct source for them")
        }
    }

    /// Queue for a from-scratch rebuild every bucket a price change reaches
    /// (#217), and log each change as `model, window, old → new`.
    ///
    /// This is what fixes old data: a corrected curated record, a catalog
    /// price change, or a model gaining its first price rebuilds exactly the
    /// buckets that were priced by that model over the affected window —
    /// and nothing else. Past usage is re-priced at the rate in effect when
    /// it was made, never at today's.
    /// Set when this cycle queued buckets for repricing; read (and cleared)
    /// by the cycle's telemetry.
    private var cycleRepriced = false

    private func rebuildRepricedBuckets(_ changes: [PriceChange], persister: SamplePersister) throws {
        guard !changes.isEmpty else { return }
        let scope = try PriceLedgerStore.affectedBuckets(context: context, changes: changes)
        // One line per change that reaches a bucket. A first sync "changes"
        // every key from unpriced to priced and reaches none of them, so
        // those collapse into one count.
        let reaching = scope.lines.filter {
            !$0.daily.isEmpty || $0.hourly > 0 || $0.project > 0 || $0.sessions > 0
        }
        for line in reaching {
            log("pricing: \(line.change) — rebuilding \(line.daily.count) daily, \(line.hourly) hourly, "
                + "\(line.project) project, \(line.sessions) session bucket(s)")
        }
        if reaching.count < changes.count {
            log("pricing: \(changes.count - reaching.count) price change(s) reach no stored bucket")
        }
        guard !scope.isEmpty else { return }
        cycleRepriced = true
        persister.addDirtyPairs(scope.daily)
        persister.addDirtyHourBuckets(scope.hourly)
        persister.addDirtyProjectDates(scope.project)
        persister.addDirtySessionIds(scope.sessions, reason: .reprice)
        pendingReprice = scope.lines.filter { !$0.daily.isEmpty }
    }

    /// The second half of the reprice log: each change's daily cost, before
    /// and after its rebuild. Reads this cycle's uncommitted rollup rows.
    private func logRepriceOutcome() {
        guard !pendingReprice.isEmpty else { return }
        defer { pendingReprice = [] }
        guard let rows = try? context.fetch(FetchDescriptor<DailyAggregate>()) else { return }
        var cost: [DateModelPair: Double] = [:]
        for r in rows { cost[DateModelPair(date: r.date, model: r.model)] = r.totalCostUSD }
        for line in pendingReprice {
            let after = line.daily.reduce(0) { $0 + (cost[$1] ?? 0) }
            log(String(format: "pricing: rebuilt %@: daily cost $%.2f → $%.2f",
                       line.change.key.description, line.costBefore, after))
        }
    }

    /// How long after its last fast-path write a bucket is rebuilt from its
    /// samples, and how often every open bucket is, written to or not. The
    /// ten-minute pass these replaced checked every open bucket together
    /// (#151). Fifteen minutes from the last write, not five from the first
    /// (#653): see `LiveBucketVerifier`.
    nonisolated static let liveWriteDelay: TimeInterval = 15 * 60
    nonisolated static let liveSweepAge: TimeInterval = 30 * 60
    /// Rebuilds per cycle, per kind. A day-long bucket re-reads a whole day's
    /// samples (hundreds of ms for a busy project); an hour bucket, an hour's.
    nonisolated static let liveDayLimit = 3
    nonisolated static let liveHourLimit = 6

    /// See `LiveBucketVerifier`.
    private var liveDaily = LiveBucketVerifier<DateModelPair>(
        limit: ScanCoordinator.liveDayLimit, writeDelay: ScanCoordinator.liveWriteDelay,
        sweepAge: ScanCoordinator.liveSweepAge) { "\($0.date)|\($0.model)" }
    private var liveProject = LiveBucketVerifier<ProjectDatePair>(
        limit: ScanCoordinator.liveDayLimit, writeDelay: ScanCoordinator.liveWriteDelay,
        sweepAge: ScanCoordinator.liveSweepAge) { "\($0.date)|\($0.projectPath)" }
    private var liveHourly = LiveBucketVerifier<DateHourModelTriple>(
        limit: ScanCoordinator.liveHourLimit, writeDelay: ScanCoordinator.liveWriteDelay,
        sweepAge: ScanCoordinator.liveSweepAge) { "\($0.date)|\($0.hour)|\($0.model)" }
    /// The hour the queued closes run up to, written to the watermark once
    /// every one of them has been rebuilt. nil when none are queued.
    private var liveSettlePending: Date?
    /// When the sweep next reads which buckets are open. Once a minute is
    /// plenty for a sweep measured in half-hours.
    private var liveOpenReadAt: Date = .distantPast

    /// The clock the live verification runs on. Tests move it.
    var liveClock: () -> Date = { Date() }
    /// Whether this cycle's check marked anything, for `logIfInteresting`.
    private var liveVerifiedThisCycle = false
    /// The buckets this cycle's check picked that nothing else wrote: their
    /// rebuilds are compared with the rows they replace (#653).
    private var liveVerifyOnly: (daily: Set<DateModelPair>, project: Set<ProjectDatePair>,
                                 hourly: Set<DateHourModelTriple>) = ([], [], [])

    /// Drop every `SessionRollupCache` entry if prices changed since the
    /// last check (see `SessionRollupCache.forgetAllIfPricingChanged`).
    /// Called right before each session recompute, so the recompute's own
    /// `SampleCostCache.current()` read is as close to it as it can be.
    private func forgetSessionRollupsIfPricingChanged() {
        // Display mode never prices anything, so a price change can't make a
        // cached session total stale.
        guard configuration.costMode != .display else { return }
        if sessionRollupCache.forgetAllIfPricingChanged(generation: SampleCostCache.generation) {
            log("pricing: prices changed — session rollups take the full path on next touch")
        }
    }

    /// Mark for a from-scratch rebuild the buckets `LiveBucketVerifier` says
    /// are due, once this cycle's own marks are in.
    ///
    /// Marking them polluted as well as dirty (`addDirty*`) is the point: the
    /// recomputers' incremental path must not touch them, which forces the
    /// rebuild from samples.
    ///
    /// Sessions are not in here: their cached totals expire on their own —
    /// see `SessionRollupCache.maxAge`.
    func verifyLiveBuckets(persister: SamplePersister, now: Date) throws {
        // A cycle that died after its check must not hand its picks to this one.
        liveVerifyOnly = ([], [], [])
        liveDaily.note(written: persister.dirtyPairs,
                       rebuilt: persister.pollutedDailyPairs, now: now)
        liveProject.note(written: persister.dirtyProjectDates,
                         rebuilt: persister.pollutedProjectPairs, now: now)
        liveHourly.note(written: persister.dirtyHourBuckets,
                        rebuilt: persister.pollutedHourBuckets, now: now)

        try enqueueClosedBuckets(now: now)

        var open: (daily: Set<DateModelPair>, project: Set<ProjectDatePair>,
                   hourly: Set<DateHourModelTriple>)?
        if now >= liveOpenReadAt {
            open = try openBuckets(now: now)
            liveOpenReadAt = now.addingTimeInterval(60)
        }

        let pairs = liveDaily.pick(open: open?.daily, now: now)
        let projects = liveProject.pick(open: open?.project, now: now)
        let triples = liveHourly.pick(open: open?.hourly, now: now)
        if !pairs.isEmpty || !projects.isEmpty || !triples.isEmpty {
            // So `dailyR` / `hourR` / `projR` on this cycle's line can be read
            // against what was rebuilt from samples on purpose.
            let queued = liveDaily.closed.count + liveProject.closed.count + liveHourly.closed.count
            log("verify: rebuilding daily \(pairs.count) project \(projects.count) hourly \(triples.count)"
                + (queued > 0 ? " · \(queued) closed still queued" : ""))
            liveVerifiedThisCycle = true
            // Those nothing else wrote this cycle: a rebuild that changes one
            // of them is drift the incremental path left, counted by the
            // recomputers and logged after them (#653).
            liveVerifyOnly = (pairs.subtracting(persister.dirtyPairs),
                              projects.subtracting(persister.dirtyProjectDates),
                              triples.subtracting(persister.dirtyHourBuckets))
            persister.addDirtyPairs(pairs)
            persister.addDirtyProjectDates(projects)
            persister.addDirtyHourBuckets(triples)
        }

        if let settled = liveSettlePending,
           liveDaily.closed.isEmpty, liveProject.closed.isEmpty, liveHourly.closed.isEmpty {
            try writeMeta(ClaudeCodeMetaKey.liveBucketsSettledThrough,
                          value: String(settled.timeIntervalSince1970))
            liveSettlePending = nil
        }
    }

    /// What the live verifier's rebuilds of otherwise untouched buckets found:
    /// how many of the rows they replaced were wrong (#653). Drift is what the
    /// timing in `LiveBucketVerifier` is a bet against, so every check says
    /// how it came out.
    private func logLiveDrift(daily: (found: Int, checked: Int), project: (found: Int, checked: Int),
                              hourly: (found: Int, checked: Int)) {
        guard daily.checked + project.checked + hourly.checked > 0 else { return }
        log("verify: drift daily \(daily.found)/\(daily.checked) project \(project.found)/\(project.checked)"
            + " hourly \(hourly.found)/\(hourly.checked)")
    }

    /// Queue every hour and day bucket that closed since the watermark.
    ///
    /// The watermark is the start of the hour up to which every closed bucket
    /// has been rebuilt after its close. It is persisted, so a close that
    /// happened while Pacer was not running is caught up on the next launch,
    /// and it moves only once everything queued from it is done, so quitting
    /// mid-way loses nothing: the next launch queues the same closes again.
    private func enqueueClosedBuckets(now: Date) throws {
        guard liveSettlePending == nil else { return }
        let calendar = Calendar.current
        guard let hourStart = calendar.dateInterval(of: .hour, for: now)?.start else { return }
        guard let raw = try fetchMeta(ClaudeCodeMetaKey.liveBucketsSettledThrough),
              let seconds = TimeInterval(raw) else {
            // First run: start from here. Rebuilding all of history is not
            // this check's job (`make verify-data` and the integrity walk
            // cover it), and cold start is the most expensive cycle already.
            try writeMeta(ClaudeCodeMetaKey.liveBucketsSettledThrough,
                          value: String(hourStart.timeIntervalSince1970))
            return
        }
        let settled = Date(timeIntervalSince1970: seconds)
        guard settled < hourStart else { return }

        let tz = calendar.timeZone
        let fromDate = TokenSample.formatDate(settled, timeZone: tz)
        let fromHour = calendar.component(.hour, from: settled)
        let toDate = TokenSample.formatDate(hourStart, timeZone: tz)
        let toHour = calendar.component(.hour, from: hourStart)
        // (date, hour) in [settled, hourStart): the hours that closed. Local
        // date strings and hours compare in time order.
        func closedHour(_ date: String, _ hour: Int) -> Bool {
            (date, hour) >= (fromDate, fromHour) && (date, hour) < (toDate, toHour)
        }

        var hours = FetchDescriptor<HourlyAggregate>(predicate: #Predicate<HourlyAggregate> {
            $0.date >= fromDate && $0.date <= toDate })
        hours.propertiesToFetch = [\.date, \.hour, \.model]
        let triples = try context.fetch(hours)
            .filter { closedHour($0.date, $0.hour) }
            .map { DateHourModelTriple(date: $0.date, hour: $0.hour, model: $0.model) }

        // A day closed in the range if it began at or after the watermark's
        // day and is not today.
        var days = FetchDescriptor<DailyAggregate>(predicate: #Predicate<DailyAggregate> {
            $0.date >= fromDate && $0.date < toDate })
        days.propertiesToFetch = [\.date, \.model]
        let pairs = try context.fetch(days).map { DateModelPair(date: $0.date, model: $0.model) }
        var projects = FetchDescriptor<ProjectDailyAggregate>(
            predicate: #Predicate<ProjectDailyAggregate> { $0.date >= fromDate && $0.date < toDate })
        projects.propertiesToFetch = [\.date, \.projectPath]
        let projectPairs = try context.fetch(projects)
            .map { ProjectDatePair(projectPath: $0.projectPath, date: $0.date) }

        liveHourly.enqueueClosed(Set(triples))
        liveDaily.enqueueClosed(Set(pairs))
        liveProject.enqueueClosed(Set(projectPairs))
        liveSettlePending = hourStart
        if pairs.count + projectPairs.count + triples.count > 0 {
            log("verify: \(triples.count) hour and \(pairs.count + projectPairs.count) day bucket(s) closed since \(fromDate) \(fromHour):00")
        }
    }

    /// Today's day-long buckets and the current hour's, for the sweep.
    private func openBuckets(now: Date) throws
        -> (daily: Set<DateModelPair>, project: Set<ProjectDatePair>, hourly: Set<DateHourModelTriple>) {
        let calendar = Calendar.current
        let date = TokenSample.formatDate(now, timeZone: calendar.timeZone)
        let hour = calendar.component(.hour, from: now)

        var models = FetchDescriptor<DailyAggregate>(
            predicate: #Predicate<DailyAggregate> { $0.date == date })
        models.propertiesToFetch = [\.model]
        let modelNames = try context.fetch(models).map(\.model)

        var hourRows = FetchDescriptor<HourlyAggregate>(
            predicate: #Predicate<HourlyAggregate> { $0.date == date && $0.hour == hour })
        hourRows.propertiesToFetch = [\.model]

        var paths = FetchDescriptor<ProjectDailyAggregate>(
            predicate: #Predicate<ProjectDailyAggregate> { $0.date == date })
        paths.propertiesToFetch = [\.projectPath]

        return (Set(modelNames.map { DateModelPair(date: date, model: $0) }),
                Set(try context.fetch(paths).map { ProjectDatePair(projectPath: $0.projectPath, date: date) }),
                Set(try context.fetch(hourRows).map { DateHourModelTriple(date: date, hour: hour, model: $0.model) }))
    }

    private func integrityWalkIsDue() throws -> Bool {
        guard let raw = try fetchMeta(ClaudeCodeMetaKey.lastIntegrityWalkAt),
              let at = TimeInterval(raw) else { return true }   // never run
        return Date().timeIntervalSince1970 - at >= Self.integrityWalkInterval
    }

    /// Run a full scan through the injected bulk importer, shaped as a
    /// `JSONLScanner.ScanResult` so everything downstream — the sink, the
    /// persister, cursor saving, the phase log — behaves identically to the
    /// line parser's path.
    ///
    /// Cursors are seeded from the size/mtime the importer observed, so the
    /// next incremental cycle resumes at the end of what was imported rather
    /// than re-reading it. A file that grew in between is harmless: its mtime
    /// won't match the saved cursor, so the next scan re-opens it and reads
    /// the tail.
    private func bulkScan(
        importer: BulkTranscriptImporter,
        roots: [ClaudePathResolver.ResolvedRoot],
        aliases: [String: String],
        sink: InsertSink
    ) throws -> JSONLScanner.ScanResult {
        var imported = try importer.importAll(roots: roots, aliases: aliases)
        let entryCount = imported.entries.count
        // Handed over whole: copied entry by entry, the sink held a second
        // array of every turn in history next to the importer's (#337).
        sink.adopt(&imported.entries)
        log(String(format: "bulk import: %d entries from %d files in %.1fs",
                   entryCount, imported.fileMarks.count, imported.seconds))
        return JSONLScanner.ScanResult(
            progress: JSONLScanner.ScanProgress(
                filesScanned: imported.fileMarks.count,
                filesSkipped: 0,
                entriesParsed: entryCount,
                entriesAccepted: entryCount,
                // The importer deduplicates in SQL, so whatever it dropped is
                // already gone before we see it — reporting a number here
                // would be inventing one.
                duplicatesDropped: 0),
            updatedCursors: imported.fileMarks.mapValues {
                JSONLScanner.CursorState(byteOffset: $0.size, lastSeenMtime: $0.mtime)
            },
            // Whatever transcript metadata the importer read itself (#275;
            // `ArchiveImporter` defers its own to a pass after the cycle).
            metadata: imported.metadata)
    }

    /// Return the cached cursor map, loading from disk on first call.
    /// Subsequent cycles reuse the cache — `saveCursors` mutates it
    /// in lock-step with the disk writes so the two never drift.
    private func loadCursorsCached() throws -> [String: JSONLScanner.CursorState] {
        if let cached = cursorsCache { return cached }
        let descriptor = FetchDescriptor<JSONLFileCursor>()
        let rows = try context.fetch(descriptor)
        var out: [String: JSONLScanner.CursorState] = [:]
        out.reserveCapacity(rows.count)
        for row in rows {
            out[row.path] = JSONLScanner.CursorState(
                byteOffset: row.byteOffset,
                lastSeenMtime: row.lastSeenMtime
            )
        }
        cursorsCache = out
        return out
    }

    /// Cursor updates above which one full-table fetch beats a per-path
    /// lookup each. An incremental cycle updates 1-3 cursors and the indexed
    /// per-path fetch is ideal there; a full scan updates every file, and on a
    /// real 1,701-file store that was **33.7 s of a 70 s scan** — 1,701
    /// round-trips to avoid reading a table with 1,701 rows in it.
    private static let bulkCursorSaveThreshold = 32

    /// Persist cursor updates to disk and mirror them into the cache.
    ///
    /// Two strategies, because the two call shapes are genuinely different:
    /// a handful of changed files (incremental — indexed lookup per path,
    /// pulls almost nothing) versus all of them (full scan — one fetch, then
    /// dictionary hits).
    private func saveCursors(_ updates: [String: JSONLScanner.CursorState]) throws {
        guard !updates.isEmpty else { return }
        var existingByPath: [String: JSONLFileCursor]?
        if updates.count >= Self.bulkCursorSaveThreshold {
            var byPath: [String: JSONLFileCursor] = [:]
            for row in try context.fetch(FetchDescriptor<JSONLFileCursor>()) {
                byPath[row.path] = row
            }
            existingByPath = byPath
        }
        for (path, state) in updates {
            let pathLocal = path
            let existing: JSONLFileCursor?
            if let existingByPath {
                existing = existingByPath[pathLocal]
            } else {
                let descriptor = FetchDescriptor<JSONLFileCursor>(
                    predicate: #Predicate<JSONLFileCursor> { $0.path == pathLocal }
                )
                existing = try context.fetch(descriptor).first
            }
            if let existing {
                existing.byteOffset = state.byteOffset
                existing.lastSeenMtime = state.lastSeenMtime
            } else {
                context.insert(JSONLFileCursor(
                    path: pathLocal,
                    byteOffset: state.byteOffset,
                    lastSeenMtime: state.lastSeenMtime
                ))
            }
            // Mirror into cache so the next cycle's `loadCursorsCached`
            // sees the same state. If we ever skip this update path
            // (early-return etc.), the cache would drift — keep the
            // mirror in lockstep with the disk write.
            cursorsCache?[pathLocal] = state
        }
    }

    /// Walk every `JSONLFileCursor` row, delete the ones whose path no
    /// longer exists on disk. Called once on startup from
    /// `runForever`. Returns the count deleted so the log line can
    /// report it. ~1 ms per stat × ~1000 cursors = ~300 ms one-shot
    /// startup cost; cleanup is permanent until new stale paths
    /// accumulate. Mirrors deletions into the in-memory cache if it's
    /// populated (it won't be on the very first startup call, but the
    /// guard is cheap and protects against future call-order
    /// reshuffling).
    private func pruneStaleCursors() throws -> Int {
        let descriptor = FetchDescriptor<JSONLFileCursor>()
        let rows = try context.fetch(descriptor)
        let fm = FileManager.default
        var deletedPaths: [String] = []
        for row in rows where !fm.fileExists(atPath: row.path) {
            deletedPaths.append(row.path)
            context.delete(row)
        }
        if cursorsCache != nil {
            for path in deletedPaths {
                cursorsCache?[path] = nil
            }
        }
        // Commit the prune so the table stays small even if the
        // startup scan errors out before its own save.
        if context.hasChanges {
            try context.save()
        }
        return deletedPaths.count
    }

    private func deleteAllCursors() throws {
        let descriptor = FetchDescriptor<JSONLFileCursor>()
        let rows = try context.fetch(descriptor)
        for row in rows {
            context.delete(row)
        }
        // Wipe the cache so the next cycle starts from an empty
        // cursor state (which then re-populates from disk —
        // empty until new scans write rows).
        cursorsCache = [:]
    }

    private func loadAliases() throws -> [String: String] {
        let descriptor = FetchDescriptor<ProjectPathAlias>()
        let rows = try context.fetch(descriptor)
        var out: [String: String] = [:]
        out.reserveCapacity(rows.count)
        for row in rows {
            out[row.sourcePath] = row.canonicalPath
        }
        return out
    }

    /// Distinct project paths Pacer has seen so far. Sourced from
    /// the `ProjectDailyAggregate` rollup (smaller than walking
    /// `TokenSample`) and used as the candidate set for
    /// auto-aliasing. Filters out the synthetic "(unknown)" bucket
    /// so we don't try to walk a non-path.
    private func fetchDistinctProjectPaths() throws -> [String] {
        var descriptor = FetchDescriptor<ProjectDailyAggregate>()
        descriptor.propertiesToFetch = [\.projectPath]
        let rows = try context.fetch(descriptor)
        var set: Set<String> = []
        set.reserveCapacity(rows.count)
        for row in rows where row.projectPath != ProjectDailyAggregate.unknownProjectPath {
            set.insert(row.projectPath)
        }
        return Array(set)
    }

    /// Give the turns of every project separated since the last pass back to
    /// it (`ProjectPathAliasManager.remove`). The notes that asked are for the
    /// caller to delete, in the save that commits the rebuilt days and
    /// sessions: the turns are saved as they move, and until then the notes are
    /// all that tells the next launch to finish.
    private func separateDeletedAliases(
        aliases: [String: String], persister: SamplePersister
    ) throws -> (moved: Int, notes: [ClaudeCodeMeta]) {
        let prefix = ClaudeCodeMetaKey.separatedProjectPrefix
        func source(_ note: ClaudeCodeMeta) -> String {
            String(note.key.dropFirst(prefix.count).prefix { $0 != "\n" })
        }
        let notes = try context.fetch(FetchDescriptor<ClaudeCodeMeta>(
            predicate: #Predicate<ClaudeCodeMeta> { $0.key.starts(with: prefix) }))
            // Still merged: the alias came back, or this cycle read the aliases
            // just before it was deleted. The next pass decides.
            .filter { aliases[source($0)] != $0.value }
        // An alias changed more than once has a note for each project its turns
        // may be in: one of them a round, beside those of the other aliases.
        var (moved, removed, left) = (0, [String: String](), notes)
        while !left.isEmpty {
            for note in left { removed[source(note)] = note.value }
            left.removeAll { removed[source($0)] == $0.value }
            moved += try persister.separateSamples(removed: removed, aliases: aliases)
        }
        return (moved, notes)
    }

    /// Re-key path-keyed *user* rows (ProjectMeta color seeds, ProjectBudget
    /// caps) through the canonicalizer after an alias change. Unlike
    /// aggregates, these aren't rebuilt from samples, so a merge would
    /// leave them stranded at the pre-merge path. Where the canonical path
    /// already has a row, that one wins. The source's color seed is then
    /// deleted, to be made again if it is ever needed; its budget is the
    /// user's, so it stays where it was: it alerts on nothing while no turn is
    /// under that path, and is there again when the two are separated. One that
    /// did move goes back then.
    private func reattributeUserRows(aliases: [String: String]) throws {
        // Delete-old + insert-new rather than mutating the projectPath in
        // place: SwiftData doesn't reliably persist an in-place change to a
        // `@Attribute(.unique)` key.
        let metas = try context.fetch(FetchDescriptor<ProjectMeta>())
        var metaPaths = Set(metas.map(\.projectPath))
        for row in metas {
            let canon = ProjectPathCanonicalizer.canonicalize(row.projectPath, aliases: aliases)
            guard canon != row.projectPath else { continue }
            if !metaPaths.contains(canon) {
                context.insert(ProjectMeta(
                    projectPath: canon,
                    colorSeed: row.colorSeed,
                    colorHex: row.colorHex,
                    updatedAt: row.updatedAt
                ))
                metaPaths.insert(canon)
            }
            context.delete(row)
            metaPaths.remove(row.projectPath)
        }

        let budgets = try context.fetch(FetchDescriptor<ProjectBudget>())
        var budgetPaths = Set(budgets.map(\.projectPath))
        for row in budgets {
            let homeKey = ClaudeCodeMetaKey.budgetHomePrefix + row.projectPath
            let home = try fetchMeta(homeKey) ?? row.projectPath
            let canon = ProjectPathCanonicalizer.canonicalize(home, aliases: aliases)
            guard canon != row.projectPath else { continue }
            guard budgetPaths.insert(canon).inserted else { continue }
            try writeMeta(ClaudeCodeMetaKey.budgetHomePrefix + canon, value: home)
            try writeMeta(homeKey, value: row.projectPath)
            context.insert(ProjectBudget(
                projectPath: canon,
                dailyLimitUSD: row.dailyLimitUSD,
                weeklyLimitUSD: row.weeklyLimitUSD,
                enabled: row.enabled,
                updatedAt: row.updatedAt
            ))
            context.delete(row)
            budgetPaths.remove(row.projectPath)
        }
    }

    /// Record a stable `ProjectMeta.colorSeed` — the git remote's address
    /// when the project has one, else its canonical path — for every project
    /// that lacks one. Frozen once so the derived donut/legend color
    /// survives folder renames, remote changes, and rank reshuffles.
    /// Idempotent; returns true if it created or updated any row. `paths`
    /// is the current canonical project set (committed rollups ∪ this
    /// cycle's freshly-seen paths — the latter aren't in the queryable
    /// aggregate table yet on a first scan).
    private func assignProjectColorSeeds(paths: [String]) throws -> Bool {
        guard !paths.isEmpty else { return false }
        let metas = try context.fetch(FetchDescriptor<ProjectMeta>())
        var metaByPath = Dictionary(metas.map { ($0.projectPath, $0) }, uniquingKeysWith: { a, _ in a })
        let probes = try context.fetch(FetchDescriptor<ProjectPathProbe>())
        var originByPath: [String: String] = [:]
        for p in probes {
            if let origin = p.originURL, !origin.isEmpty { originByPath[p.path] = origin }
        }
        var changed = false
        for path in paths {
            let seed = originByPath[path] ?? path
            if let existing = metaByPath[path] {
                if existing.colorSeed == nil {
                    existing.colorSeed = seed
                    changed = true
                }
            } else {
                let meta = ProjectMeta(projectPath: path, colorSeed: seed)
                context.insert(meta)
                metaByPath[path] = meta
                changed = true
            }
        }
        return changed
    }

    /// Deterministic fingerprint of an alias dictionary. Stable across
    /// process restarts; changes whenever any key/value differs. Used
    /// to detect "user changed an alias" between scans without
    /// requiring the UI to flip a meta flag.
    nonisolated static func fingerprint(aliases: [String: String]) -> String {
        if aliases.isEmpty { return "empty" }
        // Sort the pairs so insertion order doesn't matter.
        let sorted = aliases.sorted { $0.key < $1.key }
        let joined = sorted.map { "\($0.key)\u{001F}\($0.value)" }.joined(separator: "\u{001E}")
        // Simple stable hash. Cryptographic strength not required — we
        // only care that two equal alias maps produce equal strings
        // and unequal ones don't. `String.hashValue` would do but
        // Swift's hash is randomized per-process; this stays stable
        // across restarts.
        return Self.fnv1aHex(joined)
    }

    /// FNV-1a 64-bit hash of the joined string, rendered as hex. Tiny,
    /// stable across processes, no external dependency.
    nonisolated private static func fnv1aHex(_ s: String) -> String {
        String(StableHash.fnv1a64(s), radix: 16)
    }

    private func fetchMeta(_ key: String) throws -> String? {
        let descriptor = FetchDescriptor<ClaudeCodeMeta>(
            predicate: #Predicate<ClaudeCodeMeta> { $0.key == key }
        )
        return try context.fetch(descriptor).first?.value
    }

    private func writeMeta(_ key: String, value: String) throws {
        let descriptor = FetchDescriptor<ClaudeCodeMeta>(
            predicate: #Predicate<ClaudeCodeMeta> { $0.key == key }
        )
        if let existing = try context.fetch(descriptor).first {
            existing.value = value
        } else {
            context.insert(ClaudeCodeMeta(key: key, value: value))
        }
    }

    private func log(_ message: String) {
        Log.write("ScanCoordinator", message)
    }

    /// Emit a log line for "interesting" scans only:
    /// - any scan with dups > 0 (potential cross-file dedup activity)
    /// - any scan slower than 1 second (unusual; pre-cursor scans were ~10s)
    /// - any scan that rebuilt buckets on purpose (`verify:`), so what each
    ///   check costs is on the line after it
    /// - the first scan after each `routineLogInterval` window (so the
    ///   log shows the daemon is alive without spamming)
    /// Routine fast scans with no dups stay silent.
    private func logIfInteresting(_ report: ScanReport) {
        let now = Date()
        let isSlow = report.durationSeconds > 1.0
        let hasDups = report.persisterStats.skippedAsDuplicate > 0
        let hasInserts = report.persisterStats.inserted > 0
        let throttleExpired: Bool = {
            guard let last = lastRoutineLogAt else { return true }
            return now.timeIntervalSince(last) >= Self.routineLogInterval
        }()

        cyclesSinceRoutineLog += 1
        let verified = liveVerifiedThisCycle
        liveVerifiedThisCycle = false
        if isSlow || hasDups || verified {
            log("scan: \(formatReport(report))\(cycleRateSuffix(now: now))")
            lastRoutineLogAt = now
            cyclesSinceRoutineLog = 0
        } else if hasInserts && throttleExpired {
            log("scan: \(formatReport(report))\(cycleRateSuffix(now: now))")
            lastRoutineLogAt = now
            cyclesSinceRoutineLog = 0
        }
    }

    /// `  (N cycles in Ms, ~R/s)` — how many cycles the throttle swallowed
    /// since the last line, and how fast they were arriving.
    ///
    /// Without this the log shows a handful of lines a minute and a cycle
    /// cost of a couple hundred milliseconds, which reads as ~1% CPU. The
    /// truth under continuous transcript writes is ~2 cycles a second, and
    /// the same numbers then mean half a core. The rate is the part that
    /// turns a cost into a problem, and it was the part not being recorded.
    private func cycleRateSuffix(now: Date) -> String {
        guard cyclesSinceRoutineLog > 1, let last = lastRoutineLogAt else { return "" }
        let elapsed = now.timeIntervalSince(last)
        guard elapsed > 0 else { return "" }
        let rate = Double(cyclesSinceRoutineLog) / elapsed
        return String(format: "  (%d cycles in %.0fs, %.1f/s)",
                      cyclesSinceRoutineLog, elapsed, rate)
    }

    /// Compact one-line summary for the daemon log. Caller adds the
    /// "scan: " or "startup: " prefix; we don't include the kind here
    /// twice (duplication was a cosmetic bug in earlier versions).
    ///
    /// Format:
    ///   `<kind> files=N skipped=N parsed=N inserted=N dups=N
    ///    aggs=N hourAggs=N projAggs=N sess=N ms=N lag=N
    ///    [autoA=N prep=N mig=N scan=N flush=N curs=N
    ///     dailyR=N hourR=N projR=N sessR=N probe=N save=N notif=N]`
    ///
    /// `lag=` only on a cycle that inserted a turn (`lagToken`).
    ///
    /// The bracketed phase tail is what makes "the 1500ms cycle"
    /// debuggable post-hoc — without it the log only tells you the
    /// total. Phases are in execution order so reading left-to-right
    /// follows the cycle.
    func formatReport(_ r: ScanReport) -> String {
        let kind = r.wasFullScan ? "full" : "incremental"
        // `fast=N/M` is fast-path-applied / recomputed for the daily rollup;
        // `sMiss=p/e/u` says why sessions missed: polluted / expired / uncached.
        // `hFast=`, `pFast=` and `sFast=` are the same ratio for the hourly,
        // project and session rollups. Each has its own pollution sources
        // (the session one alone depends on `SessionRollupCache` being warm),
        // so the daily ratio stopped being a proxy for the rest (#146).
        // `fast=` keeps its name and position so existing log greps still parse.
        let dailyFast = r.recomputeStats.fastPathApplied
        let dailyPairs = r.recomputeStats.pairsRecomputed
        let h = r.hourlyRecomputeStats, pj = r.projectRecomputeStats, ss = r.sessionRecomputeStats
        let otherFast = "hFast=\(h.fastPathApplied)/\(h.bucketsRecomputed) pFast=\(pj.fastPathApplied)/\(pj.pairsRecomputed) sFast=\(ss.fastPathApplied)/\(ss.sessionsRecomputed) sMiss=\(ss.missPolluted)/\(ss.missExpired)/\(ss.missUncached)"
            + Self.pollutionToken(r.persisterStats.sessionPollution)
        let base = "\(kind) files=\(r.scanProgress.filesScanned) skipped=\(r.scanProgress.filesSkipped) parsed=\(r.scanProgress.entriesParsed) inserted=\(r.persisterStats.inserted) dups=\(r.persisterStats.skippedAsDuplicate) upg=\(r.persisterStats.upgradedFromPartial) aggs=\(r.recomputeStats.aggregatesUpserted) hourAggs=\(r.hourlyRecomputeStats.aggregatesUpserted) projAggs=\(r.projectRecomputeStats.aggregatesUpserted) sess=\(r.sessionRecomputeStats.sessionsUpserted) fast=\(dailyFast)/\(dailyPairs) \(otherFast) ms=\(Int(r.durationSeconds * 1000))\(Self.lagToken(r.ingestLagSeconds))"
            // A dedup map found behind the store (`SamplePersister.applyIfAhead`).
            + (r.persisterStats.keptStoredOverBehindMap > 0
                ? " keptStored=\(r.persisterStats.keptStoredOverBehindMap)" : "")
        let p = r.phaseTimings
        let phases = "[autoA=\(Self.fmtMs(p.autoAliasMs)) prep=\(Self.fmtMs(p.metaPrepMs)) mig=\(Self.fmtMs(p.migrationMs)) consume=\(Self.fmtMs(p.consumeChangedPathsMs)) scan=\(Self.fmtMs(p.scanMs)) flush=\(Self.fmtMs(p.flushMs)) curs=\(Self.fmtMs(p.saveCursorsMs)) dailyR=\(Self.fmtMs(p.dailyRecomputeMs)) hourR=\(Self.fmtMs(p.hourlyRecomputeMs)) projR=\(Self.fmtMs(p.projectRecomputeMs)) sessR=\(Self.fmtMs(p.sessionRecomputeMs)) probe=\(Self.fmtMs(p.probeMs)) save=\(Self.fmtMs(p.saveMs)) notif=\(Self.fmtMs(p.notifMs))\(p.archiveRestoreMs > 0 ? " restore=\(Self.fmtMs(p.archiveRestoreMs))" : "")]"
        return "\(base) \(phases)"
    }

    /// ` lag=N` — whole seconds from the newest turn the cycle inserted to its
    /// commit (#608): how far the store ran behind the transcripts, which is
    /// how far behind the live meter was. Empty when the cycle inserted
    /// nothing. After `ms=`, so the `ms=` greps still read the cycle's time.
    nonisolated static func lagToken(_ seconds: Double?) -> String {
        guard let seconds, seconds.isFinite else { return "" }
        return " lag=\(Int(max(0, seconds).rounded()))"
    }

    /// ` sPol=upgrade:2,cap:1` — why sessions were marked polluted this cycle,
    /// the reason `sMiss=`'s first number is what it is. Empty when nothing
    /// was, so a quiet cycle's line is unchanged. Sorted for stable greps.
    nonisolated static func pollutionToken(_ counts: [String: Int]) -> String {
        guard !counts.isEmpty else { return "" }
        return " sPol=" + counts.keys.sorted().map { "\($0):\(counts[$0]!)" }.joined(separator: ",")
    }

    /// Round to int milliseconds for the log line — every phase emits
    /// hundreds of values per minute on an active machine, sub-ms
    /// precision adds noise without signal. Tests can still read the
    /// raw `Double` off `PhaseTimings`.
    private static func fmtMs(_ ms: Double) -> String {
        String(Int(ms.rounded()))
    }
}

/// Bridges scanner emit (off-actor, sync) into MainActor-isolated
/// SwiftData inserts. The scanner runs on its own actor and used to
/// `await sink.consume(entry)` per parsed line — which under MainActor
/// pressure was ~100 ms of suspend/resume PER ENTRY. We now collect
/// all parsed entries into a Sendable array (lock-protected) during
/// the scan, then `flush()` them all on MainActor in one shot. That
/// turns N MainActor hops into 1, regardless of cycle entry count.
///
/// `@unchecked Sendable` because the lock is what makes this safe to
/// cross queues; Swift can't see through the lock to verify.
private final class InsertSink: @unchecked Sendable {
    private let persister: SamplePersister
    private let lock = NSLock()
    /// Entries collected by `consume` during scan, drained by `flush`.
    /// `nonisolated(unsafe)` because the lock is the synchronization
    /// primitive — nothing else may touch this field.
    private var collected: [ParsedUsageEntry] = []
    private var firstError: Error?

    init(persister: SamplePersister) {
        self.persister = persister
    }

    /// Called by the scanner actor on each parsed line. Sync — no
    /// MainActor hop. Just appends to the collected list.
    func consume(_ entry: ParsedUsageEntry) {
        lock.lock()
        collected.append(entry)
        lock.unlock()
    }

    /// Take a whole batch — the bulk importer's, every turn in history —
    /// without copying it; `entries` is left empty.
    func adopt(_ entries: inout [ParsedUsageEntry]) {
        lock.lock()
        if collected.isEmpty {
            swap(&collected, &entries)
        } else {
            collected.append(contentsOf: entries)
            entries = []
        }
        lock.unlock()
    }

    /// MainActor pass that inserts every collected entry into the
    /// persister and surfaces the first error. Called by ScanCoordinator
    /// once after `scanner.scan` returns. One MainActor pass instead of
    /// one-hop-per-entry is the entire point of this design.
    ///
    /// Each entry is released once it is in (#337): after a bulk import that
    /// is hundreds of MB of parsed turns, and holding them all to the end
    /// kept them resident while the inserts allocated alongside them.
    /// Reversed first so `popLast` still inserts in arrival order.
    @ScanActor
    func flush() throws {
        lock.lock()
        var toInsert: [ParsedUsageEntry] = []
        swap(&toInsert, &collected)
        lock.unlock()
        toInsert.reverse()
        while let entry = toInsert.popLast() {
            do {
                if try persister.insert(entry), newestInserted.map({ entry.timestamp > $0 }) ?? true {
                    newestInserted = entry.timestamp
                }
            } catch {
                firstError = error
                break
            }
        }
        if let firstError { throw firstError }
    }

    /// The newest turn this sink inserted, by its transcript timestamp: what
    /// the scan line's `lag=` is measured from (#608). A turn the store
    /// already held, or a copy that only upgraded one, doesn't count.
    @ScanActor private(set) var newestInserted: Date?
}

/// Shared ISO-8601 formatter for ClaudeCodeMeta date round-trips. Apple
/// documents `.string(from:)` and `.date(from:)` as thread-safe so a
/// single shared instance is fine.
extension ISO8601DateFormatter {
    nonisolated(unsafe) fileprivate static let shared: ISO8601DateFormatter = {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return f
    }()
}

/// Resumes one continuation once, on whichever comes first: the event it
/// waits for, or a cancellation — which can arrive before the continuation
/// is even armed, and then resumes it as soon as it is.
private final class OneShotWake: @unchecked Sendable {
    private let lock = NSLock()
    private var fired = false
    private var continuation: CheckedContinuation<Void, Never>?

    func arm(_ continuation: CheckedContinuation<Void, Never>) {
        lock.lock()
        if fired {
            lock.unlock()
            continuation.resume()
            return
        }
        self.continuation = continuation
        lock.unlock()
    }

    func fire() {
        lock.lock()
        if fired {
            lock.unlock()
            return
        }
        fired = true
        let pending = continuation
        continuation = nil
        lock.unlock()
        pending?.resume()
    }
}
