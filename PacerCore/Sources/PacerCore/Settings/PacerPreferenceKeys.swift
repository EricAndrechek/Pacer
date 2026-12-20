import Foundation

/// The names of this Mac's own preferences: how Pacer looks here, what it may send, and whether
/// it goes on without its app. What is counted and alerted is set in the daemon (`/v1/settings`).
///
/// In the App Group's `UserDefaults`, which the widgets read too.
public enum PacerPreferenceKeys {
    /// "Keep counting in the background" (`BackgroundAgent`).
    public static let keepCounting           = "pacer.engine.keepCounting"
    /// A `SetupState`.
    public static let setup                  = "pacer.setup"
    public static let menuBarIconStyle       = "pacer.menuBarIconStyle"
    /// Which window's use colours the icon: a `MenuBarWindowItem.key`. See
    /// `MenuBarWindows.resolveDriver`.
    public static let menuBarIconDriver      = "pacer.menuBarIconDriver"
    /// Up to three window keys, outer to inner, with commas: the rings of the icon. See
    /// `MenuBarWindows.resolveRingWindows`.
    public static let menuBarRingWindows     = "pacer.menuBarRingWindows"
    /// The ordered list of what the menu bar shows, with commas: the ids of `MenuBarChip`, and
    /// scoped-window tokens `scoped_pct:<identity>`. An empty string hides the item.
    public static let menuBarChips           = "pacer.menuBarChips"
    /// The days that Projects and Models show.
    public static let timeRange              = "pacer.view.timeRange"
    public static let projectsSort           = "pacer.view.projectsSort"
    /// Opt-out: send crash reports, app hangs, macOS diagnostics, problem
    /// reports and performance data to Pacer's Sentry project. On by default (decided 2026-10-21);
    /// a missing value means on. Read live by every send hook, so turning it
    /// off stops sending immediately. See docs/telemetry-plan.md.
    public static let telemetryCrashReports = "pacer.telemetry.crashReports"
    /// "YYYY-MM-DD" the day this install first ran (or, for installs that
    /// predate the key, the earliest evidence in the store). Reported by the
    /// daily check-in as `install.first_seen` and `install.age_days`.
    public static let installFirstSeen = "pacer.install.firstSeen"
    /// Opt-out: send product usage events to Pacer's PostHog project (which
    /// features are used; docs/telemetry-plan.md, "PostHog"). On by default; a
    /// missing value means on. Until 2026-11 this key also covered Sentry's
    /// performance data; see `TelemetryConsent` for the migration.
    public static let telemetryUsageData = "pacer.telemetry.usageData"
    /// When the appcast was last requested (Sparkle's own date is already "now" when the delegate
    /// runs), and the local day (`YYYY-MM-DD`) that it last sent `X-Pacer-First-Today`
    /// (`FeedRequestHeaders`).
    public static let appcastLastCheck = "pacer.appcast.lastCheck"
    public static let appcastLastFirstToday = "pacer.appcast.lastFirstToday"
    /// Set once the two-toggle migration has run (`TelemetryConsent.migrate`).
    public static let telemetryMigrated = "pacer.telemetry.migratedTwoToggles"
    /// Set by the migration when the old usage toggle was off: Sentry then
    /// sends crashes, hangs and MetricKit only, until the user changes a
    /// Privacy toggle (`TelemetryConsent`).
    public static let telemetryPerformanceHeld = "pacer.telemetry.performanceHeld"
}

