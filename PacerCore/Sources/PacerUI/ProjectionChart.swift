import Charts
import PacerCore
import SwiftUI

/// The compare panel's chart, drawn as 0.9 drew it (`ProjectionDetailView` on 0.9's main): zoomed
/// from a little before now to where the lines end, so that the ways of saying where a limit ends
/// can be told apart. The dashboard's chart (`PaceChartView`) is the whole window and stays as it
/// is: the first port drew these lines on it, where they lay on top of each other under the even
/// pace, which the owner saw at once as broken (12-23).
public struct ProjectionChart: View {
    /// What is drawn: the limit's line as the card has it, and the lines of the ways compared.
    public struct Model: Equatable, Sendable {
        /// Its points end at now, as `PaceChartView.Data.reaching` pins them.
        public let data: PaceChartView.Data
        public let lines: [Line]

        public init(data: PaceChartView.Data, lines: [Line]) {
            self.data = data
            self.lines = lines
        }
    }

    /// One way's line: from where the limit is now to where it has it at the reset.
    public struct Line: Equatable, Identifiable, Sendable {
        public let id: String
        public let end: PaceChartView.Data.Point
        public let color: Color
        /// The one on the dashboard: drawn last, so on top, whole and wider.
        public let isHighlighted: Bool

        public init(id: String, end: PaceChartView.Data.Point, color: Color, isHighlighted: Bool = false) {
            self.id = id
            self.end = end
            self.color = color
            self.isHighlighted = isHighlighted
        }
    }

    /// What the axes show, worked out as 0.9 did.
    public struct Frame: Equatable, Sendable {
        /// Where the lines branch off: the last point of the limit's line. Nil without one.
        public let now: Date?
        public let start: Date
        public let end: Date
        public let low: Double
        public let high: Double
        /// The limit's line from `start` on, with the one point before it, so that it comes in from
        /// the left edge.
        public let actual: [PaceChartView.Data.Point]
        /// Those of the lines that go on past now.
        public let lines: [Line]

        public init(_ model: Model) {
            let data = model.data
            let tail = data.points.last
            let lines = model.lines.filter { line in tail.map { line.end.time > $0.time } ?? false }
            let branch = lines.isEmpty ? nil : tail?.time
            // Right: where the last line ends, with 8% of the stretch ahead as room, never past the
            // reset. Left: a quarter of that stretch before now, never before the window began.
            var left = data.cycleStart
            var right = data.resetsAt
            if let branch, let last = lines.map(\.end.time).max(), last > branch {
                right = min(last.addingTimeInterval(last.timeIntervalSince(branch) * 0.08), data.resetsAt)
                left = max(data.cycleStart, branch.addingTimeInterval(-right.timeIntervalSince(branch) * 0.25))
            }
            let from = data.points.firstIndex { $0.time >= left } ?? data.points.endIndex
            let shown = Array(data.points[max(0, from - 1)...])
            now = branch
            start = left
            end = right
            actual = shown
            self.lines = lines.filter { !$0.isHighlighted } + lines.filter(\.isHighlighted)
            // Up: room above the highest value, which keeps the 100% line out of the picture when
            // nothing comes near it, never above 100. Down: from 0, unless everything is above 30.
            let values = shown.map(\.value) + lines.map(\.end.value)
            let top = values.max() ?? 0
            high = min(100, max(25, min(top * 1.3, top + 12)))
            let bottom = values.min() ?? 0
            low = bottom > 30 ? max(0, ((bottom - max(2, (top - bottom) * 0.1)) / 5).rounded(.down) * 5) : 0
        }
    }

    let model: Model

    public init(_ model: Model) {
        self.model = model
    }

