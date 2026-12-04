import Foundation

/// The engine's immutable per-user feature representation — everything the
/// fitted models read, built once per scan tick from the whole store so the
/// typed `answer(_:)` API never touches SwiftData on the read path.
///
/// It is deliberately split from the actor: `build` is a *pure* function over
/// plain value rows (not `@Model` objects), so the whole feature pipeline —
/// the cumulative-by-hour series, the diurnal activity grid, the rate-limit
/// segmentation — unit-tests without a `ModelContainer`, and the same builder
/// runs against the research CSVs to validate on the real store.
///
/// The one genuinely new signal here is the **activity grid**: a `[7][24]`
/// `P(active)` diurnal shape (probability that a given weekday×hour has *any*
/// token arrival), measured over complete prior days. It feeds two things the
/// earlier PRs deferred for lack of a live feature stream: the empirical-Bayes
/// *prior* that `DiurnalBurnModel` shrinks thin per-cell rates toward, and the
/// end-of-day **idle/done gate** (don't scale a near-zero quiet day up by a
/// back-loaded weekday shape when the rest of the day is typically idle).
struct EngineFeatures: Sendable {

    let now: Date
    let calendar: Calendar
    /// Local start-of-day for `now`.
    let todayStart: Date

    /// `yyyy-MM-dd` → realized cost, for every day that had spend (gaps are
    /// absent — callers that need a zero-filled grid walk the calendar). The
    /// authoritative repriced daily cost, summed across models.
    let dailyCosts: [String: Double]

    /// Prior *complete* days as cumulative-by-hour `Point` series (oldest →
    /// newest), for the end-of-day shape and its conformal calibration. Capped
    /// to a recent window so old behaviour doesn't anchor the shape.
    let dailyPeriods: [ForecastInput.PriorPeriod]

    /// How many complete days `dailyPeriods` keeps, so the newest day is
    /// scored against the `eodPriorDays - 1` before it. A replay of an older
    /// day uses the same window (#329).
    static let eodPriorDays = 60

    /// Every complete prior day's per-hour cost (`yyyy-MM-dd` → 24 values),
    /// uncapped: the priced history the end-of-day scoreboard is a backtest
    /// of. The refit checks the scoreboard's stored truths against it and
    /// replays what changed (#329). `dailyPeriods` is its recent slice.
    let priorDayHourlyCosts: [String: [Double]]

    /// Today's cumulative-cost series so far (last point at `now`).
    let todayElapsed: [ForecastInput.Point]

    /// Rate-limit utilisation samples per window key (`five_hour`/`seven_day`,
    /// plus any scoped `limits[]` identities), as the `(at, usedPercentage,
    /// resetsAt)` tuples `BurnTrajectory.segment` consumes. Only rows with a
    /// known reset are kept.
    let rateLimit: [String: [(at: Date, usedPercentage: Double, resetsAt: Date)]]

    /// The window SET the engine forecasts, driving every per-window loop
    /// (`makeFit`, `recompute`, `newRLOutcomes`, `snapshotDrafts`, the record
    /// backfill and the arena's grading streams). The fixed blocks the account
    /// has come first (`five_hour`, `seven_day`, in that order — matching the
    /// old `RateLimitWindowKind.allCases` iteration; see `presentFixedWindows`),
    /// then any discovered scoped per-model windows, deterministically ordered.
    /// Each spec carries the `(key, duration)` the pure per-window statics
    /// already take, so the fixed windows reproduce the old behaviour exactly.
    let windows: [WindowSpec]

    /// `[weekday 0=Sun…6=Sat][hour 0…23]` probability that the cell has any
    /// token arrival, over complete prior days. Unit-meanable shape for the
    /// diurnal prior; `remainingActivityShare` reads it for the idle gate.
    let activityGrid: [[Double]]

    /// Wall-clock of the most recent token arrival — the idle gate's "have we
    /// gone quiet?" signal. `nil` when there's been no activity at all.
    let lastArrivalAt: Date?

    /// Scoped window identities that were the *binding* limit in their group in
    /// the latest poll — the "this is what's gating you right now" hint the
    /// snapshot/widget surfaces. A pure display flag; it never enters a forecast.
    let activeScopedIdentities: Set<String>

