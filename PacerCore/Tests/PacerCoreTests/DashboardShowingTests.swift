import CoreGraphics
import Foundation
import Testing
@testable import PacerCore

/// Where the dashboard goes each time it is shown (#586).
@Suite("Dashboard showing placement")
struct DashboardShowingTests {

    // A three-display arrangement as `NSScreen.visibleFrame` reports it, the
    // one `WindowPlacementFitTests` uses.
    private let builtIn = CGRect(x: 0, y: 0, width: 1512, height: 944)
    private let portrait = CGRect(x: 2500, y: 551, width: 1080, height: 1920)
    private let ultrawide = CGRect(x: -1596, y: 982, width: 4096, height: 1152)
    private var allScreens: [CGRect] { [builtIn, portrait, ultrawide] }

    /// Where SwiftUI puts the window, and where it is kept.
    private let swiftUIDefault = CGRect(x: -88, y: 982, width: 1080, height: 945)
    private let remembered = CGRect(x: 2500, y: 551, width: 1080, height: 945)
    /// Half off the portrait display: the user's, though under half on a
    /// screen is not worth storing for the next launch.
    private let tucked = CGRect(x: 3200, y: 551, width: 1080, height: 945)
    /// On the built-in display, and stored as home.
    private let dragged = CGRect(x: 200, y: 0, width: 1080, height: 900)

    // MARK: - The decision

    /// The bug. Pacer closed the window at launch, SwiftUI showed the same
    /// window again, and nothing placed it.
    @Test("the first showing after a closed-at-launch adopts the remembered frame")
    func firstShowAfterClosedAtLaunchAdopts() {
        var showing = DashboardShowing()
        // Pacer closes it at launch: never placed, never visible.
        showing.observe(isVisible: false)
        // SwiftUI shows that same window again, at its own frame.
        let began = showing.observe(isVisible: true)
        #expect(began)
        let decision = showing.place(current: swiftUIDefault, remembered: remembered, screens: allScreens)
        #expect(decision == .adopt(remembered))
        #expect(showing.holdsRememberedFrame)
    }

    @Test("a re-show after the user moved the window keeps the user's frame")
    func reshowAfterUserMoveKeepsUsersFrame() {
        var showing = DashboardShowing()
        showing.observe(isVisible: true)
        let first = showing.place(current: swiftUIDefault, remembered: remembered, screens: allScreens)
        #expect(first == .adopt(remembered))
        showing.noteOwnMove()
        showing.noteUserMoved(to: tucked)
        // Closed, then shown again: the same window, still where they left it.
        showing.observe(isVisible: false)
        let began = showing.observe(isVisible: true)
        #expect(began)
        let again = showing.place(current: tucked, remembered: remembered, screens: allScreens)
        #expect(again == .keepUsersFrame)
        #expect(!showing.holdsRememberedFrame)
    }

    @Test("a re-show after a recorded user move lands on the user's frame")
    func reshowAfterRecordedUserMoveLandsOnIt() {
        var showing = DashboardShowing()
        showing.observe(isVisible: true)
        _ = showing.place(current: swiftUIDefault, remembered: remembered, screens: allScreens)
        showing.noteOwnMove()
        showing.noteUserMoved(to: dragged)
        showing.observe(isVisible: false)
        showing.observe(isVisible: true)
        let again = showing.place(current: dragged, remembered: dragged, screens: allScreens)
        #expect(again == .keepUsersFrame)
        // A window rebuilt since (a new object, so the user's frame is
        // forgotten) still lands there, from the remembered frame.
        showing.forgetWindow()
        showing.observe(isVisible: true)
        let rebuilt = showing.place(current: swiftUIDefault, remembered: dragged, screens: allScreens)
        #expect(rebuilt == .adopt(dragged))
    }

    @Test("a remembered frame on a display that is not connected is centered")
    func homeDisplayGoneCenters() {
        // The portrait display is unplugged.
        let decision = DashboardShowing.decide(
            placedThisShowing: false, current: swiftUIDefault, usersFrame: nil,
            remembered: remembered, screens: [builtIn, ultrawide])
        #expect(decision == .centerHomeGone)
    }

