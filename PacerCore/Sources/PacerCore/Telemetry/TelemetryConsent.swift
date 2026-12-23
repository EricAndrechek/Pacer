import Foundation
import Synchronization

/// What each Settings → Privacy toggle allows, and the one-time migration
/// from the first telemetry release's meaning of the toggles.
///
/// **The two toggles** (decided 2026-11-03):
/// - "Crash reports and performance" (`telemetry.crashes`, Sentry):
///   crashes, hangs, MetricKit, performance metrics and spans, forecast
///   accuracy, release-health sessions, and a minimal daily check-in
///   (version, macOS, Mac model, build config) so crash rates per version
///   have a denominator.
/// - "Usage data" (`telemetry.usage`, PostHog): which features are used.
///
/// **They are the engine's settings,** for every computer of the person's,
/// so `pacer telemetry off` at a terminal, or a line in their settings file,
/// turns them off here too. `AppSettingsFollower` keeps a copy of what the
/// engine said last in the store (`PacerPreferenceKeys.telemetryCrashes`,
/// `.telemetryUsage`), and every send reads the copy. **Until it has been
/// read once, nothing is sent:** somebody may have said no on another
/// computer, or at a terminal, which only the engine knows.
///
/// **Migration.** In the first release, "Share usage data" also covered
/// Sentry's performance metrics, spans, sessions and check-in. Someone who
/// turned it off refused those, so after this release they must stay off
/// even though they now live under the other toggle. `migrate` runs once per
/// install (flag `telemetryMigrated`): if the old usage toggle was explicitly
/// off it sets `telemetryPerformanceHeld`, which keeps Sentry to crashes,
/// hangs and MetricKit only. PostHog stays off because it reads the same
/// usage key. The hold lifts the first time the user changes either toggle
/// (`userChangedToggle`), because then they have seen the new pair. Nothing a
/// user refused is ever turned on by an upgrade.
public enum TelemetryConsent {

    public struct State: Sendable, Equatable {
        /// Crashes, hangs, MetricKit, problem reports (Sentry).
        public let crashes: Bool
        /// Performance metrics and spans, sessions, forecast accuracy and
        /// the minimal check-in (Sentry).
        public let performance: Bool
        /// Product usage events (PostHog).
        public let usage: Bool
    }

    /// Runs once per install. Call before the first read of `state`.
    public static func migrate(store: UserDefaults) {
        guard !store.bool(forKey: PacerPreferenceKeys.telemetryMigrated) else { return }
        if (store.object(forKey: PacerPreferenceKeys.telemetryUsageData) as? Bool) == false {
            store.set(true, forKey: PacerPreferenceKeys.telemetryPerformanceHeld)
        }
        store.set(true, forKey: PacerPreferenceKeys.telemetryMigrated)
    }

    /// The Settings toggles call this when the user flips either one: the
    /// migration hold ends once they have chosen under the new pair.
    public static func userChangedToggle(store: UserDefaults) {
        store.removeObject(forKey: PacerPreferenceKeys.telemetryPerformanceHeld)
    }

    /// The toggles as the app last wrote their copy in this process (#505), read on
    /// the main thread from the store it wrote through, right after the write.
    /// Sends run on other threads, and on macOS 15 a read there could still
    /// find a value from before a write on the main thread had returned: a
    /// toggle turned off could have let a send through.
    private static let written = Mutex<State?>(nil)

    /// Called right after either copy is written.
    public static func noteToggleWritten(store: UserDefaults) {
        let now = state(store: store)
        written.withLock { $0 = now }
    }

    /// What a send checks, erring on privacy: allowed only if the store
    /// allows it and, once the app has written the copy in this process,
    /// what it wrote does too. A switch the engine turned off stops sends at
    /// once even where the store read lags; one turned off in the store from
    /// outside (`defaults write`) is honoured at once too. One turned on there
    /// waits for the next change, and one the engine turned on for the store
    /// read to catch up.
    public static func current(store: UserDefaults) -> State {
        let stored = state(store: store)
        guard let w = written.withLock({ $0 }) else { return stored }
        return State(crashes: stored.crashes && w.crashes,
                     performance: stored.performance && w.performance,
                     usage: stored.usage && w.usage)
    }

    /// For tests: forget what was written.
    static func resetWritten() { written.withLock { $0 = nil } }

    /// Read from the store alone (toggles apply at once). Off until the
    /// engine's were read once.
    public static func state(store: UserDefaults) -> State {
        let crashes = PacerPreferences.telemetryCrashes(from: store) ?? false
        let held = store.bool(forKey: PacerPreferenceKeys.telemetryPerformanceHeld)
        return State(crashes: crashes,
                     performance: crashes && !held,
                     usage: PacerPreferences.telemetryUsage(from: store) ?? false)
    }

    /// Whether the store says that both are off: then nothing of Sentry needs to start. Not yet
    /// read is not off, as the engine may say yes a moment later.
    public static func isAllOff(store: UserDefaults) -> Bool {
        PacerPreferences.telemetryCrashes(from: store) == false
            && PacerPreferences.telemetryUsage(from: store) == false
    }

    /// What the engine said, kept as the copy that sends read. On the main thread, as Settings'
    /// own writes were: what a send finds is then this at once (`noteToggleWritten`).
    public static func follow(crashes: Bool, usage: Bool, store: UserDefaults) -> Bool {
        let was = (PacerPreferences.telemetryCrashes(from: store), PacerPreferences.telemetryUsage(from: store))
        guard was.0 != crashes || was.1 != usage else { return false }
        store.set(crashes, forKey: PacerPreferenceKeys.telemetryCrashes)
        store.set(usage, forKey: PacerPreferenceKeys.telemetryUsage)
        noteToggleWritten(store: store)
        return true
    }
}
