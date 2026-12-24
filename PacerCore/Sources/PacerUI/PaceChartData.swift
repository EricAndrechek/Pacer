import Foundation
import PacerCore

/// One reading of a window: when, how full, and which reset it named.
public struct PaceReading: Sendable, Equatable {
    public let at: Date
    public let percent: Double
    public let resetsAt: Date?

    public init(at: Date, percent: Double, resetsAt: Date?) {
        self.at = at
        self.percent = percent
        self.resetsAt = resetsAt
    }

    /// Whether it is of the window that ends at `reset`.
    ///
    /// Never `resetsAt ==`: the server writes the moment anew for each answer, and it moves by
    /// milliseconds, so that one week names thousands of them. Equality finds about one reading,
    /// and the chart is a single dot.
    func isOfWindow(ending reset: Date, lasting duration: TimeInterval) -> Bool {
        guard let resetsAt else { return true }
        return abs(resetsAt.timeIntervalSince(reset)) < duration / 2
    }
}

/// The one place that makes a chart's line of a window's readings, for the card, the sheets and
/// the widgets: each had its own once, and they drifted apart.
public extension PaceChartView.Data {

    /// The window that ends at `resetsAt`. `readings` may be in any order and of other windows
    /// too; `usedPct` is where it stands.
    ///
    /// With `endsBy`, the line's end moves by so many seconds at a time and not with every `now`:
    /// for a chart that is compared and left alone while what it draws is the same (the pace
    /// card's). The end is then the last such step before `now`, or the last reading where that is
    /// later, which then says `usedPct`.
    static func cycle(
        of readings: [PaceReading], usedPct: Double, resetsAt: Date, duration: TimeInterval, now: Date,
        endsBy grain: TimeInterval? = nil
    ) -> PaceChartView.Data {
        build(
            points: readings
                .filter { $0.isOfWindow(ending: resetsAt, lasting: duration) }
                .map { (time: $0.at, value: $0.percent) },
            latestUsed: usedPct, resetsAt: resetsAt, duration: duration, now: now, grain: grain)
    }

    /// `moment` at the last whole step of `grain` seconds before it.
    private static func step(_ moment: Date, by grain: TimeInterval?) -> Date {
        guard let grain, grain > 0 else { return moment }
        return Date(timeIntervalSince1970: (moment.timeIntervalSince1970 / grain).rounded(.down) * grain)
    }

    /// The same line some time later, when nothing else was read: it goes on at its level up to
    /// `now`, unless that is a gap away. With `grain`, up to the last whole step of so many
    /// seconds before `now` (`cycle(…endsBy:)`); whether that is a gap away is still asked of
    /// `now`, so that the end is drawn apart no later than it was.
    func reaching(_ now: Date, by grain: TimeInterval? = nil) -> PaceChartView.Data {
        let end = min(Self.step(now, by: grain), resetsAt)
        guard let last = points.last, last.time < end else { return self }
        let gap = ReadingCoverage.isGap(from: last.time, to: min(now, resetsAt))
        return PaceChartView.Data(
            cycleStart: cycleStart, resetsAt: resetsAt, durationSeconds: durationSeconds,
            points: points + [Point(time: end, value: usedPct, gapBefore: gap)], usedPct: usedPct,
            earlyResets: earlyResets, projection: projection,
            projectionReachesFull: projectionReachesFull)
    }

    /// The same line with a ring at each of `falls` inside its cycle: where the meter fell from
    /// when it was reset early (#594). Only the dashboard's chart has them, so that the picture to
    /// share and the widgets draw the line as it was.
    func withEarlyResets(_ falls: [Point]) -> PaceChartView.Data {
        let marks = falls.filter { $0.time >= cycleStart && $0.time <= resetsAt }
        guard marks != earlyResets else { return self }
        return PaceChartView.Data(
            cycleStart: cycleStart, resetsAt: resetsAt, durationSeconds: durationSeconds,
            points: points, usedPct: usedPct, earlyResets: marks, projection: projection,
            projectionReachesFull: projectionReachesFull)
    }

    /// The same line going on to `percent` at its reset, as the daemon's forecast says. Only the
    /// dashboard's chart has it, as with the rings.
    func withProjection(_ percent: Double?, reachesFullAt: Date? = nil, reachesFull: Bool = false) -> PaceChartView.Data {
        let ahead = percent.map { percent in
            reachesFull
                ? Point(time: min(reachesFullAt ?? resetsAt, resetsAt), value: 100)
                : Point(time: resetsAt, value: min(100, max(usedPct, percent)))
        }
        guard ahead != projection || reachesFull != projectionReachesFull else { return self }
        return PaceChartView.Data(
            cycleStart: cycleStart, resetsAt: resetsAt, durationSeconds: durationSeconds,
            points: points, usedPct: usedPct, earlyResets: earlyResets, projection: ahead,
            projectionReachesFull: reachesFull)
    }

