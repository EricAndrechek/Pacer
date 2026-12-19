import Foundation
import Testing
@testable import PacerCore

/// The dropdown draws while it is open, once as it closes, and otherwise only for a change of size
/// (#505).
@MainActor
@Suite("Menu dropdown drawing")
struct MenuDropdownDrawingTests {

    @Test func theDropdownDrawsWhileOpenOnceAsItClosesAndNeverWhileClosed() {
        let opening = StatusMenuOpening()
        func drawing() -> MenuDropdownDrawing {
            MenuDropdownDrawing(isOpen: opening.isOpen, opening: opening.count)
        }
        let launch = drawing()
        // Closed: any number of passes (reads landing, a wake delivering
        // what it held) draw nothing.
        #expect(drawing() == launch)

        opening.willOpen()
        let open = drawing()
        #expect(open != launch)
        // Open: every pass draws.
        #expect(drawing() != open)

        opening.didClose()
        let closed = drawing()
        // The closing pass draws once, then holds.
        #expect(closed != open)
        #expect(drawing() == closed)

        // The next opening draws again, from what the reads kept current.
        opening.willOpen()
        #expect(drawing() != closed)
    }

    private func block(_ id: String, header: Bool = true, windows: [String] = ["five_hour", "seven_day"],
                       caption: Bool = false) -> MenuDropdownDrawing.Block {
        .init(id: id, header: header, windows: windows, caption: caption)
    }

    /// The menu is measured as it opens, from whatever was last drawn: a
    /// closed pass that changes the size must be drawn, one that only moves
    /// a number must not.
    @Test func aClosedDropdownRedrawsOnlyForAChangeOfSize() {
        let base = [block("work")]
        let closed = MenuDropdownDrawing(isOpen: false, opening: 3, layout: base)
        // Same shape: skipped, however many reads land.
        #expect(MenuDropdownDrawing(isOpen: false, opening: 3, layout: [block("work")]) == closed)
        // A new account block.
        #expect(MenuDropdownDrawing(isOpen: false, opening: 3,
                                    layout: base + [block("personal")]) != closed)
        // A new window row.
        #expect(MenuDropdownDrawing(isOpen: false, opening: 3,
                                    layout: [block("work", windows: ["five_hour", "seven_day", "model|fable|"])])
                != closed)
        // A caption line appears.
        #expect(MenuDropdownDrawing(isOpen: false, opening: 3, layout: [block("work", caption: true)]) != closed)
        // The name line appears.
        #expect(MenuDropdownDrawing(isOpen: false, opening: 3, layout: [block("work", header: false)]) != closed)
        // Before the first read: the launch layout differs from the read one,
        // so the first opening is measured from the read data.
        let launch = MenuDropdownDrawing(isOpen: false, opening: 0, layout: [block("scope", header: false)])
        #expect(MenuDropdownDrawing(isOpen: false, opening: 0, layout: [block("scope", header: false,
                                    windows: ["seven_day"])]) != launch)
    }
}
