import Foundation
import Testing
@testable import PacerUI
@testable import PacerCore

/// The pace chart is compared (`==`), and with `.equatable()` drawn again only when it is another
/// (`PaceColumn`). So its `==` has to see everything that it draws from: a field that it does not
/// look at is a chart that stops following it, with nothing to show for it.
@Suite @MainActor struct PaceChartViewTests {
    private typealias Point = PaceChartView.Data.Point

    private static let resets = Date(timeIntervalSinceReferenceDate: 1_000_000)
    private static let duration: TimeInterval = 5 * 3600
    private static var start: Date { resets.addingTimeInterval(-duration) }

    private static func at(_ minutes: Double) -> Date { start.addingTimeInterval(minutes * 60) }

    private static func data(
        cycleStart: Date = start, resetsAt: Date = resets, duration: TimeInterval = duration,
        points: [Point] = [Point(time: at(10), value: 5), Point(time: at(60), value: 21)],
        used: Double = 21, earlyResets: [Point] = [], projection: Point? = nil, reachesFull: Bool = false
    ) -> PaceChartView.Data {
        PaceChartView.Data(
            cycleStart: cycleStart, resetsAt: resetsAt, durationSeconds: duration, points: points, usedPct: used,
            earlyResets: earlyResets, projection: projection, projectionReachesFull: reachesFull)
    }

    /// `==` of a view is written by hand (the compiler's would be the main actor's, and
    /// `Equatable` asks for one that is nobody's). It names `data` and `style`, each compared by
    /// the `==` that the compiler made. One more stored field has to go into it, and into this.
    @Test func allThatItDrawsFromIsCompared() {
        let one = PaceChartView(data: Self.data(), style: .detailed)
        #expect(Mirror(reflecting: one).children.map(\.label) == ["data", "style"])
        #expect(one == PaceChartView(data: Self.data(), style: .detailed))
        #expect(one != PaceChartView(data: Self.data(used: 22), style: .detailed))
        #expect(one != PaceChartView(data: Self.data(), style: .compact))
    }

    /// Each thing that the chart draws from, changed alone, is another chart.
    @Test func eachDrawnInputChangedAloneIsAnotherChart() {
        let one = Self.data()
        // What the compiler compares for `Data`: this list is what the changes below go through.
        #expect(Mirror(reflecting: one).children.map(\.label) == [
            "cycleStart", "resetsAt", "durationSeconds", "points", "usedPct", "earlyResets", "projection",
            "projectionReachesFull",
        ])
        #expect(one == Self.data())
        // The even pace and both axes.
        #expect(one != Self.data(cycleStart: Self.start.addingTimeInterval(-60)))
        #expect(one != Self.data(resetsAt: Self.resets.addingTimeInterval(60)))
        #expect(one != Self.data(duration: Self.duration + 60))
        // The line: one point more, one moved in time, one moved in height, a gap before one.
        let points = one.points
        #expect(one != Self.data(points: points + [Point(time: Self.at(61), value: 21)]))
        #expect(one != Self.data(points: [points[0], Point(time: Self.at(59), value: 21)]))
        #expect(one != Self.data(points: [points[0], Point(time: Self.at(60), value: 22)]))
        #expect(one != Self.data(points: [points[0], Point(time: Self.at(60), value: 21, gapBefore: true)]))
        // What `reaching` and `withProjection` end the line in.
        #expect(one != Self.data(used: 22))
        // The ring of an early reset.
        #expect(one != Self.data(earlyResets: [points[0]]))
        // Where the forecast has it at the reset, and that it is the limit reached.
        let ahead = Point(time: Self.resets, value: 80)
        #expect(one != Self.data(projection: ahead))
        #expect(Self.data(projection: ahead) != Self.data(projection: Point(time: Self.resets, value: 81)))
        #expect(Self.data(projection: ahead) != Self.data(projection: ahead, reachesFull: true))
    }

    /// The line a minute later reaches further, so a chart that is compared still moves with the
    /// clock.
    @Test func aMinuteMoreIsAnotherChart() {
        let one = Self.data()
        #expect(one.reaching(Self.at(90)) != one.reaching(Self.at(91)))
        #expect(one.reaching(Self.at(90)) == one.reaching(Self.at(90)))
    }
}
