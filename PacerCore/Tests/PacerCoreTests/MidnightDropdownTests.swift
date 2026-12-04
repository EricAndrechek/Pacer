import Foundation
import Testing
@testable import PacerCore

/// #519: the midnight day change must not draw the closed menu. The dropdown
/// keeps its identity across the day (only a scope switch rebuilds it), a
/// closed pass whose size did not change is skipped, and the day's engine
/// answers asked before midnight are dropped when they land.
@MainActor
@Suite("Midnight dropdown")
struct MidnightDropdownTests {

    private let layout = [MenuDropdownDrawing.Block(id: "scope", header: false,
                                                    windows: ["five_hour", "seven_day"], caption: true)]

    /// `MenuBarKeyedContent` gives the dropdown this `.id`, handed the day as
    /// well as the scope: put the day back into it and this fails.
    @Test func theDayChangeKeepsTheDropdownsIdentity() {
        // Same scope before and after midnight: no rebuild, so nothing is
        // drawn for a new view.
        #expect(MenuDropdownIdentity.key(scope: "orgA", day: "2026-12-03")
                == MenuDropdownIdentity.key(scope: "orgA", day: "2026-12-04"))
        #expect(MenuDropdownIdentity.key(scope: nil, day: "2026-12-03")
                == MenuDropdownIdentity.key(scope: nil, day: "2026-12-04"))
        // A scope switch still rebuilds.
        #expect(MenuDropdownIdentity.key(scope: "orgA", day: "2026-12-04")
                != MenuDropdownIdentity.key(scope: "orgB", day: "2026-12-04"))
        #expect(MenuDropdownIdentity.key(scope: nil, day: "2026-12-04")
                != MenuDropdownIdentity.key(scope: "orgA", day: "2026-12-04"))
    }

    @Test func aDayChangeWhileClosedDrawsNothingUntilTheMenuOpens() {
        let opening = StatusMenuOpening()
        opening.willOpen()
        opening.didClose()
        // The pass drawn as it closed, before midnight.
        let beforeMidnight = MenuDropdownDrawing(isOpen: opening.isOpen, opening: opening.count, layout: layout)
        // After midnight: the day's answers re-asked, the Outlook row cleared,
        // the same rows and captions. Skipped.
        let afterMidnight = MenuDropdownDrawing(isOpen: opening.isOpen, opening: opening.count, layout: layout)
        #expect(afterMidnight == beforeMidnight)
        // Opening it draws, from the new day's data.
        opening.willOpen()
        #expect(MenuDropdownDrawing(isOpen: opening.isOpen, opening: opening.count, layout: layout)
                != afterMidnight)
    }

    @Test func aDayChangeWhileOpenDrawsAtOnce() {
        let opening = StatusMenuOpening()
        opening.willOpen()
        let before = MenuDropdownDrawing(isOpen: opening.isOpen, opening: opening.count, layout: layout)
        let after = MenuDropdownDrawing(isOpen: opening.isOpen, opening: opening.count, layout: layout)
        #expect(after != before)
    }

    @Test func anAnswerAskedBeforeMidnightIsDropped() {
        let asked = MenuDropdownEngineScope(day: "2026-12-03", scope: "orgA")
        #expect(asked.stillWanted(now: MenuDropdownEngineScope(day: "2026-12-03", scope: "orgA")))
        #expect(!asked.stillWanted(now: MenuDropdownEngineScope(day: "2026-12-04", scope: "orgA")))
        #expect(!asked.stillWanted(now: MenuDropdownEngineScope(day: "2026-12-03", scope: nil)))
    }

    /// Asked after midnight, answered from the engine's last fit, made before
    /// it: yesterday's pace rank is not shown under today's weekday name.
    @Test func anAnswerFromYesterdaysFitIsNotShownAfterMidnight() {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .current
        let midnight = calendar.startOfDay(for: Date(timeIntervalSince1970: 1_800_000_000))
        let today = TokenSample.formatDate(midnight)
        let asked = MenuDropdownEngineScope(day: today, scope: "orgA")
        #expect(!asked.todayAnswersFit(fittedAt: midnight.addingTimeInterval(-120)))
        #expect(!asked.todayAnswersFit(fittedAt: nil))
        #expect(asked.todayAnswersFit(fittedAt: midnight.addingTimeInterval(300)))
    }
}
