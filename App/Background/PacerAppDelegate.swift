import AppKit
import PacerCore
import PacerFeed
import UserNotifications

/// How Pacer starts, what reaches it from macOS, and how it ends.
///
/// The app shows what the daemon knows (docs/mac-app-design.md). It counts nothing itself: what
/// it does for that is see to it that an engine runs (`Engine`).
@MainActor
final class PacerAppDelegate: NSObject, NSApplicationDelegate {
    /// From the moment that somebody quit it.
    private(set) static var isQuitting = false

    private let dashboard = DashboardWindow()
    private let widgets = WidgetRefreshCoordinator()
    private lazy var statusItem = StatusItem(actions: .init(
        openPacer: { [dashboard] in dashboard.show(from: .menu) },
        openSettings: { [dashboard] in dashboard.show(.settings, from: .settings) }))
    /// Kept here, as macOS does not.
    private lazy var notices = NoticesInFront { [dashboard] in dashboard.show(from: .notification) }

    /// In a diagnostic run only: whatever macOS wants opened is for the user's Pacer.
    private lazy var handoff = DiagnosticLaunchHandoff.makeCoordinator()

    override init() {
        if LaunchMode.isDiagnosticRun {
            // It writes to the log of the Pacer that it runs beside.
            Log.processTag = LaunchMode.isActive(.liveRender) ? "render" : "shot"
            PacerSettings.registerDefaults()
        } else {
            ProcessSetup.writeLogToFile()
            ProcessSetup.beTheOnlyOne()
            PacerSettings.registerDefaults()
            // As early as can be, for a crash at launch.
            TelemetryController.shared.startIfAllowed()
            AnalyticsController.shared.startIfAllowed()
        }
        super.init()
    }

    // MARK: - Starting

    func applicationWillFinishLaunching(_ notification: Notification) {
        NSWindow.allowsAutomaticWindowTabbing = false
        if !LaunchMode.isDiagnosticRun {
            AppLaunch.captureOrigin()
            if AppLaunch.origin == .person { DashboardWindow.waitForWindow() }
        }
        // A tapped widget opens a `pacer://` address. Taken here, SwiftUI's scenes do not get it,
        // and it is in place for the one that started the app.
        NSAppleEventManager.shared().setEventHandler(
            self, andSelector: #selector(openURL(_:withReplyEvent:)),
            forEventClass: AEEventClass(kInternetEventClass), andEventID: AEEventID(kAEGetURL))
        if handoff != nil {
            // Not the delegate's method, which SwiftUI's own delegate stands in front of.
            NotificationCenter.default.addObserver(
                forName: NSApplication.didBecomeActiveNotification, object: nil, queue: nil
            ) { [weak self] _ in
                Task { @MainActor in self?.handoff?.handle(.activated) }
            }
        }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        Log.write("Lifecycle", "launched")
        if LaunchMode.isDiagnosticRun { return runDiagnostic() }

        UNUserNotificationCenter.current().delegate = notices
        Task { await Engine.keepCounting() }
        Engine.lookAfter()
        CoreFeed.shared.start()
        WidgetExtensionRelauncher.bounceIfBundleReplaced()
        widgets.start()

        MainWindowPlacement.noteLaunch()
        // Else the window that sets Pacer up comes first, and opens the other.
        if !SetupWindow.isAtLaunch { MainWindowPlacement.openIfWantedAtLaunch() }
        dashboard.follow()
        statusItem.follow()
        HotkeyManager.shared.register { [dashboard] in dashboard.toggle() }

        AppPresenceTracker.shared.start()
        MainThreadStallWatchdog.shared.start()
        ClickLatencyProbe.shared.start()
        CrashReportForwardingService.shared.start()
        EngineSwitches.shared.bring()
        CheckInSender.shared.start()
        AppLaunch.record()
        AnalyticsUsage.shared.appLaunched(AppLaunch.origin)
        // Not on this thread: it asks another process, which has taken seconds (PACER-N).
        Task.detached(priority: .utility) { LoginItemController.reconcileAtLaunch() }
        // The app can have been moved, or be another one now.
        Task.detached(priority: .utility) { MacSetup.follow() }
        // And what was not read in yet goes on.
        MacSetup.intake.start()
    }

    private func runDiagnostic() {
        NSApp.setActivationPolicy(DiagnosticLaunchHandoff.launchPolicy)
        // macOS refuses it later.
        if ScreenshotMode.showsWindow { NSApp.activate() }
        DashboardWindow.suppress()
        CoreFeed.shared.start()
        Task {
            var isWhole = true
            if LaunchMode.isActive(.tooltipSelfTest) {
                await MenuBarTooltipSelfTest.run()
            } else if LaunchMode.isActive(.liveRender) {
                await LiveRenderMode.run()
            } else {
                isWhole = await ReadmePictures.run(statusItem)
            }
            // An open that came meanwhile has to get where it belongs.
            await handoff?.finishBeforeExit()
            exit(isWhole ? 0 : 1)
        }
    }

    // MARK: - What reaches it

    @objc private func openURL(_ event: NSAppleEventDescriptor, withReplyEvent reply: NSAppleEventDescriptor) {
        guard let address = event.paramDescriptor(forKeyword: AEKeyword(keyDirectObject))?.stringValue,
              let url = URL(string: address) else { return }
        if let handoff { handoff.handle(.open([url])) } else { dashboard.open([url]) }
    }

    /// The Dock, Raycast, the Finder, or Pacer itself (`DashboardWindow.show`).
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        if let handoff {
            handoff.handle(.reopen)
            return false
        }
        dashboard.noteDockOpen(hasVisibleWindows: hasVisibleWindows)
        if SetupWindow.isAtLaunch, !hasVisibleWindows {
            dashboard.show()
            return false
        }
        return true
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

    // MARK: - Ending

    /// Ends the app and what it runs itself. The engine that macOS runs goes on counting.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        Log.write("Lifecycle", "terminating")
        Self.isQuitting = true
        FeedbackWindow.shared.flushDraft()
        CoreFeed.shared.stop()
        Task {
            await Engine.agent.endChild()
            AnalyticsUsage.shared.appQuit()
            await TelemetryController.shared.prepareForTermination()
            await AnalyticsController.shared.prepareForTermination()
            AppLaunch.markCleanExit()
            Log.write("Lifecycle", "replying to terminate")
            _ = await Task.detached { Log.flush() }.value
            NSApp.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }
}
