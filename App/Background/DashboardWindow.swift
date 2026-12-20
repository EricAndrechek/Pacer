import AppKit
import Observation
import PacerCore
import PacerUI

/// Pacer's one window: opened, hidden and followed from outside of SwiftUI, which owns it
/// (`Window("Pacer", id: "main")`). Where it stands is `MainWindowPlacement`'s.
@MainActor
final class DashboardWindow {
    /// The tab to show, asked for by whoever is not in the window: a menu, a shortcut, another
    /// process. `ContentView` takes it, at once or when it is made.
    @Observable
    final class Request {
        var tab: ContentView.Destination?
    }
    static let request = Request()

    /// Makes it, which only SwiftUI can. Nil until the app has its scenes.
    static var make: (() -> Void)?

    private var observers: [NSObjectProtocol] = []

    private var window: NSWindow? { NSApp.windows.first { MainWindowPlacement.isDashboard($0) } }

    /// `waitForWindow`
    private static var askedAt: ContinuousClock.Instant?
    private static var isAwaited: Bool { askedAt.map { .now - $0 < .seconds(10) } ?? false }

    // MARK: - Opening

    /// In front of the person, who did something to ask for it.
    func show(_ tab: ContentView.Destination? = nil, from trigger: AnalyticsEvent.DashboardTrigger? = nil) {
        if let tab { Self.request.tab = tab }
        if let trigger { AnalyticsUsage.shared.nextDashboardTrigger = trigger }
        TelemetryCounters.add("ui.window.open")
        if let window {
            // It stays on the display and the Space where it was left, and takes the person there.
            MainWindowPlacement.apply(to: window, reason: "menu-bar open")
            window.deminiaturize(nil)
            Self.bringToFront(window)
            // AppKit can move a window a little as it comes to the front.
            MainWindowPlacement.apply(to: window, reason: "menu-bar open")
            revealAcrossSpaces(window)
            return
        }
        // Closed, SwiftUI has no window, and only a view can have it made (`openWindow`). Opening
        // the app again has the same effect. While it quits, that would start a second one.
        guard !PacerAppDelegate.isQuitting else {
            Log.write("Placement", "not reopening the dashboard: quitting")
            return
        }
        Self.waitForWindow()
        // Where the launch began with another window, macOS has none to open again.
        if SetupWindow.isAtLaunch, let make = Self.make { return make() }
        NSWorkspace.shared.open(Bundle.main.bundleURL)
    }

    /// The order is what macOS 27 wants of an app that had no window. Before it is one of those in
    /// the Dock it may not come to the front, and its window stays behind what is open
    /// (docs/research/macos-background-agent.md).
    private static func bringToFront(_ window: NSWindow) {
        goIntoDock()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    /// Somebody asked for the window, or opened Pacer, and it has to be made first.
    static func waitForWindow() {
        askedAt = .now
        goIntoDock()
    }

    /// Becomes one of the apps in the Dock, which have menus.
    ///
    /// A press on a notice can make it active before. macOS 15 then leaves the menus of the app that
    /// was in front in the menu bar, so that one takes the front once more.
    private static func goIntoDock() {
        guard NSApp.activationPolicy() != .regular else { return }
        if NSApp.isActive { NSWorkspace.shared.menuBarOwningApplication?.activate() }
        NSApp.setActivationPolicy(.regular)
    }

    /// `window` was made, the dashboard or the one that sets Pacer up, and is not yet on the screen.
    /// Only one that somebody waits for comes to the front: it is made also at login, and after an
    /// update.
    static func wasMade(_ window: NSWindow) {
        guard isAwaited else { return }
        // SwiftUI orders it in first.
        DispatchQueue.main.async {
            bringToFront(window)
            askedAt = nil
        }
    }

    /// The shortcut: away when it is in front, else to the front.
    func toggle() {
        if let window, window.isKeyWindow, window.isVisible, NSApp.isActive {
            window.orderOut(nil)
            MainWindowPlacement.noteHidden(window)
            AnalyticsUsage.shared.endDashboard()
        } else {
            show(from: .hotkey)
        }
    }

    /// Ordering a window to the front takes one to its Space, unless that is switched off in
    /// Desktop & Dock ("When switching to an application, …"). Then a click would seem to do
    /// nothing, so the window is brought over.
    private func revealAcrossSpaces(_ window: NSWindow) {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) {
            MainActor.assumeIsolated {
                guard window.isVisible, !window.isOnActiveSpace else { return }
                Log.write("Placement", "summon: macOS did not follow the window to its Space — bringing it over")
                // Inserted: AppKit's own, as `.managed`, must stay.
                window.collectionBehavior.insert(.moveToActiveSpace)
                window.makeKeyAndOrderFront(nil)
                // For this once, or the window would follow from Space to Space. A turn later, when
                // AppKit has moved it.
                DispatchQueue.main.async { window.collectionBehavior.remove(.moveToActiveSpace) }
            }
        }
    }