    // MARK: - Plain input rows (so `build` is SwiftData-free and testable)

    struct DailyRow: Sendable { let date: String; let cost: Double }
    struct HourlyRow: Sendable { let date: String; let hour: Int; let cost: Double; let sampleCount: Int }
    struct RateRow: Sendable { let window: String; let at: Date; let usedPercentage: Double; let resetsAt: Date? }

    /// One observation of a scoped `limits[]` window (`UsageLimitSample`),
    /// keyed by its stable `identity`. The `group`/`label`/scope fields let
    /// `build` construct the scoped `WindowSpec` (duration from the group hint)
    /// for the identities present in the latest batch; `resetsAt` is the series
    /// value the engine forecasts, exactly like a `RateRow`.
    struct ScopedRow: Sendable {
        let identity: String
        let group: String
        let label: String
        let modelId: String?
        let modelDisplayName: String?
        let surface: String?
        let at: Date
        let usedPercentage: Double
        let resetsAt: Date?
        /// Whether this row belongs to the most-recent poll ("latest batch") —
        /// only identities still present there get a live `WindowSpec`, so a
        /// vanished limit simply goes quiet (staleness guard).
        let inLatestBatch: Bool
        /// The `is_active` binding flag as of this row (display hint only).
        let isActive: Bool
    }

    /// Build the feature snapshot from store rows. Pure — no I/O, no clock
    /// reads beyond the passed `now`.
    static func build(
        now: Date,
        calendar: Calendar,
        daily: [DailyRow],
        hourly: [HourlyRow],
        rate: [RateRow],
        lastArrivalAt: Date?,
        scoped: [ScopedRow] = [],
        eodPriorDays: Int = EngineFeatures.eodPriorDays
    ) -> EngineFeatures {
        let todayStart = calendar.startOfDay(for: now)
        let todayKey = TokenSample.formatDate(now, timeZone: calendar.timeZone)

        // Daily costs summed across models.
        var dailyCosts: [String: Double] = [:]
        for r in daily { dailyCosts[r.date, default: 0] += r.cost }

        // Hourly costs summed across models, indexed by (date, hour).
        var hourCost: [String: [Double]] = [:]    // date → [24] cost
        for r in hourly where r.hour >= 0 && r.hour < 24 && (r.cost > 0 || r.sampleCount > 0) {
            hourCost[r.date, default: [Double](repeating: 0, count: 24)][r.hour] += r.cost
        }

        // Prior complete days as cumulative-by-hour Point series.
        let priorHours = hourCost.filter { $0.key < todayKey }
        let priorKeys = priorHours.keys.sorted()
        let dailyPeriods = priorPeriods(priorHours, keys: priorKeys.suffix(max(0, eodPriorDays)),
                                        calendar: calendar)

        // Today so far — last point pinned to `now`.
        let nowHour = calendar.component(.hour, from: now)
        var todayElapsed: [ForecastInput.Point] = []
        if let todayHours = hourCost[todayKey] {
            todayElapsed = cumulativePoints(todayHours, dayStart: todayStart, cap: nowHour, lastAt: now) ?? []
        }

        // Diurnal P(active) grid over complete prior days (idle days counted in
        // the denominator — a quiet Saturday lowers weekend activity).
        let activityGrid = buildActivityGrid(hourCost: hourCost, dailyCosts: dailyCosts,
                                             todayKey: todayKey, calendar: calendar)

        // Rate-limit tuples per window key. The fixed 5h/7d series come from
        // `rate` (RateLimitSample); scoped per-model series come from `scoped`
        // (UsageLimitSample). Both fold into the SAME dict keyed by window key,
        // so downstream sees one uniform per-window series shape.
        var rateLimit: [String: [(at: Date, usedPercentage: Double, resetsAt: Date)]] = [:]
        for r in rate {
            guard let resets = r.resetsAt else { continue }
            rateLimit[r.window, default: []].append((r.at, r.usedPercentage, resets))
        }
        for s in scoped {
            guard let resets = s.resetsAt else { continue }
            rateLimit[s.identity, default: []].append((s.at, s.usedPercentage, resets))
        }
        // The window set: the fixed blocks this account has (canonical order),
        // then the scoped identities present in the latest batch, ordered
        // deterministically by identity so iteration and persistence are
        // reproducible.
        var windows = presentFixedWindows(rate)
        // A fixed window the account no longer has keeps its rows in the store
        // (never deleted), but not here: with no series, every answer for it is
        // "insufficient" and nothing downstream can fit, grade, snapshot or
        // project it from history that stopped at the change.
        for spec in WindowSpec.fixedWindows where !windows.contains(spec) {
            rateLimit[spec.key] = nil
        }
        for k in rateLimit.keys { rateLimit[k]?.sort { $0.at < $1.at } }
        windows.append(contentsOf: scopedWindows(scoped))

        // Binding scoped identities (latest batch, is_active) — the widget hint.
        let activeScoped = Set(scoped.lazy
            .filter { $0.inLatestBatch && $0.isActive && isModelScoped($0) }
            .map { $0.identity })

        return EngineFeatures(
            now: now, calendar: calendar, todayStart: todayStart,
            dailyCosts: dailyCosts, dailyPeriods: dailyPeriods, priorDayHourlyCosts: priorHours,
            todayElapsed: todayElapsed,
            rateLimit: rateLimit, windows: windows, activityGrid: activityGrid,
            lastArrivalAt: lastArrivalAt, activeScopedIdentities: activeScoped)
    }

