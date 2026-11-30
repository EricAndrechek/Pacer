import Foundation

/// Forward-trajectory forecasting for a rate-limit window's usage curve — the
/// model layer behind the dashed projection overlaid on the 5h/7d pace charts.
///
/// Unlike the end-of-period *total* ensemble (which returns a scalar), a burn
/// surface wants the whole forward *curve*: usage% at every future instant
/// from now to the window reset, so it can be drawn against the actual line.
/// Same tournament idea though — several curve fits compete, scored by how
/// well they predicted the *remainder* of the user's past cycles, and the
/// per-window winner's trajectory is what we plot.
///
/// On real data there's no universal winner (recency-weighted tracks the 5h
/// window best; plain linear-over-a-recent-window tracks the 7d best), which
/// is exactly why this is a backtest-selected ensemble rather than one
/// hardcoded fit.
public enum BurnTrajectory {

    /// One usage observation in a cycle.
    public struct Sample: Sendable, Equatable {
        public let at: Date
        public let usedPercentage: Double
        public init(at: Date, usedPercentage: Double) {
            self.at = at
            self.usedPercentage = usedPercentage
        }
    }

    /// A cycle's samples plus its boundaries. `now` is the projection origin
    /// (the latest real sample for the live chart; a past cut for backtests).
    public struct PartialCycle: Sendable {
        public let samples: [Sample]      // within [cycleStart, now], time-ordered
        public let now: Date
        public let cycleStart: Date
        public let resetsAt: Date
        public init(samples: [Sample], now: Date, cycleStart: Date, resetsAt: Date) {
            var seen = samples.filter { $0.at <= now }.sorted { $0.at < $1.at }
            // A window opens at 0%: that is a reading, not a guess. Counting
            // it lets a model draw a line from the window's first poll. An
            // account read every 5–10 minutes otherwise had no forecast for
            // the first 10–20 minutes of every window: a line needs two
            // readings, and only 45% of 5-hour windows had them by minute 6.
            // Measured on the owner's store, the anchored line beats both a
            // flat meter and the account's typical final from minute 6, and
            // costs ≤ 0.5 pp from minute 15 on.
            if let first = seen.first, first.at > cycleStart.addingTimeInterval(1) {
                seen.insert(Sample(at: cycleStart, usedPercentage: 0), at: 0)
            }
            self.samples = seen
            self.now = now
            self.cycleStart = cycleStart
            self.resetsAt = resetsAt
        }
        public var durationHours: Double { resetsAt.timeIntervalSince(cycleStart) / 3600 }
        public var nowHours: Double { now.timeIntervalSince(cycleStart) / 3600 }
        func hours(_ date: Date) -> Double { date.timeIntervalSince(cycleStart) / 3600 }

        /// The live meter's value (#318), when the asker has one: what the
        /// meter reads now, estimated from the spend since its last reading.
        ///
        /// Its own input, beside the readings and never among them: a sample
        /// appended to `samples` would be fitted as if the server had said
        /// it, and the fit, the self-evaluation record and the residuals all
        /// learn from readings only. Only the asking path sets it
        /// (`UsageIntelligenceEngine`'s `live:` parameters); refits, scoring
        /// and snapshots never do, so with no live value every answer is
        /// byte-identical to one without this.
        public var liveUsed: Double?

        /// Where the forecast starts: the live value when there is one, else
        /// the last reading.
        public var usedNow: Double { liveUsed ?? samples.last?.usedPercentage ?? 0 }

        /// This cycle with `live` as "used now", when it describes this
        /// cycle: built on this cycle's latest reading or a newer one, in
        /// the same window (`RateLimitCycle.contains`, never `resetsAt ==`),
        /// and not restarted past its reset. Otherwise unchanged.
        public func withLive(_ live: LiveMeterValue?, duration: TimeInterval) -> PartialCycle {
            guard let live, !live.restarted,
                  RateLimitCycle.contains(sampleReset: live.reading.resetsAt, resets: resetsAt, duration: duration),
                  live.reading.at >= (samples.last?.at ?? .distantPast).addingTimeInterval(-1)
            else { return self }
            var out = self
            // The number the surfaces show (one decimal when an estimate), so
            // the forecast starts where the hero number and the chart's tip
            // are.
            out.liveUsed = live.shownPercent
            return out
        }
    }

