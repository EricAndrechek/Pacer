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
              let run = names[index + 1], core(run) == "CFRunLoopRun" else { return false }
        return true
    }

    /// The same decision over Sentry's frames (outermost caller first, the
    /// running frame last). In-process frames carry addresses, not names, so
    /// names come from `symbolName`.
    ///
    /// Idle needs the whole stack to agree, not just its top: a nested run
    /// loop waiting in a mode `HangWatch` does not observe (a synchronous
    /// AppleEvent, a message-port reply) has the same idle top with Pacer's
    /// own frames, or a second `__CFRunLoopRun`, below. Those keep their real
    /// grouping (`HangFingerprint`), so exactly one `__CFRunLoopRun` and no
    /// in-app frame but the entry point.
    public static func isIdle(frames: [HangFingerprint.Frame],
                              symbolName: (UInt) -> String? = HangStackSummary.symbolName(at:)) -> Bool {
        func name(_ index: Int) -> String? {
            let frame = frames[index]
            if let function = frame.function, !function.isEmpty { return function }
            guard let address = frame.address, address > 0 else { return nil }
            // A return address is one past the call; see `HangFingerprint`.
            return symbolName(index == frames.count - 1 ? address : address - 1)
        }
        let window = machMessageRun.upperBound + 2
        let top: [String?] = frames.indices.reversed().prefix(window).map(name)
        guard isIdle(innermostFirst: top) else { return false }
        for index in frames.indices {
            if HangFingerprint.isInApp(frames[index]) {
                if !HangFingerprint.isEntryPoint(name(index)) { return false }
            }
        }
        // Run-loop frames are CoreFoundation's: only those (or unattributed
        // ones) are named for the count.
        var loops = 0
        for index in frames.indices {
            let image = HangFingerprint.imageName(frames[index].image)
            guard image == nil || image == "CoreFoundation" else { continue }
            if let n = name(index), core(n) == "CFRunLoopRun" { loops += 1 }
        }
        return loops == 1
    }

    /// Leading underscores and a compiler clone suffix are not part of the name.
    private static func core(_ name: String) -> String {
        HangFingerprint.withoutCloneSuffix(String(name.drop { $0 == "_" }))
    }
}
