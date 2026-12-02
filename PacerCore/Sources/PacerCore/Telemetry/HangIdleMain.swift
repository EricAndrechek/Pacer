import Foundation

/// Whether a hang's main thread was idle: parked in the run loop's wait for
/// its next message, so the stall was the process not being scheduled (memory
/// pressure, displays asleep), not work on the main thread (#507).
///
/// Every set of system frames above that wait groups as its own Sentry issue,
/// and the same idle stack kept making new ones. An idle stack gets one fixed
/// fingerprint and the tag `hang.main=idle`; anything else is `busy` and keeps
/// its grouping. Doubt is `busy`: an unrecognised stack must never be folded
/// into the idle issue, and a short or empty one cannot be shown idle.
///
/// The idle stack, innermost first: `mach_msg2_trap`, `mach_msg2_internal`,
/// `mach_msg_overwrite`, `mach_msg`, `__CFRunLoopServiceMachPort`,
/// `__CFRunLoopRun`. The mach_msg run may be shorter or longer across macOS
/// releases, so any run of 1...6 `mach_msg*` frames counts.
public enum HangIdleMain {
    public static let fingerprint = ["app-hang-idle-main-thread"]
    public static let tagKey = "hang.main"
    public static let idleTag = "idle"
    public static let busyTag = "busy"

    static let machMessageRun = 1...6

    /// - Parameter innermostFirst: function names from the innermost frame
    ///   outwards; `nil` for a frame that could not be named.
    public static func isIdle(innermostFirst names: [String?]) -> Bool {
        var index = 0
        var machFrames = 0
        while index < names.count, let name = names[index], core(name).hasPrefix("mach_msg") {
            machFrames += 1
            index += 1
        }
        guard machMessageRun.contains(machFrames), index + 1 < names.count,
              let service = names[index], core(service) == "CFRunLoopServiceMachPort",
              let run = names[index + 1], core(run).hasPrefix("CFRunLoopRun") else { return false }
        return true
    }

    /// The same decision over Sentry's frames (outermost caller first, the
    /// running frame last). In-process frames carry addresses, not names, so
    /// only the innermost few are resolved through `symbolName`.
    public static func isIdle(frames: [HangFingerprint.Frame],
                              symbolName: (UInt) -> String? = HangStackSummary.symbolName(at:)) -> Bool {
        let window = machMessageRun.upperBound + 2
        let names: [String?] = frames.reversed().prefix(window).enumerated().map { offset, frame in
            if let function = frame.function, !function.isEmpty { return function }
            guard let address = frame.address, address > 0 else { return nil }
            // A return address is one past the call; see `HangFingerprint`.
            return symbolName(offset == 0 ? address : address - 1)
        }
        return isIdle(innermostFirst: names)
    }

    /// Leading underscores and a compiler clone suffix are not part of the name.
    private static func core(_ name: String) -> String {
        HangFingerprint.withoutCloneSuffix(String(name.drop { $0 == "_" }))
    }
}