    /// A complete past cycle, used for backtesting.
    public struct Cycle: Sendable {
        public let samples: [Sample]
        public let cycleStart: Date
        public let resetsAt: Date
        public init(samples: [Sample], cycleStart: Date, resetsAt: Date) {
            self.samples = samples.sorted { $0.at < $1.at }
            self.cycleStart = cycleStart
            self.resetsAt = resetsAt
        }

        /// The highest reading: where the meter ended.
        public var final: Double { samples.map(\.usedPercentage).max() ?? 0 }

        /// What a forecast made in this cycle is graded against: `final`,
        /// when something was used.
        ///
        /// Also when the readings stopped before the reset (Pacer quit, the
        /// Mac asleep), though the meter could have climbed unseen after
        /// them: it seldom does. On the owner's store the meter moved across
        /// 31 of 103 gaps inside five-hour cycles and 19 of 374 inside weekly
        /// ones, since a Mac that is not reading is usually not being used
        /// either. Treating those cycles as censored (#424) dropped 35 of 589
        /// five-hour and 11 of 55 weekly cycles from the record and the
        /// bands, and replayed walk-forward it made every forecast worse:
        /// five-hour median miss 3.78 → 4.00 pp and early-window band
        /// coverage 0.72 → 0.69; weekly median 1.13 → 2.00 pp, with bands
        /// stated at 157 moments instead of 222 (`research/harness/gap_rules.py`).
        public var gradedFinal: Double? {
            let f = final
            return f > 0 ? f : nil
        }

        /// The readings a forecast made at `now` had, when they show the
        /// meter there: at least three, the last no more than
        /// `ReadingCoverage.maxGap` before `now`. Nil: nothing is graded at
        /// `now`. A cut inside a gap is a moment nobody was reading, so no
        /// forecast was shown then, and the readings from before the gap say
        /// nothing about what the meter did in it: graded, the gap's climb
        /// was charged to the model (#424). Every grading and backtest of a
        /// cut reads this, so they all skip the same cuts.
        public func gradedReadings(at now: Date) -> [Sample]? {
            let seen = samples.prefix { $0.at <= now }
            guard seen.count >= 3, let last = seen.last, !ReadingCoverage.isGap(from: last.at, to: now)
            else { return nil }
            return Array(seen)
        }

        /// The cut fractions of `cuts` this cycle is graded at: every cut
        /// `gradedReadings` answers, none when nothing was used.
        public func gradedCuts(_ cuts: [Double]) -> [Double] {
            guard gradedFinal != nil else { return [] }
            let duration = resetsAt.timeIntervalSince(cycleStart)
            guard duration > 0 else { return [] }
            return cuts.filter { gradedReadings(at: cycleStart.addingTimeInterval(duration * $0)) != nil }
        }
    }

    /// A curve-fit candidate. `fit` returns a closure giving projected usage%
    /// at any future date, or nil when it can't fit the cycle-so-far.
    public protocol Model: Sendable {
        var id: String { get }
        var complexity: Int { get }
        func fit(_ cycle: PartialCycle) -> (@Sendable (Date) -> Double)?
    }

    /// The end-at-reset value the app shows for a projection: anchored to the
    /// live value (shift up only: smoothed fits sit under a spiking last
    /// sample) and clamped to [usedNow, 100]. The outlook's point, the
    /// self-eval record and the conformal residuals all go through this, so a
    /// model is graded on what the user is shown. Scoring the raw line instead
    /// rewarded how far past 100% it ran: 45–288 pp of "error" on 7-day early
    /// cuts whose displayed value was off by 0–8 pp (#300). The harness's
    /// `displayed_at_reset` is its port, pinned by `RLDisplayedParityTests`.
    public static func displayedAtReset(_ projection: (Date) -> Double, partial: PartialCycle) -> Double {
        let anchor = max(0, partial.usedNow - projection(partial.now))
        return min(100, max(partial.usedNow, projection(partial.resetsAt) + anchor))
    }