    @Test("with no remembered frame the window is left where SwiftUI put it")
    func noRememberedFrameLeavesIt() {
        let decision = DashboardShowing.decide(
            placedThisShowing: false, current: swiftUIDefault, usersFrame: nil,
            remembered: nil, screens: allScreens)
        #expect(decision == .leave)
    }

    // MARK: - Never fight the user

    @Test("within a showing, the window is placed once")
    func placedOncePerShowing() {
        var showing = DashboardShowing()
        showing.observe(isVisible: true)
        let first = showing.place(current: swiftUIDefault, remembered: remembered, screens: allScreens)
        #expect(first == .adopt(remembered))
        showing.noteOwnMove()
        // The user drags it somewhere. Stored or not, a later occlusion change
        // or click into the window must not move it back.
        showing.noteUserMoved(to: dragged)
        let began = showing.observe(isVisible: true)
        #expect(!began)
        let later = showing.place(current: dragged, remembered: remembered, screens: allScreens)
        #expect(later == .alreadyPlaced)
    }

    @Test("a user move before the showing was placed is kept")
    func userMoveBeforePlacementIsKept() {
        var showing = DashboardShowing()
        showing.observe(isVisible: true)
        showing.noteUserMoved(to: dragged)
        let decision = showing.place(current: dragged, remembered: remembered, screens: allScreens)
        #expect(decision == .keepUsersFrame)
    }

    /// The user's frame is only worth keeping while the window is still in it.
    /// A display going away while the window was closed, or SwiftUI placing it
    /// as it comes back, moves it off that frame.
    @Test("a window moved off the user's frame since takes the remembered one")
    func movedOffUsersFrameAdopts() {
        var showing = DashboardShowing()
        showing.observe(isVisible: true)
        showing.noteUserMoved(to: tucked)
        showing.observe(isVisible: false)
        showing.observe(isVisible: true)
        let decision = showing.place(current: swiftUIDefault, remembered: remembered, screens: allScreens)
        #expect(decision == .adopt(remembered))
    }

    @Test("Pacer moving the window itself forgets the user's frame")
    func ownMoveForgetsUsersFrame() {
        var showing = DashboardShowing()
        showing.noteUserMoved(to: remembered)
        showing.noteOwnMove()
        #expect(showing.usersFrame == nil)
    }

    @Test("a new window forgets everything about the old one")
    func newWindowForgets() {
        var showing = DashboardShowing()
        showing.observe(isVisible: true)
        _ = showing.place(current: swiftUIDefault, remembered: remembered, screens: allScreens)
        showing.noteUserMoved(to: swiftUIDefault)
        showing.forgetWindow()
        #expect(!showing.isShown)
        #expect(showing.placement == nil)
        #expect(showing.usersFrame == nil)
        // A rebuilt window comes up at SwiftUI's frame: not the user's frame,
        // even if it is the same rectangle the old one was dragged to.
        let decision = showing.place(current: swiftUIDefault, remembered: remembered, screens: allScreens)
        #expect(decision == .adopt(remembered))
    }

    // MARK: - What a showing is

    @Test("only not-visible to visible begins a showing")
    func showingBoundaries() {
        var showing = DashboardShowing()
        var began: [Bool] = []
        // Never seen, shown, covered and uncovered or a Space switch (still
        // visible), closed, shown again.
        for visible in [false, true, true, false, true] {
            began.append(showing.observe(isVisible: visible))
        }
        #expect(began == [false, true, false, false, true])
    }

    /// SwiftUI builds the window and Pacer places it before it is on screen,
    /// so the user never sees it at SwiftUI's frame. Appearing decides again:
    /// a no-op when nothing moved it, and the hold is anchored to the moment
    /// the window appeared rather than to when it was built.
    @Test("a placement made before the window appears is decided again as it appears")
    func prePlacementIsDecidedAgainOnAppearance() {
        var showing = DashboardShowing()
        let built = showing.place(current: swiftUIDefault, remembered: remembered, screens: allScreens)
        #expect(built == .adopt(remembered))
        let stillHidden = showing.place(current: remembered, remembered: remembered, screens: allScreens)
        #expect(stillHidden == .alreadyPlaced)
        let began = showing.observe(isVisible: true)
        #expect(began)
        let appeared = showing.place(current: remembered, remembered: remembered, screens: allScreens)
        #expect(appeared == .adopt(remembered))
    }

