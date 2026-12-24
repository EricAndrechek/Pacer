import Foundation
import Testing
@testable import PacerCore
@testable import PacerUI

/// The daemon's estimate between two readings, as every surface shows it (#318,
/// `core/docs/live-estimate.md`): the decimal is the mark, the reading is said beside it, and the
/// range is one step in.
@Suite("The live estimate as it is shown")
struct LiveReadoutTests {
    static let now = Date(timeIntervalSince1970: 1_790_000_000)
    static let readAt = now.addingTimeInterval(-180)

    static func live(_ percent: Double, isEstimate: Bool = true, until: TimeInterval? = 57 * 60,
                     low: Double? = nil, high: Double? = nil, asOf: TimeInterval? = nil) -> LiveEstimate? {
        LiveEstimate(percent: percent, isEstimate: isEstimate, until: until.map(now.addingTimeInterval),
                     low: low, high: high, asOf: asOf.map(now.addingTimeInterval))
    }

    static func readout(_ reading: Double, _ live: LiveEstimate?, resetsIn: TimeInterval? = 3600,
                        at: Date = now) -> LiveReadout {
        LiveReadout(reading: reading, readAt: readAt, resetsAt: resetsIn.map(now.addingTimeInterval), live: live, now: at)
    }

    // MARK: - The number

    @Test func aReadingIsWholeAndAnEstimateHasItsDecimal() {
        #expect(PacerMeterFormat.percent(42, isEstimate: false) == "42%")
        #expect(PacerMeterFormat.percent(42.6, isEstimate: true) == "42.6%")
        // On a whole number too, so that the rule has no exception.
        #expect(PacerMeterFormat.percent(43, isEstimate: true) == "43.0%")
        // Cut, never rounded up: the whole part is always what the alerts judge.
        #expect(PacerMeterFormat.percent(42.96, isEstimate: true) == "42.9%")
        #expect(PacerMeterFormat.percent(42.59999999, isEstimate: true) == "42.6%")
        #expect(PacerMeterFormat.percent(100, isEstimate: true) == "100.0%")
    }

    @Test func anEstimateIsTheNumberWithTheReadingBesideIt() {
        let shown = Self.readout(42, Self.live(42.6))
        #expect(shown.isEstimate)
        #expect(shown.percent == 42.6)
        #expect(shown.text == "42.6%")
        #expect(shown.readBeside == "read 42%")
        #expect(shown.caption(age: "3m ago") == "estimate · Anthropic read 42% 3m ago")
        #expect(shown.help(age: "3m ago") == "read 42% 3m ago · estimate 42.6%")
    }

    @Test func aReadingSaysOnlyHowOldItIs() {
        for live in [nil, Self.live(42, isEstimate: false, until: nil)] {
            let shown = Self.readout(42, live)
            #expect(!shown.isEstimate)
            #expect(shown.text == "42%")
            #expect(shown.readBeside == nil)
            #expect(shown.caption(age: "3m ago") == "read 3m ago")
            #expect(shown.help(age: "3m ago") == "read 42% 3m ago")
        }
    }

    // MARK: - The range, one step in

    @Test func whereTheNextReadingWillLikelyBeIsInTheHoverOnly() {
        let shown = Self.readout(42, Self.live(42.6, low: 42, high: 44))
        #expect(shown.likelyText == "likely 42–44%")
        #expect(shown.help(age: "3m ago") == "read 42% 3m ago · estimate 42.6% · likely 42–44%")
        // Nothing of it where a surface shows the number at a glance.
        #expect(shown.text == "42.6%")
        #expect(shown.readBeside == "read 42%")
        #expect(shown.caption(age: "3m ago") == "estimate · Anthropic read 42% 3m ago")
        // A range of one point is no range.
        #expect(Self.readout(42, Self.live(42.6, low: 43, high: 43)).likelyText == nil)
        #expect(Self.readout(42, Self.live(42.6, low: 42, high: nil)).likelyText == nil)
        // And never beside a reading.
        #expect(Self.readout(42, Self.live(42, isEstimate: false, low: 42, high: 44)).likelyText == nil)
    }

    // MARK: - When it stops

    @Test func pastItsEndTheReadingIsShownAgain() {
        let live = Self.live(42.6, until: 600)
        #expect(Self.readout(42, live, at: Self.now.addingTimeInterval(599)).isEstimate)
        #expect(!Self.readout(42, live, at: Self.now.addingTimeInterval(600)).isEstimate)
        #expect(Self.readout(42, live, at: Self.now.addingTimeInterval(600)).text == "42%")
        // An end that nobody said is no end, within the window that was read (past its reset,
        // `anEstimateMadeBeforeTheResetIsNotShownAfterIt`).
        let unended = Self.live(42.6, until: nil)
        #expect(Self.readout(42, unended, resetsIn: 7 * 86_400, at: Self.now.addingTimeInterval(86_400)).isEstimate)
    }

    @Test func atTheLimitTheReadingIsShown() {
        let shown = Self.readout(100, Self.live(100))
        #expect(!shown.isEstimate)
        #expect(shown.text == "100%")
        // Below it an estimate can reach it.
        #expect(Self.readout(99, Self.live(100)).text == "100.0%")
    }