    /// The selected fit's forward trajectory, sampled for plotting.
    public struct Trajectory: Sendable, Equatable {
        public let modelId: String
        /// Points from `now` to `resetsAt`, inclusive, clamped to 0…100 for display.
        public let points: [Sample]
        /// First future instant the (unclamped) projection reaches 100%, if any.
        public let crossesFullAt: Date?
    }

    /// Default roster. Quadratic is deliberately excluded — it reliably
    /// explodes on real cycles and was the worst fit in every backtest.
    public static var defaultModels: [any Model] {
        [
            LinearRecent(),
            RecencyWeighted(),
            DampedAcceleration(),
            Saturating(),
            KalmanTrend(),
            RecentRate(),
        ]
    }

    // MARK: - Backtest + selection

    /// Score each model by how well it predicted the *remainder* of past
    /// cycles, reusing the ensemble's `Backtester.Score` so the shared
    /// `ForecastSelector` can pick the winner. Error is median absolute
    /// percentage-*points* over the unseen tail of each cycle.
    public static func score(
        models: [any Model],
        cycles: [Cycle],
        cutFractions: [Double] = [0.5, 0.6, 0.7]
    ) -> [Backtester.Score] {
        models.map { model in
            var errors: [Double] = []
            var attempts = 0
            for cycle in cycles {
                let duration = cycle.resetsAt.timeIntervalSince(cycle.cycleStart)
                for cf in cutFractions {
                    let now = cycle.cycleStart.addingTimeInterval(duration * cf)
                    let future = cycle.samples.filter { $0.at > now }
                    guard let seen = cycle.gradedReadings(at: now), future.count >= 2 else { continue }
                    attempts += 1
                    let partial = PartialCycle(samples: seen, now: now,
                                               cycleStart: cycle.cycleStart, resetsAt: cycle.resetsAt)
                    guard let projection = model.fit(partial) else { continue }
                    let absErrors = future.map { abs(projection($0.at) - $0.usedPercentage) }
                    errors.append(absErrors.sorted()[absErrors.count / 2])  // per-cycle median
                }
            }
            let coverage = attempts == 0 ? 0 : Double(errors.count) / Double(attempts)
            return Backtester.Score(
                id: model.id, complexity: model.complexity,
                medianAbsPctError: median(errors),
                meanAbsPctError: errors.isEmpty ? .infinity : errors.reduce(0, +) / Double(errors.count),
                coverage: coverage, scoredCount: errors.count)
        }
    }

    /// A drop of at least this many utilisation points, landing at or below
    /// `resetLowMax`, marks an *off-schedule reset* inside one anchor's samples.
    /// Within a real cycle utilisation is monotone non-decreasing, so only a
    /// reset produces that. (The companion to `GlobalRateLimitReset.detect`,
    /// reading the value drop the dropped null-anchor samples leave behind.)
    static let resetDropPoints: Double = 15
    static let resetLowMax: Double = 5

    /// First index *after* the last in-cycle reset, or 0 when the run never
    /// resets. Used to keep only the post-reset tail of a contaminated cycle.
    static func postResetStartIndex(
        _ rows: [(at: Date, usedPercentage: Double, resetsAt: Date)]
    ) -> Int {
        guard rows.count > 1 else { return 0 }
        var split = 0
        for i in 1..<rows.count where
            rows[i - 1].usedPercentage - rows[i].usedPercentage >= resetDropPoints
            && rows[i].usedPercentage <= resetLowMax {
            split = i
        }
        return split
    }

