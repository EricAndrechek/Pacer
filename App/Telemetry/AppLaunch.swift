import AppKit
import PacerCore

/// How this run began, and whether the one before ended as it should.
@MainActor
enum AppLaunch {
    private static let runningKey = "pacer.telemetry.lifecycle.running"
    private static let launchesKey = "pacer.telemetry.lifecycle.launches"
    private static let uncleanKey = "pacer.telemetry.lifecycle.unclean"

    /// Who opened it. `.other` in a diagnostic run, which nobody opens to see a window.
    private(set) static var origin = LaunchOrigin.other

    /// In `applicationWillFinishLaunching`: as early as can be, as whoever opened it may end soon. The
    /// address of a widget or a notice comes later, and asks for the window itself
    /// (`DashboardWindow.open`).
    static func captureOrigin() {
        let opener = opener()
        origin = .of(
            opener: opener,
            isForWindow: LaunchOrigin.takeComesBackToFront()
                || CommandLine.arguments.contains(LaunchOrigin.windowArgument))
        Log.write("Lifecycle", "opened by \(opener ?? "no app"): \(origin.rawValue)")
    }

    /// The bundle identifier of the app that asked macOS to open this one. Nil if it was none, or has
    /// ended.
    ///
    /// Only the old Process Manager tells it. It is marked as deprecated, so Swift does not see it; and
    /// it is looked up here, so that Pacer starts without it on a macOS that no longer has it.
    private static func opener() -> String? {
        typealias CopyInformation = @convention(c) (
            UnsafePointer<ProcessSerialNumber>, UInt32) -> Unmanaged<CFDictionary>?
        typealias GetPID = @convention(c) (
            UnsafePointer<ProcessSerialNumber>, UnsafeMutablePointer<pid_t>) -> OSStatus
        let everywhere = UnsafeMutableRawPointer(bitPattern: -2)  // RTLD_DEFAULT
        guard let copyInformation = dlsym(everywhere, "ProcessInformationCopyDictionary"),
              let getPID = dlsym(everywhere, "GetProcessPID") else { return nil }
        var this = ProcessSerialNumber(highLongOfPSN: 0, lowLongOfPSN: UInt32(kCurrentProcess))
        let all = UInt32.max  // kProcessDictionaryIncludeAllInformationMask
        let information = unsafeBitCast(copyInformation, to: CopyInformation.self)(&this, all)
        guard let number = (information?.takeRetainedValue() as? [String: Any])?["ParentPSN"] as? NSNumber
        else { return nil }
        let bits = number.uint64Value
        var parent = ProcessSerialNumber(
            highLongOfPSN: UInt32(bits >> 32), lowLongOfPSN: UInt32(truncatingIfNeeded: bits))
        var pid: pid_t = 0
        guard unsafeBitCast(getPID, to: GetPID.self)(&parent, &pid) == noErr else { return nil }
        return NSRunningApplication(processIdentifier: pid)?.bundleIdentifier
    }

    /// Counts the launch, and the run before as one that crashed or was killed if it left no mark.
    /// The daily check-in sends both.
    static func record() {
        let store = PacerPreferences.store
        origin.record(store: store)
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
