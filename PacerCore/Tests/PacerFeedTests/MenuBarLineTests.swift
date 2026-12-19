import Foundation
import PacerCore
@testable import PacerFeed
import PacerUI
import Testing

/// What the chips that somebody chose become, from what was read.
@Suite struct MenuBarLineTests {
    private static let now = Date(timeIntervalSince1970: 1_792_065_600)

    private func window(_ key: String, _ used: Double?, resetsIn: TimeInterval? = 3600,
                        name: String = "") -> MenuBarWindowItem {
        MenuBarWindowItem(
            key: key, displayName: name, usedPercentage: used, sampledAt: Self.now.addingTimeInterval(-180),
            resetsAt: resetsIn.map(Self.now.addingTimeInterval),
            duration: key == "five_hour" ? 5 * 3600 : 7 * 86_400, group: "", isScoped: !name.isEmpty)
    }

    private func line(_ chips: String, icon: MenuBarIconStyle = .gaugeNeedle, driver: String = "five_hour",
                      rings: String = "five_hour,seven_day", _ windows: [MenuBarWindowItem]? = nil,
                      today: TodaysUse? = nil) -> MenuBarLine {
        MenuBarLine(
            settings: .init(chips: chips, iconStyle: icon.rawValue, iconDriver: driver, ringWindows: rings),
            limits: windows.map { ShownLimits(windows: $0) }, today: today, now: Self.now)
    }

    @Test func theSessionSaysItsNameOnlyBesideAnother() {
        let windows = [window("five_hour", 42), window("seven_day", 61)]
        #expect(line("five_hour_pct", windows).items == [.percent(prefix: nil, 42)])
        #expect(line("five_hour_pct,seven_day_pct", windows).items
            == [.percent(prefix: "5h ", 42), .percent(prefix: "7d ", 61)])
    }

    @Test func aPlanWithoutASessionShowsItsWeekOnce() {
        let windows = [window("seven_day", 61)]
        #expect(line("five_hour_pct", windows).items == [.percent(prefix: "7d ", 61)])
        #expect(line("five_hour_pct,seven_day_pct", windows).items == [.percent(prefix: "7d ", 61)])
    }

    @Test func beforeAnythingWasReadNothingIsSaid() {
        let line = line("icon,five_hour_pct,today_cost")
        #expect(line.items == [
            .symbol(name: "gauge.with.dots.needle.0percent", band: nil), .percent(prefix: nil, nil), .text("—"),
        ])
        #expect(line.tooltip == "Pacer — collecting…")
    }

    /// What was read is of the window before: 97% in red until somebody works again would be wrong.
    @Test func aWindowThatResetIsEmpty() {
        let windows = [window("five_hour", 97, resetsIn: -60), window("seven_day", 61)]
        let line = line("icon,five_hour_pct", windows)
        #expect(line.items == [
            .symbol(name: "gauge.with.dots.needle.0percent", band: .green), .percent(prefix: nil, 0),
        ])
        #expect(line.tooltip == "5h: 0% • 7d: 61% • read 3m ago")
    }

    @Test func aLimitOfOneModelIsThereWhileTheAccountHasIt() {
        let chips = "scoped_pct:weekly_scoped|Fable|"
        let fable = window("weekly_scoped|Fable|", 16, name: "Fable")
        #expect(line(chips, [window("seven_day", 61), fable]).items == [.percent(prefix: "Fable ", 16)])
        #expect(line(chips, [window("seven_day", 61)]).items == [])
    }

    @Test func ringsGoFromTheOutsideIn() {
        let windows = [window("five_hour", 42), window("seven_day", nil)]
        #expect(line("icon", icon: .activityRings, windows).items == [.rings([42, nil])])
        #expect(line("icon", icon: .activityRings, rings: "seven_day", windows).items == [.rings([nil])])
    }

    @Test func theIconFollowsTheLimitThatWasChosen() {
        let windows = [window("five_hour", 42), window("seven_day", 95)]
        #expect(line("icon", icon: .ringFill, driver: "seven_day", windows).items
            == [.symbol(name: "circle.fill", band: .red)])
    }

    @Test func hoveringSaysTheRest() {
        let windows = [window("five_hour", 42), window("seven_day", 61), window("x", 16, name: "Fable")]
        let resets = pacerRelative(Self.now.addingTimeInterval(3600), now: Self.now)
        #expect(line("icon", windows).tooltip
            == "5h: 42% • 7d: 61% • Fable: 16% • read 3m ago • 5h resets \(resets)")
    }
}
