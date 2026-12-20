import AppKit
import Foundation
import PacerCore

/// Owns where the dashboard window is, and whether it should come back.
///
/// AppKit's `frameAutosaveName` is the obvious mechanism and it does not work
/// here, for two reasons that only show up together:
///
/// 1. **SwiftUI mints per-instance autosave names.** `main`,
///    `main-AppWindow-1`, `Pacer.ContentView-1-AppWindow-1` — this machine
///    accumulated five saved frames under four names across two displays, and
///    which one a relaunched window is handed is not stable.
/// 2. **Autosave writes on every move.** So even after adopting one stable
///    name, SwiftUI restoring *its* frame after our code ran counted as a
///    move, and AppKit dutifully saved that wrong frame over the good one.
///    The window drifted a little further from home on every launch, and each
///    fix that only re-read the key inherited the corruption.
///
/// So this does not share a mechanism with SwiftUI. The frame lives under a
/// Pacer-owned key that nothing else writes, and is applied *after* SwiftUI
/// has finished placing the window rather than racing it.
///
/// It also says whether a launch shows the window at all
/// (`isWantedAtLaunch`). One that was closed stays closed at login and after
/// an update, and one that was open on a second monitor comes back.
///
/// ## Four things that made the restore unreliable
///
/// **The hold was anchored to process launch.** Re-asserting our frame for
/// three seconds after launch only covers a window that SwiftUI restores
/// immediately. One that came later often landed after the three seconds
/// were up — so on exactly the relaunch this feature exists for
/// (install an update, app restarts), nothing re-asserted the frame and
/// SwiftUI's own placement got the last word: wrong display, default size.
/// The hold is now anchored to the window appearing.
///
/// **"Can become main and isn't a panel" is not a test for the dashboard.**
/// Settings, the About box and Sparkle's update alert all pass it. Adopting
/// one of those moved *that* window to the dashboard's parked frame, marked
/// the dashboard as "already placed" for the rest of the launch, and let its
/// frame be recorded as the dashboard's home. The scene tells us which
/// window is really hers — see `register(_:)`.
///
/// **Windows were remembered by `ObjectIdentifier`.** That is an address.
/// Close the dashboard and reopen it and the new `NSWindow` can land on the
/// freed one's address, at which point we skip placing it because we think
/// we already did. Identity is now held weakly, so a dead window cannot
/// vouch for a live one.
///
/// **Placement was owed once per window object (#586).** SwiftUI does not
/// always build a new window to show the dashboard again: it can order the
/// same one back in, at its own default frame and on the wrong display, where
/// it stayed, as nothing else placed it. Placement is now owed once per
/// *showing*, whatever showed it (`DashboardShowing`); within a showing the
/// window is the user's.
@MainActor
enum MainWindowPlacement {
    private static let frameKey = "PacerMainWindowFrame"
    private static let wasOpenKey = "PacerMainWindowWasOpen"

    /// Arbitrates which moves are the user parking the window. See
    /// `WindowPlacementGate` for why this is a clock and not a flag.
    private static var gate = WindowPlacementGate()

    /// The dashboard, once anything has positively identified it.
    ///
    /// Weak on purpose: when the dashboard is closed the window is
    /// deallocated, and holding it strongly (or by address) is how a dead
    /// window ends up answering for a live one.
    private static weak var dashboardWindow: NSWindow?

    /// Whether `dashboardWindow` has been put where the user left it during
    /// its current showing, and where the user last put it. Placement is owed
    /// once per *showing*, not once per window object (#586): see
    /// `DashboardShowing`. Forgotten whenever a different window becomes the
    /// dashboard.
    private static var showing = DashboardShowing()

    /// False until the app reaches its normal launch path.
    ///
    /// The screenshot renderer, cold-start probe, archive round-trip and
    /// account-assign modes all render real scenes in a second process of
    /// the same bundle and exit before `noteLaunch()`. None of them should
    /// move a window onto the user's display or record what their throwaway
    /// window did. Gating on "did we get to the real launch" rather than
    /// enumerating the modes keeps this from rotting the next time one is
    /// added — the mode list already has to be kept in sync in two places.
    private static var isEnabled = false

