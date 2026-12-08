import CoreGraphics
import Foundation

/// Where the dashboard goes each time it comes on screen (#586).
///
/// Placement used to be owed once per window *object*: when SwiftUI built the
/// window, or at launch. A window shown again without being rebuilt was never
/// placed. On 2026-12-05 Pacer closed the dashboard at launch (it had been
/// closed at quit), SwiftUI showed that same `NSWindow` again 0.6 s later, and
/// it stayed at SwiftUI's default frame on the wrong display while the
/// remembered frame sat untouched in defaults. The launch path was the only
/// one that reached the restore, and it had skipped that window on purpose.
///
/// So placement is owed once per *showing*: every time the window goes from
/// not visible to visible, whatever showed it (SwiftUI after a closed-at-launch,
/// a reopen, a hand-off, the menu's Open Pacer, an unminimize, an unhide).
/// Within a showing it is placed once and then belongs to the user.
///
/// Kept apart from AppKit, like `WindowPlacementGate`, because the rule is the
/// bug: `decide` is pure, and the struct only remembers what `decide` needs
/// between observations.
public struct DashboardShowing: Sendable {

    public enum Decision: Equatable, Sendable {
        /// Placed already during this showing. Placing it again, on the next
        /// occlusion change or click into the window, would undo whatever the
        /// user has done with it since.
        case alreadyPlaced
        /// Still exactly where the user last put it this session, so a
        /// re-show leaves it there. The remembered frame usually says the
        /// same, but a move the user made does not always reach it: a frame
        /// under half on one screen is never stored (`WindowPlacementFit`),
        /// and a keyboard or tiling move made just before closing is dropped
        /// before it settles (`WindowPlacementGate.settleDelay`).
        case keepUsersFrame
        /// Nothing remembered: SwiftUI's frame stands, and the first move the
        /// user makes becomes home.
        case leave
        /// Home is on a display that is not connected. Centered, as at launch;
        /// the remembered frame is kept for when that display returns.
        case centerHomeGone
        /// Put it at the remembered frame.
        case adopt(CGRect)

        /// Whether Pacer puts the window somewhere for this decision: at the
        /// remembered frame, or centered. Only these start the appearance
        /// grace (`WindowPlacementGate.noteShowingPlaced`): a showing that
        /// keeps the user's frame or leaves SwiftUI's moves nothing, so the
        /// next move made without the mouse (keyboard, tiling) is the user's.
        public var placesWindow: Bool {
            switch self {
            case .adopt, .centerHomeGone: true
            case .alreadyPlaced, .keepUsersFrame, .leave: false
            }
        }
    }

    /// The placement a showing of the window gets.
    ///
    /// - Parameters:
    ///   - placedThisShowing: a decision was already taken for this showing.
    ///   - current: the window's frame now.
    ///   - usersFrame: where the user last put this window this session,
    ///     unless Pacer has moved it since (`noteUserMoved`, `noteOwnMove`).
    ///   - remembered: the stored frame, if there is one.
    ///   - screens: `NSScreen.visibleFrame` for each connected screen.
    public static func decide(
        placedThisShowing: Bool,
        current: CGRect,
        usersFrame: CGRect?,
        remembered: CGRect?,
        screens: [CGRect]
    ) -> Decision {
        if placedThisShowing { return .alreadyPlaced }
        // Compared with where the window is now, not merely "the user moved
        // it": if anything has moved it since (a display coming or going, or
        // SwiftUI placing it as it comes back), the user's frame is no longer
        // what is on screen and the remembered one is the better answer.
        if let usersFrame, usersFrame == current { return .keepUsersFrame }
        guard let remembered else { return .leave }
        guard WindowPlacementFit.isRestorable(remembered, onAnyOf: screens) else {
            return .centerHomeGone
        }
        return .adopt(remembered)
    }

    /// Whether the window was visible when last observed.
    public private(set) var isShown = false
    /// What this showing's placement decided; nil until it has been placed.
    /// A placement made while the window is not yet visible (as SwiftUI builds
    /// it) counts until the window appears; the showing then decides again.
    public private(set) var placement: Decision?
    /// Where the user last put the window this session, unless Pacer has moved
    /// it since.
    public private(set) var usersFrame: CGRect?

    public init() {}

    /// The window's visibility, as an observer saw it. Returns true when this
    /// observation begins a showing: not visible (or never seen) before,
    /// visible now.
    ///
    /// Occlusion changes inside a showing (another window covering it, a Space
    /// switch, the displays sleeping) leave the window visible, so they begin
    /// nothing. A placement made before the window appeared is decided again
    /// as it appears, which also anchors the hold to the moment it did.
    @discardableResult
    public mutating func observe(isVisible: Bool) -> Bool {
        defer { isShown = isVisible }
        guard isVisible, !isShown else { return false }
        placement = nil
        return true
    }

    /// Decide for the window as it is now. The first decision of a showing is
    /// kept for the rest of it, so every later call answers `.alreadyPlaced`.
    public mutating func place(current: CGRect, remembered: CGRect?, screens: [CGRect]) -> Decision {
        let decision = Self.decide(
            placedThisShowing: placement != nil, current: current,
            usersFrame: usersFrame, remembered: remembered, screens: screens)
        if placement == nil { placement = decision }
        return decision
    }

    /// Whether the window is being held at the remembered frame while SwiftUI
    /// finishes placing it: only when this showing adopted it. Holding it
    /// there after a keep would drag it off the user's frame, and after a
    /// center or a leave there is no usable frame to hold.
    public var holdsRememberedFrame: Bool {
        if case .adopt = placement { return true }
        return false
    }

    /// A move the gate judged the user's (`WindowPlacementGate`).
    public mutating func noteUserMoved(to frame: CGRect) {
        usersFrame = frame
    }

    /// Pacer is moving the window itself: from here it is no longer where the
    /// user left it.
    public mutating func noteOwnMove() {
        usersFrame = nil
    }

    /// A different window became the dashboard. Nothing about the old one
    /// applies to it, its user's frame included: a new window starts at
    /// SwiftUI's frame, not at the frame the old one was dragged to.
    public mutating func forgetWindow() {
        self = Self()
    }
}