    /// Clip to the cycle, sort ascending, and pin a tail at "now" so the line
    /// tracks to the current time even when the newest poll is a few minutes
    /// old. The tail is clamped to the reset: once `now > resetsAt` (cycle
    /// over, no fresh sample yet) a point at `now` would fall outside the
    /// chart's x domain.
    private static func build(
        points raw: [(time: Date, value: Double)], latestUsed: Double,
        resetsAt: Date, duration: TimeInterval, now: Date, grain: TimeInterval? = nil
    ) -> PaceChartView.Data {
        let cycleStart = resetsAt.addingTimeInterval(-duration)
        var points = raw
            .filter { $0.time >= cycleStart && $0.time <= now }
            .sorted { $0.time < $1.time }
            .map { Point(time: $0.time, value: $0.value) }
        // Gaps are found on the raw readings and each run decimated on its
        // own, so a gap's edges survive and decimation can't invent a gap
        // between two kept points (#423).
        let runs = Point.runs(of: Point.markingGaps(points))
        let total = max(1, runs.reduce(0) { $0 + $1.count })
        points = runs.flatMap {
            decimate($0, to: max(4, plotPointCap * $0.count / total))
        }
        var tailTime = min(now, resetsAt)
        if grain != nil {
            // In steps, and never back before a reading: the last one is then the end, at the
            // level that the limit says of itself now.
            tailTime = max(step(tailTime, by: grain), points.last?.time ?? cycleStart)
            if let last = points.last, last.time == tailTime, last.value != latestUsed {
                points[points.count - 1] = Point(time: last.time, value: latestUsed, gapBefore: last.gapBefore)
            }
        }
        if points.last?.time != tailTime {
            // The tail is where the line reaches "now". If the last reading
            // is a gap old, the tail starts a run of its own: no line is
            // drawn from the reading to now.
            let gap = points.last.map { ReadingCoverage.isGap(from: $0.time, to: tailTime) } ?? false
            points.append(Point(time: tailTime, value: latestUsed, gapBefore: gap))
        }
        return PaceChartView.Data(
            cycleStart: cycleStart, resetsAt: resetsAt, durationSeconds: duration,
            points: points, usedPct: latestUsed)
    }

    /// How many points a line may carry into the chart.
    ///
    /// The polling cadence, not the chart, decided this before: a 7-day cycle
    /// at roughly a sample a minute is ~10,000 points, drawn into a column a
    /// few hundred points wide. The data preparation was never the problem —
    /// measured at under 50 ms — but handing Swift Charts ten thousand marks
    /// per column, three columns at a time, cost **2.3 seconds of main thread**
    /// on first render and 110–330 ms every time anything re-rendered.
    ///
    /// 400 is still more than one point per pixel at any width this card is
    /// laid out at, so the line is pixel-identical.
    static var plotPointCap: Int { 400 }

    /// Reduce a series to at most `cap` points without changing its shape.
    ///
    /// Min/max per time bucket rather than every-nth: a rate-limit line is a
    /// staircase with a vertical drop at each reset, and plain decimation
    /// eventually lands on neither side of a drop and rounds the corner off.
    /// Keeping both extremes of each bucket preserves the envelope — the
    /// steps, the spikes, and the cliff — at two points per bucket.
    ///
    /// The first and last points are always kept: the first anchors the line
    /// to the cycle start, and the last is where the "now" tail attaches.
    static func decimate(_ points: [Point], to cap: Int) -> [Point] {
        guard cap >= 4, points.count > cap,
              let first = points.first, let last = points.last else { return points }

        let buckets = cap / 2
        let start = first.time.timeIntervalSinceReferenceDate
        let span = max(last.time.timeIntervalSinceReferenceDate - start, .ulpOfOne)

        var out: [Point] = []
        out.reserveCapacity(cap + 2)
        var index = 0
        for bucket in 0..<buckets {
            let upper = start + span * Double(bucket + 1) / Double(buckets)
            var low: Point?
            var high: Point?
            while index < points.count {
                let p = points[index]
                let t = p.time.timeIntervalSinceReferenceDate
                if t >= upper && bucket < buckets - 1 { break }
                if low == nil || p.value < low!.value { low = p }
                if high == nil || p.value > high!.value { high = p }
                index += 1
            }
            guard let low, let high else { continue }
            // Emit in time order, or the line doubles back on itself.
            if low.time == high.time {
                out.append(low)
            } else if low.time < high.time {
                out.append(low); out.append(high)
            } else {
                out.append(high); out.append(low)
            }
        }

        if out.first?.time != first.time { out.insert(first, at: 0) }
        if out.last?.time != last.time { out.append(last) }
        return out
    }
}