    @Test func anEstimateAfterAResetStartsFromNothing() {
        // Read at 97% before the reset ten minutes ago, 1.3% of the new window since.
        let shown = Self.readout(97, Self.live(1.3), resetsIn: -600)
        #expect(shown.isEstimate && shown.restarted)
        #expect(shown.text == "1.3%")
        // The reading is of the window before, so it is not said as this one's.
        #expect(shown.readBeside == nil)
        #expect(shown.caption(age: "50m ago") == "estimate · Anthropic read 97% 50m ago, reset since")
        #expect(shown.help(age: "50m ago") == "read 97% 50m ago, reset since · estimate 1.3%")
        // Also where the daemon has the new reset already: an estimate is never under its reading.
        #expect(Self.readout(97, Self.live(1.3)).restarted)
        // At the limit before the reset is not at the limit after it.
        #expect(Self.readout(100, Self.live(2.0), resetsIn: -60).isEstimate)
        // Made after the reset, an estimate over the old reading is the new window's too.
        let after = Self.readout(1, Self.live(1.3, asOf: -60), resetsIn: -600)
        #expect(after.isEstimate && after.restarted && after.text == "1.3%")
    }

    /// Read at 97% twenty minutes before the reset and estimated a little over it, then nothing:
    /// past the reset that is the old window's number, not the new one's (the review of
    /// 2026-12-23). An engine from before it said so until an hour after the reading.
    @Test func anEstimateMadeBeforeTheResetIsNotShownAfterIt() {
        let before = Self.live(97.4, until: 3600, asOf: -1200)
        let shown = Self.readout(97, before, resetsIn: -600)
        #expect(!shown.isEstimate && !shown.restarted)
        #expect(shown.text == "97%")
        // Nor where the source does not say when it was made.
        #expect(!Self.readout(97, Self.live(97.4, until: 3600), resetsIn: -600).isEstimate)
        // Before the reset it is shown.
        #expect(Self.readout(97, before, resetsIn: 600).text == "97.4%")
    }

    // MARK: - The menu's bars

    @Test func aBarIsSolidToTheReadingWithATailToTheEstimate() throws {
        let window = MenuBarWindowItem(
            key: RateLimitWindowName.sevenDay, displayName: "7-day", usedPercentage: 54, sampledAt: Self.readAt,
            resetsAt: Self.now.addingTimeInterval(5 * 86_400), duration: 7 * 86_400, group: "", isScoped: false,
            live: Self.live(54.8))
        let row = window.fuelRow(now: Self.now)
        #expect(row.value == .percent(54))
        #expect(row.filled == 54)
        #expect(row.estimate == 54.8)
        #expect(row.readout?.readBeside == "read 54%")
        let (solid, tail) = PacerFuelBar.stretches(reading: row.filled, estimate: row.estimate)
        #expect(abs(solid - 0.54) < 1e-9 && abs(tail - 0.548) < 1e-6)
        // Past its end: the reading alone.
        let later = window.fuelRow(now: Self.now.addingTimeInterval(3600))
        #expect(later.estimate == nil)
        #expect(later.value == .percent(54))
    }

    @Test func aBarAfterAResetIsTheTailAlone() {
        let window = MenuBarWindowItem(
            key: RateLimitWindowName.fiveHour, displayName: "5-hour", usedPercentage: 97, sampledAt: Self.readAt,
            resetsAt: Self.now.addingTimeInterval(-600), duration: 5 * 3600, group: "", isScoped: false,
            live: Self.live(1.3, until: 600))
        let row = window.fuelRow(now: Self.now)
        // Nothing is read of the new window, and the old one's 97% is not its own.
        #expect(row.value == .percent(0))
        #expect(row.estimate == 1.3)
        #expect(row.pace == nil && row.resetsAt == nil)
        let (solid, tail) = PacerFuelBar.stretches(reading: row.filled, estimate: row.estimate)
        #expect(solid == 0 && abs(tail - 0.013) < 1e-6)
        // Once it stops: idle, as it was without one.
        #expect(window.fuelRow(now: Self.now.addingTimeInterval(600)).value == .idle)
        // A bar handed the old reading draws the tail alone all the same.
        #expect(PacerFuelBar.stretches(reading: 97, estimate: 1.3).solid == 0)
    }

    @Test func withoutAnEstimateABarIsAsItWas() {
        let window = MenuBarWindowItem(
            key: RateLimitWindowName.sevenDay, displayName: "7-day", usedPercentage: 54, resetsAt: Self.now.addingTimeInterval(86_400),
            duration: 7 * 86_400, group: "", isScoped: false)
        let row = window.fuelRow(now: Self.now)
        #expect(row.estimate == nil)
        let alone = PacerFuelBar.stretches(reading: 54, estimate: nil)
        #expect(alone.solid == alone.tail && abs(alone.solid - 0.54) < 1e-9)
        let unread = PacerFuelBar.stretches(reading: nil, estimate: 12)
        #expect(unread.solid == 0 && unread.tail == 0)
        #expect(window.asRead == window)
    }

    @Test func aLineOfReadingsIsNotAskedAgainBecauseAnEstimateMoved() {
        let one = MenuBarWindowItem(
            key: RateLimitWindowName.sevenDay, displayName: "7-day", usedPercentage: 54, resetsAt: nil,
            duration: 7 * 86_400, group: "", isScoped: false, live: Self.live(54.2))
        let other = MenuBarWindowItem(
            key: RateLimitWindowName.sevenDay, displayName: "7-day", usedPercentage: 54, resetsAt: nil,
            duration: 7 * 86_400, group: "", isScoped: false, live: Self.live(54.9))
        #expect(one != other)
        #expect(one.asRead == other.asRead)
    }
}