    static func noteLaunch() {
        isEnabled = true
        // The scene can have mounted before this runs, with the gate closed.
        // Act the instant it opens rather than waiting for the sweep a runloop
        // turn later, which is a turn with the window on screen at SwiftUI's
        // frame.
        if let window = dashboardWindow { adopt(window) }
    }

    /// Home is on a display that is not connected: put the window somewhere
    /// predictable instead of wherever SwiftUI happened to drop it.
    ///
    /// `apply(to:reason:)` deliberately declines to move a window whose stored
    /// frame is on no connected display — the frame is right again the moment
    /// that monitor comes back, and dragging the window to another screen in
    /// the meantime would be a move nobody asked for. But declining leaves the
    /// window at SwiftUI's own default, which on 2026-09-17 put a restored
    /// dashboard at `-88,1089`: clipped off the left edge of a display the user
    /// was working on, rather than the vertical monitor they keep it on.
    ///
    /// Centering is not a guess about where they want it — it is the
    /// consolation prize `rescueIfOffscreen` already uses when there is no home
    /// to go to. The stored frame is untouched (the gate disowns our own
    /// moves), so `noteDisplayConfigurationChanged` still takes the window home
    /// the moment that display returns. Every showing gets it, not only the
    /// launch's (`DashboardShowing.Decision.centerHomeGone`).
    private static func centerBecauseHomeDisplayIsGone(_ window: NSWindow) {
        guard !isFullScreen(window) else { return }
        let before = window.frame
        noteOwnMove()
        window.center()
        guard window.frame != before else { return }
        Log.write("Placement", "home display is not connected — centered at \(fmt(window.frame))")
    }

    // MARK: - Which window is the dashboard

    /// The dashboard scene telling us which `NSWindow` is actually hers.
    ///
    /// Called from `WindowRegistrar`, mounted in the scene's view
    /// tree, so this is exact by construction and lands the moment the
    /// content view is put into a window — earlier than any of AppKit's
    /// visibility notifications, which is the point.
    static func register(_ window: NSWindow) {
        claim(window)
        adopt(window)
        DashboardWindow.wasMade(window)
    }

    /// Make `window` the dashboard, forgetting everything about a previous
    /// one: its showing, its placement and where its user put it.
    private static func claim(_ window: NSWindow) {
        guard dashboardWindow !== window else { return }
        dashboardWindow = window
        showing.forgetWindow()
        Log.write("Placement", "dashboard is \(describe(window))")
    }

    // MARK: - Showings

    /// An observer saw the dashboard, visible or not. Called before `adopt` by
    /// every path that can see it come on screen: the occlusion observer (the
    /// one that fires for a window shown in the background, as `open -g` shows
    /// it), the key observer, and the launch sweep.
    ///
    /// A change from not visible to visible begins a showing, which is owed a
    /// placement (`DashboardShowing`). Logs what asked for it, so a dashboard
    /// that appears when nobody asked can be traced: the trigger is what
    /// Pacer's own paths recorded (`AnalyticsUsage.nextDashboardTrigger`;
    /// `.dock` is any reopen event, `.launch` means none of them has run since
    /// launch).
    static func noteVisibility(of window: NSWindow, trigger: AnalyticsEvent.DashboardTrigger) {
        guard isEnabled, isDashboard(window) else { return }
        claim(window)
        guard showing.observe(isVisible: window.isVisible) else { return }
        Log.write("Placement", "dashboard shown — \(describe(trigger))")
    }

    /// The dashboard is closing or being ordered out: its showing ends, so the
    /// next time it appears it is placed again. Called from `willClose`, where
    /// `isVisible` still reads true, and from the hotkey's `orderOut`.
    static func noteHidden(_ window: NSWindow) {
        guard isEnabled, isDashboard(window) else { return }
        showing.observe(isVisible: false)
    }

    private static func describe(_ trigger: AnalyticsEvent.DashboardTrigger) -> String {
        switch trigger {
        case .launch: "nothing in Pacer asked since launch (SwiftUI showed it on its own)"
        case .dock: "a reopen event (Dock, Finder, Raycast, `open`, or Pacer's own reopen)"
        case .menu: "the menu's Open Pacer"
        case .hotkey: "the hotkey"
        case .notification: "a notification"
        case .settings: "Settings"
        case .widget: "a widget"
        case .other: "no request recorded (an unminimize, an unhide, or SwiftUI)"
        }
    }