    /// Segment a flat run of samples (each carrying its window's `resetsAt`)
    /// into the current partial cycle and the prior complete cycles, by
    /// grouping on the reset boundary. The group whose reset is latest is the
    /// current cycle; the rest are history for the backtest. `duration` is the
    /// window length (5h or 7d). Order-agnostic.
    ///
    /// Reset-aware: an off-schedule global reset can zero a window mid-cycle
    /// while leaving its `resetsAt` anchor unchanged (Anthropic restored the
    /// same 7-day anchor on 2026-06-20), which would otherwise fuse the pre-
    /// and post-reset readings into one NON-MONOTONE cycle — distorting the live
    /// fit (a bogus negative slope, an under-scaled level, the wrong band
    /// stratum) and poisoning the completed-cycle backtest the engine learns
    /// from. We keep only the post-reset tail of such a group and re-anchor its
    /// start to the reset, so every cycle handed downstream is monotone from
    /// its own start.
    public static func segment(
        samples: [(at: Date, usedPercentage: Double, resetsAt: Date)],
        duration: TimeInterval,
        now: Date
    ) -> (current: PartialCycle?, history: [Cycle]) {
        let sorted = samples.sorted { $0.at < $1.at }
        var groups: [Date: [(at: Date, usedPercentage: Double, resetsAt: Date)]] = [:]
        // Bucket by reset rounded to the minute so jitter doesn't split a cycle.
        for s in sorted {
            let key = Date(timeIntervalSince1970: (s.resetsAt.timeIntervalSince1970 / 60).rounded() * 60)
            groups[key, default: []].append(s)
        }
        guard let currentReset = groups.keys.max() else { return (nil, []) }

        var history: [Cycle] = []
        var current: PartialCycle?
        for (key, rowsRaw) in groups {
            let rows = rowsRaw.sorted { $0.at < $1.at }
            // Drop the pre-reset prefix of a contaminated cycle.
            let split = postResetStartIndex(rows)
            let kept = Array(rows[split...])
            guard !kept.isEmpty else { continue }
            // Use the real reset from the readings, not the rounded group key.
            let reset = kept.map { $0.resetsAt }.max() ?? key
            // A reset restarts the budget at the drop edge (the last reading
            // before the collapse ≈ the reset instant, and a safe lower bound
            // on it); an unbroken cycle begins one window-length before reset.
            let cycleStart = split > 0 ? rows[split - 1].at : reset.addingTimeInterval(-duration)
            let cycleSamples = kept.map { Sample(at: $0.at, usedPercentage: $0.usedPercentage) }
            if key == currentReset {
                current = PartialCycle(samples: cycleSamples, now: now, cycleStart: cycleStart, resetsAt: reset)
            } else {
                history.append(Cycle(samples: cycleSamples, cycleStart: cycleStart, resetsAt: reset))
            }
        }
        return (current, history.sorted { $0.cycleStart < $1.cycleStart })
    }

    /// One model's forward trajectory plus its realized accuracy — for the
    /// "show all models" detail view. Built by the engine
    /// (`UsageIntelligenceEngine.rateLimitTrajectories`), which pairs each
    /// candidate with its accuracy from the persisted per-user track record.
    public struct ScoredTrajectory: Sendable, Identifiable {
        public let modelId: String
        public let complexity: Int
        public let trajectory: Trajectory
        /// Typical absolute error (percentage points) of the displayed value
        /// against the realized final of completed cycles — the statistic
        /// selection ranks by (`EngineSelfEval.typicalError`). `.infinity`
        /// when there's no record yet.
        public let typicalAbsError: Double
        public let coverage: Double
        public let isSelected: Bool
        /// Why this model has no line this cycle ("nothing used yet this
        /// cycle"), or nil when it projects. The compare sheet lists every
        /// model the window knows, with its record, rather than only those
        /// that fit (#307): at 0% a weekly window showed 3–4 rows of six.
        public var unavailableReason: String? = nil
        /// Whether this model has a line this cycle.
        public var canProject: Bool { unavailableReason == nil }
        public var id: String { modelId }

        /// The same trajectory, marked as the one on display. Used when the
        /// scoreboard's pick could not fit this cycle and a present model has
        /// to stand in — see `rateLimitTrajectories`.
        public func selecting() -> ScoredTrajectory {
            ScoredTrajectory(modelId: modelId, complexity: complexity, trajectory: trajectory,
                             typicalAbsError: typicalAbsError, coverage: coverage, isSelected: true,
                             unavailableReason: unavailableReason)
        }
    }

