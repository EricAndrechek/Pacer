import AppKit
import Foundation
import PacerCore

/// Keeps `AppPresence` current: the mirror of what anyone can see of Pacer that
/// the hang reporter reads from its own queue while the main thread is stuck,
/// and the stall watchdog reads for a stall of 2 s or more (#598).
///
/// It only observes. Every read is of Pacer's own state (its activation
/// policy, whether it is active, its windows' occlusion); it moves, raises and
/// activates nothing.
///
/// Everything here runs on events that already reach the main thread (a
/// window's or the app's occlusion changing, a window closing, activation, the
/// menu opening and closing). Nothing polls.
@MainActor
final class AppPresenceTracker {
    static let shared = AppPresenceTracker()

    private var started = false
    private var observers: [NSObjectProtocol] = []

    private init() {}

    /// Normal launches only: the diagnostic modes report no hangs.
    func start() {
        guard !started, LaunchMode.isNormalLaunch else { return }
        started = true
        // The app's own occlusion covers the status item too: it goes when the
        // menu bar does, behind the screen saver or the lock screen, which no
        // window notification of ours need report. Activation changes who is
        // in front. AppKit posts all three on main.
        let center = NotificationCenter.default
        observers.append(center.addObserver(
            forName: NSApplication.didChangeOcclusionStateNotification, object: nil, queue: .main
        ) { _ in
            MainActor.assumeIsolated { AppPresenceTracker.shared.refresh() }
        })
        observers.append(center.addObserver(
            forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { _ in
            MainActor.assumeIsolated { AppPresenceTracker.shared.refresh() }
        })
        observers.append(center.addObserver(
            forName: NSApplication.didResignActiveNotification, object: nil, queue: .main
        ) { _ in
            MainActor.assumeIsolated { AppPresenceTracker.shared.refresh() }
        })
        refresh()
    }

    /// Re-read the dashboard's and the app's visibility and the activation
    /// state. Called on every occlusion change, window close and activation
    /// policy update: a lookup in `NSApp.windows` (a handful) and a few
    /// property reads.
    func refresh() {
        guard started else { return }
        let window = NSApp.windows.first { MainWindowPlacement.isDashboard($0) }
        let dashboard: AppPresence.Dashboard
        if let window, window.isVisible {
            // `.visible`: at least part of the window is on screen and not
            // covered.
            dashboard = window.occlusionState.contains(.visible) && !window.isMiniaturized ? .visible : .occluded
        } else {
            dashboard = .closed
        }
        let policy: String
        switch NSApp.activationPolicy() {
        case .regular: policy = "regular"
        case .accessory: policy = "accessory"
        case .prohibited: policy = "prohibited"
        @unknown default: policy = "unknown"
        }
        let active = NSApp.isActive
        let appVisible = NSApp.occlusionState.contains(.visible)
        AppPresence.update {
            $0.dashboard = dashboard
            $0.policy = policy
            $0.active = active
            $0.appVisible = appVisible
            $0.reported = true
        }
    }

    func menu(open: Bool) {
        AppPresence.update { $0.menuOpen = open }
    }
}
