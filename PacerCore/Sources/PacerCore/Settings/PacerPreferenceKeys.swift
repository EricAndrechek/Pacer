import Foundation

/// The names of this Mac's own preferences: what a window looks like now, the app's own
/// bookkeeping, and whether the engine goes on without its app.
///
/// **Every setting of the person's is the engine's** (`/v1/settings`, `core/docs/settings.md`):
/// what is counted and alerted, what the menu bar shows and what Pacer may send. Those can be kept
/// in somebody's dotfiles and go with them to the next computer. What stays here is of this Mac
/// alone and of the app: a tab's range and sort, where a window was, when the feed was asked, and
/// "Keep counting in the background", which decides whether macOS starts the engine at all (a login
/// item, as "Open at Login" is), so the engine cannot be the one that keeps it.
///
/// In the App Group's `UserDefaults`, which the widgets read too, unless it says otherwise.
public enum PacerPreferenceKeys {
    /// "Keep counting in the background" (`BackgroundAgent`).
    public static let keepCounting           = "pacer.engine.keepCounting"
    /// A `SetupState`.
    public static let setup                  = "pacer.setup"
    /// What an app before the engine kept the menu bar's settings had them in, as the Menu bar card
    /// wrote them: read once, to carry them to the engine (`menubar`), and drawn until then.
    public static let menuBarIconStyle       = "pacer.menuBarIconStyle"
    /// Which window's use coloured the icon: a `MenuBarWindowItem.key`.
    public static let menuBarIconDriver      = "pacer.menuBarIconDriver"
    /// Up to three window keys, outer to inner, with commas: the rings of the icon.
    public static let menuBarRingWindows     = "pacer.menuBarRingWindows"
    /// The ordered list of what the menu bar showed, with commas: the ids of `MenuBarChip`, and
    /// scoped-window tokens `scoped_pct:<identity>`. An empty string hid the item.
    public static let menuBarChips           = "pacer.menuBarChips"
    /// In `PacerPreferences.privateStore`: a copy of what the engine's `menubar` comes to
    /// (`MenuBarLabelSettings.Values`), so that the label draws it at the next launch before the
    /// engine answers.
    public static let menuBarCopy            = "pacer.menuBar.fromEngine"
    /// In `PacerPreferences.privateStore`: set once what this Mac had of the menu bar, and of the two
    /// switches of Privacy, was carried to the engine, or the engine had its own. The keys above
    /// are not read after that; the two toggles' are looked at once at each start
    /// (`telemetryCarriedFrom`).
    public static let carriedMenuBar         = "pacer.engine.carriedMenuBar"
    public static let carriedTelemetry       = "pacer.engine.carriedTelemetry"
    /// In `PacerPreferences.privateStore`: the switches of Privacy that were turned off here and
    /// that the engine has not stored yet, by their names, with when each was turned. Until it has,
    /// they stay off here, also across a quit, whatever an engine says, unless it has a later word.
    public static let telemetryOffUnsent     = "pacer.engine.telemetryOffUnsent"
    /// In `PacerPreferences.privateStore`: the two toggles of an app before the engine kept them, as
    /// they were when the last of their noes was carried, by the switches' names. One that says no
    /// again after somebody started that app once more is carried again.
    public static let telemetryCarriedFrom   = "pacer.engine.telemetryCarriedFrom"
    /// A copy of the engine's `telemetry.crashes` and `telemetry.usage` as the app read them last,
    /// which every send checks (`TelemetryConsent`). Missing until they were read once: until then
    /// nothing is sent.
    public static let telemetryCrashes       = "pacer.telemetry.crashes"
    public static let telemetryUsage         = "pacer.telemetry.usage"
    /// The days that Projects and Models show.
    public static let timeRange              = "pacer.view.timeRange"
    public static let projectsSort           = "pacer.view.projectsSort"
    /// "Crash reports and performance" as an app before the engine kept it had it: on where
    /// missing. Carried to the engine once (`telemetry.crashes`); see `telemetryCrashes`.
    public static let telemetryCrashReports = "pacer.telemetry.crashReports"
    /// "YYYY-MM-DD" the day this install first ran (or, for installs that
    /// predate the key, the earliest evidence in the store). Reported by the
    /// daily check-in as `install.first_seen` and `install.age_days`.
    public static let installFirstSeen = "pacer.install.firstSeen"
    /// "Usage data" as an app before the engine kept it had it: on where missing. Carried to the
    /// engine once (`telemetry.usage`). Until 2026-11 this key also covered Sentry's performance
    /// data; see `TelemetryConsent` for the migration.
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

    /// The two switches as the engine said them last: nil until the app has read them once, and
    /// nothing is sent until then.
    public static func telemetryCrashes(from store: UserDefaults = store) -> Bool? {
        store.object(forKey: PacerPreferenceKeys.telemetryCrashes) as? Bool
    }

    public static func telemetryUsage(from store: UserDefaults = store) -> Bool? {
        store.object(forKey: PacerPreferenceKeys.telemetryUsage) as? Bool
    }

    /// As an app before the engine kept them had them, to carry them there. Nil where nobody turned
    /// one: that is not carried, as what nobody said is never written as said (on holds there, as
    /// decided, and would go to the person's other computers as a "yes" nobody gave).
    public static func telemetryBefore(from store: UserDefaults = store) -> (crashes: Bool?, usage: Bool?) {
        (store.object(forKey: PacerPreferenceKeys.telemetryCrashReports) as? Bool,
         store.object(forKey: PacerPreferenceKeys.telemetryUsageData) as? Bool)
    }

    /// Whether the engine goes on while the app is closed. Only once somebody has said so, with
    /// "Set Up" or in Settings: macOS tells them of a login item that nobody has asked for yet.
    /// Until then it runs as long as the app does.
    public static func keepCounting(from store: UserDefaults = store) -> Bool {
        store.bool(forKey: PacerPreferenceKeys.keepCounting)
    }
}