    // MARK: - The appearance grace

    /// The #587 review's scenario: shown by the hotkey where the user left it,
    /// tiled by keyboard within the grace, hidden and shown again. The grace
    /// started for every showing dropped the tile (not a drag), and the next
    /// showing adopted the remembered frame: the window snapped back.
    @Test("a keyboard move right after a showing that kept the user's frame is the user's")
    func keyboardMoveAfterKeepIsRecorded() {
        let t0 = Date(timeIntervalSince1970: 1_700_000_000)
        let tiled = CGRect(x: 0, y: 0, width: 756, height: 944)
        var showing = DashboardShowing()
        var gate = WindowPlacementGate()
        showing.observe(isVisible: true)
        _ = showing.place(current: swiftUIDefault, remembered: remembered, screens: allScreens)
        showing.noteOwnMove()
        showing.noteUserMoved(to: tucked)
        showing.observe(isVisible: false)

        // The hotkey shows it again, still where the user left it.
        showing.observe(isVisible: true)
        let kept = showing.place(current: tucked, remembered: remembered, screens: allScreens)
        #expect(kept == .keepUsersFrame)
        gate.noteShowingPlaced(kept, at: t0)
        #expect(!gate.isPlacingNewWindow(at: t0))

        // A keyboard tile half a second later: recorded, and once settled it
        // is the user's frame.
        let movedAt = t0.addingTimeInterval(0.5)
        #expect(gate.shouldRecordMove(userDriven: false, at: movedAt))
        let settled = movedAt.addingTimeInterval(WindowPlacementGate.settleDelay)
        #expect(gate.shouldCommitSettledMove(observedAt: movedAt, at: settled))
        showing.noteUserMoved(to: tiled)

        // Hidden and shown again: it stays tiled.
        showing.observe(isVisible: false)
        showing.observe(isVisible: true)
        let again = showing.place(current: tiled, remembered: remembered, screens: allScreens)
        #expect(again == .keepUsersFrame)
    }

    @Test("only a showing Pacer places starts the appearance grace")
    func onlyPlacingDecisionsStartTheGrace() {
        let t0 = Date(timeIntervalSince1970: 1_700_000_000)
        let soon = t0.addingTimeInterval(0.5)
        let quiet: [DashboardShowing.Decision] = [.alreadyPlaced, .keepUsersFrame, .leave]
        for decision in quiet {
            var gate = WindowPlacementGate()
            gate.noteShowingPlaced(decision, at: t0)
            #expect(!decision.placesWindow)
            #expect(gate.shouldRecordMove(userDriven: false, at: soon))
        }
        let placing: [DashboardShowing.Decision] = [.adopt(remembered), .centerHomeGone]
        for decision in placing {
            var gate = WindowPlacementGate()
            gate.noteShowingPlaced(decision, at: t0)
            #expect(decision.placesWindow)
            #expect(gate.isPlacingNewWindow(at: soon))
            #expect(!gate.shouldRecordMove(userDriven: false, at: soon))
        }
    }

    @Test("only an adopt holds the remembered frame")
    func onlyAdoptHolds() {
        var centered = DashboardShowing()
        centered.observe(isVisible: true)
        _ = centered.place(current: swiftUIDefault, remembered: remembered, screens: [builtIn])
        #expect(centered.placement == .centerHomeGone)
        #expect(!centered.holdsRememberedFrame)

        var left = DashboardShowing()
        left.observe(isVisible: true)
        _ = left.place(current: swiftUIDefault, remembered: nil, screens: allScreens)
        #expect(left.placement == .leave)
        #expect(!left.holdsRememberedFrame)
    }
}
