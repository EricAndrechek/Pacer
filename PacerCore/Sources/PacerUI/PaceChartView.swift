import SwiftUI
import Charts
import PacerCore

/// The pace chart, rendered identically across the dashboard, the menu
/// bar (eventually), and the widgets. Takes pre-resolved data — sample
/// points already filtered to the current cycle, sorted ascending —
/// so the consumer's data layer is irrelevant: the dashboard ships
/// it from a `@Query`, the widget extension from a `TimelineProvider`.
///
/// Visual recipe (matches the original `App/Views/PaceChartCard.swift`):
///   - Dashed `secondary` pace line: `(cycleStart, 0%) → (resetsAt, 100%)`.
///   - Multi-segment actual-usage line: each `i → i+1` is its own
///     `series` so SwiftUI Charts doesn't auto-blend colors between
///     adjacent segments. Each segment is colored by the `PaceBand`
///     classification at the segment's *earlier* endpoint, so a curve
///     that started under-pace and ramped over-pace renders multi-
///     colored along its length.
///   - Tail point at the most-recent sample, colored by the latest
///     segment's band.
///
/// `Style.detailed` adds locale-aware x-axis ticks and a left y-axis
/// (0/50/100%); `Style.compact` hides both for tight widget canvases.
public struct PaceChartView: View {

    /// `Sendable` so the dashboard can build it off the main actor
    /// (`PaceSeriesPrep`) and hand it across.
    public struct Data: Equatable, Sendable {
        public let cycleStart: Date
        public let resetsAt: Date
        public let durationSeconds: TimeInterval
        public let points: [Point]
        public let usedPct: Double
        /// Optional forecast: the projected usage trajectory from "now" to the
        /// reset, drawn as a faint dashed line so you can see where the curve
        /// is heading vs. where it's been. `nil` (the default) draws nothing —
        /// so widgets and the share card are unaffected unless they opt in.
        public let projection: [Point]?
        /// First instant the projection reaches 100% within the window, if
        /// any — marked on the chart as the forecast limit-hit.
        public let projectionCrossesFullAt: Date?
        /// Whether that crossing is claimed (the red "limit in …"). A crossing
        /// the claim withholds is drawn orange, like its "may hit limit in …"
        /// chip: a red line under an orange chip said two things at once.
        public let projectionClaimed: Bool
        /// The live meter's value at now (#318), when it differs from the
        /// last reading: drawn as a short dotted segment from that reading,
        /// so the stretch past the last real data reads as an estimate.
        /// `points` stays readings only. `nil` (the default) draws the line
        /// as before, its tail held flat at the reading.
        public let live: Point?
        /// Where the meter fell to about zero mid-cycle (`LimitResetUse`,
        /// #594): each the top of its fall, marked with a small ring. Empty
        /// (the default) draws nothing, so the widgets and the share image
        /// are as they were; the dashboard's chart layers them on
        /// (`withResetUses`).
        public let resetUses: [Point]

        public struct Point: Equatable, Identifiable, Sendable {
            public let time: Date
            public let value: Double
            /// Pacer wasn't reading between the previous point and this one
            /// (`ReadingCoverage.isGap`, #423): the line breaks here and
            /// nothing is drawn across the gap. Set by `PaceChartView.Data.cycle`
            /// on the raw readings, before they are decimated, because a
            /// decimated neighbour can sit further away than a reading was.
            public let gapBefore: Bool
            public var id: TimeInterval { time.timeIntervalSince1970 }

            public init(time: Date, value: Double, gapBefore: Bool = false) {
                self.time = time
                self.value = value
                self.gapBefore = gapBefore
            }
        }

        /// `points` split into continuous runs at each `gapBefore`. Every
        /// surface draws the actual line from these, never from `points`
        /// directly, so none can draw a segment across a gap.
        public var runs: [[Point]] { Point.runs(of: points) }