    /// The fixed windows the account actually has, judged by its latest poll
    /// (#366). Since 2026-10-30 a verified Ultra account's polls carry
    /// `seven_day` and no `five_hour`, and #361 made every surface follow that
    /// rule (`LimitSamplePoint.hasNoFiveHourWindow`). The engine kept fitting,
    /// grading, snapshotting and asking the arena about `five_hour` from the
    /// history before the change: work for a window nothing shows, and grading
    /// rows for cycles that will never come again.
    ///
    /// The same rule, applied to the same rows the fit reads, so the engine
    /// cannot disagree with the card about whether the window exists. A poll
    /// with neither window (no reading yet, a failed read) keeps both, and a
    /// 5-hour window that comes back (an unverified Ultra account keeps a
    /// temporary cap) is fitted again from the next refit.
    static func presentFixedWindows(_ rate: [RateRow]) -> [WindowSpec] {
        guard let newest = rate.lazy.map(\.at).max() else { return WindowSpec.fixedWindows }
        // Only the newest poll matters; `latestBatch` applies its own
        // tolerance inside this generous slice, so the rule is the shared one
        // rather than a copy of it.
        let cutoff = newest.addingTimeInterval(-60)
        let tail = rate.lazy.filter { $0.at >= cutoff }.map {
            LimitSamplePoint(sampledAt: $0.at, window: $0.window,
                             usedPercentage: $0.usedPercentage, resetsAt: $0.resetsAt)
        }
        guard Array(tail).hasNoFiveHourWindow else { return WindowSpec.fixedWindows }
        return WindowSpec.fixedWindows.filter { $0.key != RateLimitWindowName.fiveHour }
    }

    /// The windows the readings hold a series for that `present` (a build's
    /// `windows`) leaves out, each with its series, oldest first: a fixed
    /// window the account no longer has (`presentFixedWindows`) and a scoped
    /// limit the latest poll no longer names. Only the full-history record
    /// pass asks (#424), so a refit never builds these.
    static func windowsGone(rate: [RateRow], scoped: [ScopedRow], present: [WindowSpec])
        -> [(window: WindowSpec, samples: [(at: Date, usedPercentage: Double, resetsAt: Date)])] {
        let keys = Set(present.map(\.key))
        var out: [(window: WindowSpec, samples: [(at: Date, usedPercentage: Double, resetsAt: Date)])] = []
        for spec in WindowSpec.fixedWindows where !keys.contains(spec.key) {
            let samples = rate.compactMap { r in
                r.window == spec.key ? r.resetsAt.map { (at: r.at, usedPercentage: r.usedPercentage, resetsAt: $0) } : nil
            }
            if !samples.isEmpty { out.append((spec, samples.sorted { $0.at < $1.at })) }
        }
        let gone = scoped.filter { isModelScoped($0) && !keys.contains($0.identity) }
        let byIdentity = Dictionary(grouping: gone, by: \.identity)
        for spec in scopedSpecs(gone, identities: Set(byIdentity.keys)) {
            let samples = (byIdentity[spec.key] ?? []).compactMap { s in
                s.resetsAt.map { (at: s.at, usedPercentage: s.usedPercentage, resetsAt: $0) }
            }
            if !samples.isEmpty { out.append((spec, samples.sorted { $0.at < $1.at })) }
        }
        return out
    }