    // MARK: - Asked from outside

    /// A widget that was tapped (`WidgetTapURL`), or a notice (`NoticeURL`).
    func open(_ urls: [URL]) {
        for url in urls {
            if let tap = WidgetTapURL.parse(url) {
                Analytics.capture(.widgetTapped(kind: tap.kind, family: tap.family))
                show(from: .widget)
            } else if NoticeURL.isIt(url) {
                show(from: .notification)
            }
        }
    }

    /// The Dock, Raycast or the Finder, unless something more exact is known of this opening.
    func noteDockOpen(hasVisibleWindows: Bool) {
        if !hasVisibleWindows, [.other, .launch].contains(AnalyticsUsage.shared.nextDashboardTrigger) {
            AnalyticsUsage.shared.nextDashboardTrigger = .dock
        }
    }

    /// From another process: "close" and "reopen", by which `make record` sees the window made
    /// anew, without an input event and without the front; and "handoff", an open that Launch
    /// Services gave to a diagnostic run (`DiagnosticLaunchHandoff`).
    private func observeRequests() {
        // lint:allow main-queue-observer posted by another process; its post never waits on this one
        DistributedNotificationCenter.default().addObserver(
            forName: DiagnosticLaunchHandoff.requestName, object: nil, queue: .main
        ) { [weak self] note in
            let request = note.object as? String
            let activate = note.userInfo?[DiagnosticLaunchHandoff.activateKey] as? Bool ?? false
            let urls = (note.userInfo?[DiagnosticLaunchHandoff.urlsKey] as? [String] ?? []).compactMap { URL(string: $0) }
            MainActor.assumeIsolated {
                switch request {
                case "close":
                    Log.write("Placement", "closing the dashboard (external request)")
                    if let window = self?.window, window.isVisible { window.close() }
                case "reopen":
                    Log.write("Placement", "reopening the dashboard (external request)")
                    MainWindowPlacement.reopenInBackground()
                case DiagnosticLaunchHandoff.handoffRequest:
                    self?.takeHandoff(activate: activate, urls: urls)
                default:
                    break
                }
            }
        }
    }

    /// What the open would have done here.
    private func takeHandoff(activate: Bool, urls: [URL]) {
        Log.write("Handoff", "an open that reached a diagnostic run, passed on" + (activate ? "" : " (background)"))
        let taps = urls.compactMap(WidgetTapURL.parse)
        for tap in taps { Analytics.capture(.widgetTapped(kind: tap.kind, family: tap.family)) }
        if !taps.isEmpty {
            AnalyticsUsage.shared.nextDashboardTrigger = .widget
        } else if urls.contains(where: NoticeURL.isIt) {
            AnalyticsUsage.shared.nextDashboardTrigger = .notification
        } else {
            noteDockOpen(hasVisibleWindows: window?.isVisible == true)
        }
        if let window {
            if activate {
                show()
            } else if !window.isVisible {
                window.orderFront(nil)
            }
            return
        }
        // The diagnostic run has yielded to this one.
        if activate { Self.waitForWindow() }
        // Not by opening the bundle, which can reach that run again.
        MainWindowPlacement.reopenThroughOwnEvent()
    }

    // MARK: - Following it