        public init(
            cycleStart: Date,
            resetsAt: Date,
            durationSeconds: TimeInterval,
            points: [Point],
            usedPct: Double,
            projection: [Point]? = nil,
            projectionCrossesFullAt: Date? = nil,
            projectionClaimed: Bool = false,
            live: Point? = nil,
            resetUses: [Point] = []
        ) {
            self.cycleStart = cycleStart
            self.resetsAt = resetsAt
            self.durationSeconds = durationSeconds
            self.points = points
            self.usedPct = usedPct
            self.projection = projection
            self.projectionCrossesFullAt = projectionCrossesFullAt
            self.projectionClaimed = projectionClaimed
            self.live = live
            self.resetUses = resetUses
        }

        /// Where the line ends now: the live point when there is one, else
        /// the last point. The forecast starts here.
        public var tip: Point? { live ?? points.last }
    }

    public enum Style {
        /// Dashboard / large-widget treatment: axis ticks, full label
        /// typography, line weight 2pt.
        case detailed
        /// Compact widget treatment: no axis labels, line weight 1.6pt,
        /// smaller tail dot. Saves vertical pixels for small/medium
        /// widget canvases where ticks would crowd the chart.
        case compact
    }

    public let data: Data
    public let style: Style

    public init(data: Data, style: Style = .detailed) {
        self.data = data
        self.style = style
    }

    /// Max points plotted after downsampling. The 7-day window collects a
    /// sample every 5 min (~2,000 per cycle); plotting all of them is both
    /// visually jagged when blown up and a lot of Charts marks on a view
    /// that re-renders every poll. Utilization is monotonic within a
    /// cycle, so time-bucketing to this many points and keeping the real
    /// sample values preserves the shape — it drops redundant samples, it
    /// doesn't synthesize any. The 5-hour window (~60 points) is already
    /// under this and passes through untouched.
    private static let pointTarget = 220

    /// `data.runs`, each reduced to its share of `pointTarget`. A run is
    /// reduced on its own so a gap's two edges always survive (#423).
    private var plotRuns: [[Data.Point]] {
        let runs = data.runs
        let total = max(1, runs.reduce(0) { $0 + $1.count })
        return runs.map {
            Self.downsample($0, target: max(4, Self.pointTarget * $0.count / total))
        }
    }

    /// `pts` reduced to at most `target`, endpoints preserved.
    /// Time-bucketed; the last sample in each bucket wins, which for
    /// monotonic data is also the bucket's max — so the climb is never
    /// understated.
    private static func downsample(_ pts: [Data.Point], target: Int) -> [Data.Point] {
        guard pts.count > target,
              let first = pts.first, let last = pts.last else { return pts }
        let start = first.time.timeIntervalSince1970
        let span = last.time.timeIntervalSince1970 - start
        guard span > 0 else { return pts }
        var repByBucket: [Int: Data.Point] = [:]
        for p in pts {
            let frac = (p.time.timeIntervalSince1970 - start) / span
            let bucket = min(target - 1, max(0, Int(frac * Double(target))))
            repByBucket[bucket] = p
        }
        var out = repByBucket.keys.sorted().map { repByBucket[$0]! }
        if out.first?.id != first.id { out.insert(first, at: 0) }
        if out.last?.id != last.id { out.append(last) }
        return out
    }

    /// `pts` grouped into maximal runs of constant `PaceBand`, each run
    /// sharing its boundary point with the next so the line stays
    /// continuous across a color change. Each run renders as ONE
    /// multi-point series (a handful total, vs. one 2-point series per
    /// sample before): collapses the mark count, and lets the line carry a
    /// smooth `.monotone` interpolation within the run. Band is keyed off
    /// each segment's earlier endpoint, matching the prior per-segment
    /// coloring exactly.
    ///
    /// `continuous` are the line's runs between gaps in the readings (#423).
    /// Band runs never span one, and a run of a single reading is kept as a
    /// one-point `BandRun`, drawn as a mark: a lone reading between two gaps
    /// is real data.
    private func bandRuns(from continuous: [[Data.Point]]) -> [BandRun] {
        var runs: [BandRun] = []
        for pts in continuous {
            if pts.count == 1, let only = pts.first {
                runs.append(BandRun(id: runs.count, band: band(at: only), points: pts))
                continue
            }
            var i = 0
            while i < pts.count - 1 {
                let here = band(at: pts[i])
                var j = i
                while j < pts.count - 1 && band(at: pts[j]) == here { j += 1 }
                runs.append(BandRun(id: runs.count, band: here, points: Array(pts[i...j])))
                i = j
            }
        }
        return runs
    }

