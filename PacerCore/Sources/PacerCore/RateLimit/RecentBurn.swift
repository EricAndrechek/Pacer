import Foundation

/// The burn rate over the last few polls, measured rather than modelled.
///
/// The engine's `slopePercentPerHour` reads a 90-minute lookback on a session
/// window and 24 hours on a weekly one, which is right for a forecast and
/// wrong for a decision you are making now: it deliberately smooths away the
/// burst you are in the middle of. This is the other number — first-to-last
/// over the last half hour, no weighting, no fit — for as long as the
/// readings can resolve one over that half hour.
///
/// **Poll resolution is the floor and it is not ours to lower.** A single
/// token is polled every 5 minutes (`OAuthPollScheduler.Tuning`, whose
/// per-token invariant is what keeps Pacer off Anthropic's ~30-minute
/// throttle), so a 30-minute lookback is six readings on a well-fed account
/// and two on an account with one token. Below two readings there is no slope
/// and this returns nil rather than a confident zero.
///
/// **Whole points are the other floor (#358).** The server reports every
/// window in whole percent. A 5-hour window burning a tenth of its even pace
/// (2%/h) climbs a point every half hour, so half an hour resolves it. A
/// weekly window at 1–4%/h — several times its even pace of 0.6%/h — often
/// climbs no point in half an hour at all, and first-to-last read exactly 0
/// while it was plainly rising: on the owner's store, 840 of the 2,331
/// weekly moments that rose over the next half hour had been called 0. So
/// when the half hour climbed fewer than `resolvingPoints`, the rate comes
/// from the ticks instead (`fromTicks`), reaching back as far as
/// `lookbackLimit`: the span over which one point is a tenth of the window's
/// even pace, the same resolution the half hour gives a 5-hour window. That
/// is the half hour itself on a 5-hour window, whose answers are therefore
/// unchanged, and 16.8 hours on a weekly one.
public enum RecentBurn {

    /// One reading, flattened so both sample tables feed the same maths.
    public struct Reading: Sendable, Equatable {
        public let at: Date
        public let percent: Double
        public let resetsAt: Date?

        public init(at: Date, percent: Double, resetsAt: Date?) {
            self.at = at
            self.percent = percent
            self.resetsAt = resetsAt
        }
    }

    /// Default lookback. Long enough to hold two readings at the slowest
    /// cadence, short enough that a burst still dominates it.
    public static let defaultLookback: TimeInterval = 1800

    /// How far back the rate may reach for a window of `duration` when the
    /// lookback climbed too little to measure: a tenth of the window, never
    /// less than `lookback`. A point over this span is a tenth of the window's
    /// even pace (100% per `duration`), which is the resolution `lookback`
    /// gives the 5-hour window it was chosen for. A caller that hands over
    /// readings this far back gets the weekly rate (#358); one that hands
    /// over only the last half hour gets the half-hour answer, as before.
    ///
    /// Not shorter: replayed on the owner's store (`RecentBurnReplayProbe`),
    /// a six-hour reach called 340 of the 4,089 weekly moments that rose
    /// over the next two hours 0, against 218 at this one. Not longer: past
    /// it, a point is under a tenth of the window's even pace, a rate too
    /// slow to be worth reaching further back to see.
    public static func lookbackLimit(duration: TimeInterval,
                                     lookback: TimeInterval = defaultLookback) -> TimeInterval {
        max(lookback, duration / 10)
    }

    /// The climb, in whole points, the lookback must show for first-to-last
    /// over it to stand. Below it the readings moved by at most one step of
    /// their own resolution, and first-to-last is 0 or a full point's worth
    /// of rate depending only on where the ticks happened to fall.
    static let resolvingPoints = 2.0