    func follow() {
        observeRequests()
        on(NSWindow.didChangeOcclusionStateNotification) { window in
            // The one sign of a window that is shown in the background: no window becomes key
            // then. Not for the activation policy: a window that is being made is not visible
            // yet, and an app without one would go away under it.
            Self.place(window)
            if MainWindowPlacement.isDashboard(window), window.isVisible {
                MainWindowPlacement.wasOpen = true
                AnalyticsUsage.shared.dashboardShown()
            }
            AppPresenceTracker.shared.refresh()
        }
        on(NSWindow.didBecomeKeyNotification) { window in
            Self.applyActivationPolicy()
            Self.place(window)
        }
        on(NSWindow.didMoveNotification) { MainWindowPlacement.record($0) }
        on(NSWindow.didResizeNotification) { MainWindowPlacement.record($0) }
        on(NSWindow.willCloseNotification) { window in
            Self.applyActivationPolicy()
            guard MainWindowPlacement.isDashboard(window) else { return }
            MainWindowPlacement.wasOpen = false
            MainWindowPlacement.noteHidden(window)
            AnalyticsUsage.shared.endDashboard()
        }
        observers.append(NotificationCenter.default.addObserver(
            forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main
        ) { _ in
            // AppKit moves every window when a display goes, and the person did not.
            Task { @MainActor in MainWindowPlacement.noteDisplayConfigurationChanged() }
        })
        // One that AppKit restored before any of this.
        Task { @MainActor in
            for window in NSApp.windows where MainWindowPlacement.isDashboard(window) { Self.place(window) }
        }
        Self.applyActivationPolicy()
    }

    /// `act` runs a turn later, so that a window which closes is gone.
    private func on(_ name: Notification.Name, _ act: @escaping @MainActor (NSWindow) -> Void) {
        // lint:allow main-queue-observer NSWindow posts these on main
        observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { note in
            let window = note.object as? NSWindow
            Task { @MainActor in
                if let window { act(window) }
            }
        })
    }

    /// Of any window; nothing happens to one that is not the dashboard.
    private static func place(_ window: NSWindow) {
        // First: a showing begins here, and each is placed once (#586).
        MainWindowPlacement.noteVisibility(of: window, trigger: AnalyticsUsage.shared.nextDashboardTrigger)
        MainWindowPlacement.adopt(window)
        MainWindowPlacement.holdPlacement(for: window)
        MainWindowPlacement.rescueIfOffscreen(window)
    }

    /// In the Dock while a window is open or on its way, and only then.
    static func applyActivationPolicy() {
        let hasWindow = isAwaited || NSApp.windows.contains { $0.isVisible && $0.canBecomeMain && !($0 is NSPanel) }
        let policy: NSApplication.ActivationPolicy = hasWindow ? .regular : .accessory
        if NSApp.activationPolicy() != policy {
            // Becoming regular puts the app in front. Whoever asked for a window has activated it
            // before, so if it is not active this is a window that came back by itself at launch,
            // and the front belongs to what the person works in.
            let front = NSApp.isActive ? nil : NSWorkspace.shared.frontmostApplication
            NSApp.setActivationPolicy(policy)
            if policy == .regular, front != nil, let setup = SetupWindow.unanswered {
                // Nothing goes on before it is answered, so it is not left behind what else is open.
                // Without the keyboard, which somebody may be typing on.
                setup.orderFrontRegardless()
            } else if policy == .regular, let front, front.processIdentifier != ProcessInfo.processInfo.processIdentifier {
                front.activate()
                Log.write("Placement", "promoted to .regular without taking the front from "
                    + (front.localizedName ?? "the frontmost app"))
            }
        }
        AppPresenceTracker.shared.refresh()
    }

    // MARK: - Diagnostic runs

    /// Closes whatever window comes up in a run that shows none. By observing, as macOS restores
    /// one when it likes.
    static func suppress() {
        // lint:allow main-queue-observer NSWindow posts this on main
        NotificationCenter.default.addObserver(
            forName: NSWindow.didChangeOcclusionStateNotification, object: nil, queue: .main
        ) { note in
            let window = note.object as? NSWindow
            Task { @MainActor in
                if let window { suppress(window) }
            }
        }
        DispatchQueue.main.async {
            for window in NSApp.windows { suppress(window) }
        }
    }

    private static func suppress(_ window: NSWindow) {
        // A menu is there because the run opened it.
        if window.level == .popUpMenu { return }
        // The README run photographs the window and its sheets.
        if ScreenshotMode.showsWindow, MainWindowPlacement.isDashboard(window) || window.isSheet { return }
        window.close()
    }
}
