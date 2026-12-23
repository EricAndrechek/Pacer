import AppKit
import Foundation
import PacerCore

/// The app-side state a few usage events need: how long the dashboard has
/// been open, which tab is showing and since when, what opened the window,
/// the app's version at the last launch (for `update_installed`), and the
/// settings watcher. Everything here runs on a user action, a window change
/// or a defaults write, never on a timer, a scan cycle or a frame.
///
/// All of it is a no-op while `Analytics` has no sink (tests, diagnostic
/// modes, builds without a PostHog token), and the sink checks the toggle.
@MainActor
final class AnalyticsUsage {

    static let shared = AnalyticsUsage()

    private let launchedAt = Date()
    private var dashboardOpenedAt: Date?
    private var tab: (name: String, since: Date)?
    /// What the next dashboard open is attributed to; reset after use.
    var nextDashboardTrigger: AnalyticsEvent.DashboardTrigger = .launch
    private var settingsSnapshot: [String: String] = [:]
    private var settingsRead: CoalescedRead<([String: String], Bool)>?
    /// Whether Usage data was on when `settingsSnapshot` was taken.
    private var settingsUsage = false
    private var settingsObserver: NSObjectProtocol?

    static let lastVersionKey = "pacer.analytics.lastVersion"

    // MARK: - Launch and quit

    /// Once per launch, after `AnalyticsController` started.
    func appLaunched(_ launch: LaunchOrigin) {
        guard AnalyticsController.shared.isRunning else { return }
        let store = PacerPreferences.store
        let version = AnalyticsController.appVersion
        let previous = store.string(forKey: Self.lastVersionKey)
        store.set(version, forKey: Self.lastVersionKey)
        let updated = previous != nil && previous != version
        if updated, let previous {
            Analytics.capture(.updateInstalled(from: previous, to: version))
        }
        let origin: AnalyticsEvent.LaunchOrigin = updated ? .afterUpdate
            : (launch == .login ? .loginItem : .manual)
        Analytics.capture(.appLaunched(origin: origin, set: Self.personProperties()))
        startSettingsWatch()
    }

    func appQuit() {
        endDashboard()
        Analytics.capture(.appQuit(uptimeSeconds: Date().timeIntervalSince(launchedAt)))
    }

    /// The Mac model, read once: `hw.model` never changes while running.
    nonisolated private static let macModel: (id: String, name: String) = {
        let id = MacModelName.identifier
        return (id, MacModelName.name(for: id))
    }()

    /// Person properties that are cheap to read at any time (`$set`): a few
    /// defaults reads and constants, so the sink recomputes them for every
    /// event (`AnalyticsProfile.stamped`). The daily check-in adds accounts,
    /// install age and widgets, saved through `AnalyticsProfile`.
    nonisolated static func personProperties() -> Analytics.Properties {
        let store = PacerPreferences.store
        let os = ProcessInfo.processInfo.operatingSystemVersion
        // What sends see (`current`), so the `toggles.*` it reports cannot
        // lag a toggle just written on macOS 15 (#505).
        let consent = TelemetryConsent.current(store: store)
        let menuBar = MenuBarLabelSettings.Values.atLaunch(copy: PacerPreferences.privateStore, before: store)
        let chips = menuBar.chips
        return [
            "version": .string(AnalyticsController.appVersion),
            "build.config": .string(TelemetryController.buildConfig),
            "macos": .string("\(os.majorVersion).\(os.minorVersion)"),
            "env.model": .string(macModel.id),
            "env.model_name": .string(macModel.name),
            "menu_bar.shown": .bool(!chips.split(separator: ",").isEmpty),
            "menu_bar.chips": .string(AnalyticsSettings.chipsSummary(chips)),
            "menu_bar.icon_style": .string(AnalyticsSettings.sendable(
                menuBar.iconStyle, policy: .fixed(AnalyticsSettings.iconStyles)) ?? "default"),
            "menu_bar.icon_driver": .string(AnalyticsSettings.sendable(
                menuBar.iconDriver, policy: .window) ?? "five_hour"),
            "toggles.crash_reports": .bool(consent.crashes),
            "toggles.performance": .bool(consent.performance),
            "toggles.usage_data": .bool(consent.usage),
        ]
    }