    /// Pace band for a single point — its used% vs. the linear pace target
    /// at that point's time. Shared by the run grouping and the tail dot.
    private func band(at p: Data.Point) -> PaceBand {
        let pace = PaceMath.paceFraction(
            now: p.time, resetsAt: data.resetsAt, windowDuration: data.durationSeconds
        ) * 100
        return PaceBand(usedPct: p.value, paceEndPct: pace)
    }

    public var body: some View {
        let plotted = plotRuns
        let pts = plotted.flatMap { $0 }
        let runs = bandRuns(from: plotted)
        // The dot sits at the live value when there is one: that is the
        // number the hero shows.
        let tail = data.live ?? pts.last
        // Colour the tail dot by the CURRENT point's band so it matches
        // the dashboard hero %, rather than the band the last run began in.
        let tailBand = tail.map { band(at: $0) } ?? .white

        Chart {
            // Dashed pace target.
            LineMark(
                x: .value("time", data.cycleStart),
                y: .value("pct", 0.0),
                series: .value("series", "pace")
            )
            LineMark(
                x: .value("time", data.resetsAt),
                y: .value("pct", 100.0),
                series: .value("series", "pace")
            )
            .foregroundStyle(.secondary.opacity(0.4))
            .lineStyle(StrokeStyle(lineWidth: 1, dash: [3, 3]))

            // Actual-usage line: one multi-point series per band run, so
            // adjacent colors don't blend and each run carries a smooth
            // monotone interpolation (which can't overshoot, so it never
            // implies a dip or peak the samples don't have).
            ForEach(runs) { run in
                // A lone reading between two gaps: a line of one point draws
                // nothing, so it is a mark. The tail already has its dot.
                if run.points.count == 1, let only = run.points.first, only.time != tail?.time {
                    PointMark(x: .value("time", only.time), y: .value("pct", only.value))
                        .foregroundStyle(run.band.color)
                        .symbolSize(style.tailSymbolSize * 0.35)
                }
                ForEach(run.points) { pt in
                    LineMark(
                        x: .value("time", pt.time),
                        y: .value("pct", pt.value),
                        series: .value("series", "run-\(run.id)")
                    )
                    .foregroundStyle(run.band.color)
                    .lineStyle(StrokeStyle(lineWidth: style.lineWidth, lineCap: .round))
                    .interpolationMethod(.monotone)
                }
            }

            // The live meter's estimate past the last reading (#318): dotted,
            // finer than the readings' line and the forecast's dashes, in the
            // band the estimate lands in.
            if let live = data.live, let last = pts.last, live.time > last.time {
                ForEach([last, live]) { pt in
                    LineMark(
                        x: .value("time", pt.time),
                        y: .value("pct", pt.value),
                        series: .value("series", "live")
                    )
                    .foregroundStyle(tailBand.color)
                    .lineStyle(StrokeStyle(lineWidth: style.lineWidth, lineCap: .round, dash: [0.5, 3.5]))
                }
            }

            // Forecast trajectory: a faint dashed continuation from "now" to
            // the reset. Drawn under the tail dot, distinct from the gray
            // pace line, so it reads as "where this is heading" without
            // pretending to be observed data. Tinted when it reaches the cap
            // before the reset: red when that is the engine's claim, orange
            // when the claim is withheld, matching the chip above it.
            if let projection = data.projection, projection.count >= 2 {
                let crossTint: Color? = data.projectionCrossesFullAt == nil ? nil
                    : (data.projectionClaimed ? .red : .orange)
                ForEach(projection) { pt in
                    LineMark(
                        x: .value("time", pt.time),
                        y: .value("pct", pt.value),
                        series: .value("series", "projection")
                    )
                    .foregroundStyle((crossTint ?? Color.primary).opacity(0.4))
                    .lineStyle(StrokeStyle(lineWidth: style.lineWidth * 0.85, dash: [5, 4]))
                    .interpolationMethod(.monotone)
                }
                if let crossAt = data.projectionCrossesFullAt {
                    PointMark(x: .value("time", crossAt), y: .value("pct", 100.0))
                        .foregroundStyle((crossTint ?? .red).opacity(0.6))
                        .symbolSize(style.tailSymbolSize * 0.7)
                        .symbol(.circle)
                }
            }

            // Where the meter was reset mid-cycle (#594), by a limit reset
            // or by Anthropic for everyone (neither the ring nor the chip
            // says which; the chip reads "reset early" for any): a ring on the top of the fall, hollow so the line's
            // corner shows through, in the text
            // colour so it belongs to no pace band.
            ForEach(data.resetUses) { use in
                PointMark(x: .value("time", use.time), y: .value("pct", use.value))
                    .symbol {
                        Circle()
                            .fill(PacerDesign.cardBackground)
                            .overlay(Circle().strokeBorder(Color.primary.opacity(0.85), lineWidth: 1.5))
                            .frame(width: style.resetRingDiameter, height: style.resetRingDiameter)
                    }
            }

            if let tail {
                PointMark(
                    x: .value("time", tail.time),
                    y: .value("pct", tail.value)
                )
                .foregroundStyle(tailBand.color)
                .symbolSize(style.tailSymbolSize)
            }
        }
        .chartXScale(domain: data.cycleStart...data.resetsAt)
        .chartYScale(domain: 0...100)
        .modifier(AxisModifier(
            style: style,
            durationSeconds: data.durationSeconds,
            cycleStart: data.cycleStart,
            resetsAt: data.resetsAt
        ))
    }

