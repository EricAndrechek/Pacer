import Foundation
import Testing
@testable import PacerCore

/// The climb over the last 10 minutes of readings (#614), which the gate pads
/// by when it is faster than the half hour. Fictional readings, three
/// minutes apart unless a test says otherwise.
@Suite("Recent burn: the short-term rate")
struct RecentBurnShortTermTests {

    static let now = Date(timeIntervalSince1970: 1_800_000_000)
    static let fiveHours: TimeInterval = 5 * 3600

    static func readings(_ points: [(TimeInterval, Double)], resets: Date? = now.addingTimeInterval(7200))
        -> [RecentBurn.Reading] {
        points.map { RecentBurn.Reading(at: now.addingTimeInterval($0.0), percent: $0.1, resetsAt: resets) }
    }

    static func short(_ readings: [RecentBurn.Reading], now: Date = now,
                      duration: TimeInterval = fiveHours) -> Double? {
        RecentBurn.shortTermPercentPerHour(readings: readings, now: now, duration: duration)
    }

    /// The moment #614 is about: 73% → 77% → 88% in the last 403 s, after a
    /// half hour that climbed at about 76%/h.
    @Test func aSurgeReadsFasterThanTheHalfHour() throws {
        let r = Self.readings([(-1570, 55), (-1381, 56), (-1193, 60), (-1011, 61), (-828, 64),
                               (-604, 65), (-403, 73), (-181, 77), (0, 88)])
        let short = try #require(Self.short(r))
        let half = try #require(RecentBurn.percentPerHour(readings: r, now: Self.now, duration: Self.fiveHours))
        #expect(abs(short - 15.0 / 403 * 3600) < 1e-9)
        #expect(abs(half - 33.0 / 1570 * 3600) < 1e-9)
        #expect(short > half * 1.7)
    }

    /// A steady climb reads the same over 10 minutes as over the half hour.
    @Test func aSteadyClimbReadsWhatTheHalfHourReads() throws {
        // 36%/h: a point every 100 s, read every 180 s.
        let r = Self.readings(stride(from: -1800.0, through: 0, by: 180).map { ($0, (60 + ($0 + 1800) / 100).rounded(.down)) })
        let short = try #require(Self.short(r))
        let half = try #require(RecentBurn.percentPerHour(readings: r, now: Self.now, duration: Self.fiveHours))
        #expect(abs(short - half) < 6, "short \(short), half hour \(half)")
    }

    /// Under two points the span cannot tell a climb from where the ticks
    /// fell: no rate, and the half hour decides.
    @Test func underTwoPointsThereIsNoShortRate() {
        #expect(Self.short(Self.readings([(-540, 40), (-360, 40), (-180, 41), (0, 41)])) == nil)
        #expect(Self.short(Self.readings([(-540, 40), (0, 42)])) != nil)
    }

    /// Readings under five minutes apart measure mostly when the ticks fell.
    @Test func underFiveMinutesThereIsNoShortRate() {
        #expect(Self.short(Self.readings([(-240, 40), (-120, 44), (0, 48)])) == nil)
        #expect(Self.short(Self.readings([(-300, 40), (0, 48)])) != nil)
    }

    /// The span is the 10 minutes up to the newest reading, which may be a few
    /// minutes old; older than 10 minutes, there is no short rate.
    @Test func itMeasuresUpToTheNewestReadingNotToNow() throws {
        let r = Self.readings([(-1200, 50), (-900, 52), (-600, 58), (-420, 64)])
        // From −900 (within 10 minutes of the newest, −420): 12 points in 480 s.
        let rate = try #require(Self.short(r))
        #expect(abs(rate - 12.0 / 480 * 3600) < 1e-9)
        #expect(Self.short(r, now: Self.now.addingTimeInterval(181)) == nil)
    }

    /// A reset inside the 10 minutes starts a new cycle; the old one's 97%
    /// is not a climb from 2%.
    @Test func onlyTheNewestCycleCounts() {
        let old = Self.readings([(-560, 95), (-380, 97)], resets: Self.now.addingTimeInterval(-300))
        let new = Self.readings([(-200, 2), (0, 5)], resets: Self.now.addingTimeInterval(5 * 3600 - 300))
        #expect(Self.short(old + new) == nil, "200 s of the new cycle is under five minutes")
        let longer = Self.readings([(-320, 1), (-200, 2), (0, 5)], resets: Self.now.addingTimeInterval(5 * 3600 - 300))
        #expect(abs((Self.short(old + longer) ?? 0) - 4.0 / 320 * 3600) < 1e-9)
    }

    /// A reading whose window has closed by now measured the last cycle.
    @Test func aClosedWindowHasNoShortRate() {
        let r = Self.readings([(-540, 80), (-360, 85), (-180, 90), (0, 95)], resets: Self.now)
        #expect(Self.short(r) == nil)
    }

    /// A weekly window climbing a point or two an hour has no short rate; one
    /// surging does.
    @Test func aWeeklyWindowsOrdinaryClimbHasNoShortRate() {
        let week: TimeInterval = 7 * 86400
        let resets = Self.now.addingTimeInterval(3 * 86400)
        let slow = Self.readings(stride(from: -3600.0, through: 0, by: 60).map { ($0, (70 + ($0 + 3600) / 1800).rounded(.down)) },
                                 resets: resets)
        #expect(Self.short(slow, duration: week) == nil)
        let surging = Self.readings([(-540, 70), (-360, 71), (-180, 72), (0, 73)], resets: resets)
        #expect(abs((Self.short(surging, duration: week) ?? 0) - 3.0 / 540 * 3600) < 1e-9)
    }
}
