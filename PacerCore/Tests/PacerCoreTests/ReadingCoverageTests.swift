import Foundation
import Testing
@testable import PacerCore

/// One definition of when a window's readings show it continuously (#421).
@Suite("Reading coverage")
struct ReadingCoverageTests {

    struct R: Equatable {
        let at: Date
        let percent: Double
    }

    static let t0 = Date(timeIntervalSince1970: 1_800_000_000)
    static func r(_ seconds: TimeInterval, _ percent: Double) -> R {
        R(at: t0.addingTimeInterval(seconds), percent: percent)
    }
    static func run(_ items: [R]) -> [R] {
        Array(ReadingCoverage.continuousRun(items, at: \.at))
    }

    /// Thirty minutes between polls is still continuous; a millisecond more
    /// is a gap, and the run starts after it.
    @Test func theRunStartsAfterTheLastGap() {
        let continuous = [Self.r(0, 1), Self.r(1800, 2), Self.r(3600, 3)]
        #expect(Self.run(continuous) == continuous)
        let gapped = [Self.r(0, 1), Self.r(1800.001, 2), Self.r(2100, 3)]
        #expect(Self.run(gapped) == [Self.r(1800.001, 2), Self.r(2100, 3)])
        #expect(ReadingCoverage.isGap(from: Self.t0, to: Self.t0.addingTimeInterval(1800)) == false)
        #expect(ReadingCoverage.isGap(from: Self.t0, to: Self.t0.addingTimeInterval(1800.001)))
    }

    /// Only the last gap matters: the run is what reaches the newest reading.
    @Test func onlyTheLastGapCuts() {
        let readings = [Self.r(0, 1), Self.r(7200, 2), Self.r(7500, 3), Self.r(20_000, 4), Self.r(20_300, 5)]
        #expect(Self.run(readings) == [Self.r(20_000, 4), Self.r(20_300, 5)])
        #expect(Self.run([Self.r(0, 1)]) == [Self.r(0, 1)])
        #expect(Self.run([]).isEmpty)
    }

    /// `ReadingFreshness` counts an account's cadence in the same polls.
    @Test func freshnessUsesTheSamePoll() {
        #expect(ReadingFreshness.pollBurst == ReadingCoverage.pollBurst)
    }

    // MARK: - The span behind the current reading (#427)

    private static func span(_ readings: [R], now: TimeInterval, duration: TimeInterval) -> TimeInterval? {
        RecentBurn.coverageSeconds(
            readings: readings.map { RecentBurn.Reading(at: $0.at, percent: $0.percent, resetsAt: nil) },
            now: t0.addingTimeInterval(now), duration: duration)
    }

    /// Right after a resume the span is the post-gap readings', not the
    /// stretch that was unwatched: two readings 16 s apart after a 3 h gap.
    @Test func rightAfterAResumeTheSpanIsThePostGapReadings() {
        let gap: TimeInterval = 3 * 3600  // inside the weekly reach, or the cutoff hides the gap
        let readings = [Self.r(0, 40), Self.r(300, 41), Self.r(gap, 98), Self.r(gap + 16, 99)]
        #expect(Self.span(readings, now: gap + 20, duration: 7 * 86_400) == 16)
        #expect(Self.span(Array(readings.prefix(3)), now: gap + 5, duration: 7 * 86_400) == 0)
    }

    /// An unbroken day reads the reach: the oldest reading the burn looks at,
    /// not the day.
    @Test func afterAnUnbrokenDayTheSpanIsTheReach() throws {
        let duration: TimeInterval = 7 * 86_400
        let day: TimeInterval = 86_400
        let readings = stride(from: 0.0, through: day, by: 300).map { Self.r($0, 10) }
        let reach = RecentBurn.lookbackLimit(duration: duration)
        let got = try #require(Self.span(readings, now: day, duration: duration))
        #expect(abs(got - reach) <= 300)
        #expect(got >= reach - 300)
        #expect(Self.span([], now: day, duration: duration) == nil)
    }
}