    /// Resolve the scoped `WindowSpec` set from scoped rows: one spec per
    /// identity that (a) is present in the latest batch and (b) is genuinely
    /// model/surface-scoped (not an account-wide `session`/`weekly_all` row,
    /// which the fixed 5h/7d hero windows already own — Decision C). Duration
    /// comes from the group hint with a reset-spacing fallback (Decision B).
    static func scopedWindows(_ scoped: [ScopedRow]) -> [WindowSpec] {
        guard !scoped.isEmpty else { return [] }
        // Latest-batch identities that carry a real scope.
        let liveIdentities = Set(scoped.lazy
            .filter { $0.inLatestBatch && isModelScoped($0) }
            .map { $0.identity })
        guard !liveIdentities.isEmpty else { return [] }
        return scopedSpecs(scoped, identities: liveIdentities)
    }

    /// The spec of each of `identities` from its rows: named by the latest
    /// batch's last row (else its last row), its duration from its resets.
    static func scopedSpecs(_ scoped: [ScopedRow], identities: Set<String>) -> [WindowSpec] {
        let byIdentity = Dictionary(grouping: scoped.filter { identities.contains($0.identity) },
                                    by: { $0.identity })
        var specs: [WindowSpec] = []
        for identity in identities.sorted() {
            guard let rows = byIdentity[identity], let latest = rows.filter({ $0.inLatestBatch }).last ?? rows.last
            else { continue }
            specs.append(WindowSpec.scoped(
                identity: identity, group: latest.group, label: latest.label,
                modelId: latest.modelId, modelDisplayName: latest.modelDisplayName, surface: latest.surface,
                resetSpacings: resetSpacings(rows)))
        }
        return specs
    }

    /// A scoped row is a real per-model/per-surface window (vs. an account-wide
    /// `session`/`weekly_all` limit that duplicates the fixed hero windows) when
    /// it names a model or a surface.
    static func isModelScoped(_ r: ScopedRow) -> Bool {
        (r.modelId?.isEmpty == false) || (r.modelDisplayName?.isEmpty == false) || (r.surface?.isEmpty == false)
    }

    /// Distinct reset-to-reset spacings (seconds) over an identity's history —
    /// the fallback signal for a scoped window's duration when its `group` isn't
    /// a known cadence word.
    static func resetSpacings(_ rows: [ScopedRow]) -> [TimeInterval] {
        let resets = rows.compactMap { $0.resetsAt }
            .map { Date(timeIntervalSince1970: ($0.timeIntervalSince1970 / 60).rounded() * 60) }
        let distinct = Array(Set(resets)).sorted()
        guard distinct.count >= 2 else { return [] }
        return zip(distinct.dropFirst(), distinct).map { $0.timeIntervalSince($1) }
    }

    // MARK: - Idle gate

    /// Share of a weekday's typical daily activity that lands *after* `hour`,
    /// from the activity grid. ~0 means the rest of the day is normally idle;
    /// 1 (the safe default) when the grid can't judge, so the gate never fires
    /// on no information.
    static func remainingActivityShare(_ grid: [[Double]], weekday: Int, afterHour hour: Int) -> Double {
        guard grid.indices.contains(weekday) else { return 1 }
        let row = grid[weekday]
        let total = row.reduce(0, +)
        guard total > 0 else { return 1 }
        let from = hour + 1
        let remaining = from < 24 ? row[from...].reduce(0, +) : 0
        return remaining / total
    }

    // MARK: - Helpers

