import Foundation

/// Which of Pacer's non-normal launch modes, if any, this process is in.
///
/// **Why one place**: each diagnostic mode is a second process of the same
/// bundle that must not behave like the user's app (no stderr redirect, no
/// single-instance gate, no alerts, and now no telemetry). The app delegate
/// used to list the modes by hand at four sites, and a mode missing from one
/// list silently fell through to a normal startup. Every mode's `isActive`
/// reads from here, and anything that must happen only for the real app asks
/// `LaunchMode.isNormalLaunch`.
///
/// Modes overlap on purpose: the live render and the tooltip self-test also
/// set `PACER_SCREENSHOT_MODE`, because they reuse the screenshot path.
public enum LaunchMode: String, CaseIterable, Sendable {
    case screenshot       // PACER_SCREENSHOT_MODE=1 (make screenshots)
    case liveRender       // PACER_RENDER_LIVE=<scopes> (make render-live)
    case tooltipSelfTest  // PACER_TOOLTIP_SELFTEST=1
    case coldStartProbe   // PACER_COLD_START_PROBE=1
    case archiveBackfill  // PACER_ARCHIVE_BACKFILL=1
    case archiveRoundTrip // PACER_ARCHIVE_ROUNDTRIP=1
    case accountAssign    // PACER_ACCOUNT_ASSIGN=<spec>

    /// The variable that selects the mode.
    public var environmentKey: String {
        switch self {
        case .screenshot: "PACER_SCREENSHOT_MODE"
        case .liveRender: "PACER_RENDER_LIVE"
        case .tooltipSelfTest: "PACER_TOOLTIP_SELFTEST"
        case .coldStartProbe: "PACER_COLD_START_PROBE"
        case .archiveBackfill: "PACER_ARCHIVE_BACKFILL"
        case .archiveRoundTrip: "PACER_ARCHIVE_ROUNDTRIP"
        case .accountAssign: "PACER_ACCOUNT_ASSIGN"
        }
    }

    /// A flag mode is on at `1`; the others carry a value (scopes, a spec)
    /// and are on when it is not empty.
    private var takesValue: Bool { self == .liveRender || self == .accountAssign }

    public static func active(in environment: [String: String]) -> Set<LaunchMode> {
        Set(allCases.filter { mode in
            let value = environment[mode.environmentKey] ?? ""
            return mode.takesValue ? !value.isEmpty : value == "1"
        })
    }

    /// The modes of this process. Read once: the environment does not change.
    public static let current: Set<LaunchMode> = active(in: ProcessInfo.processInfo.environment)

    public static func isActive(_ mode: LaunchMode) -> Bool { current.contains(mode) }

    /// The user's own app: no diagnostic mode and not a test process.
    public static var isNormalLaunch: Bool {
        current.isEmpty && !PacerPreferences.isTestProcess
    }

    /// A diagnostic run: skips the normal single-instance gate (its own side
    /// of it is `DiagnosticInstanceGate`), and hands any open that reaches it
    /// on to the user's Pacer (`LaunchHandoff`).
    public static var isDiagnosticRun: Bool { !current.isEmpty }

    /// The mode works beside the user's running Pacer. The archive modes and
    /// account assignment do not: `make verify-archive` and `make
    /// assign-accounts` quit Pacer first (the archive's lock, the store's
    /// writes) and reopen it afterwards, so they hold the instance lock while
    /// they run (`DiagnosticInstanceGate`), and an open that reaches one waits
    /// for it to finish.
    public var runsBesideTheApp: Bool {
        switch self {
        case .screenshot, .liveRender, .tooltipSelfTest, .coldStartProbe: true
        case .archiveBackfill, .archiveRoundTrip, .accountAssign: false
        }
    }

    /// Every mode of `modes` runs beside the app.
    public static func runBesideTheApp(_ modes: Set<LaunchMode>) -> Bool {
        modes.allSatisfy(\.runsBesideTheApp)
    }

    // MARK: - The environment of a Pacer a diagnostic run starts

    /// Pacer's environment namespace. Every mode's trigger and every setting
    /// a mode reads (`PACER_SCREENSHOT_*`, `PACER_RENDER_*`,
    /// `PACER_COLD_START_*`, `PACER_TOOLTIP_SELFTEST_DIR`, the archive and
    /// account variables, `PACER_ISOLATED_DEFAULTS`, the screenshot clock's
    /// `PACER_FIXED_NOW`) is in it, and only Pacer's own tooling sets any of
    /// it: a Pacer opened from the Dock has none of it.
    public static let environmentNamespace = "PACER_"

    /// A variable a diagnostic run may carry that the user's Pacer must not:
    /// Pacer's namespace, what `bin/dev-screenshots.sh` sets beside it to pin
    /// the clock (`DYLD_INSERT_LIBRARIES` with `bin/fixed-clock.c`, and `TZ`),
    /// and the frozen transcript tree the cold-start probe is pointed at
    /// (`CLAUDE_CONFIG_DIR`, `ColdStartProbe`): a Pacer started with that one
    /// would read only the frozen copy and record nothing new. A Pacer opened
    /// from the Dock has none of these. `LaunchModeEnvironmentTests` checks
    /// every Pacer variable the sources read and every variable the scripts
    /// set before starting a run; `bin/dev-render-live.sh` applies the same
    /// rule to its own reopen.
    public static func isLaunchModeVariable(_ key: String) -> Bool {
        key.hasPrefix(environmentNamespace) || key.hasPrefix("DYLD_")
            || key == "TZ" || key == "CLAUDE_CONFIG_DIR"
    }

    /// The environment for a real Pacer that a diagnostic run starts (#570):
    /// this one without any launch-mode variable, everything else kept.
    ///
    /// **Why**: Launch Services gives an app it launches the *caller's*
    /// environment. A render that started the user's Pacer through
    /// `NSWorkspace` passed it `PACER_SCREENSHOT_MODE` and `PACER_RENDER_LIVE`,
    /// so the "real" Pacer started as another render: no window, no instance
    /// lock, nothing logged (owner's on-machine check, 2026-12-05).
    /// `NSWorkspace.OpenConfiguration.environment` cannot fix that: it is
    /// merged over the caller's, so a variable can be changed there but never
    /// removed. The caller's environment is what has to be clean, which is why
    /// `DiagnosticLaunchHandoff` runs `/usr/bin/open` with this one
    /// (`bin/check-launch-environment.sh` shows both).
    public static func environmentForRealLaunch(from environment: [String: String]) -> [String: String] {
        environment.filter { !isLaunchModeVariable($0.key) }
    }
}
