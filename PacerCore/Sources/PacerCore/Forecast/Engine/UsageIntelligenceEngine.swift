import Foundation
import SwiftData

/// A rate-limit window, typed for the engine's question API. (`RateLimitWindow`
/// is already a per-window *snapshot* struct elsewhere; this is just the window
/// identity.)
public enum RateLimitWindowKind: String, Sendable, CaseIterable {
    case fiveHour = "five_hour"
    case sevenDay = "seven_day"
}

/// Horizon for a cost projection.
public enum CostHorizon: Sendable, Equatable {
    /// End of the current local day.
    case today
    /// End of the current calendar month.
    case thisMonth
}

/// The fixed set of questions the engine answers. Every one resolves to an
/// `Estimate` (value + honest band + confidence + support), so a view renders
/// one consistent shape and can lean on the interval when the point is too
/// early to trust. The engine owns the meaning of `value` per question:
/// dollars for `projectedCost`, utilisation percentage points for
/// `rateLimitOutlook`, a percentile in [0,1] for `pace`, a robust z-score for
/// `isAnomalous` (with the categorical verdict in `note`).
public enum EngineQuestion: Sendable, Equatable {
    /// Projected total cost for a horizon (dollars).
    case projectedCost(CostHorizon)
    /// Projected final utilisation at the window's reset (percentage points).
    case rateLimitOutlook(RateLimitWindowKind)
    /// Projected final utilisation for a SCOPED per-model window, keyed by its
    /// `limits[]` identity (`kind|model|surface`). Same forecast/band treatment
    /// as `rateLimitOutlook`; the generic sibling for windows the server invents.
    case scopedOutlook(String)
    /// Today's projected spend as a percentile of the user's own daily norm.
    case pace
    /// Spend-so-far vs the user's typical spend **by this hour** on this kind
    /// of day (weekday/weekend regime). `value` is the multiple — 1.8 means
    /// "1.8× your usual Friday by now". The most insightful intraday number:
    /// it compares like-for-like at the same clock position instead of
    /// against a whole-day figure.
    case paceVsNow
    /// Typical daily cost for today's weekday (the personal "normal" band).
    case typicalUsage
    /// Whether the most recent complete day was anomalous (z-score; `note`
    /// carries `lull`/`normal`/`spike`).
    case isAnomalous
    /// A next-day cost estimate — wide by nature; ship the band, not the point.
    case shortHorizon
}