    /// Complete days as cumulative-by-hour periods, in `keys` order. Live
    /// scoring and the scoreboard's replay (#329) both build them here, so a
    /// replayed day is the same input the live day was.
    static func priorPeriods(_ hours: [String: [Double]], keys: some Sequence<String>,
                             calendar: Calendar) -> [ForecastInput.PriorPeriod] {
        var out: [ForecastInput.PriorPeriod] = []
        for key in keys {
            guard let costs = hours[key], let start = parseDay(key, calendar: calendar),
                  let pts = cumulativePoints(costs, dayStart: start, cap: nil) else { continue }
            // Carry the per-hour costs alongside the cumulative series — the
            // walk-forward calibration reads them thousands of times per
            // refit, and deriving them back from points costs 24 Calendar
            // operations a call (the difference between a ~1.5s and a
            // sub-200ms refit on a 50-day store).
            out.append(.init(start: start, points: pts, cachedHourlyCosts: costs))
        }
        return out
    }

    /// Cumulative-cost `Point` series from a day's per-hour costs: one point at
    /// the middle of each active hour carrying the running total, so
    /// `HourOfDayShapeForecaster.hourlyCosts` reconstructs the per-hour costs
    /// exactly. `cap` limits to hours ≤ cap (today); `lastAt` pins the final
    /// point's timestamp (so "now" isn't in the future). `nil` if no activity.
    static func cumulativePoints(_ hourCosts: [Double], dayStart: Date, cap: Int?, lastAt: Date? = nil) -> [ForecastInput.Point]? {
        let maxHour = min(23, cap ?? 23)
        var cumulative = 0.0
        var pts: [ForecastInput.Point] = []
        for h in 0...maxHour where h < hourCosts.count {
            cumulative += hourCosts[h]
            guard hourCosts[h] > 0 else { continue }
            let at = dayStart.addingTimeInterval(Double(h) * 3600 + 1800)
            pts.append(.init(at: at, cumulative: cumulative))
        }
        guard !pts.isEmpty else { return nil }
        if let lastAt {
            let last = pts.removeLast()
            pts.append(.init(at: min(last.at, lastAt), cumulative: last.cumulative))
        }
        return pts
    }

    private static func buildActivityGrid(
        hourCost: [String: [Double]],
        dailyCosts: [String: Double],
        todayKey: String,
        calendar: Calendar
    ) -> [[Double]] {
        // Span the full calendar from the earliest observed day to the last
        // complete day, so idle (gap) days land in the per-weekday denominator.
        let allKeys = Set(hourCost.keys).union(dailyCosts.keys).filter { $0 < todayKey }
        guard let minKey = allKeys.min(),
              let start = parseDay(minKey, calendar: calendar),
              let todayStart = parseDay(todayKey, calendar: calendar),
              let lastComplete = calendar.date(byAdding: .day, value: -1, to: todayStart) else {
            return [[Double]](repeating: [Double](repeating: 0, count: 24), count: 7)
        }
        var dayCount = [Double](repeating: 0, count: 7)
        var activeCount = [[Double]](repeating: [Double](repeating: 0, count: 24), count: 7)
        var day = start
        while day <= lastComplete {
            let key = TokenSample.formatDate(day, timeZone: calendar.timeZone)
            let wd = calendar.component(.weekday, from: day) - 1
            if wd >= 0 && wd < 7 {
                dayCount[wd] += 1
                if let hours = hourCost[key] {
                    for h in 0..<24 where hours[h] > 0 { activeCount[wd][h] += 1 }
                }
            }
            guard let next = calendar.date(byAdding: .day, value: 1, to: day) else { break }
            day = next
        }
        var grid = [[Double]](repeating: [Double](repeating: 0, count: 24), count: 7)
        for wd in 0..<7 where dayCount[wd] > 0 {
            for h in 0..<24 { grid[wd][h] = activeCount[wd][h] / dayCount[wd] }
        }
        return grid
    }

    static func parseDay(_ ymd: String, calendar: Calendar) -> Date? {
        let p = ymd.split(separator: "-").compactMap { Int($0) }
        guard p.count == 3 else { return nil }
        var dc = DateComponents(); dc.year = p[0]; dc.month = p[1]; dc.day = p[2]
        return calendar.date(from: dc)
    }
}