    /// Friendly display name for a model id: what the line does, in words.
    public static func displayName(_ modelId: String) -> String {
        switch modelId {
        case "linear-recent": return "Straight line, recent stretch"
        case "recency-weighted": return "Trend, weighted to recent"
        case "damped-acceleration": return "Trend with a fading speed-up"
        case "saturating": return "Slowing toward a ceiling"
        case "kalman-trend": return "Smoothed trend (Kalman filter)"
        case "recent-rate": return "Latest pace, held"
        case "diurnal-rate": return "Your daily rhythm"
        // A ported arena model: named from its parts (`ArenaModelNames`), so
        // the sheet never shows a folder name.
        default: return ArenaModelNames.displayName(modelId) ?? modelId
        }
    }

    /// One line on what a model does, for the compare sheet's hover.
    public static func summary(_ modelId: String) -> String? {
        switch modelId {
        case "linear-recent": return "A straight line through the most recent readings, extended to the reset."
        case "recency-weighted": return "One straight line through the whole window, recent readings weighted most."
        case "damped-acceleration": return "The weighted trend, plus a speed-up term that fades before the reset."
        case "saturating": return "A curve that rises and flattens toward a ceiling it fits."
        case "kalman-trend": return "A filter that tracks your level and pace through noisy readings."
        case "recent-rate": return "Your most recent rise, held at the same pace until the reset."
        case "diurnal-rate": return "Your usual pace at each hour of each weekday, added up to the reset."
        default: return ArenaModelNames.summary(modelId)
        }
    }

    /// How a model works, with the numbers it runs on for a window of this
    /// length — the compare sheet's info popover. Read from the same
    /// constants the models fit with (`EngineParams`, `RecentRate.lookback`),
    /// so the text can't drift from the code.
    public static func howItWorks(_ modelId: String, windowDuration: TimeInterval) -> String? {
        let p = EngineParams.current
        switch modelId {
        case "linear-recent":
            let span = approxSpan(windowDuration * p.linearRecentLookbackFraction)
            return "Fits a least-squares line through the readings of the last \(span) and extends it to the reset. "
                + "It follows a change of pace quickly; early in a window it has only a few readings to go on."
        case "recency-weighted":
            let halfLife = approxSpan(windowDuration * p.recencyHalfLifeFraction)
            return "Fits one straight line through every reading in the window, weighting each by how recent it is: "
                + "a reading's weight halves every \(halfLife). One busy stretch early on doesn't steer it."
        case "damped-acceleration":
            return "Fits the weighted trend with an extra term for speeding up or slowing down, so the line can bend "
                + "when your pace is changing. The speed-up fades over the time left, so it can't run away."
        case "saturating":
            return "Fits L·(1 − e^(−k·t)), a curve that climbs fast and flattens toward a ceiling L, trying ceilings "
                + "and keeping the one closest to this window's readings. It suits usage that tapers off."
        case "kalman-trend":
            return "A Kalman filter estimates your current level and pace, weighing each new reading against how "
                + "noisy readings usually are, and carries the smoothed pace forward to the reset."
        case "recent-rate":
            let span = approxSpan(RecentRate.lookback(cycleDuration: windowDuration))
            return "Takes how far the meter rose over the last \(span) and assumes that pace holds from the latest "
                + "reading until the reset. No curve is fitted, so a few odd readings can't bend it."
        case "diurnal-rate":
            return "Learns how fast your usage usually climbs at each hour of each weekday, then adds up the hours "
                + "left until the reset, so quiet nights and weekends add little. One scale factor matches it to "
                + "this window's pace so far."
        default:
            // Arena models describe themselves in one line; their numbers
            // live in their ports, not in `EngineParams`.
            return ArenaModelNames.summary(modelId)
        }
    }

    /// "45 minutes" / "90 minutes" / "25 hours" / "2 days".
    static func approxSpan(_ seconds: TimeInterval) -> String {
        if seconds < 2 * 3600 {
            let m = max(5, SafeInt.value((seconds / 300), rounding: .toNearestOrAwayFromZero) * 5)
            return m == 60 ? "hour" : "\(m) minutes"
        }
        if seconds < 36 * 3600 {
            let h = SafeInt.value((seconds / 3600), rounding: .toNearestOrAwayFromZero)
            return h == 24 ? "day" : "\(h) hours"
        }
        return "\(SafeInt.value((seconds / 86400), rounding: .toNearestOrAwayFromZero)) days"
    }