    /// Is this the dashboard?
    ///
    /// Identity when we have it. Before the scene has mounted — the launch
    /// sweep runs then — fall back to the marks SwiftUI puts on its own
    /// window. Both `main…` (the scene id) and `Pacer.ContentView…` have
    /// been observed across macOS releases; Settings (`com_apple_SwiftUI_
    /// Settings_window`), About (`about`) and Sparkle (`SUUpdateAlert2`)
    /// are excluded by the same test, which is the whole reason it is a
    /// name match and not a class test.
    static func isDashboard(_ window: NSWindow) -> Bool {
        if let known = dashboardWindow { return window === known }
        guard window.canBecomeMain, !(window is NSPanel) else { return false }
        let marks = [window.identifier?.rawValue, window.frameAutosaveName]
            .compactMap { $0 }
            .filter { !$0.isEmpty }
        return marks.contains {
            $0 == "main" || $0.hasPrefix("main-") || $0.hasPrefix("Pacer.ContentView")
        }
    }

    // MARK: - Stored state

    static var storedFrame: NSRect? {
        get {
            guard let raw = UserDefaults.standard.string(forKey: frameKey) else { return nil }
            let parts = raw.split(separator: " ").compactMap { Double($0) }
            guard parts.count == 4 else { return nil }
            return NSRect(x: parts[0], y: parts[1], width: parts[2], height: parts[3])
        }
        set {
            guard let f = newValue else {
                UserDefaults.standard.removeObject(forKey: frameKey)
                return
            }
            UserDefaults.standard.set(
                "\(f.origin.x) \(f.origin.y) \(f.size.width) \(f.size.height)",
                forKey: frameKey
            )
        }
    }

    static var wasOpen: Bool {
        get { UserDefaults.standard.bool(forKey: wasOpenKey) }
        set { UserDefaults.standard.set(newValue, forKey: wasOpenKey) }
    }

    /// Whether this launch shows it: as it was when Pacer was last quit, or
    /// because a person opened Pacer, who wants to see it. SwiftUI would show
    /// it at every launch. Asked as the scenes are made, so before the window
    /// observers write `wasOpen`.
    static let isWantedAtLaunch: Bool = {
        if LaunchMode.isDiagnosticRun { return ScreenshotMode.showsWindow }
        // It has the launch, and opens the dashboard when it is done.
        if SetupWindow.isAtLaunch { return false }
        return wasOpen || AppLaunch.origin == .person
    }()

    // MARK: - Applying

    /// A frame worth restoring: enough of it lands on one connected screen
    /// to be worth looking at, and it is not collapsed to a sliver. Both
    /// failures end with the user staring at nothing, so neither is worth
    /// obeying. See `WindowPlacementFit` for why "touches a screen" is not
    /// the same question.
    static func isUsable(_ frame: NSRect) -> Bool {
        WindowPlacementFit.isRestorable(frame, onAnyOf: NSScreen.screens.map(\.visibleFrame))
    }

    /// Take the dashboard off AppKit's autosave and put it where the user
    /// left it, once per showing (`DashboardShowing`).
    ///
    /// Clearing `frameAutosaveName` is the load-bearing half: it stops
    /// AppKit writing a frame we did not choose, which is what corrupted
    /// every previous attempt.
    static func adopt(_ window: NSWindow) {
        guard isEnabled, isDashboard(window) else { return }
        claim(window)
        if !window.frameAutosaveName.isEmpty {
            window.setFrameAutosaveName("")
        }
        // Position it once per showing. Re-applying on every becomes-key or
        // occlusion change would fight the user the moment they moved the
        // window, and moves a window while a menu may be open — see
        // `holdPlacement`.
        let decision = showing.place(
            current: window.frame, remembered: storedFrame,
            screens: NSScreen.screens.map(\.visibleFrame))
        if decision == .alreadyPlaced { return }
        // When Pacer places the window, SwiftUI may still be placing it too,
        // and none of its moves are the user's. A showing that keeps the
        // user's frame or leaves SwiftUI's starts no grace: the grace drops
        // every move not made with the mouse, so a keyboard tile right after
        // a hotkey showing was lost and the next showing snapped back.
        gate.noteShowingPlaced(decision)
        switch decision {
        case .alreadyPlaced, .leave:
            break
        case .keepUsersFrame:
            Log.write("Placement", "shown where the user left it: \(fmt(window.frame))")
        case .adopt:
            apply(to: window, reason: "adopt")
        case .centerHomeGone:
            // `apply` logs where home is and declines; then the consolation.
            apply(to: window, reason: "adopt")
            centerBecauseHomeDisplayIsGone(window)
        }
    }