    /// Percentage points per hour across `lookback`, or across the ticks
    /// back to `lookbackLimit` when `lookback` climbed less than
    /// `resolvingPoints`; nil when the readings cannot support one.
    ///
    /// **Same cycle only.** A window that reset inside the lookback went from
    /// 90% to 0%, and a slope fitted across that is a large negative number
    /// describing nothing. `currentCycle` keeps the newest reading's cycle,
    /// which also holds when that reading carries no reset (#339). Never
    /// negative, then: inside one cycle usage does not fall.
    ///
    /// Nil when the newest reading is older than `lookback`, and when its own
    /// window had closed by `now`: what it measured was the last cycle's
    /// burn, and the next reading starts a new one.
    ///
    /// **Continuous readings only (#421).** The rate reads the readings
    /// since the last gap in coverage (`ReadingCoverage.continuousRun`), and
    /// no span shorter than `ReadingCoverage.minRateSpan`. A reading after a
    /// gap is a level, not a tick: its value is known, not when the meter got
    /// there. An account whose login had lapsed for 61 hours came back with
    /// the oauth lane's 98% and the cswap lane's 99%, 16 s apart, and nothing
    /// else in reach: first-to-last over those two read 222%/h, which
    /// `pacer gate`, the card and the rotation controller all acted on. Nil
    /// sends them to the engine's slope, or to no rate at all, rather than to
    /// a gap read as a burn.
    public static func percentPerHour(
        readings: [Reading],
        now: Date = Date(),
        duration: TimeInterval,
        lookback: TimeInterval = defaultLookback
    ) -> Double? {
        let recentCutoff = now.addingTimeInterval(-lookback)
        let cutoff = now.addingTimeInterval(-lookbackLimit(duration: duration, lookback: lookback))
        let sorted = ascending(readings.filter { $0.at >= cutoff })
        let run = Array(ReadingCoverage.continuousRun(sorted, at: \.at))
        let cycle = currentCycle(run, duration: duration)
        guard let newest = cycle.last, newest.at >= recentCutoff else { return nil }
        if let reset = newest.resetsAt, reset <= now { return nil }
        if let first = cycle.first(where: { $0.at >= recentCutoff }),
           newest.percent - first.percent >= resolvingPoints,
           newest.at.timeIntervalSince(first.at) >= ReadingCoverage.minRateSpan {
            return perHour(newest.percent - first.percent, over: newest.at.timeIntervalSince(first.at))
        }
        return fromTicks(cycle)
    }

    /// How far back the short-term rate reads (#614), from the newest reading.
    public static let shortLookback: TimeInterval = 600