    public var body: some View {
        let frame = Frame(model)
        let data = model.data
        let runs = Self.bandRuns(frame.actual, data: data)
        let pace = [frame.start, frame.end].map { time in
            PaceChartView.Data.Point(time: time, value: 100 * PaceMath.paceFraction(
                now: time, resetsAt: data.resetsAt, windowDuration: data.durationSeconds))
        }
        let tail = frame.actual.last
        Chart {
            // The even pace across what is shown: dashed and grey here, as 0.9's panel had it, so
            // that the lines of the ways compared are what stands out. Both marks carry the style:
            // a line is drawn in its first point's.
            ForEach(pace) { point in
                LineMark(x: .value("t", point.time), y: .value("pct", point.value), series: .value("s", "pace"))
                    .foregroundStyle(Color.secondary.opacity(0.6))
                    .lineStyle(StrokeStyle(lineWidth: 1.5, dash: [4, 3]))
            }
            if frame.high >= 100 {
                RuleMark(y: .value("full", 100))
                    .foregroundStyle(.secondary.opacity(0.25))
                    .lineStyle(StrokeStyle(lineWidth: 1, dash: [2, 4]))
            }
            ForEach(runs) { run in
                // A lone reading between two gaps (#423) draws no line, so it is a mark. Not a run
                // left with one point by a change of band: the run before already reaches it.
                if run.isAlone, let only = run.points.first, only.time != tail?.time {
                    PointMark(x: .value("t", only.time), y: .value("pct", only.value))
                        .foregroundStyle(run.color)
                        .symbolSize(24)
                }
                ForEach(run.points) { point in
                    LineMark(x: .value("t", point.time), y: .value("pct", point.value),
                             series: .value("s", "actual-\(run.id)"))
                        .foregroundStyle(run.color)
                        .lineStyle(StrokeStyle(lineWidth: 2.4, lineCap: .round))
                        .interpolationMethod(.monotone)
                }
            }
            if let tail {
                PointMark(x: .value("t", tail.time), y: .value("pct", tail.value))
                    .foregroundStyle(Self.band(tail, data: data).color)
                    .symbolSize(60)
            }
            ForEach(frame.lines) { line in
                ForEach(tail.map { [$0, line.end] } ?? []) { point in
                    LineMark(x: .value("t", point.time), y: .value("pct", point.value),
                             series: .value("s", "way-\(line.id)"))
                        .foregroundStyle(line.color.opacity(line.isHighlighted ? 1 : 0.75))
                        .lineStyle(Self.stroke(line))
                }
            }
            if let now = frame.now {
                RuleMark(x: .value("now", now))
                    .foregroundStyle(Color.secondary.opacity(0.35))
                    .lineStyle(StrokeStyle(lineWidth: 1, dash: [2, 3]))
            }
        }
        .chartXScale(domain: frame.start...frame.end)
        .chartYScale(domain: frame.low...frame.high)
        .chartYAxis { AxisMarks(values: .automatic(desiredCount: 4)) { _ in AxisGridLine(); AxisValueLabel() } }
        .chartPlotStyle { $0.clipped() }
    }

    private static func stroke(_ line: Line) -> StrokeStyle {
        line.isHighlighted
            ? StrokeStyle(lineWidth: 2.6, dash: [6, 3])
            : StrokeStyle(lineWidth: 1.8, dash: [4, 4])
    }

    private struct BandRun: Identifiable {
        let id: Int
        let points: [PaceChartView.Data.Point]
        let color: Color
        /// The whole stretch between two gaps is this one point.
        let isAlone: Bool
    }

    private static func band(_ point: PaceChartView.Data.Point, data: PaceChartView.Data) -> PaceBand {
        let pace = 100 * PaceMath.paceFraction(
            now: point.time, resetsAt: data.resetsAt, windowDuration: data.durationSeconds)
        return PaceBand(usedPct: point.value, paceEndPct: pace)
    }

    /// The line in runs of one band each, as the dashboard draws it, never across a gap in the
    /// readings (#423); each run takes the next one's first point, so that they meet.
    private static func bandRuns(_ points: [PaceChartView.Data.Point], data: PaceChartView.Data) -> [BandRun] {
        var runs: [BandRun] = []
        for stretch in PaceChartView.Data.Point.runs(of: points) {
            var first = 0
            while first < stretch.count {
                let color = band(stretch[first], data: data).color
                var next = first + 1
                while next < stretch.count, band(stretch[next], data: data).color == color { next += 1 }
                runs.append(BandRun(id: runs.count, points: Array(stretch[first..<min(next + 1, stretch.count)]),
                                    color: color, isAlone: stretch.count == 1))
                first = next
            }
        }
        return runs
    }
}
