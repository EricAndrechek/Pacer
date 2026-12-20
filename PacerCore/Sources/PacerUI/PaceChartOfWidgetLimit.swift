import PacerCore

public extension PaceChartView.Data {
    /// A limit's line as the widgets draw it. Nil for one that is not running, which has none.
    ///
    /// The daemon has thinned the readings out already and says itself where nobody read, so the
    /// distance between two points means nothing here: in a week they are an hour and a half apart.
    init?(_ limit: WidgetLimit) {
        guard case .running(let percent, let resetsAt, let readings) = limit.state else { return nil }
        var points = readings.map { Point(time: $0.at, value: $0.usedPercent, gapBefore: $0.isAfterGap) }
        // Up to the moment that it is drawn for, unless nobody knows how it went on.
        if let last = points.last, last.time < limit.moment {
            let isGap = ReadingCoverage.isGap(from: last.time, to: limit.moment)
            points.append(Point(time: limit.moment, value: percent, gapBefore: isGap))
        }
        self.init(
            cycleStart: resetsAt.addingTimeInterval(-limit.duration), resetsAt: resetsAt,
            durationSeconds: limit.duration, points: points, usedPct: percent)
    }
}