    private struct BandRun: Identifiable {
        let id: Int
        let band: PaceBand
        let points: [Data.Point]
    }
}

private extension PaceChartView.Style {
    var lineWidth: CGFloat {
        switch self {
        case .detailed: return 2
        case .compact:  return 1.6
        }
    }
    var tailSymbolSize: CGFloat {
        switch self {
        case .detailed: return 44
        case .compact:  return 22
        }
    }
    /// A little larger than the tail dot (about 7.5 pt across at 44).
    var resetRingDiameter: CGFloat {
        switch self {
        case .detailed: return 8
        case .compact:  return 6
        }
    }
}

/// Conditional axis-styling. Lives in a ViewModifier so we can use
/// `if/else` in the modifier's `body(content:)` (a SwiftUI
/// ViewBuilder); `@AxisContentBuilder` doesn't allow control flow,
/// so we couldn't just inline `if style == .compact { ... } else { ... }`
/// inside `.chartXAxis { ... }`.
private struct AxisModifier: ViewModifier {
    let style: PaceChartView.Style
    let durationSeconds: TimeInterval
    let cycleStart: Date
    let resetsAt: Date

    func body(content: Content) -> some View {
        if style == .compact {
            content
                .chartXAxis(.hidden)
                .chartYAxis(.hidden)
        } else {
            content
                .chartXAxis { xAxisMarks }
                .chartYAxis {
                    AxisMarks(values: [0, 50, 100]) { value in
                        AxisValueLabel {
                            if let v = value.as(Int.self) {
                                Text("\(v)%")
                                    .font(.system(size: 9))
                                    .foregroundStyle(.secondary)
                            }
                        }
                        AxisGridLine().foregroundStyle(.secondary.opacity(0.18))
                    }
                }
        }
    }

    /// X-axis ticks tuned per window. 5h cycles get hourly ticks
    /// inside the cycle; 7d cycles get a tick at every local midnight
    /// inside the cycle, centered under each weekday's column. Same
    /// logic the dashboard had before the refactor.
    @AxisContentBuilder
    private var xAxisMarks: some AxisContent {
        let isShortCycle = durationSeconds <= 6 * 3600
        AxisMarks(values: ticks) { value in
            AxisValueLabel(centered: !isShortCycle) {
                if let d = value.as(Date.self) {
                    Text(isShortCycle
                        ? pacerHour(d, style: .compact)
                        : pacerWeekdayShort(d))
                        .font(.system(size: 9))
                        .foregroundStyle(.secondary)
                }
            }
            AxisGridLine().foregroundStyle(.secondary.opacity(0.10))
        }
    }