    // MARK: - Dashboard and tabs

    /// The dashboard window became visible. Idempotent while it stays open.
    func dashboardShown() {
        guard dashboardOpenedAt == nil else { return }
        dashboardOpenedAt = Date()
        Analytics.capture(.dashboardOpened(trigger: nextDashboardTrigger))
        nextDashboardTrigger = .other
    }

    /// Closed, or hidden by the hotkey.
    func endDashboard() {
        endTab()
        guard let opened = dashboardOpenedAt else { return }
        dashboardOpenedAt = nil
        Analytics.capture(.dashboardClosed(openSeconds: Date().timeIntervalSince(opened)))
    }

    /// The tab now showing. Sends the previous one with its dwell time.
    func tabShown(_ name: String) {
        if tab?.name == name { return }
        endTab()
        tab = (name, Date())
    }

    private func endTab() {
        guard let tab else { return }
        self.tab = nil
        Analytics.capture(.tabViewed(tab: tab.name, dwellSeconds: Date().timeIntervalSince(tab.since)))
    }

    // MARK: - Settings and card controls

    /// One observer for every setting and card control (`AnalyticsSettings`
    /// lists the keys and which values may be sent). Defaults changes are
    /// rare and the diff reads ~40 keys, so this costs nothing measurable.
    ///
    /// The notification fires on every write to the store, the send budget's
    /// included, so the keys are read off the main thread (`CoalescedRead`,
    /// #505) and only the diff runs here.
    private func startSettingsWatch() {
        guard settingsObserver == nil else { return }
        let store = PacerPreferences.store
        settingsSnapshot = AnalyticsSettings.snapshot(store, menuBar: Self.menuBar())
        settingsUsage = TelemetryController.analyticsAllowed
        // UserDefaults is documented thread-safe; it just isn't marked Sendable.
        nonisolated(unsafe) let readStore = store
        // The toggle is read with the keys, so a diff knows whether Usage
        // data was on at both ends of it.
        let read = CoalescedRead(read: { (AnalyticsSettings.snapshot(readStore, menuBar: Self.menuBar()), TelemetryController.analyticsAllowed) },
                                 apply: { [weak self] read in self?.settingsDidChange(read.0, usage: read.1) })
        settingsRead = read
        // No queue, and a hop (#456): defaults post this on the writer's
        // thread, and the poller and the telemetry budget write off main;
        // `queue: .main` made each such write wait until main ran this.
        settingsObserver = NotificationCenter.default.addObserver(
            forName: UserDefaults.didChangeNotification, object: store, queue: nil
        ) { _ in
            Task { @MainActor in
                MainThreadTrail.mark("defaults change")
                read.request()
            }
        }
    }

    /// The menu bar's look as the label has it: a copy of the engine's, or until there is one, what
    /// this Mac had before.
    nonisolated private static func menuBar() -> MenuBarLabelSettings.Values {
        MenuBarLabelSettings.Values.atLaunch(copy: PacerPreferences.privateStore, before: PacerPreferences.store)
    }

    /// The menu bar's setting changed in the engine: its copy is in a store that nobody watches.
    func menuBarMayHaveChanged() {
        settingsRead?.request()
    }

    private func settingsDidChange(_ now: [String: String], usage: Bool) {
        defer { settingsUsage = usage }
        guard now != settingsSnapshot else { return }
        let events = AnalyticsSettings.changesToSend(from: settingsSnapshot, to: now,
                                                     usageWasOn: settingsUsage, usageIsOn: usage)
        settingsSnapshot = now
        for event in events { Analytics.capture(event) }
    }
}
