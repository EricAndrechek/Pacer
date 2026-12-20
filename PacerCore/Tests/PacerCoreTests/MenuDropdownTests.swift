import Foundation
import Testing
@testable import PacerCore
@testable import PacerUI

/// The menu-bar dropdown's bars (#318): one row for each window, and one caption line for each
/// account.
@Suite("Menu dropdown: the bars and the caption")
struct MenuDropdownTests {

    static let now = Date(timeIntervalSince1970: 1_790_000_000)
    static let hour: TimeInterval = 3600
    static let day: TimeInterval = 86400

    static func item(_ key: String, _ used: Double?, resetsIn: TimeInterval?) -> MenuBarWindowItem {
        let names = [RateLimitWindowName.fiveHour: "5-hour", RateLimitWindowName.sevenDay: "7-day"]
        return MenuBarWindowItem(key: key, displayName: names[key] ?? "Fable", usedPercentage: used,
                                 resetsAt: resetsIn.map { now.addingTimeInterval($0) },
                                 duration: key == RateLimitWindowName.fiveHour ? 5 * hour : 7 * day,
                                 group: names[key] == nil ? "weekly" : "", isScoped: names[key] == nil)
    }
    static func five(_ used: Double?, _ resetsIn: TimeInterval?) -> MenuBarWindowItem {
        item(RateLimitWindowName.fiveHour, used, resetsIn: resetsIn)
    }
    static func week(_ used: Double?, _ resetsIn: TimeInterval?) -> MenuBarWindowItem {
        item(RateLimitWindowName.sevenDay, used, resetsIn: resetsIn)
    }
    static func fable(_ used: Double?, _ resetsIn: TimeInterval?) -> MenuBarWindowItem {
        item("weekly_scoped|Fable|", used, resetsIn: resetsIn)
    }
    static func caption(_ items: MenuBarWindowItem..., at: Date = now) -> String {
        MenuBarWindows.caption(items, now: at)
    }

    // MARK: - The caption

    @Test func theMostUsedWindowSaysWhenItResets() {
        #expect(Self.caption(Self.five(30, 3 * Self.hour), Self.week(62, 4 * Self.day), Self.fable(2, 4 * Self.day))
                == "weekly resets in 4 days")
        // Used alike: the one that resets first.
        #expect(Self.caption(Self.week(40, 4 * Self.day), Self.five(40, 3 * Self.hour)) == "5-hour resets in 3 hr")
    }

    @Test func aWindowAtItsLimitComesFirst() {
        #expect(Self.caption(Self.week(60, 3 * Self.day), Self.five(100, 2 * Self.hour))
                == "5-hour resets in 2 hr · weekly resets in 3 days")
        // Two facts at most, the limit that ends first before the other.
        #expect(Self.caption(Self.week(100, 3 * Self.day), Self.five(100, 2 * Self.hour), Self.fable(90, 3 * Self.day))
                == "5-hour resets in 2 hr · weekly resets in 3 days")
        // The same words are not said twice.
        #expect(Self.caption(Self.week(100, 2 * Self.day), Self.fable(40, 2 * Self.day)) == "weekly resets in 2 days")
    }

    @Test func whatIsLeftIsNotRoundedUp() {
        #expect(Self.caption(Self.week(68, 5 * Self.day + 17 * Self.hour)) == "weekly resets in 5 days")
        #expect(Self.caption(Self.week(68, 14 * Self.hour + 59 * 60)) == "weekly resets in 14 hr")
        #expect(Self.caption(Self.five(68, 2 * Self.hour)) == "5-hour resets in 2 hr")
        #expect(Self.caption(Self.five(68, 2 * Self.hour - 5 * 60)) == "5-hour resets in 115 min")
    }

    @Test func idleAndUnreadWindowsSayNothing() {
        #expect(Self.caption().isEmpty)
        #expect(Self.caption(Self.five(0, nil), Self.week(0, 6 * Self.day), Self.fable(nil, nil)).isEmpty)
        // Past its reset, what was read is of the window before.
        #expect(Self.caption(Self.week(80, -60)).isEmpty)
    }

    @Test func theCaptionCountsDownOnTheGivenClock() {
        let window = Self.five(50, 47 * 60)
        #expect(Self.caption(window) == "5-hour resets in 45 min")
        #expect(Self.caption(window, at: Self.now.addingTimeInterval(20 * 60)) == "5-hour resets in 25 min")
        #expect(Self.caption(window, at: Self.now.addingTimeInterval(48 * 60)).isEmpty)
    }

    // MARK: - The rows

    @Test func aRunningWindowHasItsBarTickAndNumber() throws {
        // Two days into a 7-day cycle: the tick at 2/7.
        let row = Self.week(54, 5 * Self.day).fuelRow(now: Self.now)
        #expect(row.value == .percent(54))
        #expect(row.filled == 54)
        #expect(abs(try #require(row.pace) - 2.0 / 7) < 1e-9)
        #expect(row.resetsAt == Self.now.addingTimeInterval(5 * Self.day))
    }

    @Test func idleWindowsAreIdle() {
        #expect(Self.five(0, nil).fuelRow(now: Self.now).value == .idle)
        // Past its reset: the old cycle's 80% is not this window's.
        let past = Self.week(80, -60).fuelRow(now: Self.now)
        #expect(past.value == .idle)
        #expect(past.filled == nil)
        #expect(past.pace == nil)
        // Never read is not idle, and not 0%.
        #expect(Self.week(nil, nil).fuelRow(now: Self.now).value == .noReading)
    }

    @Test func theBarsLengthAndTick() {
        #expect(PacerFuelBar.drawn(0.54, of: 200) == 108)
        // A sliver still shows.
        #expect(PacerFuelBar.drawn(0.004, of: 200) == 2)
        // The tick stays inside the bar at either end.
        #expect(PacerFuelBar.tickOffset(0, width: 200) == 0)
        #expect(PacerFuelBar.tickOffset(1, width: 200) == 198)
        #expect(PacerFuelBar.tickOffset(0.5, width: 200) == 99)
    }

    @Test func rowsAreNamedShortAndCaptionsLong() {
        #expect(Self.five(1, nil).barLabel == "5H")
        #expect(Self.five(1, nil).captionName == "5-hour")
        #expect(Self.week(1, nil).barLabel == "7D")
        #expect(Self.week(1, nil).captionName == "weekly")
        #expect(Self.fable(1, nil).barLabel == "FABLE")
        #expect(Self.fable(1, nil).captionName == "Fable")
    }
}