    /// The climb over the last few readings, in points per hour (#614): first
    /// to last across the readings in the `shortLookback` (10 minutes) up to
    /// the newest one, inside its cycle and its continuous run. Nil when they
    /// span under `ReadingCoverage.minRateSpan` or climbed under
    /// `resolvingPoints`, and when the newest reading is older than
    /// `shortLookback` or its window had closed by `now`.
    ///
    /// **Why a second rate.** `percentPerHour` reads half an hour, and a
    /// surge outruns it: on 2026-12-09 a dozen sessions on one login took its
    /// 5-hour window 73 → 77 → 88 → 91 → 97 → 100 in 16 minutes, readings
    /// three minutes apart. At 88% the half hour read about 76%/h while the
    /// last seven minutes climbed at 134%/h, so `pacer gate` padded for the
    /// slower rate, said GO at 88 and 91, and the sessions ran into the hard
    /// limit mid-step. The gate pads by the faster of the two
    /// (`PaceRules.burnRate`), so a surge pulls the stop point down within a
    /// reading or two and a lull never raises it above what the half hour
    /// allows.
    ///
    /// **Measured from the newest reading back, not from `now`.** The gate
    /// pads for the reading's age separately; anchoring here on `now` would
    /// shrink the span as the reading ages and leave no rate at all a few
    /// minutes after it.
    ///
    /// **Two points at least.** A 10-minute span at whole-point resolution
    /// reads one tick as 6–12%/h. On a weekly window, whose real burn is a
    /// point or two an hour, that would shorten every GO near its limit for
    /// nothing; under two points the half-hour (or tick) rate already says
    /// all the readings can. Two points in ten minutes, 12%/h, is where a
    /// short span starts to say something the half hour cannot.
    ///
    /// Replayed on the owner's store (`GateSurgeReplayProbe`: the one login
    /// with a 5-hour window, 28 hours of readings over 12-09 and 12-10, five
    /// cycles that reached 100%, a gate every minute between readings): a GO
    /// followed by 100% within 10 minutes went from 10 moments of 1,939 to 3,
    /// and within the GO's own life from 10 to 5, at the cost of 9 more
    /// pauses, 7 of which reached 100% within 10 minutes anyway. On the
    /// cycle above the gate first stops at 88%, 9 minutes before the limit,
    /// where it stopped at 97%, 3 minutes before. No GO was followed by 100%
    /// at the very next reading under either rule: what ran into the limit
    /// was work started on a GO that outlived it. On five accounts' weekly
    /// windows (18,940 moments) it changed no verdict.
    public static func shortTermPercentPerHour(
        readings: [Reading],
        now: Date = Date(),
        duration: TimeInterval
    ) -> Double? {
        let sorted = ascending(readings)
        guard let newest = sorted.last, newest.at >= now.addingTimeInterval(-shortLookback) else { return nil }
        if let reset = newest.resetsAt, reset <= now { return nil }
        let cutoff = newest.at.addingTimeInterval(-shortLookback)
        let recent = sorted[(sorted.firstIndex { $0.at >= cutoff } ?? sorted.endIndex)...]
        let cycle = currentCycle(Array(ReadingCoverage.continuousRun(recent, at: \.at)), duration: duration)
        guard let first = cycle.first else { return nil }
        let span = newest.at.timeIntervalSince(first.at)
        let climb = newest.percent - first.percent
        guard span >= ReadingCoverage.minRateSpan, climb >= resolvingPoints else { return nil }
        return perHour(climb, over: span)
    }

    /// How long the readings behind the newest have been continuous (#427):
    /// the span of `ReadingCoverage.continuousRun` over the readings within
    /// the same reach `percentPerHour` reads, newest minus oldest. Right after
    /// a resume that is the span of the post-gap readings (0 for one reading);
    /// after an unbroken stretch it is the reach itself. A consumer that sees
    /// `recent_burn` absent and a small `sample_age` cannot tell a resumed
    /// account from a quiet one; this says which, and how soon a rate comes
    /// (`ReadingCoverage.minRateSpan`). Nil with no reading in reach.
    public static func coverageSeconds(
        readings: [Reading],
        now: Date = Date(),
        duration: TimeInterval,
        lookback: TimeInterval = defaultLookback
    ) -> TimeInterval? {
        let cutoff = now.addingTimeInterval(-lookbackLimit(duration: duration, lookback: lookback))
        let sorted = ascending(readings.filter { $0.at >= cutoff })
        let run = ReadingCoverage.continuousRun(sorted, at: \.at)
        guard let first = run.first, let last = run.last else { return nil }
        return last.at.timeIntervalSince(first.at)
    }

    /// `readings` oldest first. Ties by percent: two lanes landing in the same
    /// instant are not a drop, and within a cycle the higher of them is the
    /// later state.
    ///
    /// A weekly window hands over up to 16.8 hours of readings, thousands on
    /// a busy account, and the callers already hold them in time order (the
    /// card newest first), so an ordered input is reversed or kept rather
    /// than sorted on every draw.
    static func ascending(_ readings: [Reading]) -> [Reading] {
        let before = { (a: Reading, b: Reading) in (a.at, a.percent) <= (b.at, b.percent) }
        if zip(readings, readings.dropFirst()).allSatisfy(before) { return readings }
        if zip(readings, readings.dropFirst()).allSatisfy({ before($1, $0) }) { return readings.reversed() }
        return readings.sorted { ($0.at, $0.percent) < ($1.at, $1.percent) }
    }

