import AppKit
import PacerCore

/// How this run began, and whether the one before ended as it should.
@MainActor
enum AppLaunch {
    private static let runningKey = "pacer.telemetry.lifecycle.running"
    private static let launchesKey = "pacer.telemetry.lifecycle.launches"
    private static let uncleanKey = "pacer.telemetry.lifecycle.unclean"

    private static var originTask: Task<LaunchOrigin, Never>?

    /// By macOS at login, or by somebody.
    static var origin: LaunchOrigin {
        get async { await originTask?.value ?? .manual }
    }

    /// In `applicationWillFinishLaunching`, the only moment at which `currentAppleEvent` is the one
    /// that opened the app.
    static func captureOrigin() {
        let event = NSAppleEventManager.shared().currentAppleEvent
        let saysLogin = event?.eventID == AEEventID(kAEOpenApplication)
            && event?.paramDescriptor(forKeyword: AEKeyword(keyAEPropData))?.enumCodeValue
                == OSType(keyAELaunchedAsLogInItem)
        let uptime = ProcessInfo.processInfo.systemUptime
        originTask = Task {
            await LaunchOrigin.resolve(appleEventSaysLogin: saysLogin, secondsSinceBoot: uptime) {
                // Not on the main thread: a round trip to a system process that has taken seconds.
                await LoginItemController.statusOffMain() == .enabled
            }
        }
    }

    /// Counts the launch, and the run before as one that crashed or was killed if it left no mark.
    /// The daily check-in sends both.
    static func record() {
        let store = PacerPreferences.store
        Task { await origin.record(store: store) }
        if store.bool(forKey: runningKey) { store.set(store.integer(forKey: uncleanKey) + 1, forKey: uncleanKey) }
        store.set(store.integer(forKey: launchesKey) + 1, forKey: launchesKey)
        store.set(true, forKey: runningKey)
    }

    /// Since the last time that this was asked.
    static func takeCounts() -> (launches: Int, unclean: Int) {
        let store = PacerPreferences.store
        let counts = (store.integer(forKey: launchesKey), store.integer(forKey: uncleanKey))
        store.set(0, forKey: launchesKey)
        store.set(0, forKey: uncleanKey)
        return counts
    }

    static func markCleanExit() { PacerPreferences.store.set(false, forKey: runningKey) }
}