    /// We are about to move the window ourselves: the gate disowns the move,
    /// and the window stops being where the user left it.
    private static func noteOwnMove() {
        gate.noteProgrammaticMove()
        showing.noteOwnMove()
    }

    /// Apply the stored frame, if we have a usable one, the window isn't
    /// already there and it is not in full screen (`WindowPlacementFit.restore`).
    static func apply(to window: NSWindow, reason: String) {
        guard isEnabled, isDashboard(window) else { return }
        switch WindowPlacementFit.restore(
            current: window.frame, remembered: storedFrame, isFullScreen: isFullScreen(window),
            onAnyOf: NSScreen.screens.map(\.visibleFrame)) {
        case .nothingRemembered, .alreadyThere:
            return
        case .fullScreen:
            // A display change, the menu's Open Pacer or the hold would
            // otherwise set a frame on a full-screen dashboard.
            Log.write("Placement", "\(reason): in full screen — leaving it")
        case .homeGone(let frame):
            // A display that has not come back yet. Leaving the window alone
            // beats dragging it somewhere arbitrary — and critically, the
            // stored frame is left untouched so it still points home when
            // the display returns.
            Log.write("Placement", "\(reason): \(fmt(frame)) is on no connected display — leaving it")
        case .move(let frame):
            let from = window.frame
            noteOwnMove()
            window.setFrame(frame, display: true)
            Log.write("Placement", "\(reason): \(fmt(from)) → \(fmt(frame))")
        }
    }

    /// A full-screen window's frame belongs to its Space: Pacer never sets
    /// one on it, centers it, or stores it as where the user parks it.
    private static func isFullScreen(_ window: NSWindow) -> Bool {
        window.styleMask.contains(.fullScreen)
    }

    /// Record a move the user actually made.
    ///
    /// A drag is stored at once. Anything else waits out
    /// `WindowPlacementGate.settleDelay` first and is dropped if the displays
    /// changed around it or the window has moved on since — AppKit can move
    /// the window *before* it reports the display change that caused it.
    static func record(_ window: NSWindow) {
        // Full screen is not a place the user parked it: stored, its frame
        // would come back as a screen-sized window that is not in full screen.
        guard isEnabled, isDashboard(window), window.isVisible, !isFullScreen(window) else { return }
        let userDriven = isUserDrivenMove()
        guard gate.shouldRecordMove(userDriven: userDriven) else { return }
        if userDriven {
            // The user's frame for the rest of this session, and the end of
            // any hold, wherever it lands: a frame not worth restoring at the
            // next launch (below) is still where they want it now.
            showing.noteUserMoved(to: window.frame)
            gate.noteUserParked()
        }
        guard isUsable(window.frame) else { return }
        if userDriven {
            store(window.frame)
            return
        }
        let frame = window.frame
        let observedAt = Date()
        DispatchQueue.main.asyncAfter(deadline: .now() + WindowPlacementGate.settleDelay) {
            MainActor.assumeIsolated {
                guard window.isVisible, window.frame == frame, !isFullScreen(window),
                      gate.shouldCommitSettledMove(observedAt: observedAt),
                      // Judged again against the screens as they are now:
                      // the layout it was usable in may have been transient.
                      isUsable(frame) else { return }
                if window === dashboardWindow { showing.noteUserMoved(to: frame) }
                store(frame)
            }
        }
    }

    private static func store(_ frame: NSRect) {
        guard frame != storedFrame else {
            wasOpen = true
            return
        }
        storedFrame = frame
        wasOpen = true
        Log.write("Placement", "parked at \(fmt(frame))")
    }