    /// The newest reading's cycle: the run of readings back from it that
    /// stays in one window. The run stops at the first reading that
    ///
    /// - is higher than the one after it. Usage never falls inside a window,
    ///   so a fall is a reset wherever the anchors say; that includes an
    ///   off-schedule reset that kept the old anchor, and a reading at 0%
    ///   whose `resets_at` is null because the new window has not opened yet;
    /// - carries a reset at or before the newest reading: its window had
    ///   already closed;
    /// - carries a reset outside the run's anchor (`RateLimitCycle.contains`,
    ///   never `==`: the server's reset jitters in the milliseconds). The
    ///   anchor is the newest reset in the run, so a newest reading with
    ///   null `resets_at` takes the one before it.
    ///
    /// A null reset, on its own, stops nothing: it is the server's 0% at the
    /// start of a window and says nothing about which one.
    ///
    /// Anchoring on the newest reading's reset alone (#339) let every older
    /// reading in whenever that reset was null, which the server sends at 0%
    /// on about a quarter of 5-hour readings: right after a reset, 9% → 0%
    /// read −19%/h and held there for the half hour. Replayed on the owner's
    /// store (`RecentBurnReplayProbe`, a moment every 10 minutes over every
    /// reading of four accounts), 142 of 15,396 five-hour moments and 6 of
    /// 18,521 weekly ones read negative; none do now.
    static func currentCycle(_ sorted: [Reading], duration: TimeInterval) -> ArraySlice<Reading> {
        guard let newest = sorted.last else { return [] }
        var anchor = newest.resetsAt
        var start = sorted.endIndex - 1
        while start > sorted.startIndex {
            let earlier = sorted[start - 1]
            if earlier.percent > sorted[start].percent { break }
            if let reset = earlier.resetsAt {
                if reset <= newest.at { break }
                if let anchor, !RateLimitCycle.contains(sampleReset: reset, resets: anchor, duration: duration) {
                    break
                }
                anchor = anchor ?? reset
            }
            start -= 1
        }
        return sorted[start...]
    }

    /// The rate from the readings' ticks (#358), for a cycle whose lookback
    /// climbed less than `resolvingPoints`.
    ///
    /// A tick is the first reading at a new whole point. The server's meter
    /// is floored (`LiveMeter`), so at a tick it sits at the bottom of its
    /// point, to within one poll: between two ticks the climb is known
    /// exactly, which first-to-last between two arbitrary readings is not.
    /// So the rate is the climb from the latest tick at least
    /// `resolvingPoints` below the last one (else the earliest tick there
    /// is) to the last tick, over the time between them.
    ///
    /// Then the readings since the last tick: they held, so the meter has
    /// climbed less than one point since it. The rate is never more than one
    /// point over that hold, which is what brings it down once a burst ends,
    /// rather than holding the rate of the climb that stopped. A burst that
    /// stopped an hour ago reads at most 1%/h, and it does not read 0: it
    /// may still be climbing inside its point.
    ///
    /// With fewer than two ticks, first-to-last across the cycle, under the
    /// same cap. With none, 0: the readings did not climb a point across the
    /// whole of `lookbackLimit`, which is the resolution this number stops
    /// at, or across the whole run since a gap.
    ///
    /// The cycle's first reading is never a tick, because there is no
    /// earlier reading for it to climb from. After a gap in coverage the
    /// cycle starts there (#421), so the climb across the gap is never dated.
    ///
    /// Replayed on the owner's store (`RecentBurnReplayProbe`: every weekly
    /// reading of four accounts, a moment every 10 minutes, scored against
    /// the climb over the next two hours), against the half hour alone: the
    /// moments that rose but were called 0 went from 1,711 to 218 of 4,089,
    /// the rising moments' mean error from 2.04 to 1.84 points per hour and
    /// their bias from −0.21 to +0.01. The moments that then held read
    /// 0.14%/h on average, against 0.08: "under a point since the tick" is an
    /// upper bound, and a week that has stopped pays a few hundredths of a
    /// point an hour for it.
    static func fromTicks(_ cycle: ArraySlice<Reading>) -> Double? {
        guard let first = cycle.first, let newest = cycle.last,
              newest.at.timeIntervalSince(first.at) >= ReadingCoverage.minRateSpan else { return nil }
        var ticks: [Reading] = []
        for (earlier, later) in zip(cycle, cycle.dropFirst()) where later.percent > earlier.percent {
            ticks.append(later)
        }
        guard let last = ticks.last else { return 0 }
        // A tick is dated to within one poll, so two ticks closer than
        // `minRateSpan` measure mostly that error.
        let apart = { (tick: Reading) in last.at.timeIntervalSince(tick.at) >= ReadingCoverage.minRateSpan }
        var rate: Double
        if let start = ticks.last(where: { apart($0) && last.percent - $0.percent >= resolvingPoints })
            ?? ticks.first(where: apart) {
            rate = perHour(last.percent - start.percent, over: last.at.timeIntervalSince(start.at))
        } else {
            rate = perHour(newest.percent - first.percent, over: newest.at.timeIntervalSince(first.at))
        }
        let held = newest.at.timeIntervalSince(last.at)
        if held > 0 { rate = min(rate, perHour(1, over: held)) }
        return rate
    }