    static func median(_ xs: [Double]) -> Double {
        guard !xs.isEmpty else { return .infinity }
        let s = xs.sorted(); let n = s.count
        return n % 2 == 1 ? s[n / 2] : (s[n / 2 - 1] + s[n / 2]) / 2
    }

    /// Rebase a forward projection so its first sample lands exactly on the
    /// live actual-line tail `(tailTime, tailValue)`, so the dashed line
    /// *continues* the solid one with no step.
    ///
    /// Why this is needed: the engine builds a trajectory from the feature
    /// snapshot captured at its last refit — its first point is `(f.now,
    /// usedNow)`. By the time a view (or a widget reading a persisted
    /// snapshot) renders, a newer sample and a later clock have usually moved
    /// the actual tail *past* that origin, so the projection draws starting
    /// below and behind the current dot — a visible gap in the compare-models
    /// modal, and near the cap a stray floating crossing dot on the dashboard
    /// card. The join can't be reconciled engine-side (the actor never sees
    /// the view's live `@Query` tail), so we shift the whole curve here: time
    /// by the clock delta, value by the level delta (every rebased sample
    /// stays ≥ `tailTime` because the inputs are time-ordered from the
    /// origin). The cap crossing is recomputed as the first rebased sample to
    /// reach `cap`, so the drawn line and the "limit in N min" marker agree
    /// with the live position rather than the stale snapshot.
    ///
    /// Tuple-based and public so the app views (via ``Trajectory/reanchored(toTime:value:cap:)``)
    /// and the widget extension (which only has decoded `(time, value)` points)
    /// share the exact same math.
    public static func reanchor(
        points: [(at: Date, value: Double)],
        toTime tailTime: Date,
        value tailValue: Double,
        cap: Double = 100
    ) -> (points: [(at: Date, value: Double)], crossesFullAt: Date?) {
        guard let origin = points.first else { return (points, nil) }
        let dt = tailTime.timeIntervalSince(origin.at)
        let dy = tailValue - origin.value
        var out: [(at: Date, value: Double)] = []
        out.reserveCapacity(points.count)
        var crossing: Date?
        for p in points {
            let t = p.at.addingTimeInterval(dt)
            let raw = p.value + dy
            out.append((t, min(cap, max(0, raw))))
            // The curve ends at the cap: a flat run pinned at 100% past the
            // crossing is noise (matches how the engine truncates its own).
            if raw >= cap { crossing = t; break }
        }
        return (out, crossing)
    }
}

public extension BurnTrajectory.Trajectory {
    /// ``BurnTrajectory/reanchor(points:toTime:value:cap:)`` applied to this
    /// trajectory's samples — see there for the full rationale.
    func reanchored(toTime tailTime: Date, value tailValue: Double, cap: Double = 100) -> BurnTrajectory.Trajectory {
        let r = BurnTrajectory.reanchor(
            points: points.map { ($0.at, $0.usedPercentage) },
            toTime: tailTime, value: tailValue, cap: cap)
        return BurnTrajectory.Trajectory(
            modelId: modelId,
            points: r.points.map { .init(at: $0.at, usedPercentage: $0.value) },
            crossesFullAt: r.crossesFullAt)
    }
}

public extension BurnTrajectory.ScoredTrajectory {
    /// Rebase the underlying trajectory onto the live tail while preserving
    /// this candidate's accuracy record and selection flag.
    func reanchored(toTime tailTime: Date, value tailValue: Double, cap: Double = 100) -> BurnTrajectory.ScoredTrajectory {
        BurnTrajectory.ScoredTrajectory(
            modelId: modelId, complexity: complexity,
            trajectory: trajectory.reanchored(toTime: tailTime, value: tailValue, cap: cap),
            typicalAbsError: typicalAbsError, coverage: coverage, isSelected: isSelected,
            unavailableReason: unavailableReason)
    }
}
