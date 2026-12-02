import Foundation
import Observation

/// Whether the status menu is open, and how many times it has opened, for the
/// dropdown to read in its body.
///
/// `willOpen` is called by `PacerAppDelegate.menuWillOpen`, before it
/// re-measures the dropdown; `didClose` by `menuDidClose`. See
/// `MenuStatusContent.body` and `MenuDropdownDrawing`.
@MainActor
@Observable
public final class StatusMenuOpening {
    public static let shared = StatusMenuOpening()

    public private(set) var count = 0
    public private(set) var isOpen = false

    init() {}

    public func willOpen() {
        count &+= 1
        isOpen = true
    }

    public func didClose() { isOpen = false }
}

/// When the dropdown draws (#505): every pass while the menu is open, one
/// pass as it closes, and none while it is closed.
///
/// The dropdown is kept mounted between openings so its reads follow the
/// data: when the menu opens, its feed and forecasts are current and the
/// menu is measured from them at once. But each read that landed while it
/// was closed also redrew its bars and captions and laid it out again, for a
/// menu nobody could see, and on a wake after hours asleep that was part of
/// a one-second main-thread stall. So the drawn part sits behind
/// `.equatable()` on this value: two closed passes of the same opening are
/// equal and SwiftUI skips them, while the reads (`.task(id:)` outside it)
/// keep running. Opening is a new value, so the menu draws from current data
/// before it is measured.
public struct MenuDropdownDrawing: Equatable, Sendable {
    public let isOpen: Bool
    public let opening: Int

    public init(isOpen: Bool, opening: Int) {
        self.isOpen = isOpen
        self.opening = opening
    }

    /// Equal, so not drawn again, only while closed and still the same
    /// closing. The pass that closes it is drawn once, in its closed form
    /// (no clocks running), and then it holds.
    public static func == (a: Self, b: Self) -> Bool {
        !a.isOpen && !b.isOpen && a.opening == b.opening
    }
}