    /// Computed outside the AxisContentBuilder so we're free to use
    /// for-loops + early returns + var locals.
    private var ticks: [Date] {
        PaceChartView.axisTicks(cycleStart: cycleStart, resetsAt: resetsAt,
                                durationSeconds: durationSeconds)
    }
}

public extension PaceChartView {

    /// How close to the reset a tick may sit and still have room for its label.
    ///
    /// Short-cycle labels are *leading*-aligned (`AxisValueLabel(centered:)` is
    /// false for the 5-hour window), so a tick a few minutes before the reset
    /// starts its text at the very right edge of the plot and the text runs off
    /// it: the 5-hour column read `9|` instead of `9p`, in every render of the
    /// card. A tick that close adds nothing anyway — the reset time is already
    /// spelled out in the column header.
    ///
    /// The day/month axis (`pacerDateAxis`) drops its edge bands for exactly
    /// this reason and has done for a while; this is the same rule for the one
    /// axis that did not have it.
    nonisolated static let tickEdgeMargin = 0.08

    /// The x-axis ticks for a cycle: hourly inside a short window, midnight
    /// inside a long one, with any tick too close to the reset dropped.
    ///
    /// Static and `public` so it can be tested without hosting a chart — the
    /// clipping it prevents is invisible to every check except looking.
    /// `nonisolated` because it is pure date arithmetic and a `View`'s statics
    /// are main-actor-isolated by default — which made the test process trap
    /// rather than fail, with no message.
    nonisolated static func axisTicks(
        cycleStart: Date, resetsAt: Date, durationSeconds: TimeInterval,
        calendar: Calendar = .current
    ) -> [Date] {
        let cal = calendar
        var out: [Date] = []
        if durationSeconds <= 6 * 3600 {
            // Hourly ticks inside the cycle.
            guard let first = cal.nextDate(
                after: cycleStart,
                matching: DateComponents(minute: 0, second: 0),
                matchingPolicy: .nextTime
            ) else { return [] }
            var t = first
            while t < resetsAt {
                out.append(t)
                guard let next = cal.date(byAdding: .hour, value: 1, to: t) else { break }
                t = next
            }
        } else {
            // Midnight ticks inside the cycle.
            guard let first = cal.nextDate(
                after: cycleStart,
                matching: DateComponents(hour: 0, minute: 0, second: 0),
                matchingPolicy: .nextTime
            ) else { return [] }
            var t = first
            while t < resetsAt {
                out.append(t)
                guard let next = cal.date(byAdding: .day, value: 1, to: t) else { break }
                t = next
            }
        }
        let margin = durationSeconds * tickEdgeMargin
        return out.filter { resetsAt.timeIntervalSince($0) >= margin }
    }
}

public extension PaceChartView.Data.Point {
    /// `points` split before every point whose `gapBefore` is set.
    static func runs(of points: [PaceChartView.Data.Point]) -> [[PaceChartView.Data.Point]] {
        var out: [[PaceChartView.Data.Point]] = []
        for p in points {
            if p.gapBefore || out.isEmpty { out.append([p]) } else { out[out.count - 1].append(p) }
        }
        return out
    }

    /// `points` (sorted ascending) with `gapBefore` set wherever consecutive
    /// readings are a `ReadingCoverage` gap apart. Call on raw readings, before
    /// any decimation.
    static func markingGaps(_ points: [PaceChartView.Data.Point]) -> [PaceChartView.Data.Point] {
        points.enumerated().map { i, p in
            let gap = i > 0 && ReadingCoverage.isGap(from: points[i - 1].time, to: p.time)
            return gap == p.gapBefore ? p : .init(time: p.time, value: p.value, gapBefore: gap)
        }
    }
}