/// Convenience accessor for the App Group-suite UserDefaults. Falls
/// back to `.standard` if the suite can't open (test contexts that
/// aren't running with the App Group entitlement).
public enum PacerPreferences {
    /// True when this process is a test runner.
    ///
    /// Tests write real, persistent defaults, and nothing restores them.
    ///
    /// The installed app is sandboxed, so its `UserDefaults(suiteName:)`
    /// resolves inside the App Group *container* and it was never affected.
    /// A test process is not sandboxed, so the same suite name resolves to the
    /// **user-domain** plist — and so does any Pacer binary run straight from
    /// a shell, which is what the screenshot renderer and `dev-render-live.sh`
    /// are. That is how this was caught: the README's dashboard came back with
    /// an empty pace card, having scoped itself to an account called `orgA`
    /// that a test had left behind hours earlier.
    ///
    /// Suites that need the shared store *within* a test process still get
    /// consistent reads and writes, because this is one private suite for the
    /// whole process rather than per call.
    /// Detection is deliberately belt-and-braces, because getting it wrong in
    /// the "not a test" direction silently re-arms the bug.
    ///
    /// `PACER_ISOLATED_DEFAULTS` is the reliable half — `make test` and
    /// `make verify` set it. The rest catch a bare `swift test`, where none of
    /// the obvious signals exist: the process is
    /// `swiftpm-testing-helper`, no `XCTest*` environment variables are set,
    /// and `NSClassFromString("XCTestCase")` is nil because Swift Testing does
    /// not link XCTest. What is always present is the `.xctest` bundle among
    /// the arguments. The XCTest signals are kept for `xcodebuild test`.
    public static let isTestProcess: Bool = {
        let info = ProcessInfo.processInfo
        let env = info.environment
        if env["PACER_ISOLATED_DEFAULTS"] == "1" { return true }
        if env["XCTestConfigurationFilePath"] != nil || env["XCTestBundlePath"] != nil {
            return true
        }
        if info.processName == "swiftpm-testing-helper" { return true }
        if info.arguments.contains(where: { $0.contains(".xctest") }) { return true }
        return NSClassFromString("XCTestCase") != nil
    }()

    nonisolated(unsafe) public static let store: UserDefaults = {
        if isTestProcess {
            // Per-process, so a parallel run cannot clobber another's writes.
            //
            // A named domain, not an absolute path. #336 briefly used a path
            // under the temp directory to keep the plist out of
            // ~/Library/Preferences; on CI's loaded runners a read right after
            // a write then came back stale (a removed key still read, a write
            // not yet visible, one reconcile taking 50 s), and the scope-mirror
            // tests failed on main. The leftover plists are swept by
            // `make test` instead (Makefile), which is where they piled up.
            let suite = "pacer.testprocess.\(ProcessInfo.processInfo.processIdentifier)"
            return UserDefaults(suiteName: suite) ?? .standard
        }
        return UserDefaults(suiteName: AppGroup.identifier) ?? .standard
    }()

    /// The app's own defaults, for state nothing else reads and nothing
    /// should watch: unlike `store`, no view's `@AppStorage` and no
    /// `didChangeNotification` observer is on it, so a write here redraws
    /// nothing. The telemetry send budget's app-only counts live here (#505):
    /// written every ten seconds or so while sending, on the App Group store
    /// they re-ran every `@AppStorage` view (the menu bar label among them)
    /// all night. Not for anything another process reads: the CLI's own
    /// defaults are a different domain. In a test process, a private
    /// per-process suite of its own, as `store` is.
    nonisolated(unsafe) public static let privateStore: UserDefaults = {
        if isTestProcess {
            let suite = "pacer.testprocess.\(ProcessInfo.processInfo.processIdentifier).private"
            return UserDefaults(suiteName: suite) ?? .standard
        }
        return .standard
    }()

    /// Both telemetry toggles default to on: an absent value is "on", so a
    /// reset or a fresh install never silently turns them off or on wrongly.
    public static func telemetryCrashReportsEnabled(from store: UserDefaults = store) -> Bool {
        (store.object(forKey: PacerPreferenceKeys.telemetryCrashReports) as? Bool) ?? true
    }

    public static func telemetryUsageDataEnabled(from store: UserDefaults = store) -> Bool {
        (store.object(forKey: PacerPreferenceKeys.telemetryUsageData) as? Bool) ?? true
    }

    /// Whether the engine goes on while the app is closed. Only once somebody has said so, with
    /// "Set Up" or in Settings: macOS tells them of a login item that nobody has asked for yet.
    /// Until then it runs as long as the app does.
    public static func keepCounting(from store: UserDefaults = store) -> Bool {
        store.bool(forKey: PacerPreferenceKeys.keepCounting)
    }
}