    /// Is the user's hand on this move?
    ///
    /// A window being dragged sits in a continuous run of mouse-drag events,
    /// so the event AppKit is currently dispatching still says so one
    /// main-actor hop later, when the move is judged. This is a positive
    /// signal only — "no mouse event" means keyboard, zoom, Stage Manager or
    /// a restore, all of which the clock already handles correctly.
    private static func isUserDrivenMove() -> Bool {
        switch NSApp.currentEvent?.type {
        case .leftMouseDragged, .leftMouseUp, .leftMouseDown: return true
        default: return false
        }
    }

    /// Re-assert placement while a newly appeared window is still being
    /// placed, so SwiftUI's own restore cannot get the last word.
    ///
    /// **Only while it is being placed** — the grace is anchored to the
    /// window appearing and lasts a couple of seconds. This is called from
    /// `didBecomeKey`, which fires every time the user clicks into the
    /// window, so without the bound every click scheduled five `setFrame`
    /// calls over the next two seconds. Open a dropdown and one of them
    /// lands *while the menu is up*, moving the window out from under an
    /// anchor the menu had already resolved; the menu then draws against
    /// stale geometry, which is how every popup in the app ended up in a
    /// screen corner. It was intermittent because whether a `setFrame` fell
    /// inside the menu's lifetime depended on how fast you clicked, and it
    /// sometimes self-corrected because a later one triggered a reposition.
    ///
    /// Re-asserting a frame is only needed to win a race against SwiftUI's
    /// restore. After that the window belongs to the user.
    ///
    /// And only when this showing adopted the stored frame: a showing that
    /// kept the user's own frame, or centered for a missing display, has no
    /// stored frame to hold it at (`DashboardShowing.holdsRememberedFrame`).
    static func holdPlacement(for window: NSWindow) {
        guard isEnabled, isDashboard(window), gate.isPlacingNewWindow(),
              showing.holdsRememberedFrame else { return }
        for delay in [0.0, 0.15, 0.4, 1.0, 2.0] {
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) {
                MainActor.assumeIsolated {
                    guard gate.isPlacingNewWindow(), showing.holdsRememberedFrame else { return }
                    apply(to: window, reason: "hold")
                }
            }
        }
    }

    /// The set of displays changed — one woke, slept, was plugged in, or the
    /// arrangement moved.
    ///
    /// Two jobs. Stop recording for a few seconds, because AppKit is about
    /// to shove every window onto whatever screens currently exist and none
    /// of that is the user's intent. Then put the dashboard back, because
    /// the display it lives on may be the one that just returned.
    static func noteDisplayConfigurationChanged() {
        guard isEnabled else { return }
        gate.noteDisplayConfigurationChanged()
        Log.write("Placement", "displays changed: \(NSScreen.screens.count) connected")
        for delay in [0.5, 2.0, 4.0] {
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) {
                MainActor.assumeIsolated {
                    guard let window = dashboardWindow, window.isVisible else { return }
                    apply(to: window, reason: "displays changed")
                }
            }
        }
    }

    /// Put the window back on a connected display, if it is on none.
    ///
    /// Prefers home over centering: the stored frame is usable again the
    /// moment its display comes back, and centering on the built-in screen
    /// is a consolation prize. Either way the move is ours, not the user's,
    /// so the stored frame survives it.
    static func rescueIfOffscreen(_ window: NSWindow) {
        guard isEnabled, isDashboard(window), !isFullScreen(window) else { return }
        guard !NSScreen.screens.contains(where: { $0.visibleFrame.intersects(window.frame) })
        else { return }
        if let frame = storedFrame, isUsable(frame) {
            apply(to: window, reason: "offscreen rescue")
            return
        }
        noteOwnMove()
        window.center()
        Log.write("Placement", "offscreen rescue: centered at \(fmt(window.frame))")
    }

    // MARK: - Logging

    private static func fmt(_ r: NSRect) -> String {
        "\(SafeInt.text(r.origin.x)),\(SafeInt.text(r.origin.y)) \(SafeInt.text(r.size.width))×\(SafeInt.text(r.size.height))"
    }

    private static func describe(_ window: NSWindow) -> String {
        let id = window.identifier?.rawValue ?? "-"
        let autosave = window.frameAutosaveName.isEmpty ? "-" : window.frameAutosaveName
        return "id=\(id) autosave=\(autosave) frame=\(fmt(window.frame))"
    }
}
