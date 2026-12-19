import AppKit
import PacerCore

/// What the user's own Pacer does before anything else. A diagnostic run does none of it.
enum ProcessSetup {
    /// `~/Library/Logs/Pacer/Pacer.err.log`, which `make logs` reads: nobody sees the standard
    /// error of an app. What went before a full one is kept as `.1`.
    static func writeLogToFile() {
        let files = FileManager.default
        let folder = files.homeDirectoryForCurrentUser.appendingPathComponent("Library/Logs/Pacer", isDirectory: true)
        try? files.createDirectory(at: folder, withIntermediateDirectories: true)
        let log = folder.appendingPathComponent("Pacer.err.log")
        let size = try? log.resourceValues(forKeys: [.fileSizeKey]).fileSize
        if let size, size > 5 * 1024 * 1024 {
            let last = log.appendingPathExtension("1")
            try? files.removeItem(at: last)
            try? files.moveItem(at: log, to: last)
        }
        Log.redirect(stderr, appendingTo: log.path)
    }

    /// The kernel lets go of it when the process ends, however it ends.
    @MainActor private static var lock: InstanceLock?

    /// Returns in the one Pacer there may be. A second one brings that forward and exits: Launch
    /// Services sees to it for an ordinary open, and not for `open -n`.
    ///
    /// A lock, and not a look at what runs: a diagnostic run is a process of this bundle too.
    @MainActor
    static func beTheOnlyOne() {
        guard let url = InstanceLock.defaultURL() else {
            Log.write("Instance", "no App Group container for the instance lock; launching ungated")
            return
        }
        let attempt = InstanceLock.acquire(at: url)
        switch InstanceGate.decide(attempt) {
        case .run:
            if case .acquired(let lock) = attempt { Self.lock = lock }
        case .runUngated(let code):
            Log.write("Instance", "could not take the instance lock (errno \(code)); launching ungated")
        case .exit(let holder):
            if let holder, holder != ProcessInfo.processInfo.processIdentifier,
               let other = NSRunningApplication(processIdentifier: holder), !other.isTerminated,
               other.bundleIdentifier == Bundle.main.bundleIdentifier {
                other.activate(options: [.activateAllWindows])
            }
            let named = holder.map { "pid \($0)" } ?? "pid not recorded"
            // lint:allow stderr-write the line before exit(0); Log's queue would not flush first
            FileHandle.standardError.write(Data("[Pacer] another instance is running (\(named)); exiting this one\n".utf8))
            exit(0)
        }
    }
}
