import Foundation
import Testing
@testable import PacerUI
@testable import PacerCore

/// #423: the pace line breaks where Pacer wasn't reading and draws nothing in
/// the gap. The split lives in the data (`PaceChartView.Data.runs`), which
/// every surface draws from.
@Suite("Pace chart gaps")
struct PaceChartGapTests {

    private static let duration: TimeInterval = 5 * 3600
    private static let resets = Date(timeIntervalSinceReferenceDate: 1_000_000)
    private static var start: Date { resets.addingTimeInterval(-duration) }

    private func sample(_ minutes: Double, _ pct: Double) -> LimitSamplePoint {
        LimitSamplePoint(sampledAt: Self.start.addingTimeInterval(minutes * 60),
                         window: RateLimitWindowName.fiveHour,
                         usedPercentage: pct, resetsAt: Self.resets)
    }

    private func chart(_ samples: [LimitSamplePoint], nowMinutes: Double) -> PaceChartView.Data {
        PaceChartView.Data.cycle(
            fixed: samples, duration: Self.duration,
            now: Self.start.addingTimeInterval(nowMinutes * 60))!
    }

    @Test func splitsAtMoreThanThirtyMinutes() {
        let gap = 30.0 + 0.001 / 60   // 30 min plus 1 ms
        let data = chart([sample(0, 1), sample(10, 2), sample(10 + gap, 5), sample(60, 6)],
                         nowMinutes: 60)
        let runs = data.runs
        #expect(runs.count == 2)
        #expect(runs[0].map(\.value) == [1, 2])
        #expect(runs[1].map(\.value) == [5, 6])
    }

    @Test func keepsOneRunAtExactlyThirtyMinutes() {
        let data = chart([sample(0, 1), sample(30, 2), sample(60, 3)], nowMinutes: 60)
        #expect(data.runs.count == 1)
    }

    @Test func valuesAndTimesAreUntouchedSoBandsAreToo() {
        let samples = [sample(0, 1), sample(10, 2), sample(100, 40), sample(110, 41)]
        let data = chart(samples, nowMinutes: 110)
        #expect(data.points.map(\.value) == samples.map(\.usedPercentage))
        #expect(data.points.map(\.time) == samples.map(\.sampledAt))
        // The band is a pure function of (time, value), so equal points mean
        // equal colours on both sides of the split.
        #expect(data.runs.count == 2)
    }

    @Test func anIsolatedReadingBetweenTwoGapsIsKept() {
        let data = chart([sample(0, 1), sample(5, 2), sample(100, 20), sample(200, 30), sample(205, 31)],
                         nowMinutes: 205)
        #expect(data.runs.count == 3)
        #expect(data.runs[1].map(\.value) == [20])
    }

    @Test func aStaleLastReadingDoesNotConnectToTheNowTail() {
        let data = chart([sample(0, 1), sample(10, 2)], nowMinutes: 100)
        let runs = data.runs
        #expect(runs.count == 2)
        #expect(runs[0].map(\.value) == [1, 2])
        #expect(runs[1].count == 1)
    }

    @Test func decimatingALongSeriesKeepsTheGapAndInventsNone() {
        // 7-day shape: dense readings, one real gap, many more points than the cap.
        let d7: TimeInterval = 7 * 86400
        let resets = Self.resets
        let begin = resets.addingTimeInterval(-d7)
        var pts: [LimitSamplePoint] = []
        for i in 0..<3000 {
            let t = begin.addingTimeInterval(Double(i) * 60)
            pts.append(LimitSamplePoint(sampledAt: t, window: RateLimitWindowName.sevenDay,
                                        usedPercentage: min(99, Double(i) / 40), resetsAt: resets))
        }
        for i in 4000..<6000 {
            let t = begin.addingTimeInterval(Double(i) * 60)
            pts.append(LimitSamplePoint(sampledAt: t, window: RateLimitWindowName.sevenDay,
                                        usedPercentage: min(99, Double(i) / 60), resetsAt: resets))
        }
        let now = begin.addingTimeInterval(6000 * 60)
        let data = PaceChartView.Data.cycle(fixed: pts, duration: d7, now: now)!
        #expect(data.runs.count == 2)
        #expect(data.points.count < 600)
    }
}
