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
/// pass as it closes, and while it is closed only a pass that changes its
/// size.
///
/// The dropdown is kept mounted between openings so its reads follow the
/// data. Each read that landed while it was closed used to redraw its bars
/// and captions and lay it out again, for a menu nobody could see; on a wake
/// after hours asleep that was part of a one-second main-thread stall. So
/// the drawn part sits behind `.equatable()` on this value, and SwiftUI skips
/// the closed passes this calls equal, while the reads (`.task(id:)` outside
/// it) keep running.
///
/// **What it may not skip is a change of size.** `menuWillOpen` measures the
/// dropdown (`fittingSize`) in the same turn as it opens it, and nothing
/// guarantees SwiftUI has applied the opening by then, so the measured
/// layout must already have the right shape: a closed pass whose `layout`
/// moved (a block, a window row or a caption line appeared or went) is
/// drawn. The first open after launch is measured from the read data, not
/// the empty pre-read layout. The numbers themselves are drawn at the
/// opening; they never change a size (the width is fixed and every row is
/// one line).
public struct MenuDropdownDrawing: Equatable, Sendable {

    /// What decides one account block's height.
    public struct Block: Equatable, Sendable {
        public let id: String
        /// The name line is shown.
        public let header: Bool
        /// One row per window, in order.
        public let windows: [String]
        /// The caption line under the rows is shown.
        public let caption: Bool

        public init(id: String, header: Bool, windows: [String], caption: Bool) {
            self.id = id
            self.header = header
            self.windows = windows
            self.caption = caption
        }
    }

    public let isOpen: Bool
    public let opening: Int
    /// Everything that sets the dropdown's size, block by block.
    public let layout: [Block]

    public init(isOpen: Bool, opening: Int, layout: [Block] = []) {
        self.isOpen = isOpen
        self.opening = opening
        self.layout = layout
    }

    /// Equal, so not drawn again, only while closed, still the same closing,
    /// and the same size. The pass that closes it is drawn once, in its
    /// closed form (no clocks running).
    public static func == (a: Self, b: Self) -> Bool {
        !a.isOpen && !b.isOpen && a.opening == b.opening && a.layout == b.layout
    }
}

/// Which dropdown a view of it is (#519): one per scope, and not per day.
///
/// The dropdown used to be rebuilt on a scope switch and at midnight (a new
/// `.id`), because its engine answers are one scope's and one day's. A new
/// identity draws at once whatever `MenuDropdownDrawing` says, so the day
/// change drew the closed menu with every display asleep: a 12.4 s stall at
/// midnight on a starved Mac. The day is handled inside the view instead
/// (`MenuDropdownEngineScope`); a scope switch is a person's action, so it
/// still rebuilds.
public enum MenuDropdownIdentity {
    /// The `.id` `MenuBarKeyedContent` gives the dropdown. It is handed the
    /// day too, so the rule is decided here, where a test holds it: the day
    /// must not change it.
    public static func key(scope: String?, day: String) -> String { scope ?? "*" }
}

/// Whom and which day the dropdown's engine answers are for: the Outlook
/// row's end-of-day estimate and the pace are today's, so an answer asked
/// before midnight that lands after it is dropped, and the day's answers
/// are asked again.
///
/// Asking after midnight is not enough on its own: the engine answers those
/// two from its last refit's day (`f.now`, `f.todayStart`), and refits are
/// throttled to every five to ten minutes, so the first ask of a new day can
/// still get yesterday's pace rank. `todayAnswersFit` says whether the fit
/// they came from is today's; until it is, the row shows "—".
public struct MenuDropdownEngineScope: Equatable, Sendable {
    public let day: String
    public let scope: String?

    public init(day: String, scope: String?) {
        self.day = day
        self.scope = scope
    }

    /// An answer asked for `self` may be shown while the view is for `now`.
    public func stillWanted(now: MenuDropdownEngineScope) -> Bool { self == now }

    /// The end-of-day estimate and pace from a fit made at `fittedAt` are
    /// about `day`: the fit's own local day is this one.
    public func todayAnswersFit(fittedAt: Date?) -> Bool {
        guard let fittedAt else { return false }
        return TokenSample.formatDate(fittedAt) == day
    }
}