/// The standalone, on-device usage-intelligence engine.
///
/// A background actor with **its own `ModelContext`** that owns the whole
/// dataset: on each scan tick it reads the store, rebuilds the per-user
/// `EngineFeatures`, and refits the per-user models (the regime-gated
/// end-of-day shape and its conformal calibrator, the diurnal rate-limit
/// model shrunk toward the activity-grid prior plus its calibrator, the usage-
/// norm bands, the daily baseline). Views never hand it data — they `ask`
/// typed questions and get back calibrated `Estimate`s computed from the
/// cached fit. This is the question→`Estimate` contract the rest of the
/// app (and future plugins) call.
///
/// Everything the models need is the validated pure-Swift work from the
/// earlier engine PRs (`RegimeGatedEOD`, `DiurnalBurnModel`, `UsageNorms`,
/// `MonthlyProjector`, `ConformalCalibrator`) — no CreateML/Accelerate at this
/// data scale. The actor is the integration layer: store → features → fit →
/// answer. The answer logic is split into pure statics so it tests without a
/// container. Self-eval persistence and per-regime winner selection across all
/// surfaces is the next PR; here selection is the on-the-fly walk-forward
/// backtest the burn tournament already does.
@ModelActor
public actor UsageIntelligenceEngine {

    /// Which usage this instance is fitted to. `EngineHost` builds every engine
    /// it hands out with `init(modelContainer:scope:)`, so an engine is in its
    /// scope before anything can reach it. Defaulting to `.allAccounts` keeps
    /// `@ModelActor`'s own `init(modelContainer:)` (the screenshot harness,
    /// tests) the all-accounts engine it always was.
    public private(set) var scope: EngineScope = .allAccounts

    /// An engine born in `scope` (#404).
    ///
    /// The host used to build an engine with `init(modelContainer:)` and send
    /// `adopt(scope:)` from its warm-up, a detached task. A refit that reached
    /// the new engine first fitted it as all accounts, which fits no rate
    /// limits while an account is active (`fitsRateLimits`), so that fit did
    /// not count toward the refits a hit claim needs. Set here, the scope is
    /// part of the engine before it exists to anyone else: no ordering of the
    /// warm-up and a refit can fit it in another.
    ///
    /// The body is `@ModelActor`'s generated `init(modelContainer:)` plus the
    /// scope. It cannot delegate to that init instead: an actor's delegating
    /// initializer is nonisolated, and may not set the scope after it.
    public init(modelContainer: ModelContainer, scope: EngineScope) {
        let modelContext = ModelContext(modelContainer)
        self.modelExecutor = DefaultSerialModelExecutor(modelContext: modelContext)
        self.modelContainer = modelContainer
        self.scope = scope
    }

    public func adopt(scope: EngineScope) {
        self.scope = scope
        evalRowsCache = nil
        recordBackfill = .idle
        previousGradingRetired = false
        rlRankings = [:]
        rlCurrentRankings = [:]
    }

    /// The ported arena models (`ArenaRuntime`), when the app runs them. They
    /// compete for each window the engine fits, scored by the background
    /// scorer into this engine's record and drawn from live projections it
    /// never waits for (`ArenaCachedBurnModel`). Nil: the engine's own roster
    /// only, as before.
    private(set) var arena: ArenaEngineLink?

    public func adopt(arena: ArenaEngineLink?) {
        self.arena = arena
    }

    /// Whether an engine of this scope fits rate-limit windows itself (#303).
    ///
    /// A rate-limit window belongs to one account: two 5-hour windows do not
    /// sum. So the all-accounts engine, which reads the active login's limits,
    /// fitted the very series the active account's own engine fits, and saved
    /// its record under scope-less surfaces, folding every account cswap
    /// rotated through into one scoreboard (the global 5-hour record's last 53
    /// cycles came from four accounts). Its answers then disagreed with the
    /// dashboard's per-account columns. With an active account it now fits
    /// none: rate-limit asks for "all accounts" go to that account's engine
    /// (`EngineHost.rateLimitEngine`). With none (a fresh install, a fixture)
    /// there is no account engine to ask, and it fits them as before.
    static func fitsRateLimits(scope: EngineScope, activeAccountId: String?) -> Bool {
        scope != .allAccounts || activeAccountId == nil
    }

    /// Where this engine is with the full-history record pass
    /// (`backfillRateLimitRecordIfNeeded`) this launch: in memory, so asking
    /// again after every refit costs nothing once it has run or been skipped.
    private enum RecordBackfill { case idle, running, done }
    private var recordBackfill = RecordBackfill.idle
    /// When this engine's current fit was made, nil before the first refit.
    private var lastRefitAt: Date?
    /// When this engine's current fit was made, nil before the first refit:
    /// the age a surface states when it attributes a missing line (#308).
    public func fittedAt() -> Date? { lastRefitAt }

    /// One scoreboard row, as the refit slices them.
    typealias EvalRow = (key: String, surface: String, record: EngineSelfEval.Record)

    /// This scope's scoreboard: read from the store on the first refit, then
    /// kept current in memory as the refit persists new outcomes.
    ///
    /// Re-reading it every refit was the refit's largest phase. Every scope
    /// engine fetched the WHOLE table (29,944 rows on a three-account store,
    /// growing ~650 a day) and discarded all but its own scope's rows; one
    /// scope kept 263. The scopes refit together, so each refit loaded ~120k
    /// objects while the UI waited on the same store, and under load that
    /// phase alone went from 0.5 s to 6 s per scope (#152).
    ///
    /// Safe to hold because the engine is the only writer of its own
    /// methods' rows, and `EngineHost` keeps one engine per scope. The arena
    /// scorer writes the arena models' rows, under their own method ids, and
    /// hands each batch it saves to `ingestArenaOutcomes`, so they join this
    /// cache without a re-read.
    private var evalRowsCache: [EvalRow]?

    /// The most recent feature snapshot, or nil before the first recompute.
    private(set) var features: EngineFeatures?
    /// The per-user fit derived from `features`.
    private(set) var fit = Fit()
    /// Per-surface method track records (end-of-day, rate-limit windows),
    /// refreshed each recompute. A rate-limit window's is its ranking's
    /// (`rlRankings`): every method over the same span, at the live point.
    private var accuracyBySurface: [String: EngineSelfEval.Accuracy] = [:]
    /// Each rate-limit window's record, ranked as selection read it this
    /// refit (`EngineSelfEval.rankRL`), under the grading in use
    /// (`rlGradingInUse`): what the pick, the drawn models and the compare
    /// sheet's board (`meterModelBoard`) all come from.
    private(set) var rlRankings: [String: EngineSelfEval.RLRanking] = [:]
    /// The same under the current grading, while a window still ranks on
    /// the previous one: how far the new grading has come, for the board.
    private(set) var rlCurrentRankings: [String: EngineSelfEval.RLRanking] = [:]
    /// Whether the previous grading's rows have been dropped from memory and
    /// the store this launch: once every window ranks on the current one,
    /// nothing reads them.
    private var previousGradingRetired = false
    /// Local day of the last prune past the shared depth (`pruneBeyondDepth`).
    private var lastDepthPruneDay: String?
    /// The background deletes `retirePreviousGrading`, `pruneBeyondDepth`
    /// and `dropUngradedRows` started, chained, so tests and the record pass
    /// can wait for them (`settleRecordCleanup`).
    private var recordCleanup: Task<Void, Never>?

    /// Let go of what the next refit can read again. The scoreboard is the one
    /// thing an engine holds that grows with history: on a four-account store it
    /// was 51 of the engines' 77 MB, about 280 bytes a row. The fit stays, so
    /// every ask still answers; the next refit reads the rows back (about a
    /// second per engine), which is why only `.critical` asks for this.
    public func shedRebuildableCaches() {
        evalRowsCache = nil
    }

    /// Wait for the store deletes the refits have started (tests).
    public func settleRecordCleanup() async { await recordCleanup?.value }

    /// Run `work` in the background after any cleanup already queued.
    private func queueRecordCleanup(_ work: @escaping @Sendable () -> Void) {
        let previous = recordCleanup
        recordCleanup = Task.detached(priority: BackgroundQoS.priority) {
            await previous?.value
            work()
        }
    }
    /// Last prediction-snapshot written per surface (signature + when) — the
    /// change/heartbeat policy that keeps the trail from growing per tick.
    /// In-memory only: a relaunch writes one fresh row per surface, which
    /// doubles as a restart marker in the trail.
    private var lastSnapshotSig: [String: (at: Date, sig: String)] = [:]

    /// Per-user fitted state cached between scans. Holds the shapes that are
    /// expensive to derive (calibrators, the diurnal rate table); the cheap,
    /// time-dependent projection runs on read.
    struct Fit {
        /// Per-cut trimmed pool for the end-of-day point — at each cut
        /// fraction, the candidate ids whose accumulated per-cut record is
        /// near-best, ordered best-first. The point is the median of the
        /// members' live projections (combination over selection).
        var eodPools: [Int: [String]] = [:]
        /// Remainder-ratio normalized conformal bands, per cut bucket.
        var eodRemainder: RemainderConformal?
        var rl: [String: RateLimitFit] = [:]
        var normBands: [Int: UsageNorms.Band] = [:]
        /// Prior complete days' costs, zero-filled over gaps (for pace/anomaly).
        var dailyBaseline: [Double] = []
        /// Precomputed anomaly verdict for the most recent complete day.
        var anomaly: Estimate = .insufficient(method: "anomaly-z", note: "no history yet")
    }

    struct RateLimitFit {
        var roster: [any BurnTrajectory.Model]
        /// The record's pick (or the cold backtest's).
        var selectedId: String?
        /// The model this refit SHOWS: `selectedId` when it fits the live
        /// cycle, else the stand-in `resolveModel` picks. Every surface reads
        /// this one: the outlook, the estimate, the trajectories, the band, the
        /// trail. `nil` only when no model fits.
        var resolvedId: String?
        /// The selected model a stand-in replaced, for the trail.
        var replacedId: String? { resolvedId != selectedId ? selectedId : nil }
        /// Consecutive refits of this cycle whose hit claim held
        /// (`carryClaimStreaks`).
        var claimStreak: (period: String, count: Int)?
        /// Stratified additive conformal calibrators keyed
        /// `"early|weekday"`-style, plus the `"pooled"` fallback. Strata
        /// thinner than 10 scores aren't built — lookups fall back to pooled,
        /// per the merge-or-pool rule (validated: early-weekday coverage
        /// 0.64 → 0.80 with stratification; weekend strata correctly pool).
        var calibrators: [String: ConformalCalibrator] = [:]
        var duration: TimeInterval
        var historyCount: Int
        /// Natural-frequency facts over completed cycles, for honest risk
        /// phrasing ("topped 90% about 1 in 12 afternoons — never hit the cap").
        var cyclesObserved: Int = 0
        var cyclesPeakOver90: Int = 0
        var cyclesHit100: Int = 0
        /// Every method the compare sheet lists for this window: the
        /// engine's, then the arena models in `roster` (the pick and the best
        /// recorded few, `ArenaEngineLink.compareLimit`).
        var knownIds: [String] = RateLimitRoster.engineIds
        var complexities: [String: Int] = RateLimitRoster.engineComplexities
        /// The arena models in `roster`, the window's arena identity, and
        /// where their live projections land.
        var arenaIds: [String] = []
        var arenaBinding: ArenaWindowBinding?
        var arenaCache: ArenaLiveCache?
    }

    // MARK: - Recompute (called on the scan tick)

    /// Rebuild the feature snapshot and refit every model from the live store.
    /// Cheap enough to run per scan: it reads pre-aggregated rows, not raw
    /// samples (save for a single most-recent token timestamp), and the fits
    /// are closed-form. Failures degrade to an empty fit rather than throwing.
    public func recompute(now: Date = Date(), calendar: Calendar = .pacerGregorian) {
        // Phase timings. A refit is the most expensive recurring thing Pacer
        // does — measured at ~13 s for a single scope — and until now the only
        // number anyone had was the total, which says nothing about where it
        // goes. Five `Date()` reads against thirteen seconds is free.
        //
        // On the awake clock. A phase the Mac slept through is not a slow phase:
        // one production Mac's p95 refit read 17 minutes for 4 s of awake time.
        var phase: [String: Int] = [:]
        func milliseconds(since start: SuspendingClock.Instant) -> Int {
            let d = start.duration(to: .now)
            return Int(d.components.seconds * 1000 + d.components.attoseconds / 1_000_000_000_000_000)
        }
        func timed<T>(_ label: String, _ body: () -> T) -> T {
            let t = SuspendingClock.now
            let out = body()
            phase[label, default: 0] += milliseconds(since: t)
            return out
        }
        // Wall time alone can't tell a slow refit from one the process slept or
        // starved through: the 321–396 s refits in the scan log overlapped a
        // 172 s main-thread stall that used 343 ms of CPU (#308), and a 68 s
        // refit on a production Mac used 3 s (#389). The meter's three clocks
        // say which it was.
        let meter = WorkMeter()

        let daily = timed("daily") { fetchDaily() }
        let hourly = timed("hourly") { fetchHourly() }
        // The all-accounts engine leaves rate limits to the active account's
        // engine whenever there is one (`fitsRateLimits`, #303): it would fit
        // exactly the same series while scoring every account it had rotated
        // through into one unscoped record. Decided before the reads, so it
        // doesn't fetch ~30k rows it would not use.
        let fitsRateLimits = Self.fitsRateLimits(scope: scope, activeAccountId: Account.activeId(in: modelContext))
        let rate = fitsRateLimits ? timed("rate") { fetchRate(now: now) } : []
        let arrival = timed("arrival") { fetchLastArrival() }
        let scopedLimits = fitsRateLimits ? timed("scopedLimits") { fetchScopedLimits(now: now) } : []
        let f = timed("features") {
            EngineFeatures.build(
                now: now, calendar: calendar,
                daily: daily, hourly: hourly, rate: rate,
                lastArrivalAt: arrival, scoped: scopedLimits)
        }
        self.features = f

        // Self-eval feedback loop: score newly-completed periods into the
        // persisted scoreboard (idempotent), then drive selection from the
        // accumulated per-user track record — not a value recomputed cold each
        // launch. Empty store ⇒ no records ⇒ safe defaults.
        //
        // The scope's rows are read from the store once, on the first refit,
        // and held from then on (`evalRowsCache`); every refit slices them in
        // memory. Five separate fetches a refit (existing-keys ×2 +
        // per-surface records ×3) were a measured ~0.4 s, and one whole-table
        // fetch a refit later grew to 0.5–6 s per scope.
        var allRows = timed("evalRows") { evalRowsCache ?? fetchEvalRows() }
        // Before scoring new days, bring the old ones up to date. The
        // end-of-day rows are dollars computed from history, and history gets
        // repriced; a scoreboard left in old dollars skews the pools, the
        // bands built from them and the evening track record (#329).
        let dayTotals = f.priorDayHourlyCosts.mapValues { $0.reduce(0, +) }
        if let stale = EngineSelfEval.staleEODDays(
            records: allRows.lazy.filter { $0.surface == EngineSelfEval.surfaceEOD }.map { $0.record },
            dayTotals: dayTotals) {
            allRows = timed("eodRescore") {
                rescoreEOD(allRows, from: stale.earliest, staleDays: stale.count, features: f,
                           calendar: calendar, now: now)
            }
        }
        // Only the engine's own methods are scored here, so only their keys
        // are looked up: the arena models' rows (most of a record once they
        // compete) would only make this set several times larger every refit.
        let engineMethods = Self.engineMethodIds
        let graded = timed("existing") { Self.gradedKeys(allRows, methods: engineMethods) }
        let newEOD = EngineSelfEval.newOutcomesEOD(periods: f.dailyPeriods, calendar: calendar,
                                                   existingKeys: graded.keys)
        persist(newEOD, now: now)
        // Cycles that completed inside the 32 days just read. Everything older
        // is `backfillRateLimitRecordIfNeeded`'s, which runs on its own.
        let newRL = fitsRateLimits
            ? newRLOutcomes(features: f, calendar: calendar, now: now, existingKeys: graded.keys)
            : []
        persist(newRL, now: now)
        allRows = Self.merging(allRows, newEOD + newRL, replacing: !graded.stale.isEmpty)
        evalRowsCache = allRows
        let bySurface = Dictionary(grouping: allRows, by: { $0.surface })
        func records(_ surface: String) -> [EngineSelfEval.Record] {
            (bySurface[surface] ?? []).map { $0.record }
        }

        let eodRecords = records(EngineSelfEval.surfaceEOD)
        accuracyBySurface[EngineSelfEval.surfaceEOD] = EngineSelfEval.accuracy(from: eodRecords)

        // Per-cut trimmed pools from the accumulated per-user record.
        var pools: [Int: [String]] = [:]
        for (ci, cf) in EngineSelfEval.cutFractions.enumerated() {
            pools[ci] = EngineSelfEval.poolMembers(forCut: cf, records: eodRecords)
        }

        // Evening track record: per evening cut, the best pool member's
        // realized errors — the "earned skill" number the UI footer shows.
        var eveningErrors: [Double] = []
        var eveningDays = Set<String>()
        for cf in EngineSelfEval.cutFractions where cf >= 0.75 {
            let bucket = "cut=\(String(format: "%.2f", cf))|all"
            guard let bestId = EngineSelfEval.poolMembers(forCut: cf, records: eodRecords).first else { continue }
            for r in eodRecords where r.bucket == bucket && r.method == bestId && r.truth > 0 {
                eveningErrors.append(r.absPctError)
                eveningDays.insert(r.periodKey)
            }
        }
        eveningRecord = eveningErrors.count >= 8
            ? TrackRecord(medianAbsPctError: EngineSelfEval.median(eveningErrors), days: eveningDays.count)
            : nil

        // Pick each rate-limit window's outlook model from its accumulated
        // record. Every model competes the same way, the engine's curve fits
        // and the arena's ports alike: graded on the same cuts of the same
        // cycles, ranked over the same span at the point of the window the
        // live cycle is at, by the same statistic and floor
        // (`EngineSelfEval.rankRL`). Iterates the generic window SET — fixed
        // 5h/7d plus any scoped per-model windows — each keyed by its own
        // surface, so scoped windows can never pollute the fixed windows'
        // selection.
        var rlSelection: [String: String] = [:]
        var rankings: [String: EngineSelfEval.RLRanking] = [:]
        var currentRankings: [String: EngineSelfEval.RLRanking] = [:]
        let params = EngineParams.current
        let complexities = Self.rlComplexities(arena: arena?.roster ?? .empty)
        let tie = params.rlTieRelative > 0 ? params.rlTieRelative : nil
        let disagreement = params.rlDisagreementPoints > 0 ? params.rlDisagreementPoints : nil
        // Timed: with the arena models in the record this is a few times the
        // engine's own rows, and the phase log should say what it costs.
        let selectStarted = SuspendingClock.now
        for window in f.windows where fitsRateLimits {
            let surface = EngineSelfEval.rlSurface(window.key)
            let weekly = window.isWeeklyScale
            let recs = records(surface)
            let at = Self.liveFraction(f, window: window)
            let candidates = Self.rlCandidates(window: window, arena: arena)
            func rank(_ grading: EngineSelfEval.RLGrading) -> EngineSelfEval.RLRanking {
                EngineSelfEval.rankRL(recs, grading: grading, candidates: candidates, complexity: complexities,
                                      weekly: weekly, at: at, depth: EngineSelfEval.rlDepth(weekly: weekly),
                                      tieRelative: tie, disagreement: disagreement)
            }
            let current = rank(EngineSelfEval.rlGrading)
            // "Can still run" is every selectable model with its weights
            // here, the runtime attached or not: a refit before the runtime
            // is adopted (the first of a launch) or without one (the
            // off-screen render) must not call the engine's seven enough.
            let inUse = previousGradingRetired
                ? current
                : EngineSelfEval.rlGradingInUse(current: current, previous: rank(EngineSelfEval.previousRLGrading),
                                                runnable: candidates,
                                                currentComplete: scope.accountId.map { arena?.gradedThrough($0) ?? false }
                                                    ?? false)
            rankings[window.key] = inUse
            currentRankings[window.key] = current
            accuracyBySurface[surface] = inUse.accuracy(surface: surface)
            if let pick = inUse.pick { rlSelection[window.key] = pick }
        }
        rlRankings = rankings
        rlCurrentRankings = currentRankings
        // A window this refit no longer forecasts (an Ultra account's 5-hour
        // one, #366; a scoped limit the server dropped) keeps no accuracy from
        // an earlier refit of this launch: the compare sheet and the arena
        // list would otherwise state a record for a window that is gone.
        if fitsRateLimits {
            let live = Set(f.windows.map { EngineSelfEval.rlSurface($0.key) })
            let rlPrefix = EngineSelfEval.rlSurface("")
            for surface in Array(accuracyBySurface.keys)
            where surface.hasPrefix(rlPrefix) && !live.contains(surface) {
                accuracyBySurface[surface] = nil
            }
        }
        phase["rlSelect", default: 0] += milliseconds(since: selectStarted)
        // Every window ranks on the current grading: the previous one's rows
        // are read by nothing from here (`retirePreviousGrading`). Only with
        // the runtime attached: without it (the first refit of a launch, the
        // off-screen render) the switch can rest on less than the app knows,
        // and a delete is not undone.
        if fitsRateLimits, arena != nil, !previousGradingRetired, !rankings.isEmpty,
           rankings.values.allSatisfy({ $0.grading == EngineSelfEval.rlGrading }) {
            allRows = retirePreviousGrading(allRows)
            evalRowsCache = allRows
        }

        // Once a day: the arena models' grades older than the shared depth
        // are ranked by nothing, and would grow the record without end.
        let today = TokenSample.formatDate(now, timeZone: calendar.timeZone)
        if fitsRateLimits, arena != nil, lastDepthPruneDay != today, !rankings.isEmpty {
            lastDepthPruneDay = today
            allRows = pruneBeyondDepth(allRows, rankings: rankings)
            evalRowsCache = allRows
        }

        // Each window's record under the grading it ranks on: the band and
        // the cycle facts read every cycle it has graded, not only the 32
        // days fetched (#306).
        let rlRecords = Dictionary(f.windows.map { w in
            let grading = rankings[w.key]?.grading ?? EngineSelfEval.rlGrading
            return (w.key, records(EngineSelfEval.rlSurface(w.key)).filter { grading.contains(bucket: $0.bucket) })
        }, uniquingKeysWith: { first, _ in first })
        // What `makeFit` ranks the stand-in by: each window's ranking.
        let rlAccuracy = Dictionary(rankings.map { ($0.key, $0.value.accuracy(surface: EngineSelfEval.rlSurface($0.key))) },
                                    uniquingKeysWith: { a, _ in a })
        let previousFit = self.fit
        self.fit = timed("makeFit") {
            Self.carryClaimStreaks(
                f, into: Self.makeFit(f, eodPools: pools, rlSelection: rlSelection, rlAccuracy: rlAccuracy,
                                      rateLimits: fitsRateLimits, rlRecords: rlRecords, rlRankings: rankings,
                                      arena: arena, arenaAccount: scope.accountId),
                from: previousFit)
        }

        // The arena models this fit can draw: their projections are made off
        // this actor and land in the cache for the next ask.
        if let arena { requestArenaLive(f, arena: arena) }

        // Prediction trail: record what this refit would tell the user —
        // the live answers with their bands, residual evidence, and version
        // tags — behind the change/heartbeat policy.
        timed("snapshots") { recordPredictionSnapshots(f, now: now) }
        lastRefitAt = Date()

        let reading = meter.finish()
        // Only when it is worth reading about. A warm refit on a small store
        // is milliseconds and does not need a line each time, and one the Mac
        // merely slept across was not slow.
        if reading.awakeMilliseconds >= 1000 {
            let detail = phase.sorted { $0.value > $1.value }
                .filter { $0.value > 0 }
                .map { "\($0.key):\($0.value)" }
                .joined(separator: ",")
            // Which account's limits this fit read — the global engine reads
            // the active login's, so this is how you see two engines doing the
            // same expensive work in one cycle.
            let acct = "limitAcct:" + (limitAccountId.map { String($0.suffix(4)) } ?? "nil")
            let awakeMs = reading.awakeMilliseconds
            let total = Int(reading.wall * 1000)
            // Process-wide: concurrent scope refits share these, so they bound
            // this refit's own from above.
            let cpuMs = Int(reading.activity.cpu * 1000)
            let coreWaitMs = Int(reading.activity.coreWait * 1000)
            Log.write("Engine", "recompute \(scopeLabel) \(total)ms awake:\(awakeMs)ms cpuProc:\(cpuMs)ms "
                      + "coreWait:\(coreWaitMs)ms \(reading.verdict.rawValue) {\(detail)} \(acct)")
            // Same gate as the log line: a refit is the app's most expensive
            // recurring work, but only a slow one is worth a trace.
            // The scope is "account"/"all", never the account id.
            var attributes = reading.attributes()
            attributes["scope"] = .string(scope == .allAccounts ? "all" : "account")
            attributes["awake_ms"] = .int(awakeMs)
            attributes["cpu_ms"] = .int(cpuMs)
            attributes["core_wait_ms"] = .int(coreWaitMs)
            attributes["total_ms"] = .int(total)
            Telemetry.span(.sequential(
                op: "engine.recompute", name: scope == .allAccounts ? "all" : "account",
                start: Date().addingTimeInterval(-reading.awake),
                phases: phase.sorted { $0.key < $1.key }.map { ($0.key, Double($0.value) / 1000) },
                attributes: attributes))
        }
    }

    /// Short scope tag for the phase log — which engine this was.
    private var scopeLabel: String {
        switch scope {
        case .allAccounts: return "all"
        case .account(let id): return String(id.suffix(4))
        }
    }

    /// Number of historical days the fit was trained on — for a future
    /// "the engine knows X days about you" affordance and for tests.
    public func trainingDayCount() -> Int { features?.dailyPeriods.count ?? 0 }

    // MARK: - Diagnostics (see `EngineScopeProbe`)

    public func windowSpecsForProbe() -> [WindowSpec] { features?.windows ?? [] }
    public func evalRowCountForProbe() -> Int { evalRowsCache?.count ?? 0 }
    public func rateLimitHistoryCountForProbe(_ key: String) -> Int {
        features?.rateLimit[key]?.count ?? 0
    }
    public func rateLimitCyclesForProbe(_ key: String) -> Int { fit.rl[key]?.cyclesObserved ?? 0 }

    /// The scoped per-model windows the engine is currently forecasting —
    /// discovered dynamically from the latest poll's model/surface-scoped
    /// `limits[]` rows. The dashboard's pace card renders one first-class
    /// `PaceColumn` per identity, asking `burnOutlook(windowKey:)` /
    /// `ask(.scopedOutlook(_:))` / `rateLimitTrajectories(windowKey:)` — the
    /// SAME forecast surface the fixed 5h/7d hero columns use. Empty until the
    /// first recompute or when the account has no scoped windows.
    public func scopedWindows() -> [WindowSpec] {
        (features?.windows ?? []).filter { $0.isScoped }
    }

    /// Whether a scoped identity is the binding limit in its group as of the
    /// latest poll (the "gating you right now" hint).
    public func isScopedWindowActive(_ identity: String) -> Bool {
        features?.activeScopedIdentities.contains(identity) ?? false
    }

    /// The evening track record — how close the engine's end-of-day answer has
    /// landed once most of the day is observed (cuts ≥ 0.75), as a
    /// median |error| % over the scored days. This is the honest number for a
    /// "how accurate has this been for you" affordance: the morning APE is a
    /// property of the data, the evening APE is the engine's earned skill.
    public struct TrackRecord: Sendable, Equatable {
        public let medianAbsPctError: Double
        public let days: Int
    }

    public func eveningTrackRecord() -> TrackRecord? { eveningRecord }
    private var eveningRecord: TrackRecord?

    /// Yesterday's realized cost and its rank among all complete days — for
    /// counting-statement copy ("your 3rd-highest day in 10 weeks") instead of
    /// indefensible smooth tail probabilities from ~50 points.
    public func yesterdayRank() -> (cost: Double, rankFromTop: Int, of: Int)? {
        DailyBaseline.yesterdayRank(baseline: fit.dailyBaseline)
    }

    /// How each prediction method is doing on this user's own data for a surface
    /// (`EngineSelfEval.surfaceEOD`, or `EngineSelfEval.rlSurface(window)`):
    /// median absolute % error and how many completed periods back it,
    /// best-first. `nil` before the first recompute or for an unscored surface.
    /// On a rate-limit window every number covers the same cycles, the span
    /// selection compares on (`Accuracy.span`); `periods` is still each
    /// method's whole record.
    public func selfEvalAccuracy(surface: String = EngineSelfEval.surfaceEOD) -> EngineSelfEval.Accuracy? {
        accuracyBySurface[surface]
    }

    /// Roster complexities for a rate-limit window — so the persisted-scoreboard
    /// pick can break near-ties toward the simpler model. Window-agnostic (every
    /// window shares the one roster), so it takes no window argument.
    /// Every method the engine scores itself, end of day and rate limit.
    static let engineMethodIds = Set(RateLimitRoster.engineIds + EngineSelfEval.eodCandidates.map(\.id))

    static func rlComplexities(arena: ArenaRoster = .empty) -> [String: Int] {
        RateLimitRoster.complexities(arena: arena)
    }

    // MARK: - Full-history record pass

    /// What the full-history pass covers. Live refits score each cycle as it
    /// completes, so a full pass can only add something when the record could
    /// not have scored history yet: the first launch of a build with this pass
    /// (`backfillVersion`, bumped when what it reads changes; 1 = archive
    /// included), a scoring change (`EngineSelfEval.rlBucketVersion`), or a
    /// model the record has never seen. A tuning change (`EngineParams`) is
    /// deliberately not here: the pass only fills keys that are missing, and
    /// never re-scores ones that exist.
    ///
    /// The engine's own methods only. The arena models are scored by
    /// `ArenaRecordScorer`, off this actor, with its own resumable pass:
    /// naming them here would rerun this pass on the actor every time a
    /// model is ported, to add nothing.
    static var recordBackfillFingerprint: String {
        let models = RateLimitRoster.engineIds.sorted().map { "\($0)=\(RateLimitRoster.engineInputs($0))" }
        // v3: rows carry the reading at the cut (#374); every stored cycle's
        // engine rows are graded again to fill it in.
        // v4: no grade where the readings do not show the meter (#424); the
        // rows graded there before are taken out (`dropUngradedRows`).
        // v5: and out of the windows the account no longer has
        // (`EngineFeatures.windowsGone`), which v4 did not visit.
        return "v5|\(EngineSelfEval.rlBucketVersion)|" + models.joined(separator: ",")
    }

    /// Take out of the record, in memory and (in the background) the store,
    /// every model's rows of `window` that have no grade under #424: those at
    /// a cut inside a gap in the readings (`EngineSelfEval.ungradedBuckets`),
    /// under the current grading and the previous one. They were graded
    /// before the rule, at moments nobody read, and they fed selection and
    /// the bands. Returns how many.
    ///
    /// The arena models' rows go too: their grader skips the same cuts
    /// (`ArenaRecordScorer.Stream.ungraded`), so nothing grades them again.
    /// One pass of in-memory work over the cached rows, then a delete by key,
    /// which the pass waits for before it saves its marker.
    func dropUngradedRows(window: WindowSpec, completed: [BurnTrajectory.Cycle]) -> Int {
        let gradings = [EngineSelfEval.rlGrading, EngineSelfEval.previousRLGrading]
        var ungraded: [String: Set<String>] = [:]
        for c in completed {
            let buckets = EngineSelfEval.ungradedBuckets(c, gradings: gradings)
            if !buckets.isEmpty { ungraded[EngineSelfEval.periodKeyRL(c.resetsAt)] = buckets }
        }
        guard !ungraded.isEmpty else { return 0 }
        let surface = EngineSelfEval.rlSurface(window.key)
        let rows = evalRowsCache ?? fetchEvalRows()
        var dropped = Set<String>(), stored: [String] = []
        let qualified = scope.qualify(surface)
        for row in rows where row.surface == surface {
            guard ungraded[row.record.periodKey]?.contains(row.record.bucket) == true else { continue }
            dropped.insert(row.key)
            stored.append(EngineEvalOutcome.makeKey(surface: qualified, method: row.record.method,
                                                    bucket: row.record.bucket, periodKey: row.record.periodKey))
        }
        guard !dropped.isEmpty else { evalRowsCache = rows; return 0 }
        evalRowsCache = rows.filter { !dropped.contains($0.key) }
        let container = modelContainer, keys = stored
        queueRecordCleanup { _ = Self.deleteRows(container: container, keys: keys) }
        return dropped.count
    }

    /// Delete the rows with these stored keys, in a context of its own, a
    /// few hundred keys a statement (the key is unique, so indexed). Returns
    /// how many were there.
    static func deleteRows(container: ModelContainer, keys: [String]) -> Int {
        let context = ModelContext(container)
        var removed = 0
        var start = 0
        while start < keys.count {
            let chunk = Array(keys[start..<min(start + 256, keys.count)])
            start += chunk.count
            let predicate = #Predicate<EngineEvalOutcome> { chunk.contains($0.key) }
            removed += (try? context.fetchCount(FetchDescriptor(predicate: predicate))) ?? 0
            try? context.delete(model: EngineEvalOutcome.self, where: predicate)
        }
        try? context.save()
        return removed
    }

    /// Score every completed rate-limit cycle the store holds (the live
    /// 35-day cache and `AccountUsageArchive`) for every model, unless
    /// `recordBackfillFingerprint` says this account's record already covers
    /// it. Returns the outcomes added.
    ///
    /// Not part of `recompute`. On a real store the first run scored ~300
    /// cycles inside one 14.5 s refit, and every engine ask (the pace card's
    /// projections, the compare sheet) queued behind it, while later launches
    /// re-read ~260,000 rows to add nothing. Now it is skipped unless
    /// something changed, and when it runs it scores `batch` cycles at a time
    /// with a `pause` between batches. The pause is a suspension point, so
    /// refits and asks run in between instead of behind it. Each batch reads
    /// `evalRowsCache` afresh, so a cycle a refit scored in the gap is not
    /// scored twice. The caller runs it at background priority
    /// (`AppBackgroundService`).
    @discardableResult
    public func backfillRateLimitRecordIfNeeded(
        now: Date = Date(), calendar: Calendar = .pacerGregorian,
        batch: Int = 8, pause: Duration = .milliseconds(150)
    ) async -> Int {
        guard recordBackfill == .idle else { return 0 }
        guard Self.fitsRateLimits(scope: scope, activeAccountId: Account.activeId(in: modelContext)) else {
            recordBackfill = .done
            return 0
        }
        let markerKey = "rl_record_backfill|\(limitAccountId ?? "all")"
        let fingerprint = Self.recordBackfillFingerprint
        let marker = try? modelContext.fetch(FetchDescriptor<ClaudeCodeMeta>(
            predicate: #Predicate { $0.key == markerKey })).first
        if marker?.value == fingerprint {
            recordBackfill = .done
            return 0
        }
        recordBackfill = .running
        let started = SuspendingClock.now

        var added = 0, cycles = 0, batches = 0, ungraded = 0
        let f: EngineFeatures
        // Every reading the account has, live and archived: hundreds of
        // thousands of rows on a busy one, so they go before the batches.
        do {
            let archived = fetchArchivedLimits()
            let rate = Self.merged(fetchRate(now: now, since: .distantPast), archived.rate,
                                   key: { "\($0.window)|\($0.at.timeIntervalSince1970)" }, at: \.at)
            let scoped = Self.merged(fetchScopedLimits(now: now, since: .distantPast), archived.scoped,
                                     key: { "\($0.identity)|\($0.at.timeIntervalSince1970)" }, at: \.at)
            f = EngineFeatures.build(
                now: now, calendar: calendar,
                daily: fetchDaily(), hourly: fetchHourly(),
                rate: rate, lastArrivalAt: nil, scoped: scoped)
            // A window this account no longer has is not fitted, graded or
            // ranked, but its record stays in the store and is what it ranks
            // on if it comes back. Its rows at cuts nobody read go too
            // (#424): v4 cleaned only the windows it fits, and every account
            // on the owner's store had lost its five-hour window (#366)
            // before v4 ran, which left 2,704 five-hour rows inside gaps.
            for gone in EngineFeatures.windowsGone(rate: rate, scoped: scoped, present: f.windows) {
                let (_, history) = BurnTrajectory.segment(samples: gone.samples, duration: gone.window.duration,
                                                          now: now)
                ungraded += dropUngradedRows(window: gone.window, completed: history.filter { $0.resetsAt <= now })
            }
        }
        try? await Task.sleep(for: pause)

        for window in f.windows {
            guard let samples = f.rateLimit[window.key], !samples.isEmpty else { continue }
            let (_, history) = BurnTrajectory.segment(samples: samples, duration: window.duration, now: now)
            let completed = history.filter { $0.resetsAt <= now }.sorted { $0.cycleStart < $1.cycleStart }
            cycles += completed.count
            ungraded += dropUngradedRows(window: window, completed: completed)
            var start = 0
            while start < completed.count {
                let range = start..<min(start + batch, completed.count)
                let rows = evalRowsCache ?? fetchEvalRows()
                let graded = Self.gradedKeys(rows, methods: Self.engineMethodIds)
                let news = EngineSelfEval.newOutcomesRL(
                    window: window.key, cycles: completed, activityGrid: f.activityGrid, calendar: calendar,
                    existingKeys: graded.keys, includeDiurnal: true, indices: range)
                persist(news, now: now)
                evalRowsCache = Self.merging(rows, news, replacing: !graded.stale.isEmpty)
                added += news.count
                batches += 1
                start = range.upperBound
                try? await Task.sleep(for: pause)
            }
        }

        // The marker says this record is done, so it is saved only once the
        // ungraded rows' delete has committed (`dropUngradedRows` queues it
        // at background priority). Saved first, a quit, crash or relaunch in
        // between left those rows for good: the next launch skips the pass.
        // Quit does not wait for this: the pass runs in a task of its own that
        // nothing awaits on the way out, and a pass cut short leaves the
        // marker unsaved, so the next launch runs it again.
        if ungraded > 0 { await recordCleanup?.value }
        if let marker { marker.value = fingerprint } else {
            modelContext.insert(ClaudeCodeMeta(key: markerKey, value: fingerprint))
        }
        try? modelContext.save()
        recordBackfill = .done
        let took = SuspendingClock.now - started
        Log.write("Engine", "record backfill \(String((limitAccountId ?? "all").suffix(4))): "
                  + "+\(added) outcome(s) over \(cycles) cycle(s) in \(batches) batch(es), "
                  + "\(ungraded) ungraded removed, \(took) awake")
        // Once per engine per record version, so rare. Added only when the pass did work.
        if added > 0 {
            let secs = Double(took.components.seconds) + Double(took.components.attoseconds) / 1e18
            let end = Date()
            Telemetry.span(.init(
                op: "engine.record_backfill", name: limitAccountId == nil ? "all" : "account",
                start: end.addingTimeInterval(-secs), end: end,
                attributes: ["outcomes": .int(added), "cycles": .int(cycles), "batches": .int(batches)]))
        }
        return added
    }

    private static func evalRow(_ n: EngineSelfEval.NewOutcome) -> EvalRow {
        (key: EngineEvalOutcome.makeKey(surface: n.surface, method: n.method, bucket: n.bucket, periodKey: n.periodKey),
         surface: n.surface,
         record: EngineSelfEval.Record(method: n.method, bucket: n.bucket, periodKey: n.periodKey,
                                       predicted: n.predicted, truth: n.truth, inputs: n.inputs,
                                       reading: n.reading))
    }

    /// The keys of `methods`' rows already graded as they would be now, and
    /// the current-grading keys graded with older inputs
    /// (`RateLimitRoster.engineInputs`) or without the reading at the cut:
    /// those are graded again. End-of-day rows and rows of other gradings are
    /// never stale here.
    ///
    /// The reading is model-independent, and ranking takes a moment's from
    /// any row of it (`EngineSelfEval.rankRL`). So only the engine's own
    /// methods, a few milliseconds a cycle, are graded again for it; the
    /// arena's rows from before it was recorded are not, which would be a
    /// full re-grade of every model for a number the engine's rows carry.
    static func gradedKeys(_ rows: [EvalRow], methods: Set<String>) -> (keys: Set<String>, stale: Set<String>) {
        var keys = Set<String>(), stale = Set<String>()
        for row in rows where methods.contains(row.record.method) {
            if EngineSelfEval.isCurrentRLBucket(row.record.bucket),
               row.record.inputs != RateLimitRoster.engineInputs(row.record.method) || row.record.reading == nil {
                stale.insert(row.key)
            } else {
                keys.insert(row.key)
            }
        }
        return (keys, stale)
    }

    /// `rows` with `news` added; with `replacing`, a new grade takes the place
    /// of the row with its key (a re-grade), as the store's upsert did.
    static func merging(_ rows: [EvalRow], _ news: [EngineSelfEval.NewOutcome], replacing: Bool) -> [EvalRow] {
        guard !news.isEmpty else { return rows }
        var out = rows
        let added = news.map(Self.evalRow)
        if replacing {
            let keys = Set(added.map(\.key))
            out.removeAll { keys.contains($0.key) }
        }
        out.append(contentsOf: added)
        return out
    }

    // MARK: - Ask (the typed question → Estimate contract)

    /// Answer one question from the cached fit. Pure read — no store access.
    /// Returns an `insufficient` estimate (never throws, never a confident
    /// wrong number) when there isn't enough history yet.
    public func ask(_ question: EngineQuestion) -> Estimate {
        guard let f = features else {
            return .insufficient(method: "engine", note: "engine not warmed up yet")
        }
        return Self.answer(question, features: f, fit: fit)
    }

    /// `ask`, with the live meter's value (#318) as the rate-limit outlook's
    /// "used now". Every other question ignores it.
    public func ask(_ question: EngineQuestion, live: LiveMeterValue?) -> Estimate {
        guard let f = features else {
            return .insufficient(method: "engine", note: "engine not warmed up yet")
        }
        switch question {
        case .rateLimitOutlook(let w): return Self.rateLimitOutlook(f, fit, windowKey: w.rawValue, live: live)
        case .scopedOutlook(let key):  return Self.rateLimitOutlook(f, fit, windowKey: key, live: live)
        default:                       return Self.answer(question, features: f, fit: fit)
        }
    }

    /// The pure answer function — `(question, features, fit) → Estimate`. The
    /// actor's `ask` is a thin wrapper so this whole surface tests directly.
    static func answer(_ question: EngineQuestion, features f: EngineFeatures, fit: Fit) -> Estimate {
        switch question {
        case .projectedCost(.today):     return projectedCostToday(f, fit)
        case .projectedCost(.thisMonth): return MonthlyProjector.project(dailyCosts: f.dailyCosts, now: f.now, calendar: f.calendar)
        case .rateLimitOutlook(let w):   return rateLimitOutlook(f, fit, windowKey: w.rawValue)
        case .scopedOutlook(let key):    return rateLimitOutlook(f, fit, windowKey: key)
        case .pace:                      return pace(f, fit)
        case .paceVsNow:                 return paceVsNow(f)
        case .typicalUsage:              return typicalUsage(fit, weekday: f.calendar.component(.weekday, from: f.now))
        case .isAnomalous:               return fit.anomaly
        case .shortHorizon:              return shortHorizon(f, fit)
        }
    }

    // MARK: - End-of-day (+ idle/done gate)

    static func projectedCostToday(_ f: EngineFeatures, _ fit: Fit) -> Estimate {
        let input = ForecastInput(
            now: f.now, periodStart: f.todayStart,
            periodEnd: f.todayStart.addingTimeInterval(86400),
            calendar: f.calendar, elapsed: f.todayElapsed, priorPeriods: f.dailyPeriods)
        let fraction = input.elapsedFraction

        // Point: median of the cut's trimmed pool — the candidates whose
        // accumulated per-cut record on this user is near-best (combination
        // over selection, per the M4 evidence). On the real store the pooled
        // point beats or ties the old clock↔shape router at every cut.
        let bucketIdx = fit.eodRemainder?.bucketIndex(for: fraction)
            ?? EngineSelfEval.cutFractions.enumerated()
                .min { abs($0.element - fraction) < abs($1.element - fraction) }?.offset
        let memberIds = bucketIdx.flatMap { fit.eodPools[$0] } ?? EngineSelfEval.eodCandidates.map { $0.id }
        let instances = EngineSelfEval.eodCandidates
        let points = memberIds.compactMap { id -> Double? in
            guard let cand = instances.first(where: { $0.id == id }),
                  let p = cand.projectTotal(input), p.isFinite, p >= input.soFar * 0.999, p > 0
            else { return nil }
            return p
        }
        guard !points.isEmpty else {
            return idleGate(.insufficient(method: "eod-pool",
                                          note: "not enough history to project end-of-day",
                                          support: f.dailyPeriods.count),
                            input: input, features: f)
        }
        let point = EngineSelfEval.median(points)

        // Band: remainder-ratio normalized conformal at this cut — floored at
        // spend-so-far by construction, asymmetric for the right tail, and
        // width that tightens through the day as knowledge accrues.
        let band80 = fit.eodRemainder?.interval(fraction: fraction, point: point, spend: input.soFar, level: 0.8)
        let band50 = fit.eodRemainder?.interval(fraction: fraction, point: point, spend: input.soFar, level: 0.5)
        let support = fit.eodRemainder?.support(fraction: fraction) ?? 0

        // Confidence keyed to what the band actually says (the UX lexicon
        // pairs every confidence word with its evidence): wide-relative-to-
        // point or thin record → low; tight band on a solid record → high.
        let widthRatio = band80.map { ($0.upperBound - $0.lowerBound) / max(point, 0.01) } ?? .infinity
        let confidence: Estimate.Confidence
        if support < 10 || widthRatio > 2.5 { confidence = .low }
        else if widthRatio > 1.0 { confidence = .medium }
        else { confidence = .high }

        let note = fraction < 0.5 ? "early in the day — lean on the range" : nil
        let pooled = Estimate(value: point, interval80: band80, interval50: band50,
                              method: memberIds.count == 1 ? "eod-\(memberIds[0])" : "eod-pool",
                              confidence: confidence, support: support, note: note)
        return idleGate(pooled, input: input, features: f)
    }

    // MARK: - Rate-limit outlook

    static func rateLimitOutlook(_ f: EngineFeatures, _ fit: Fit, windowKey key: String,
                                 live: LiveMeterValue? = nil) -> Estimate {
        guard let samples = f.rateLimit[key], let rf = fit.rl[key] else {
            return .insufficient(method: "rate-limit", note: "no rate-limit history yet")
        }
        let (currentOpt, _) = BurnTrajectory.segment(samples: samples, duration: rf.duration, now: f.now)
        guard let current = currentOpt?.withLive(live, duration: rf.duration) else {
            return .insufficient(method: "rate-limit", note: "no live cycle")
        }
        let model = rf.roster.first { $0.id == rf.resolvedId }
        guard let model, let projection = model.fit(current) else {
            return .insufficient(method: "rate-limit", note: "too early in the cycle to project", support: rf.historyCount)
        }
        // The displayed value: anchored to the live value and clamped, the
        // same function the record and the residuals are scored with.
        let point = BurnTrajectory.displayedAtReset(projection, partial: current)
        // Band from the stratum matching where we are in this cycle (early/
        // late × weekday/weekend), pooled fallback when the stratum was thin.
        // Centred on the displayed value, because that is what its residuals
        // are measured from.
        let cutFraction = current.durationHours > 0 ? current.nowHours / current.durationHours : 1
        let calibrator = Self.rlCalibrator(rf, cutFraction: cutFraction, cycleStart: current.cycleStart, calendar: f.calendar)
        let minResiduals = EngineParams.current.conformalMinResiduals
        let band80 = calibrator?.interval(around: point, level: 0.8, minResiduals: minResiduals)
            .map { clampPct($0, floor: current.usedNow) }
        let band50 = calibrator?.interval(around: point, level: 0.5, minResiduals: minResiduals)
            .map { clampPct($0, floor: current.usedNow) }

        let confidence: Estimate.Confidence
        if rf.historyCount < 3 { confidence = .low }
        else if current.durationHours > 0 && current.nowHours / current.durationHours < 0.3 { confidence = .low }
        else { confidence = .medium }

        // P(hitting 100%) is unlearnable for this user (one cap-hit in ~80 5h
        // cycles): never assert a hit, just flag it as rare when the projection
        // and history both sit low.
        let note = point < 60 ? "hitting the cap is rare for you" : nil
        return Estimate(value: point, interval80: band80, interval50: band50,
                        method: "rl-\(model.id)", confidence: confidence,
                        support: rf.historyCount, note: note)
    }

    // MARK: - Burn outlook + trajectories (the chart / hero-tile / warning surface)

    /// "Will I hit the cap, and when" for one rate-limit window — the answer
    /// behind the hero tiles, the burn-rate notification, and the chart
    /// overlay's crossing marker. Unlike the old per-view math (a 90-minute
    /// linear slope for 5h, a recency-weighted slope for 7d), the crossing here
    /// comes from the engine's *selected* model for the window — for 7d that's
    /// typically the diurnal shape, which knows an overnight/weekend lull is
    /// coming and stops projecting "limit tonight" from one busy afternoon.
    public struct BurnOutlook: Sendable, Equatable {
        /// Descriptive recent slope (pp/hour) — "what just happened", so the
        /// user can sanity-check the number against their own activity.
        /// First-to-last over a per-window lookback (90 min for 5h, 24 h for 7d).
        ///
        /// Nil when the readings since the last gap in coverage span less
        /// than `ReadingCoverage.minRateSpan` (#421): the rate is unknown,
        /// not 0. A 0 here reached `pacer gate` as a measured burn of zero
        /// right after a lapsed login came back at 98%, and its safe limit
        /// went to 99 with no padding instead of the unknown-burn 98; the
        /// rotation controller took it as 0 instead of assuming a burn; the
        /// card's chip called the window quiet.
        public let slopePercentPerHour: Double?
        /// First instant the selected model's projection crosses 100%, strictly
        /// before the reset. nil = the window resets first (or no signal).
        public let projectedFullAt: Date?
        public let etaSeconds: TimeInterval?
        /// Earliest-plausible crossing (the upper conformal band's crossing —
        /// "could hit as early as") and latest-plausible (lower band's). Nil
        /// when the shifted curve never crosses before reset, and BOTH nil
        /// when the calibrator lacks the residuals for an honest band
        /// (`gatedQuantile` declined) — detail surfaces then show the point
        /// alone instead of a saturated worst-case range.
        public let projectedFullAtEarliest: Date?
        public let projectedFullAtLatest: Date?
        public let usedPct: Double
        public let resetsAt: Date
        /// Upward shift that pinned the model curve to the live reading —
        /// recorded into prediction snapshots so a replay can separate model
        /// error from anchoring.
        public let anchorShift: Double
        /// Stable id of the model that produced the crossing (for affordances).
        public let method: String
        /// Natural-frequency facts over completed cycles, for honest risk
        /// copy: "topped 90% in N of M cycles — hit the cap H times".
        public let cyclesObserved: Int
        public let cyclesPeakOver90: Int
        public let cyclesHit100: Int
        /// Whether this refit's evidence supports CLAIMING a hit before the
        /// reset (#304): the latest-plausible crossing exists (the curve
        /// shifted by its own calibrated q10 still reaches 100 before the
        /// reset; the point crossing when no band is stated), and the window
        /// is at least `BurnRate.warningUsedFloor` used. A point crossing alone
        /// was claimed in red, and 130 of 149 such 5-hour cycles never reached
        /// 99%: most were an early burst extrapolated over hours.
        public let hitClaimable: Bool
        /// The claim also held on the previous refit of the same cycle, the
        /// confirmation the burn alerts always required, now shared by the
        /// chip and the menu-bar caption.
        public let claimConfirmed: Bool
        /// The red "limit in …" claim: claimable and confirmed. Every surface
        /// that says it (chip, menu bar, alert) reads this one.
        public var willHitLimitBeforeReset: Bool { hitClaimable && claimConfirmed }

        /// Why a crossing the line shows is said as "may hit limit" rather
        /// than claimed. Without it the chip fell through to the at-reset
        /// value, which the line's own crossing clamps to 100: a window at
        /// 46% read "≈100% at reset", the limit stated as the reset's problem.
        public enum HitWithheld: Sendable, Equatable {
            /// Under `BurnRate.warningUsedFloor` used. An early burst
            /// extrapolated over hours is what most unconfirmed claims were.
            case earlyInWindow
            /// The slow end of the calibrated range (the line shifted by its
            /// own q10) still resets first.
            case slowEndResetsFirst
            /// Claimable on this refit, not yet on the one before.
            case unconfirmed
        }

        /// Nil when nothing crosses before the reset, or when the crossing is
        /// claimed outright.
        public var hitWithheld: HitWithheld? {
            guard projectedFullAt != nil, !willHitLimitBeforeReset else { return nil }
            if usedPct < BurnRate.warningUsedFloor { return .earlyInWindow }
            if !hitClaimable { return .slowEndResetsFirst }
            return .unconfirmed
        }
    }

    /// `live` is the live meter's value for this window (#318): the outlook
    /// starts from it rather than the last reading. Nil asks as before.
    public func burnOutlook(window: RateLimitWindowKind, live: LiveMeterValue? = nil) -> BurnOutlook? {
        guard let f = features else { return nil }
        return Self.burnOutlook(f, fit, windowKey: window.rawValue, live: live)
    }

    /// Generic sibling keyed by window identity — for scoped per-model windows.
    public func burnOutlook(windowKey key: String, live: LiveMeterValue? = nil) -> BurnOutlook? {
        guard let f = features else { return nil }
        return Self.burnOutlook(f, fit, windowKey: key, live: live)
    }

    static func burnOutlook(_ f: EngineFeatures, _ fit: Fit, windowKey key: String,
                            live: LiveMeterValue? = nil) -> BurnOutlook? {
        guard let samples = f.rateLimit[key], let rf = fit.rl[key] else { return nil }
        let (currentOpt, _) = BurnTrajectory.segment(samples: samples, duration: rf.duration, now: f.now)
        guard let current = currentOpt?.withLive(live, duration: rf.duration), current.resetsAt > f.now
        else { return nil }

        // Descriptive slope over the recent lookback (clamped to this cycle so
        // a reset boundary can't produce a bogus negative). Session-cadence
        // windows read a 90-min lookback, weekly-cadence ones 24 h — derived
        // from the window's duration so it's identical for the fixed 5h/7d
        // blocks and correct for any scoped window.
        let lookback: TimeInterval = WindowSpec.isWeeklyScale(duration: rf.duration) ? 24 * 3600 : 90 * 60
        // Only the readings since the last gap in coverage (#421): across a
        // gap the climb is known and its timing is not, and the weekly 24 h
        // reach would spread a jump that landed in one poll across the day.
        // This is also the slope `pacer gate` falls back on when the recent
        // burn has no rate yet. The window's 0% at `cycleStart`
        // (`PartialCycle`) is cut the same way when the first poll came more
        // than `maxGap` after it.
        let cutoff = max(current.cycleStart, f.now.addingTimeInterval(-lookback))
        let recent = ReadingCoverage.continuousRun(current.samples.filter { $0.at >= cutoff }, at: \.at)
        var slope: Double?
        if let first = recent.first, let last = recent.last,
           last.at.timeIntervalSince(first.at) >= ReadingCoverage.minRateSpan {
            slope = (last.usedPercentage - first.usedPercentage)
                / (last.at.timeIntervalSince(first.at) / 3600)
        }

        let model = rf.roster.first { $0.id == rf.resolvedId }
        guard let model, let projection = model.fit(current) else {
            return BurnOutlook(slopePercentPerHour: slope, projectedFullAt: nil, etaSeconds: nil,
                               projectedFullAtEarliest: nil, projectedFullAtLatest: nil,
                               usedPct: current.usedNow, resetsAt: current.resetsAt,
                               anchorShift: 0, method: "none",
                               cyclesObserved: rf.cyclesObserved,
                               cyclesPeakOver90: rf.cyclesPeakOver90, cyclesHit100: rf.cyclesHit100,
                               hitClaimable: false, claimConfirmed: false)
        }
        // Anchor the curve to the live value: the smoothed fits (recency-
        // weighted, saturating) deliberately sit under a spiking last sample,
        // so the raw projection can start BELOW where the user currently is —
        // which on the chart reads as the forecast dipping under the dot.
        // Shift up only, never down.
        let anchor = max(0, current.usedNow - projection(f.now))

        // Crossings before the reset, walked in 5-minute steps (the sampling
        // cadence — finer adds nothing). The point crossing comes from the
        // model curve; the earliest/latest plausible from the curve shifted by
        // the stratified conformal band (monotone inversion: P(hit by t) =
        // P(U(t) ≥ 100), so the band's crossings ARE the hit-time range).
        // Already-at-100% suppresses the ETA: the tile shows the state directly.
        var crossing: Date?, earliest: Date?, latest: Date?
        var loShift: Double?
        if current.usedNow < 100 {
            let cutFraction = current.durationHours > 0 ? current.nowHours / current.durationHours : 1
            let calibrator = Self.rlCalibrator(rf, cutFraction: cutFraction, cycleStart: current.cycleStart, calendar: f.calendar)
            // Band shifts are GATED on residual count (mirrors `interval()`):
            // a 7-day calibrator built from ~5 completed cycles saturates to
            // its most extreme residual and the "range" degenerates to
            // "5 min – 32 hr". No honest band ⇒ earliest/latest stay nil and
            // the surfaces show the point crossing alone.
            let minResiduals = EngineParams.current.conformalMinResiduals
            let hiShift = calibrator?.gatedQuantile(0.9, minResiduals: minResiduals)   // upper band → earliest plausible
            loShift = calibrator?.gatedQuantile(0.1, minResiduals: minResiduals)   // lower band → latest plausible
            var t = f.now.addingTimeInterval(5 * 60)
            while t <= current.resetsAt {
                let p = projection(t) + anchor
                if let hiShift, earliest == nil, p + max(hiShift, 0) >= 100 { earliest = t }
                if crossing == nil, p >= 100 { crossing = t }
                if let loShift, latest == nil, p + min(loShift, 0) >= 100 { latest = t }
                if earliest != nil || hiShift == nil, crossing != nil, latest != nil || loShift == nil { break }
                t = t.addingTimeInterval(5 * 60)
            }
        }
        // The claim gate (#304). Measured on the owner's store at refit-like
        // spacing: per 5-hour cycle, claim precision 17% → 32% with every cycle
        // that reached the cap still claimed.
        let hitClaimable = current.usedNow >= BurnRate.warningUsedFloor
            && (loShift != nil ? latest != nil : crossing != nil)
        let streak = rf.claimStreak
        let claimConfirmed = streak?.period == EngineSelfEval.periodKeyRL(current.resetsAt)
            && (streak?.count ?? 0) >= Self.claimConfirmRefits
        return BurnOutlook(
            slopePercentPerHour: slope,
            projectedFullAt: crossing,
            etaSeconds: crossing.map { $0.timeIntervalSince(f.now) },
            projectedFullAtEarliest: earliest,
            projectedFullAtLatest: latest,
            usedPct: current.usedNow,
            resetsAt: current.resetsAt,
            anchorShift: anchor,
            method: model.id,
            cyclesObserved: rf.cyclesObserved,
            cyclesPeakOver90: rf.cyclesPeakOver90,
            cyclesHit100: rf.cyclesHit100,
            hitClaimable: hitClaimable, claimConfirmed: claimConfirmed)
    }

    /// Consecutive refits a hit claim must hold before it is said (#304), the
    /// same k the burn alerts used on their own.
    static let claimConfirmRefits = 2

    /// Carry each window's claim streak from the previous refit into the new
    /// fit: +1 while the claim holds in the same cycle, restarting on a new
    /// cycle, cleared when it lapses.
    static func carryClaimStreaks(_ f: EngineFeatures, into newFit: Fit, from previous: Fit) -> Fit {
        var out = newFit
        for key in newFit.rl.keys {
            guard let o = burnOutlook(f, newFit, windowKey: key), o.hitClaimable else {
                out.rl[key]?.claimStreak = nil
                continue
            }
            let period = EngineSelfEval.periodKeyRL(o.resetsAt)
            let prior = previous.rl[key]?.claimStreak
            out.rl[key]?.claimStreak = (period, prior?.period == period ? prior!.count + 1 : 1)
        }
        return out
    }

    /// The calibrator for a cycle position: its stratum's, else pooled.
    static func rlCalibrator(_ rf: RateLimitFit, cutFraction: Double, cycleStart: Date, calendar: Calendar) -> ConformalCalibrator? {
        let key = rlStratum(cutFraction: cutFraction, cycleStart: cycleStart, calendar: calendar)
        return rf.calibrators[key] ?? rf.calibrators["pooled"]
    }

    /// The compact outlook export the widgets read (they can't reach this
    /// actor from their process). Trajectories downsampled to ≤24 points and
    /// already truncated at the crossing.
    public func snapshot() -> EngineSnapshot {
        func windowOutlook(key: String) -> EngineSnapshot.WindowOutlook? {
            guard let f = features, let o = Self.burnOutlook(f, fit, windowKey: key) else { return nil }
            let end = Self.rateLimitOutlook(f, fit, windowKey: key)
            let selected = Self.rateLimitTrajectories(f, fit, windowKey: key, accuracy: nil, sampleCount: 24)
                .first { $0.isSelected }
            return EngineSnapshot.WindowOutlook(
                usedPct: o.usedPct,
                endPct: end.isInsufficient ? nil : end.value,
                endLoPct: end.interval80?.lowerBound,
                endHiPct: end.interval80?.upperBound,
                crossingUnix: o.projectedFullAt?.timeIntervalSince1970,
                resetsUnix: o.resetsAt.timeIntervalSince1970,
                trajectory: (selected?.trajectory.points ?? []).map {
                    .init(t: $0.at.timeIntervalSince1970, v: $0.usedPercentage)
                },
                burnPctPerHour: o.slopePercentPerHour,
                hitClaimed: o.willHitLimitBeforeReset)
        }
        // Scoped per-model windows: one outlook per discovered scoped spec that
        // still has a live cycle, keyed by identity so a widget can match it to
        // a live row. Same forecast bundle as the fixed windows.
        func scopedOutlooks() -> [EngineSnapshot.ScopedWindowOutlook]? {
            guard let f = features else { return nil }
            let out: [EngineSnapshot.ScopedWindowOutlook] = f.windows.compactMap { spec in
                guard case let .scoped(identity, group, _, _, _) = spec.origin,
                      let o = windowOutlook(key: spec.key) else { return nil }
                return EngineSnapshot.ScopedWindowOutlook(
                    identity: identity, displayName: spec.displayName, group: group,
                    isActive: f.activeScopedIdentities.contains(identity), outlook: o)
            }
            return out.isEmpty ? nil : out
        }
        func costOutlook() -> EngineSnapshot.CostOutlook? {
            guard let f = features else { return nil }
            let today = Self.projectedCostToday(f, fit)
            let month = MonthlyProjector.project(dailyCosts: f.dailyCosts, now: f.now, calendar: f.calendar)
            let pace = Self.pace(f, fit)
            return EngineSnapshot.CostOutlook(
                projectedTodayUSD: today.isInsufficient ? nil : today.value,
                projectedTodayLoUSD: today.interval80?.lowerBound,
                projectedTodayHiUSD: today.interval80?.upperBound,
                projectedMonthUSD: month.isInsufficient ? nil : month.value,
                projectedMonthLoUSD: month.interval80?.lowerBound,
                projectedMonthHiUSD: month.interval80?.upperBound,
                pacePercentile: pace.isInsufficient ? nil : pace.value,
                paceNote: pace.isInsufficient ? nil : pace.note)
        }
        return EngineSnapshot(
            generatedUnix: Date().timeIntervalSince1970,
            fiveHour: windowOutlook(key: RateLimitWindowKind.fiveHour.rawValue),
            sevenDay: windowOutlook(key: RateLimitWindowKind.sevenDay.rawValue),
            cost: costOutlook(),
            scoped: scopedOutlooks())
    }

    /// Every candidate model's forward trajectory for a window's current cycle,
    /// paired with its realized accuracy from the persisted per-user record and
    /// flagged with the engine's selection — one source of truth for the pace
    /// chart's overlay (take the selected one) and the compare-models sheet
    /// (show them all).
    public func rateLimitTrajectories(window: RateLimitWindowKind,
                                      live: LiveMeterValue? = nil) -> [BurnTrajectory.ScoredTrajectory] {
        rateLimitTrajectories(windowKey: window.rawValue, live: live)
    }

    /// Generic sibling keyed by window identity — for scoped per-model windows.
    /// `live` as for `burnOutlook`.
    public func rateLimitTrajectories(windowKey key: String,
                                      live: LiveMeterValue? = nil) -> [BurnTrajectory.ScoredTrajectory] {
        guard let f = features else { return [] }
        let accuracy = accuracyBySurface[EngineSelfEval.rlSurface(key)]
        return Self.rateLimitTrajectories(f, fit, windowKey: key, accuracy: accuracy, live: live)
    }

    static func rateLimitTrajectories(
        _ f: EngineFeatures, _ fit: Fit, windowKey key: String,
        accuracy: EngineSelfEval.Accuracy?, sampleCount: Int = 48, live: LiveMeterValue? = nil
    ) -> [BurnTrajectory.ScoredTrajectory] {
        guard let samples = f.rateLimit[key], let rf = fit.rl[key] else { return [] }
        let (currentOpt, _) = BurnTrajectory.segment(samples: samples, duration: rf.duration, now: f.now)
        guard let current = currentOpt?.withLive(live, duration: rf.duration) else { return [] }
        let span = current.resetsAt.timeIntervalSince(f.now)
        guard span > 0 else { return [] }

        let statFor = { (id: String) -> EngineSelfEval.Accuracy.MethodStat? in
            accuracy?.methods.first { $0.method == id }
        }
        let scored: [BurnTrajectory.ScoredTrajectory] = rf.roster.compactMap { model in
            scoredTrajectory(model, f, current: current, sampleCount: sampleCount, stat: statFor(model.id),
                             isSelected: model.id == rf.resolvedId)
        }

        // `isSelected` is the model `makeFit` resolved for this cycle, the
        // same one the outlook, the estimate, the band and the trail use
        // (`resolveModel`, #301). The chart used to run its own fallback here
        // when the selected model declined, so it drew a line no chip
        // described.
        //
        // Every model the window knows follows, the roster and any method its
        // record holds, each that has no line this cycle flagged with why
        // (#307). The sheet listed only the models that fit, so its rows came
        // and went with the cycle.
        let fitted = Set(scored.map(\.modelId))
        let recorded = Set(accuracy?.methods.map(\.method) ?? [])
        let known = rf.knownIds
            .filter { id in rf.roster.contains { $0.id == id } || recorded.contains(id) }
        let complexities = rf.complexities
        let unavailable = known.filter { !fitted.contains($0) }.map { id -> BurnTrajectory.ScoredTrajectory in
            let stat = statFor(id)
            return BurnTrajectory.ScoredTrajectory(
                modelId: id, complexity: complexities[id] ?? 3,
                trajectory: .init(modelId: id, points: [], crossesFullAt: nil),
                typicalAbsError: stat?.typicalAbsError ?? .infinity,
                coverage: stat == nil ? 0 : 1, isSelected: false,
                unavailableReason: rf.arenaIds.contains(id)
                    ? Self.arenaUnavailableReason(rf, id: id)
                    : Self.unavailableReason(inRoster: rf.roster.contains { $0.id == id }, current: current))
        }
        return scored + unavailable
    }

    /// One model's forward line for the live cycle, as the compare sheet and
    /// the pace chart draw it: anchored up to the live value, walked for the
    /// cap crossing, floored at the reading. Nil when the model declines.
    static func scoredTrajectory(
        _ model: BurnTrajectory.Model, _ f: EngineFeatures, current: BurnTrajectory.PartialCycle, sampleCount: Int,
        stat: EngineSelfEval.Accuracy.MethodStat?, isSelected: Bool
    ) -> BurnTrajectory.ScoredTrajectory? {
        let span = current.resetsAt.timeIntervalSince(f.now)
        guard span > 0 else { return nil }
        guard let projection = model.fit(current) else { return nil }
        // Anchor to the live value (same rule as `burnOutlook`): smoothed
        // fits sit under a spiking last sample, and an un-anchored curve
        // starts BELOW the user's current dot on the chart. Shift up only.
        let anchor = max(0, current.usedNow - projection(f.now))
        // Crossing walked at the 5-minute sampling cadence — same walk as
        // `burnOutlook`, so the chart's marker and the tile's ETA agree.
        var crossing: Date?
        if current.usedNow < 100 {
            var t = f.now.addingTimeInterval(5 * 60)
            while t <= current.resetsAt {
                if projection(t) + anchor >= 100 { crossing = t; break }
                t = t.addingTimeInterval(5 * 60)
            }
        }
        // The trajectory ENDS at the crossing: a dashed line pinned at
        // 100% for the rest of the window is noise — the curve already
        // said everything at the moment it touched the cap. The first
        // point is pinned to the live value so the dashed line continues
        // the solid one without a step.
        var points: [BurnTrajectory.Sample] = [.init(at: f.now, usedPercentage: current.usedNow)]
        for i in 1...sampleCount {
            let date = f.now.addingTimeInterval(span * Double(i) / Double(sampleCount))
            if let crossing, date >= crossing {
                points.append(.init(at: crossing, usedPercentage: 100))
                break
            }
            // Floored at the live reading, as the shown value is
            // (`BurnTrajectory.displayedAtReset`): a meter does not fall
            // inside a window, and a fit whose slope turned negative (the
            // Kalman filter after a jump then a flat stretch, #312) drew a
            // line falling to 22% under a 60% reading. Now every line ends
            // at the value that model would show.
            points.append(.init(at: date, usedPercentage: min(100, max(current.usedNow, projection(date) + anchor))))
        }
        return BurnTrajectory.ScoredTrajectory(
            modelId: model.id, complexity: model.complexity,
            trajectory: .init(modelId: model.id, points: points, crossesFullAt: crossing),
            typicalAbsError: stat?.typicalAbsError ?? .infinity,
            coverage: stat == nil ? 0 : 1,
            isSelected: isSelected)
    }

    /// Why a known model has no line this cycle: the conditions its `fit`
    /// declines on, in the cycle's terms. The models don't say which guard
    /// they tripped, so this reads the cycle; the wording is the fact, terse.
    static func unavailableReason(inRoster: Bool, current: BurnTrajectory.PartialCycle) -> String {
        if !inRoster { return "needs a completed cycle" }        // diurnal, with none in the window
        if current.samples.count < 3 { return "fewer than 3 readings yet" }
        if current.usedNow <= 0 { return "nothing used yet this cycle" }
        return "too early in the cycle"
    }

    // MARK: - Pace vs norm

    /// Days of history a percentile needs before it means anything. The same
    /// floor `paceVsNow` and `yesterdayRank` already use — `pace` was the one
    /// that only checked the baseline was *non-empty*, so a two-day-old account
    /// got a confident percentile computed against a single prior day. Rendered
    /// live, that read as "**a quiet Friday so far**" on the account's biggest
    /// day: $545 and 1.4M tokens.
    static let minPaceBaselineDays = 7

    static func pace(_ f: EngineFeatures, _ fit: Fit) -> Estimate {
        let projected = projectedCostToday(f, fit).value
        guard projected.isFinite, fit.dailyBaseline.count >= minPaceBaselineDays,
              let rank = UsageNorms.paceRank(value: projected, baseline: fit.dailyBaseline) else {
            return .insufficient(method: "pace-rank", note: "not enough history to judge pace",
                                 support: fit.dailyBaseline.count)
        }
        let note: String
        switch rank {
        case ..<0.25:  note = "quieter than usual"
        case ..<0.75:  note = "about normal"
        default:       note = "running hot"
        }
        let confidence: Estimate.Confidence = fit.dailyBaseline.count >= 14 ? .medium : .low
        return Estimate(value: rank, method: "pace-rank", confidence: confidence,
                        support: fit.dailyBaseline.count, note: note)
    }

    /// Spend-so-far ÷ the median historical spend **by this hour** on this
    /// day-regime. Regime-matched with a pooled fallback (same rule as the
    /// pickup forecaster); insufficient when the typical-by-now figure is too
    /// small to divide by honestly (pre-dawn — everyone's at ~$0, so any
    /// spend would read as an absurd multiple).
    static func paceVsNow(_ f: EngineFeatures) -> Estimate {
        let hour = min(23, max(0, f.calendar.component(.hour, from: f.now)))
        let regime = DayRegime.of(f.now, calendar: f.calendar)
        var regimeCums: [Double] = []
        var pooledCums: [Double] = []
        for p in f.dailyPeriods {
            guard let costs = p.cachedHourlyCosts else { continue }
            let cum = costs[0...hour].reduce(0, +)
            pooledCums.append(cum)
            if DayRegime.of(p.start, calendar: f.calendar) == regime { regimeCums.append(cum) }
        }
        let cums = regimeCums.count >= 5 ? regimeCums : pooledCums
        guard cums.count >= 7 else {
            return .insufficient(method: "pace-vs-now", note: "not enough history yet", support: cums.count)
        }
        let typicalByNow = EngineSelfEval.median(cums)
        let typicalDay = EngineSelfEval.median(cums.isEmpty ? [0] : f.dailyPeriods.map { $0.total })
        // Below ~2% of a typical day (or under a dollar) the denominator is
        // noise — a $3 pre-dawn spend shouldn't render as "40× usual".
        guard typicalByNow >= max(1.0, typicalDay * 0.02) else {
            return .insufficient(method: "pace-vs-now",
                                 note: "too early on this kind of day to compare", support: cums.count)
        }
        let soFar = f.todayElapsed.last?.cumulative ?? 0
        let ratio = soFar / typicalByNow
        return Estimate(value: ratio, method: "pace-vs-now",
                        confidence: cums.count >= 14 ? .medium : .low,
                        support: cums.count,
                        note: regime == .weekend ? "vs your usual weekend by now" : "vs your usual weekday by now")
    }

    // MARK: - Typical usage / short horizon (norm bands)

    static func typicalUsage(_ fit: Fit, weekday: Int) -> Estimate {
        guard let band = fit.normBands[weekday] else {
            return .insufficient(method: "usage-norm", note: "not enough history for a typical range")
        }
        let confidence: Estimate.Confidence = band.count >= 8 ? .medium : .low
        return Estimate(value: band.typical, interval80: band.range80, interval50: band.range50,
                        method: "usage-norm", confidence: confidence, support: band.count,
                        note: "typical for this weekday")
    }

    static func shortHorizon(_ f: EngineFeatures, _ fit: Fit) -> Estimate {
        // Next-day estimate = the personal norm band for tomorrow's weekday.
        // The research is blunt that next-day point error is a property of the
        // data (~60%), not fixable — so present the band and a low confidence.
        guard let tomorrow = f.calendar.date(byAdding: .day, value: 1, to: f.now) else {
            return .insufficient(method: "short-horizon", note: "could not resolve tomorrow")
        }
        let wd = f.calendar.component(.weekday, from: tomorrow)
        guard let band = fit.normBands[wd] else {
            return .insufficient(method: "short-horizon", note: "not enough history for a next-day estimate")
        }
        return Estimate(value: band.typical, interval80: band.range80, interval50: band.range50,
                        method: "short-horizon", confidence: .low, support: band.count,
                        note: "next-day estimate — wide by nature")
    }

    // MARK: - Fitting (pure; testable without a store)

    /// Build the per-user fit. `eodPools` are the per-cut trimmed pools
    /// resolved by `recompute` from the persisted self-eval scoreboard
    /// (empty = median-of-all-candidates, the safe cold-start prior).
    static func makeFit(_ f: EngineFeatures, eodPools: [Int: [String]] = [:], rlSelection: [String: String] = [:],
                        rlAccuracy: [String: EngineSelfEval.Accuracy] = [:], rateLimits: Bool = true,
                        rlRecords: [String: [EngineSelfEval.Record]] = [:],
                        rlRankings: [String: EngineSelfEval.RLRanking] = [:],
                        arena: ArenaEngineLink? = nil, arenaAccount: String? = nil) -> Fit {
        var fit = Fit()
        fit.eodPools = eodPools
        fit.eodRemainder = eodRemainderCalibrator(periods: f.dailyPeriods, calendar: f.calendar, pools: eodPools)

        // Norm bands + baselines from zero-filled prior complete days.
        let prior = priorDays(f)
        fit.dailyBaseline = prior.map { $0.cost }
        fit.normBands = normBands(prior)
        fit.anomaly = anomalyEstimate(prior)

        // Rate-limit fits per window — the generic window SET (fixed 5h/7d plus
        // any scoped per-model windows). Each spec carries its own `(key,
        // duration)`; the pure math below is identical across windows.
        for window in f.windows where rateLimits {
            let key = window.key
            let duration = window.duration
            guard let samples = f.rateLimit[key], !samples.isEmpty else { continue }
            let (current, history) = BurnTrajectory.segment(samples: samples, duration: duration, now: f.now)

            // The diurnal model competes on every window, the 5h block too:
            // the 2026-06 "measured null" there gets re-tested by the record
            // instead of trusted forever.
            var roster = BurnTrajectory.defaultModels
            // ...but only once there is a completed cycle to learn a shape
            // from. With none, `rateTable` is the activity prior alone, and on
            // a thin history that prior is zero in almost every (weekday, hour)
            // cell — so integrating it forward yields no growth and the model
            // draws a **flat line** through a window that is visibly climbing.
            //
            // Seen on a two-day-old account: the 7-day and weekly-scoped
            // windows projected 88% → 88% while the same windows under the
            // all-accounts scope, where a simpler model won, projected
            // 88% → 92% → 95% → 99%. A model with nothing to say should not be
            // in the tournament; its own doc comment already scopes it to
            // "rests on few completed 7-day cycles".
            if !history.isEmpty {
                let table = DiurnalBurnModel.rateTable(
                    cycles: history, calendar: f.calendar, prior: f.activityGrid)
                roster.append(DiurnalBurnModel(rate: table, calendar: f.calendar))
            }

            // Arena models join as live projections made off the actor
            // (`ArenaCachedBurnModel`): those among the pick and the next
            // ranked few (`ArenaEngineLink.compareLimit`), the models the
            // sheet draws by default, so each refit asks for a bounded number
            // of forecasts. With no ranking yet none are.
            let arenaPart = Self.arenaRoster(window: window, account: arenaAccount, arena: arena,
                                             pick: rlSelection[key], ranking: rlRankings[key])
            roster += arenaPart.models

            // Prefer the accumulated per-user track record (`rlSelection`);
            // fall back to a cold on-the-fly backtest, then a hardcoded default
            // (diurnal for weekly-cadence windows — it works off the activity
            // prior even with no completed cycles — recency-weighted for
            // session-cadence ones). The cold backtest runs ONLY when the record
            // can't pick: it scores every model over every cycle (for the
            // diurnal model that's a forward integration per scored point),
            // which is most of a refit's cost — paying it each tick when the
            // record already decided was the 1.4s refit.
            let selectedId: String
            if let learned = rlSelection[key] {
                selectedId = learned
            } else {
                let scores = BurnTrajectory.score(models: roster, cycles: history)
                selectedId = ForecastSelector.select(
                    scores: scores, policy: .init(minScoredCases: 6, minCoverage: 0.5)).id
                    ?? (WindowSpec.isWeeklyScale(duration: duration) ? "diurnal-rate" : "recency-weighted")
            }
            // Resolve what this refit SHOWS, once: every surface reads it, and
            // the band is calibrated on the model actually drawn.
            let resolvedId = Self.resolveModel(
                roster: roster, selectedId: selectedId, current: current,
                accuracy: rlAccuracy[key])
            let model = roster.first { $0.id == resolvedId }

            // Cap-hit frequency facts over completed cycles (for honest
            // natural-frequency risk phrasing in the UI): every cycle the
            // record has scored, not only the 32 days this refit read (#306).
            var finals: [String: Double] = [:]
            for r in rlRecords[key] ?? [] { finals[r.periodKey] = r.truth }
            for c in history {
                finals[EngineSelfEval.periodKeyRL(c.resetsAt)] = c.final
            }
            let over90 = finals.values.filter { $0 >= 90 }.count
            let hit100 = finals.values.filter { $0 >= 100 }.count

            var rf = RateLimitFit(
                roster: roster, selectedId: selectedId, resolvedId: resolvedId,
                calibrators: model.map {
                    stratifiedRLCalibrators(model: $0, history: history, duration: duration, calendar: f.calendar,
                                            records: rlRecords[key] ?? [],
                                            grading: rlRankings[key]?.grading ?? EngineSelfEval.rlGrading)
                } ?? [:],
                duration: duration, historyCount: finals.count,
                cyclesObserved: finals.count, cyclesPeakOver90: over90, cyclesHit100: hit100)
            if let binding = arenaPart.binding, let arena {
                rf.arenaIds = arenaPart.models.map(\.id)
                rf.knownIds = RateLimitRoster.engineIds + rf.arenaIds
                rf.complexities = Self.rlComplexities(arena: arena.roster)
                rf.arenaBinding = binding
                rf.arenaCache = arena.cache
            }
            fit.rl[key] = rf
        }
        return fit
    }

    /// How far through its window the live cycle is (0…1), the point ranking
    /// is matched to (`EngineSelfEval.cutWeight`); nil when there is none.
    static func liveFraction(_ f: EngineFeatures, window: WindowSpec) -> Double? {
        guard let samples = f.rateLimit[window.key] else { return nil }
        let (current, _) = BurnTrajectory.segment(samples: samples, duration: window.duration, now: f.now)
        guard let current, current.durationHours > 0 else { return nil }
        return min(1, max(0, current.nowHours / current.durationHours))
    }

    /// The methods that compete on `window`: the engine's, and the arena
    /// models that forecast its meter and can run on this Mac (every pinned
    /// weight here). Without the runtime (the first refit of a launch, the
    /// off-screen render) the app's roster and weights stand in, so the
    /// ranking, the pick and the sheet are the app's; the pick's line is a
    /// stand-in until a runtime makes its projection, as in the app before
    /// it lands.
    static func rlCandidates(window: WindowSpec, arena: ArenaEngineLink?) -> Set<String> {
        var out = Set(RateLimitRoster.engineIds)
        guard let target = RateLimitRoster.arenaTarget(window: window) else { return out }
        let roster = arena?.roster ?? standardRoster
        let present: (ArenaModelSpec) -> Bool = arena?.weightsPresent ?? { standardPresence.present($0) }
        for spec in roster.specs(for: target) where present(spec) { out.insert(spec.name) }
        return out
    }

    /// The app's roster and its weights check, for an engine with no runtime.
    static let standardRoster = ArenaRoster.standard
    static let standardPresence = ArenaWeightsPresence(roster: standardRoster, weights: ArenaRuntime.defaultWeights)

    /// The model a window shows this refit (#301): the selected one when it
    /// can fit the live cycle, else the best-recorded model that can: the
    /// lowest typical error, then the simpler model, the scoreboard's tie rule.
    ///
    /// The selected model declines routinely: diurnal-rate before 5% of the
    /// expected activity has happened, saturating at 0%. Only the chart used to
    /// fall back, so the at-reset value, ETA, band and chip were missing for
    /// 24.7% of one account's live 5-hour minutes while a dashed line was drawn.
    /// With no live cycle there is nothing to fit, so the selection stands.
    static func resolveModel(roster: [any BurnTrajectory.Model], selectedId: String,
                             current: BurnTrajectory.PartialCycle?,
                             accuracy: EngineSelfEval.Accuracy?) -> String? {
        guard let current else { return roster.contains { $0.id == selectedId } ? selectedId : roster.first?.id }
        if let selected = roster.first(where: { $0.id == selectedId }), selected.fit(current) != nil {
            return selectedId
        }
        func rank(_ m: any BurnTrajectory.Model) -> (Double, Int) {
            let stat = accuracy?.methods.first { $0.method == m.id }
            return (stat?.typicalAbsError ?? .infinity, m.complexity)
        }
        return roster.filter { $0.fit(current) != nil }.min { rank($0) < rank($1) }?.id
    }

    /// Remainder-ratio conformal calibration: walk-forward of the SAME pooled
    /// pipeline the live answer uses (per-cut members, median of projections),
    /// one nonnegative score per (day, cut). Leak-free — each day's pipeline
    /// is fit only on earlier days.
    static func eodRemainderCalibrator(
        periods: [ForecastInput.PriorPeriod],
        calendar: Calendar,
        pools: [Int: [String]]
    ) -> RemainderConformal {
        let sorted = periods.sorted { $0.start < $1.start }
        let candidates = EngineSelfEval.eodCandidates
        let cuts = EngineSelfEval.cutFractions
        return RemainderConformal.calibrate(
            dayCount: sorted.count,
            cutFractions: cuts,
            truth: { sorted[$0].total },
            pointAndSpend: { di, cf in
                let p = sorted[di]
                let priors = Array(sorted[0..<di])
                guard !priors.isEmpty else { return nil }
                let now = p.start.addingTimeInterval(86400 * cf)
                let elapsed = p.points.filter { $0.at <= now }
                let input = ForecastInput(now: now, periodStart: p.start,
                                          periodEnd: p.start.addingTimeInterval(86400),
                                          calendar: calendar, elapsed: elapsed, priorPeriods: priors)
                let ci = cuts.enumerated().min { abs($0.element - cf) < abs($1.element - cf) }?.offset
                let memberIds = ci.flatMap { pools[$0] } ?? candidates.map { $0.id }
                let pts = memberIds.compactMap { id -> Double? in
                    guard let cand = candidates.first(where: { $0.id == id }),
                          let v = cand.projectTotal(input), v.isFinite, v > 0 else { return nil }
                    return v
                }
                guard !pts.isEmpty else { return nil }
                return (EngineSelfEval.median(pts), input.soFar)
            })
    }

    /// Don't scale a near-done quiet day up by a back-loaded weekday shape.
    /// When the rest of today is typically idle *and* there's been no recent
    /// arrival, the day is effectively done — project end-of-day at what's
    /// already been spent (it can only edge up), rather than dividing a small
    /// spend by a small fraction and exploding. This is the EOD idle/done gate
    /// the activity-grid feature unlocks (deferred from PR3 for lack of the
    /// arrival stream).
    static let doneRemainingShareThreshold = 0.05
    static let doneIdleMinutes: Double = 120

    static func idleGate(_ scaled: Estimate, input: ForecastInput, features f: EngineFeatures) -> Estimate {
        let soFar = input.soFar
        guard soFar > 0 else { return scaled }
        let weekday = f.calendar.component(.weekday, from: f.now) - 1
        let hour = f.calendar.component(.hour, from: f.now)
        let remaining = EngineFeatures.remainingActivityShare(f.activityGrid, weekday: weekday, afterHour: hour)
        let idleMinutes = f.lastArrivalAt.map { f.now.timeIntervalSince($0) / 60 } ?? .infinity
        guard remaining < doneRemainingShareThreshold, idleMinutes > doneIdleMinutes else { return scaled }

        // Held estimate: the day can only edge up by the tiny remaining share.
        let hi = max(soFar * (1 + max(remaining, 0)), soFar)
        return Estimate(
            value: soFar,
            interval80: soFar...hi,
            interval50: soFar...(soFar * (1 + remaining / 2)),
            method: "eod-done-gate",
            confidence: scaled.isInsufficient ? .low : scaled.confidence,
            support: f.dailyPeriods.count,
            note: "today looks done — held at spend so far")
    }

    // MARK: - Norm / baseline helpers

    struct DayPoint { let weekday: Int; let cost: Double }

    /// Prior complete days (strictly before today), zero-filled over gap days,
    /// oldest → newest. Missing day = $0 is load-bearing (the anomalies on this
    /// user are lulls, not spikes), so gaps are real zeros, not skipped.
    static func priorDays(_ f: EngineFeatures) -> [DayPoint] {
        // The day enumeration lives in `DailyBaseline` so a *scoped* caller can
        // rank one account's days by the same rule — see its doc comment.
        DailyBaseline.priorDays(costsByDay: f.dailyCosts, now: f.now, calendar: f.calendar)
            .map { DayPoint(weekday: f.calendar.component(.weekday, from: $0.day), cost: $0.cost) }
    }

    static func normBands(_ prior: [DayPoint]) -> [Int: UsageNorms.Band] {
        guard !prior.isEmpty else { return [:] }
        let samples = prior.map { (key: String($0.weekday), value: $0.cost) }
        let byKey = UsageNorms.bands(samples)
        var out: [Int: UsageNorms.Band] = [:]
        for (k, band) in byKey { if let wd = Int(k) { out[wd] = band } }
        return out
    }

    static func anomalyEstimate(_ prior: [DayPoint]) -> Estimate {
        guard let test = prior.last else {
            return .insufficient(method: "anomaly-z", note: "no complete day to judge yet")
        }
        let baseline = prior.dropLast().map { $0.cost }
        guard baseline.count >= 14 else {
            return .insufficient(method: "anomaly-z",
                                 note: "not enough history to judge what's normal yet",
                                 support: baseline.count)
        }
        let z = UsageNorms.anomalyZ(value: test.cost, baseline: baseline)
        let verdict = UsageNorms.classify(z: z)
        let note: String
        switch verdict {
        case .lull:   note = "lull — unusually quiet"
        case .spike:  note = "spike — unusually busy"
        case .normal: note = "normal"
        }
        return Estimate(value: z, method: "anomaly-z", confidence: .medium,
                        support: baseline.count, note: note)
    }

    /// Additive conformal calibrator for a rate-limit model: walk-forward over
    /// completed cycles, projecting the final at each cut, residual = truth −
    /// projection (percentage points).
    /// Stratum key for a rate-limit cut: window phase (early/late at half the
    /// cycle) × day regime of the cycle's start. Validated on the real store:
    /// early-weekday coverage moved 0.64 → 0.80 with stratification while thin
    /// weekend strata correctly fall back to pooled.
    static func rlStratum(cutFraction: Double, cycleStart: Date, calendar: Calendar) -> String {
        let phase = cutFraction < 0.5 ? "early" : "late"
        let regime = DayRegime.of(cycleStart, calendar: calendar)
        return "\(phase)|\(regime.rawValue)"
    }
    /// A stratum needs this many scores to stand alone; thinner ones pool.
    /// Lives in `EngineParams` (the versioned, harness-sweepable set).
    static var rlStratumMinScores: Int { EngineParams.current.rlStratumMinScores }

    /// Stratified additive conformal calibrators for a rate-limit model:
    /// walk-forward over completed cycles, residual = truth − projection
    /// (percentage points), bucketed by `rlStratum` with a `"pooled"` fallback
    /// always present.
    ///
    /// **Per-cycle blocks below `conformalBlockMinCycles`:** residuals from
    /// one cycle's eight cuts are strongly correlated (a heavy week blows all
    /// of them at once), so counting them separately overstates the effective
    /// sample — on the 7d window's thin history that produced 80% bands with
    /// 12% realized coverage. With few cycles each cycle therefore
    /// contributes its MEDIAN residual per bucket (effective n = cycles,
    /// honest); with plentiful cycles the within-cycle spread is real tail
    /// information and per-cut counting resumes (5h holds 0.785 coverage).
    /// Validated fold-robust in research/harness (2026-07-06).
    ///
    /// **From the record as well as the refit's history (#306).** A refit
    /// reads 32 days, so a weekly window's calibrator could never hold more
    /// than ~4 cycles, short of the 8-residual gate forever: the 7-day window
    /// stated a band in 0.17% of snapshots, per-model weekly windows in none.
    /// Since #300 a v2 record row's `predicted` IS the displayed value, so
    /// `truth − predicted` is exactly this residual: the record's rows for
    /// `model` add every cycle it has scored. Where both cover a cycle they
    /// agree by construction; the record's row is used.
    static func stratifiedRLCalibrators(
        model: any BurnTrajectory.Model,
        history: [BurnTrajectory.Cycle],
        duration: TimeInterval,
        calendar: Calendar,
        records: [EngineSelfEval.Record] = [],
        grading: EngineSelfEval.RLGrading = EngineSelfEval.rlGrading
    ) -> [String: ConformalCalibrator] {
        // The grading's cuts inside 0.2–0.9 of the window: the range the
        // bands' coverage was validated on (eight cuts, 2026-07). The cuts
        // the current grading adds at the ends (0.1, 0.175, 0.925) feed
        // ranking; a cycle's first tenth overshoots wildly and would widen
        // every early band, so they stay out of it until the harness
        // re-validates coverage with them.
        let cutFractions = grading.cuts.filter { Self.isBandCut($0) }
        // (period, cut) → (cycle start, residual), from the history walk, then
        // overridden and extended by the record.
        var cases: [String: [Double: (cycleStart: Date, residual: Double)]] = [:]
        for cycle in history {
            // The record's rule (#424): no residual where there is no grade,
            // at a cut inside a gap.
            guard let trueFinal = cycle.gradedFinal else { continue }
            let period = EngineSelfEval.periodKeyRL(cycle.resetsAt)
            for cf in cutFractions {
                let cutNow = cycle.cycleStart.addingTimeInterval(duration * cf)
                guard let seen = cycle.gradedReadings(at: cutNow) else { continue }
                let partial = BurnTrajectory.PartialCycle(
                    samples: seen, now: cutNow, cycleStart: cycle.cycleStart, resetsAt: cycle.resetsAt)
                guard let projection = model.fit(partial) else { continue }
                // Measured from the displayed value, which is what the band is
                // centred on (#300).
                let residual = trueFinal - BurnTrajectory.displayedAtReset(projection, partial: partial)
                cases[period, default: [:]][cf] = (cycle.cycleStart, residual)
            }
        }
        for r in records where r.method == model.id && r.truth > 0 && grading.contains(bucket: r.bucket) {
            guard let cf = EngineSelfEval.rlCutFraction(r.bucket), Self.isBandCut(cf),
                  let reset = EngineSelfEval.periodDateRL(r.periodKey) else { continue }
            cases[r.periodKey, default: [:]][cf] = (reset.addingTimeInterval(-duration), r.truth - r.predicted)
        }
        return rlCalibrators(cases: cases, calendar: calendar)
    }

    /// The stratified calibrators from residual cases, `(period, cut) →
    /// (cycle start, residual)` (`stratifiedRLCalibrators`; the band coverage
    /// check-in builds them walk-forward, `bandCoverage`).
    static func rlCalibrators(cases: [String: [Double: (cycleStart: Date, residual: Double)]],
                              calendar: Calendar) -> [String: ConformalCalibrator] {
        // Cycles in time order: the block rule groups by cycle.
        let periods = cases.keys.sorted()
        var byStratum: [String: [(cycle: Int, residual: Double)]] = [:]
        var pooled: [(cycle: Int, residual: Double)] = []
        for (ci, period) in periods.enumerated() {
            for (cf, c) in cases[period]!.sorted(by: { $0.key < $1.key }) {
                pooled.append((ci, c.residual))
                byStratum[rlStratum(cutFraction: cf, cycleStart: c.cycleStart, calendar: calendar), default: []]
                    .append((ci, c.residual))
            }
        }
        let blocks = periods.count < EngineParams.current.conformalBlockMinCycles
        func residuals(_ pairs: [(cycle: Int, residual: Double)]) -> [Double] {
            guard blocks else { return pairs.map { $0.residual } }
            let byCycle = Dictionary(grouping: pairs, by: { $0.cycle })
            return byCycle.values.map { EngineSelfEval.median($0.map { $0.residual }) }
        }
        var out: [String: ConformalCalibrator] = ["pooled": ConformalCalibrator(mode: .additive, residuals: residuals(pooled))]
        for (key, pairs) in byStratum {
            let rs = residuals(pairs)
            if rs.count >= rlStratumMinScores {
                out[key] = ConformalCalibrator(mode: .additive, residuals: rs)
            }
        }
        return out
    }

    /// Whether a graded cut feeds the rate-limit bands (`stratifiedRLCalibrators`).
    static func isBandCut(_ cf: Double) -> Bool { cf >= 0.2 - 1e-9 && cf <= 0.9 + 1e-9 }

    /// A rate-limit band, clamped to what the value at reset can actually be:
    /// never above 100, and never below `floor`, the usage the meter already
    /// shows. The additive calibrator's low quantile is usually negative, so
    /// clamping at 0 alone left 76% of 5-hour 80% bands starting below the
    /// meter ("range 25–55%" at 30% used, #273). Coverage is unchanged by
    /// construction, since the outcome is always ≥ the meter: the same
    /// guarantee `RemainderConformal` gives the end-of-day band.
    static func clampPct(_ r: ClosedRange<Double>, floor: Double = 0) -> ClosedRange<Double> {
        let floor = min(100, max(0, floor))
        let lo = min(100, max(floor, r.lowerBound))
        let hi = min(100, max(floor, r.upperBound))
        return lo...max(lo, hi)
    }

    // MARK: - Prediction snapshot trail

    /// A not-yet-persisted `PredictionSnapshot` — pure output of
    /// `snapshotDrafts`, so the whole surface tests without a container.
    struct SnapshotDraft {
        let surface: String
        let method: String
        let periodKey: String
        let periodEnd: Date?
        let value: Double?
        let lo80: Double?, hi80: Double?
        let lo50: Double?, hi50: Double?
        let confidence: String
        let support: Int
        let note: String?
        var crossingAt: Date?
        var crossingEarliest: Date?
        var crossingLatest: Date?
        var usedPct: Double?
        var anchorShift: Double?
        var slopePercentPerHour: Double?
        var bandStratum: String?
        var residualCount: Int?
        var spendSoFar: Double?
        var replacedMethod: String?
        var hitClaimed: Bool?

        /// The row's identity at DISPLAY precision: a new row is worth writing
        /// exactly when the user-visible facts would change (utilisation to
        /// the whole point, dollars to 2 significant figures, crossings to
        /// the 15-minute bucket). Everything else re-records on the heartbeat.
        var signature: String {
            func pp(_ v: Double?) -> String { v.map { String(Int($0.rounded())) } ?? "-" }
            func sig2(_ v: Double?) -> String {
                guard let v, v.isFinite else { return "-" }
                guard v > 0 else { return String(v) }
                let mag = pow(10, floor(log10(v)) - 1)
                return String(Int((v / mag).rounded() * mag))
            }
            func t(_ d: Date?) -> String { d.map { String(Int($0.timeIntervalSince1970 / 900)) } ?? "-" }
            let isCost = surface == EngineSelfEval.surfaceEOD || surface == "month"
            let v = isCost ? sig2 : pp
            return [surface, method, replacedMethod ?? "-", hitClaimed.map { $0 ? "claim" : "-" } ?? "-",
                    confidence, periodKey,
                    v(value), v(lo80), v(hi80),
                    t(crossingAt), t(crossingEarliest), t(crossingLatest)].joined(separator: "|")
        }
    }

    /// Even an unchanged prediction re-records this often, so the trail shows
    /// "still saying X" rather than a gap.
    static let snapshotHeartbeat: TimeInterval = 30 * 60

    /// One draft per live surface — the same answers the views ask for, with
    /// the band-evidence facts (stratum, residual count) the views don't show.
    static func snapshotDrafts(_ f: EngineFeatures, _ fit: Fit) -> [SnapshotDraft] {
        var out: [SnapshotDraft] = []
        for window in f.windows {
            let key = window.key
            guard let o = burnOutlook(f, fit, windowKey: key) else { continue }
            let est = rateLimitOutlook(f, fit, windowKey: key)
            var stratum: String?
            var residuals: Int?
            if let samples = f.rateLimit[key], let rf = fit.rl[key],
               case let (currentOpt, _) = BurnTrajectory.segment(samples: samples, duration: rf.duration, now: f.now),
               let current = currentOpt {
                let cutFraction = current.durationHours > 0 ? current.nowHours / current.durationHours : 1
                let stratumKey = rlStratum(cutFraction: cutFraction, cycleStart: current.cycleStart, calendar: f.calendar)
                if let cal = rf.calibrators[stratumKey] { stratum = stratumKey; residuals = cal.count }
                else if let pooled = rf.calibrators["pooled"] { stratum = "pooled"; residuals = pooled.count }
            }
            out.append(SnapshotDraft(
                surface: EngineSelfEval.rlSurface(key), method: o.method,
                periodKey: EngineSelfEval.periodKeyRL(o.resetsAt), periodEnd: o.resetsAt,
                value: est.isInsufficient ? nil : est.value,
                lo80: est.interval80?.lowerBound, hi80: est.interval80?.upperBound,
                lo50: est.interval50?.lowerBound, hi50: est.interval50?.upperBound,
                confidence: est.confidence.rawValue, support: est.support, note: est.note,
                crossingAt: o.projectedFullAt,
                crossingEarliest: o.projectedFullAtEarliest,
                crossingLatest: o.projectedFullAtLatest,
                usedPct: o.usedPct, anchorShift: o.anchorShift,
                slopePercentPerHour: o.slopePercentPerHour,
                bandStratum: stratum, residualCount: residuals,
                replacedMethod: fit.rl[key]?.replacedId,
                hitClaimed: o.willHitLimitBeforeReset))
        }

        let todayKey = TokenSample.formatDate(f.now, timeZone: f.calendar.timeZone)
        let eod = projectedCostToday(f, fit)
        out.append(SnapshotDraft(
            surface: EngineSelfEval.surfaceEOD, method: eod.method,
            periodKey: todayKey, periodEnd: f.todayStart.addingTimeInterval(86400),
            value: eod.isInsufficient ? nil : eod.value,
            lo80: eod.interval80?.lowerBound, hi80: eod.interval80?.upperBound,
            lo50: eod.interval50?.lowerBound, hi50: eod.interval50?.upperBound,
            confidence: eod.confidence.rawValue, support: eod.support, note: eod.note,
            spendSoFar: f.todayElapsed.last?.cumulative ?? 0))

        let month = MonthlyProjector.project(dailyCosts: f.dailyCosts, now: f.now, calendar: f.calendar)
        out.append(SnapshotDraft(
            surface: "month", method: month.method,
            periodKey: String(todayKey.prefix(7)),
            periodEnd: f.calendar.dateInterval(of: .month, for: f.now)?.end,
            value: month.isInsufficient ? nil : month.value,
            lo80: month.interval80?.lowerBound, hi80: month.interval80?.upperBound,
            lo50: month.interval50?.lowerBound, hi50: month.interval50?.upperBound,
            confidence: month.confidence.rawValue, support: month.support, note: month.note))
        return out
    }

    /// The pricing a cost snapshot's dollars were computed under (#329):
    /// `cost-v<N>+ledger-<fingerprint>`.
    ///
    /// Two parts, because prices change two ways. A cost-recompute bump
    /// rebuilds everything; it is the store's recorded version, not this
    /// build's constant, because the scan writes it only after the rebuild
    /// it triggers has saved. A price-ledger change (a catalog refresh, a
    /// curated correction) rebuilds only the buckets it priced and bumps
    /// nothing, so the ledger's fingerprint names those. Either can run a
    /// moment ahead of the rollups while their rebuild finishes.
    private func costPricingVersion() -> String? {
        let key = ClaudeCodeMetaKey.costRecomputeVersion
        var descriptor = FetchDescriptor<ClaudeCodeMeta>(predicate: #Predicate { $0.key == key })
        descriptor.fetchLimit = 1
        let recompute = (try? modelContext.fetch(descriptor))?.first.map { "cost-v\($0.value)" }
        let ledger = SampleCostCache.current().ledger
        let prices = "ledger-" + (ledger.isProvisional ? "provisional-" : "") + ledger.fingerprint
        return [recompute, prices].compactMap { $0 }.joined(separator: "+")
    }

    /// Change/heartbeat write policy — pure, so the policy tests directly.
    static func shouldRecordSnapshot(prev: (at: Date, sig: String)?, now: Date, signature: String) -> Bool {
        guard let prev else { return true }
        return prev.sig != signature || now.timeIntervalSince(prev.at) >= snapshotHeartbeat
    }

    private func recordPredictionSnapshots(_ f: EngineFeatures, now: Date) {
        let engineVersion = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0"
        var dirty = false
        // Read once, and only if a cost snapshot is written.
        var pricing: String?
        var pricingRead = false
        for d in Self.snapshotDrafts(f, fit) {
            let sig = d.signature
            guard Self.shouldRecordSnapshot(prev: lastSnapshotSig[d.surface], now: now, signature: sig) else { continue }
            // Rate-limit surfaces are percentages; the rest are dollars.
            let isCost = !d.surface.hasPrefix(EngineSelfEval.rlSurface(""))
            if isCost && !pricingRead { pricing = costPricingVersion(); pricingRead = true }
            modelContext.insert(PredictionSnapshot(
                recordedAt: now, surface: scope.qualify(d.surface), method: d.method,
                paramsVersion: EngineParams.version, engineVersion: engineVersion,
                periodKey: d.periodKey, periodEnd: d.periodEnd,
                value: d.value, lo80: d.lo80, hi80: d.hi80, lo50: d.lo50, hi50: d.hi50,
                confidence: d.confidence, support: d.support, note: d.note,
                crossingAt: d.crossingAt, crossingEarliest: d.crossingEarliest,
                crossingLatest: d.crossingLatest, usedPct: d.usedPct,
                anchorShift: d.anchorShift, slopePercentPerHour: d.slopePercentPerHour,
                bandStratum: d.bandStratum, residualCount: d.residualCount,
                spendSoFar: d.spendSoFar, pricingVersion: isCost ? pricing : nil,
                replacedMethod: d.replacedMethod, hitClaimed: d.hitClaimed))
            lastSnapshotSig[d.surface] = (now, sig)
            dirty = true
        }
        if dirty { try? modelContext.save() }
    }

    // MARK: - Store reads

    /// Whose rate-limit history this instance fits: its own account, or the
    /// active login when it is the all-accounts instance.
    /// The file **this engine's own container** is backed by, or nil when there
    /// is not one.
    ///
    /// Emphatically not `PacerStore.storeURL()`. That is the process-wide
    /// on-disk store, and an engine does not always run against it: the tests
    /// build in-memory containers per case, screenshot mode renders a synthetic
    /// fixture, and the live renderer opens the real store read-only. Asking
    /// the process for "the" store rather than asking this context reads a
    /// different database than the one being fitted — the same mistake
    /// `PaceChartCard.reload` made, where it reached past the screenshot
    /// fixture into real data. Here it made three tests fit against the
    /// developer's live store instead of their own fixtures.
    ///
    /// Nil for in-memory containers, which falls back to the SwiftData query —
    /// correct, and no slower than before this existed.
    private var rawStoreURL: URL? {
        guard let config = modelContext.container.configurations.first,
              !config.isStoredInMemoryOnly
        else { return nil }
        return config.url
    }

    private var limitAccountId: String? {
        scope.accountId ?? Account.activeId(in: modelContext)
    }

    private func fetchDaily() -> [EngineFeatures.DailyRow] {
        guard let account = scope.accountId else {
            let rows = (try? modelContext.fetch(FetchDescriptor<DailyAggregate>())) ?? []
            return rows.map { .init(date: $0.date, cost: $0.totalCostUSD) }
        }
        let rows = (try? modelContext.fetch(FetchDescriptor<AccountDailyAggregate>(
            predicate: #Predicate { $0.accountId == account }))) ?? []
        return rows.map { .init(date: $0.date, cost: $0.totalCostUSD) }
    }

    private func fetchHourly() -> [EngineFeatures.HourlyRow] {
        guard let account = scope.accountId else {
            let rows = (try? modelContext.fetch(FetchDescriptor<HourlyAggregate>())) ?? []
            return rows.map { .init(date: $0.date, hour: $0.hour, cost: $0.totalCostUSD, sampleCount: $0.sampleCount) }
        }
        // The per-account hourly rollup carries no `sampleCount` — see
        // `HourlyRow`. Nothing in the fit reads it; it is carried for a
        // "quiet hour" affordance that does not exist yet.
        let rows = (try? modelContext.fetch(FetchDescriptor<AccountHourlyAggregate>(
            predicate: #Predicate { $0.accountId == account }))) ?? []
        return rows.map { .init(date: $0.date, hour: $0.hour, cost: $0.totalCostUSD, sampleCount: 0) }
    }

    /// ~32 days of rate-limit samples — enough to hold several complete 7-day
    /// cycles for the backtest while staying a small read. `since` widens it,
    /// for the once-per-launch record backfill.
    private func fetchRate(now: Date, since: Date? = nil) -> [EngineFeatures.RateRow] {
        let cutoff = since ?? now.addingTimeInterval(-32 * 24 * 3600)
        // Raw SQLite first — see `RawLimitReader`. Thirty-two days is ~30,000
        // rows and SwiftData spends ~1.3 s materialising them; the same read
        // through sqlite3 is a small fraction of that. `nil` means the reader
        // could not do it (no file, schema surprise), and the SwiftData query
        // below runs instead, so this can only ever be slower, never wrong.
        if let url = rawStoreURL,
           let rows = RawLimitReader.rateRows(
               storeURL: url, account: limitAccountId, since: cutoff) {
            return rows
        }
        // This instance's account. `.allAccounts` has no rate-limit meaning —
        // two 5-hour windows do not sum — so it keeps reading the *active*
        // login, exactly as it did before scopes existed, which is what makes
        // the global fit byte-identical.
        var descriptor = FetchDescriptor<RateLimitSample>(
            predicate: LimitScope.rateLimitPredicate(
                account: limitAccountId, since: cutoff))
        descriptor.sortBy = [SortDescriptor(\.sampledAt, order: .forward)]
        // No `propertiesToFetch` here, and that is a measured decision rather
        // than an oversight. The projection is the obvious move — the mapping
        // reads four scalars out of ~30,000 rows — and on this table it is
        // *slower*: 1.10-1.33 s became 1.56-1.79 s across steady-state refits,
        // consistently, about 35% worse. Same for the scoped fetch below. The
        // pace card's loader does benefit from it, so this is a property of
        // these queries rather than of the API. Do not re-add it without
        // numbers.
        let rows = (try? modelContext.fetch(descriptor)) ?? []
        return rows.map { .init(window: $0.window, at: $0.sampledAt, usedPercentage: $0.usedPercentage, resetsAt: $0.resetsAt) }
    }

    /// This scope's readings that have left the live tables. Those tables are a
    /// 35-day cache (`OAuthPoller.liveWindowDays`): every hour, older rows are
    /// moved (never deleted) into `AccountUsageArchive`, the permanent record.
    /// The record backfill reads both, or its "full history" is the last 35
    /// days. On a real store that hid 307 five-hour and 20 weekly cycles
    /// (four months), and with them every weekly band.
    private func fetchArchivedLimits() -> (rate: [EngineFeatures.RateRow], scoped: [EngineFeatures.ScopedRow]) {
        guard let account = limitAccountId else { return ([], []) }
        // Raw SQLite first, as `fetchRate` does: the archive is the biggest
        // read the engine makes, and SwiftData materialising it was most of a
        // 5.6 s pass. Either half failing falls back to the query below.
        if let url = rawStoreURL,
           let rate = RawLimitReader.archivedRateRows(storeURL: url, account: account),
           let scoped = RawLimitReader.archivedScopedRows(storeURL: url, account: account) {
            return (rate, scoped)
        }
        let rateKind = AccountUsageArchive.kindRateLimit, scopedKind = AccountUsageArchive.kindUsageLimit
        let rows = (try? modelContext.fetch(FetchDescriptor<AccountUsageArchive>(
            predicate: #Predicate { $0.accountId == account && ($0.kind == rateKind || $0.kind == scopedKind) },
            sortBy: [SortDescriptor(\.sampledAt)]))) ?? []
        return Self.archivedLimits(rows)
    }

    /// The archive rows as the engine's rows. One mapping for the SwiftData
    /// fallback and for `RawLimitReaderParityTests`, which holds the raw
    /// reader to it.
    static func archivedLimits(_ rows: [AccountUsageArchive])
        -> (rate: [EngineFeatures.RateRow], scoped: [EngineFeatures.ScopedRow]) {
        var rate: [EngineFeatures.RateRow] = [], scoped: [EngineFeatures.ScopedRow] = []
        for r in rows {
            guard let pct = r.usedPercentage else { continue }
            if r.kind == AccountUsageArchive.kindRateLimit, let window = r.window {
                rate.append(.init(window: window, at: r.sampledAt, usedPercentage: pct, resetsAt: r.resetsAt))
            } else if r.kind == AccountUsageArchive.kindUsageLimit, let identity = r.identity {
                scoped.append(.init(identity: identity, group: r.group ?? "", label: r.label ?? identity,
                                    modelId: r.modelId, modelDisplayName: r.modelDisplayName, surface: r.surface,
                                    at: r.sampledAt, usedPercentage: pct, resetsAt: r.resetsAt,
                                    inLatestBatch: false, isActive: r.isActive ?? false))
            }
        }
        return (rate, scoped)
    }

    /// Live and archived rows as one time-ordered series, de-duplicated on
    /// (series, instant): a row caught between its archive insert and its live
    /// delete must not count twice. The live copy wins.
    static func merged<Row>(_ live: [Row], _ archived: [Row], key: (Row) -> String, at: KeyPath<Row, Date>) -> [Row] {
        guard !archived.isEmpty else { return live }
        var seen = Set(live.map(key))
        var out = live
        for r in archived where seen.insert(key(r)).inserted { out.append(r) }
        return out.sorted { $0[keyPath: at] < $1[keyPath: at] }
    }

    /// ~32 days of scoped `limits[]` samples (`UsageLimitSample`) mapped to the
    /// engine's `ScopedRow` — the per-model weekly windows the driver forecasts
    /// alongside the fixed 5h/7d blocks. Mirrors `fetchRate`, including its
    /// active-account scope — and needs it more: two accounts can hold a
    /// weekly window under the *same* identity string, so unscoped this table
    /// would interleave two series into one and the driver would fit the
    /// resulting sawtooth.
    /// `inLatestBatch` marks the most-recent poll's rows (the staleness guard:
    /// a limit that vanished from the latest response goes quiet).
    private func fetchScopedLimits(now: Date, since: Date? = nil) -> [EngineFeatures.ScopedRow] {
        let cutoff = since ?? now.addingTimeInterval(-32 * 24 * 3600)
        // Same as `fetchRate`, and the bigger half: ~45,000 rows and ~3.4 s
        // through SwiftData. `inLatestBatch` is stamped here rather than in the
        // reader because it depends on the newest row in the returned set.
        if let url = rawStoreURL,
           let rows = RawLimitReader.scopedRows(
               storeURL: url, account: limitAccountId, since: cutoff) {
            guard let newest = rows.map(\.at).max() else { return [] }
            let batchCutoff = newest.addingTimeInterval(-2)   // latest-poll tolerance
            return rows.map { r in
                EngineFeatures.ScopedRow(
                    identity: r.identity, group: r.group, label: r.label,
                    modelId: r.modelId, modelDisplayName: r.modelDisplayName,
                    surface: r.surface, at: r.at, usedPercentage: r.usedPercentage,
                    resetsAt: r.resetsAt, inLatestBatch: r.at >= batchCutoff,
                    isActive: r.isActive)
            }
        }
        var descriptor = FetchDescriptor<UsageLimitSample>(
            predicate: LimitScope.usageLimitPredicate(
                account: limitAccountId, since: cutoff))
        descriptor.sortBy = [SortDescriptor(\.sampledAt, order: .forward)]
        // Deliberately no `propertiesToFetch` — see `fetchRate`. Tried and
        // measured: 2.86-3.36 s became 3.62-4.57 s. Worse, every sample.
        let rows = (try? modelContext.fetch(descriptor)) ?? []
        guard let newest = rows.map(\.sampledAt).max() else { return [] }
        let batchCutoff = newest.addingTimeInterval(-2)   // latest-poll tolerance
        return rows.map { r in
            EngineFeatures.ScopedRow(
                identity: r.identity, group: r.group, label: r.label,
                modelId: r.modelId, modelDisplayName: r.modelDisplayName, surface: r.surface,
                at: r.sampledAt, usedPercentage: r.percent, resetsAt: r.resetsAt,
                inLatestBatch: r.sampledAt >= batchCutoff, isActive: r.isActive)
        }
    }

    private func fetchLastArrival() -> Date? {
        var descriptor = FetchDescriptor<TokenSample>(sortBy: [SortDescriptor(\.sampledAt, order: .reverse)])
        descriptor.fetchLimit = 1
        return (try? modelContext.fetch(descriptor))?.first?.sampledAt
    }

    // MARK: - Self-eval persistence

    /// One pass over the whole eval table — `recompute` slices it in memory.
    /// This scope's scoreboard rows, with the scope suffix stripped.
    ///
    /// Scoping happens at exactly two points — here on the way in and in
    /// `persist` on the way out — so everything between them works in base
    /// surface ids and needs no notion of accounts at all.
    private func fetchEvalRows() -> [EvalRow] {
        // Raw SQLite first, as the limit reads do (`RawEvalReader`): with the
        // arena models scored into it the record is several times the
        // engine's own, and materialising it through SwiftData would stretch
        // the first refit of every launch. Nil falls back to the query below.
        //
        // One copy of each surface, method, bucket and period string, shared
        // by every row that names it: read row by row, each had its own four
        // heap strings, and with the arena models in it the record is tens of
        // thousands of rows an account, held for the engine's life.
        var interned: [String: String] = [:]
        func intern(_ x: String) -> String {
            if let c = interned[x] { return c }
            interned[x] = x
            return x
        }
        if let url = rawStoreURL, let raw = RawEvalReader.scopeRows(storeURL: url, suffix: scope.suffix) {
            return raw.compactMap { row in
                guard Self.isRead(surface: row.surface, bucket: row.bucket),
                      let base = scope.unqualify(row.surface).map(intern) else { return nil }
                return (EngineEvalOutcome.makeKey(surface: base, method: row.method, bucket: row.bucket,
                                                  periodKey: row.periodKey),
                        base,
                        EngineSelfEval.Record(method: intern(row.method), bucket: intern(row.bucket),
                                              periodKey: intern(row.periodKey),
                                              predicted: row.predicted, truth: row.truth,
                                              inputs: row.inputs.map(intern), reading: row.reading))
            }
        }
        // Only this scope's rows reach memory. A scoped surface id ends in
        // `#<account>` and a global one has no `#` (`EngineScope.suffix`), so
        // `contains` narrows the fetch; `unqualify` below still makes the
        // exact call.
        let suffix = scope.suffix
        let descriptor = suffix.isEmpty
            ? FetchDescriptor<EngineEvalOutcome>(
                predicate: #Predicate { !$0.surface.contains("#") })
            : FetchDescriptor<EngineEvalOutcome>(
                predicate: #Predicate { $0.surface.contains(suffix) })
        let rows = (try? modelContext.fetch(descriptor)) ?? []
        return rows.compactMap { row in
            guard Self.isRead(surface: row.surface, bucket: row.bucket),
                  let base = scope.unqualify(row.surface).map(intern) else { return nil }
            // The *base* key, not the persisted one. `existing` is compared
            // against keys built from base surfaces, so returning the stored
            // key would never match for a scoped engine and every refit would
            // try to re-persist the whole scoreboard.
            let key = EngineEvalOutcome.makeKey(surface: base, method: row.method,
                                                bucket: row.bucket, periodKey: row.periodKey)
            return (key, base,
                    EngineSelfEval.Record(method: intern(row.method), bucket: intern(row.bucket),
                                          periodKey: intern(row.periodKey),
                                          predicted: row.predicted, truth: row.truth,
                                          inputs: row.inputs.map(intern), reading: row.reading))
        }
    }

    /// Whether a stored row is one this engine reads: an end-of-day row, or a
    /// rate-limit row of the current or previous grading. v1 rate-limit rows
    /// (the raw line, before #300) are skipped on the way in, so the
    /// in-memory record holds only what selection, the bands and the sheet
    /// can use; the previous grading's go too once nothing ranks on them
    /// (`retirePreviousGrading`).
    static func isRead(surface: String, bucket: String) -> Bool {
        guard surface.hasPrefix("rl-") else { return true }
        return EngineSelfEval.isReadRLBucket(bucket)
    }

    /// Replay the end-of-day scoreboard from `from` on the history as it is
    /// now and write the result over this scope's stored rows. A row the
    /// replay reproduces is updated only if its values moved. A row it newly
    /// scores is added. A row no candidate projects any more is deleted. One
    /// save. Returns `rows` with the replayed span swapped in.
    ///
    /// The rows are fetched here, not kept: this runs once per repricing, and
    /// the cache holds values, not the objects a write needs.
    private func rescoreEOD(_ rows: [EvalRow], from: String, staleDays: Int, features f: EngineFeatures,
                            calendar: Calendar, now: Date) -> [EvalRow] {
        let days = EngineFeatures.priorPeriods(f.priorDayHourlyCosts, keys: f.priorDayHourlyCosts.keys.sorted(),
                                               calendar: calendar)
        let replayed = EngineSelfEval.replayOutcomesEOD(days: days, from: from, calendar: calendar)
        let surface = scope.qualify(EngineSelfEval.surfaceEOD)
        let stored = (try? modelContext.fetch(FetchDescriptor<EngineEvalOutcome>(
            predicate: #Predicate { $0.surface == surface }))) ?? []
        var byKey: [String: EngineEvalOutcome] = [:]
        for row in stored where row.periodKey >= from { byKey[row.key] = row }
        var rescored = 0, added = 0
        for n in replayed {
            let key = EngineEvalOutcome.makeKey(surface: surface, method: n.method, bucket: n.bucket, periodKey: n.periodKey)
            if let row = byKey.removeValue(forKey: key) {
                // Exact comparison on purpose: an unchanged day replays to
                // the same bits, and touching it would only churn the save.
                guard row.predicted != n.predicted || row.truth != n.truth else { continue }
                row.rescore(predicted: n.predicted, truth: n.truth, at: now)
                rescored += 1
            } else {
                modelContext.insert(EngineEvalOutcome(
                    surface: surface, method: n.method, bucket: n.bucket, periodKey: n.periodKey,
                    predicted: n.predicted, truth: n.truth, recordedAt: now))
                added += 1
            }
        }
        for row in byKey.values { modelContext.delete(row) }
        try? modelContext.save()
        Log.write("Engine", "eod scoreboard \(scopeLabel): \(staleDays) day(s) repriced since scored, earliest \(from); "
                  + "replayed \(replayed.count) outcome(s): \(rescored) rescored, \(added) added, \(byKey.count) removed")
        return rows.filter { !($0.surface == EngineSelfEval.surfaceEOD && $0.record.periodKey >= from) }
            + replayed.map(Self.evalRow)
    }

    private func persist(_ news: [EngineSelfEval.NewOutcome], now: Date) {
        guard !news.isEmpty else { return }
        for n in news {
            modelContext.insert(EngineEvalOutcome(
                surface: scope.qualify(n.surface), method: n.method, bucket: n.bucket,
                periodKey: n.periodKey,
                predicted: n.predicted, truth: n.truth, recordedAt: now, inputs: n.inputs,
                reading: n.reading))
        }
        try? modelContext.save()
    }

    /// Score each rate-limit window's roster over its newly-completed cycles —
    /// the standing re-score that grows the per-user track record. Pure apart
    /// from segmenting; the caller persists.
    private func newRLOutcomes(features f: EngineFeatures, calendar: Calendar, now: Date,
                               existingKeys: Set<String>) -> [EngineSelfEval.NewOutcome] {
        var out: [EngineSelfEval.NewOutcome] = []
        for window in f.windows {
            guard let samples = f.rateLimit[window.key], !samples.isEmpty else { continue }
            let (_, history) = BurnTrajectory.segment(samples: samples, duration: window.duration, now: now)
            let completed = history.filter { $0.resetsAt <= now }
            guard !completed.isEmpty else { continue }
            out += EngineSelfEval.newOutcomesRL(
                window: window.key, cycles: completed, activityGrid: f.activityGrid, calendar: calendar,
                existingKeys: existingKeys,
                includeDiurnal: true)
        }
        return out
    }
}

// MARK: - Arena models

extension UsageIntelligenceEngine {

    /// One window's arena models for this fit: those among the models the
    /// sheet draws by default, the pick and the `compareLimit` ranked after
    /// it (`drawnIds`). Each is an `ArenaCachedBurnModel`: it draws a
    /// projection made off this actor and declines until one has landed, so
    /// nothing here waits on a model. The engine's own methods among them
    /// are drawn from the fit, as always.
    static func arenaRoster(window: WindowSpec, account: String?, arena: ArenaEngineLink?, pick: String?,
                            ranking: EngineSelfEval.RLRanking?)
        -> (binding: ArenaWindowBinding?, models: [ArenaCachedBurnModel]) {
        guard let arena, let account, let binding = ArenaWindowBinding.make(account: account, window: window)
        else { return (nil, []) }
        let specs = Dictionary(arena.roster.specs(for: binding.target).map { ($0.name, $0) },
                               uniquingKeysWith: { a, _ in a })
        guard !specs.isEmpty else { return (binding, []) }
        let chosen = drawnIds(pick: pick, ranking: ranking, limit: arena.compareLimit).filter { specs[$0] != nil }
        return (binding, chosen.compactMap { specs[$0] }.map {
            ArenaCachedBurnModel(spec: $0, binding: binding, cache: arena.cache)
        })
    }

    /// The models a window draws by default, in order: the pick, then the
    /// next `limit` by rank. The well-behind ones come last in the ranking,
    /// so they are drawn only when fewer than `limit` others are ranked.
    static func drawnIds(pick: String?, ranking: EngineSelfEval.RLRanking?, limit: Int) -> [String] {
        var out = pick.map { [$0] } ?? []
        let want = limit + out.count
        for s in ranking?.standings ?? [] where out.count < want && s.isRanked && s.method != pick {
            out.append(s.method)
        }
        return out
    }

    /// Why an arena model has no line this cycle, in the sheet's terms.
    static func arenaUnavailableReason(_ rf: RateLimitFit, id: String) -> String {
        guard let binding = rf.arenaBinding, let cache = rf.arenaCache else { return "still computing" }
        return cache.failure(.init(account: binding.account, windowKey: binding.windowKey, model: id))
            ?? "still computing"
    }

    /// Ask the runtime for this fit's arena projections. Returns at once.
    func requestArenaLive(_ f: EngineFeatures, arena: ArenaEngineLink) {
        let pressure = MemoryPressure.shared.level
        var requests: [ArenaLiveRequest] = []
        for (key, rf) in fit.rl {
            guard let binding = rf.arenaBinding, !rf.arenaIds.isEmpty, let samples = f.rateLimit[key] else { continue }
            let (current, _) = BurnTrajectory.segment(samples: samples, duration: rf.duration, now: f.now)
            guard let current, current.resetsAt > f.now, let last = current.samples.last else { continue }
            let models = EngineRefitPolicy.liveModels(rf.arenaIds, pressure: pressure)
            guard !models.isEmpty else { continue }
            requests.append(ArenaLiveRequest(binding: binding, resetsAt: current.resetsAt,
                                             latestReadingAt: last.at, models: models))
        }
        if !requests.isEmpty { arena.requestLive(requests) }
    }

    /// Outcomes the arena scorer just saved for this scope (base surfaces),
    /// joined to the in-memory record so the next refit selects with them,
    /// without re-reading the table. Returns how many were new to it.
    ///
    /// A re-grade (`NewOutcome.inputs` moved) has the key of the row it
    /// replaces, in the store and here.
    @discardableResult
    public func ingestArenaOutcomes(_ news: [EngineSelfEval.NewOutcome]) -> Int {
        // Not read yet: the first refit's fetch includes them (saved first).
        guard var rows = evalRowsCache, !news.isEmpty else { return 0 }
        let surfaces = Set(news.map(\.surface))
        var index: [String: Int] = [:]
        for (i, row) in rows.enumerated() where surfaces.contains(row.surface) { index[row.key] = i }
        var added = 0
        for n in news {
            let row = Self.evalRow(n)
            if let i = index[row.key] {
                rows[i] = row
            } else {
                index[row.key] = rows.count
                rows.append(row)
                added += 1
            }
        }
        evalRowsCache = rows
        return added
    }

    /// Drop the previous grading's rate-limit rows (and v1's) from memory,
    /// and from the store in the background: every window of this scope now
    /// ranks on the current grading, and nothing else reads them. Without
    /// this, every bucket-version bump would leave a full copy of the record
    /// behind for good. Once per launch.
    func retirePreviousGrading(_ rows: [EvalRow]) -> [EvalRow] {
        previousGradingRetired = true
        let kept = rows.filter { !$0.surface.hasPrefix("rl-") || EngineSelfEval.isCurrentRLBucket($0.record.bucket) }
        let surfaces = Set(rows.lazy.filter { $0.surface.hasPrefix("rl-") }.map { self.scope.qualify($0.surface) })
        guard kept.count < rows.count || !surfaces.isEmpty else { return kept }
        let container = modelContainer
        let label = scopeLabel
        let dropped = rows.count - kept.count
        queueRecordCleanup {
            let removed = Self.deletePreviousGradings(container: container, surfaces: surfaces)
            if removed > 0 || dropped > 0 {
                Log.write("Engine", "record \(label): retired \(removed) row(s) of earlier gradings "
                          + "(\(dropped) held in memory)")
            }
        }
        return kept
    }

    /// Drop, from memory and (in the background) from the store, the arena
    /// models' current-grading rows for cycles older than each window's
    /// shared depth (`RLRanking.depthStart`). Nothing ranks them, and the
    /// grader never goes back that far, so without this the record grows by
    /// every model's grades of every cycle for good: about a megabyte a day
    /// for a heavy account. The engine's own methods keep their whole
    /// history: it is the record of every cycle, which the cycle facts and
    /// the bands read, and it grows by seven models' grades a cycle.
    func pruneBeyondDepth(_ rows: [EvalRow], rankings: [String: EngineSelfEval.RLRanking]) -> [EvalRow] {
        let engine = Self.engineMethodIds
        var cutoffs: [String: String] = [:]
        for (key, r) in rankings where r.grading == EngineSelfEval.rlGrading {
            if let start = r.depthStart, r.depthCycles >= EngineSelfEval.rlDepth(weekly: r.weekly) {
                cutoffs[EngineSelfEval.rlSurface(key)] = start
            }
        }
        guard !cutoffs.isEmpty else { return rows }
        var pruned: [String: String] = [:]
        let kept = rows.filter { row in
            guard let cutoff = cutoffs[row.surface], row.record.periodKey < cutoff,
                  !engine.contains(row.record.method), EngineSelfEval.isCurrentRLBucket(row.record.bucket)
            else { return true }
            pruned[row.surface] = cutoff
            return false
        }
        guard !pruned.isEmpty else { return rows }
        let container = modelContainer, label = scopeLabel, dropped = rows.count - kept.count
        let targets = pruned.map { (self.scope.qualify($0.key), $0.value) }
        queueRecordCleanup {
            let removed = Self.deleteBeyondDepth(container: container, cutoffs: targets)
            Log.write("Engine", "record \(label): pruned \(removed) arena grade(s) past the shared depth "
                      + "(\(dropped) held in memory)")
        }
        return kept
    }

    /// Delete each surface's current-grading rows older than its cutoff,
    /// but the engine's own methods'.
    static func deleteBeyondDepth(container: ModelContainer, cutoffs: [(surface: String, cutoff: String)]) -> Int {
        let context = ModelContext(container)
        let engine = Array(engineMethodIds)
        let grading = EngineSelfEval.rlGrading
        let buckets = grading.cuts.map(grading.bucket)
        var removed = 0
        for (surface, cutoff) in cutoffs {
            let predicate = #Predicate<EngineEvalOutcome> {
                $0.surface == surface && $0.periodKey < cutoff && buckets.contains($0.bucket)
                    && !engine.contains($0.method)
            }
            removed += (try? context.fetchCount(FetchDescriptor(predicate: predicate))) ?? 0
            try? context.delete(model: EngineEvalOutcome.self, where: predicate)
        }
        try? context.save()
        return removed
    }

    /// Every bucket a rate-limit row was ever written under but the current
    /// grading's: the previous grading's, and v1's (no version suffix).
    static var retiredRLBuckets: [String] {
        let prev = EngineSelfEval.previousRLGrading
        return prev.cuts.map(prev.bucket) + prev.cuts.map { "cut=\(String(format: "%.2f", $0))" }
    }

    /// Delete `surfaces`' rows of the retired buckets, in a context of its
    /// own. Returns how many. A delete per surface, by predicate on the
    /// (surface, bucket) index.
    static func deletePreviousGradings(container: ModelContainer, surfaces: Set<String>) -> Int {
        let context = ModelContext(container)
        let buckets = retiredRLBuckets
        var removed = 0
        for surface in surfaces.sorted() {
            let predicate = #Predicate<EngineEvalOutcome> { $0.surface == surface && buckets.contains($0.bucket) }
            removed += (try? context.fetchCount(FetchDescriptor(predicate: predicate))) ?? 0
            try? context.delete(model: EngineEvalOutcome.self, where: predicate)
        }
        try? context.save()
        return removed
    }

    /// Live projections landed: a window whose record picks an arena model
    /// that had none at the refit (so a stand-in was drawn) now draws the
    /// pick, with the band from the pick's own residuals. Returns whether
    /// anything changed, so the caller has the surfaces ask again.
    @discardableResult
    public func refreshArenaResolution() -> Bool {
        guard arena != nil, let f = features else { return false }
        var changed = false
        for (key, rf) in fit.rl {
            guard let selected = rf.selectedId, rf.arenaIds.contains(selected), rf.resolvedId != selected,
                  let samples = f.rateLimit[key],
                  let model = rf.roster.first(where: { $0.id == selected }) else { continue }
            let (current, history) = BurnTrajectory.segment(samples: samples, duration: rf.duration, now: f.now)
            guard let current, model.fit(current) != nil else { continue }
            let surface = EngineSelfEval.rlSurface(key)
            let grading = rlRankings[key]?.grading ?? EngineSelfEval.rlGrading
            let records = (evalRowsCache ?? [])
                .filter { $0.surface == surface && grading.contains(bucket: $0.record.bucket) }
                .map(\.record)
            var next = rf
            next.resolvedId = selected
            next.calibrators = Self.stratifiedRLCalibrators(model: model, history: history, duration: rf.duration,
                                                            calendar: f.calendar, records: records, grading: grading)
            fit.rl[key] = next
            changed = true
        }
        return changed
    }

    /// The coverage of `method`'s bands on `windowKey` over the cycles its
    /// ranking covers (the span the typical miss is taken over), one entry per
    /// level with at least one graded outcome that had a band. Built from what
    /// the engine holds; no model is run.
    public func bandCoverage(windowKey key: String, method: String) -> [BandCoverage] {
        guard let rf = fit.rl[key], let f = features else { return [] }
        let surface = EngineSelfEval.rlSurface(key)
        let ranking = rlRankings[key]
        let grading = ranking?.grading ?? EngineSelfEval.rlGrading
        let records = (evalRowsCache ?? fetchEvalRows())
            .filter { $0.surface == surface && grading.contains(bucket: $0.record.bucket) }
            .map(\.record)
        return Self.bandCoverage(records: records, method: method, duration: rf.duration, calendar: f.calendar,
                                 grading: grading, spanStart: ranking?.span?.start)
    }

    /// Which arena models a window's fit holds (tests, the probe).
    public func arenaModelIds(windowKey: String) -> [String] { fit.rl[windowKey]?.arenaIds ?? [] }

    /// What the fit shows for a window, and what the record picked.
    public func resolvedMethod(windowKey: String) -> (selected: String?, resolved: String?) {
        (fit.rl[windowKey]?.selectedId, fit.rl[windowKey]?.resolvedId)
    }
}