    private static func perHour(_ points: Double, over seconds: TimeInterval) -> Double {
        points / (seconds / 3600)
    }

    /// Under this a window counts as not moving: it would print "+0.0".
    public static let idleBelow = 0.05

    /// The burn-rate chip on a window's card (#318), from the same figure
    /// `pacer report` prints as "now" (`percentPerHour`): "+16%/hr" or
    /// "+0.4%/hr". Nil when the readings have not moved, and when they cannot
    /// support a rate (fewer than two).
    ///
    /// It replaced the "behind" / "on pace" / "danger" badges, which repeated
    /// what the number's colour, the "/ 68%" pace mark and the chart already
    /// show. The burn rate is new: how fast the window is moving right now.
    /// Grey on every card, so the forecast chip beside it is the one that
    /// carries a colour.
    ///
    /// There is no "idle" chip any more (round 4): beside "holds until reset"
    /// it said the same thing twice, and on a window at 0% it was the only
    /// chip and said nothing anyone needed (`chipRow`).
    public static func chipText(_ percentPerHour: Double?) -> String? {
        guard let rate = percentPerHour, rate >= idleBelow else { return nil }
        return rate >= 9.95 ? String(format: "+%.0f%%/hr", rate) : String(format: "+%.1f%%/hr", rate)
    }

    /// Which chips a window's card draws under its number.
    public struct ChipRow: Sendable, Equatable {
        /// The burn-rate chip's words (`chipText`), nil for none.
        public let burn: String?
        /// Whether the forecast chip (`ForecastChip.make`) is drawn. It can
        /// still have nothing to say.
        public let showsForecast: Bool

        public init(burn: String?, showsForecast: Bool) {
            self.burn = burn
            self.showsForecast = showsForecast
        }
    }

    /// The card's chip row (#318, the owner's round-4 rules):
    ///
    ///     moving                    "+16%/hr"  and the forecast chip
    ///     idle, above 0%            the forecast chip only ("holds until reset")
    ///     idle, at 0%               no chip at all
    ///     no rate (under two readings)   the forecast chip only
    ///
    /// "Idle" is the readings' own rate (`idleBelow`), not the engine's
    /// slope. `shownPercent` is the number the card shows, the live estimate
    /// or the reading; "at 0%" is what it writes as zero ("0%", "0.0%"). An
    /// idle window at 0% has nothing to hold, and a forecast there could
    /// only be the engine's rhythm guessing at a window nobody is using.
    public static func chipRow(percentPerHour: Double?, shownPercent: Double) -> ChipRow {
        guard let rate = percentPerHour, rate < idleBelow else {
            return ChipRow(burn: chipText(percentPerHour), showsForecast: true)
        }
        return ChipRow(burn: nil, showsForecast: PacerMeterFormat.tenths(shownPercent) > 0)
    }
}
