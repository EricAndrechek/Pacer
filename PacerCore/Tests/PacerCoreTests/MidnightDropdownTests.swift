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

    @Test func theDayChangeKeepsTheDropdownsIdentity() {
        // Same scope before and after midnight: no rebuild, so nothing is
        // drawn for a new view.
        #expect(MenuDropdownIdentity.key(scope: "orgA") == MenuDropdownIdentity.key(scope: "orgA"))
        #expect(MenuDropdownIdentity.key(scope: nil) == MenuDropdownIdentity.key(scope: nil))
        // A scope switch still rebuilds.
        #expect(MenuDropdownIdentity.key(scope: "orgA") != MenuDropdownIdentity.key(scope: "orgB"))
        #expect(MenuDropdownIdentity.key(scope: nil) != MenuDropdownIdentity.key(scope: "orgA"))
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
}
