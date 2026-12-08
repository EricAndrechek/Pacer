import CoreGraphics
import Foundation
import Synchronization

/// Whether every display is asleep. Written by `MainThreadStallWatchdog`
/// (which owns the detection: the sleep/wake notifications plus a seed from
/// the main display) and read from `HangWatch`'s queue, so it is a lock, not
/// main-actor state.
public enum DisplaySleepState {
    private static let asleep = Mutex(false)
    public static var isAsleep: Bool { asleep.withLock { $0 } }
    public static func set(asleep value: Bool) { asleep.withLock { $0 = value } }

    /// Whether every online display is asleep right now, asked of
    /// CoreGraphics directly and safe off the main thread. The flag above only
    /// flips back to awake when the wake notification reaches the main queue,
    /// and a main thread already stuck when someone wakes the screen can't
    /// receive it, so the flag would hold back exactly the hang they are
    /// watching. No online display (lid closed, no external screen) counts as
    /// asleep. A display list CoreGraphics can't give counts as awake: the
    /// dashboard holds its refreshes on this answer (#407), and an unclear
    /// answer must never be the one that leaves a visible window stale.
    public static func allDisplaysAsleepNow() -> Bool {
        var count: UInt32 = 0
        guard CGGetOnlineDisplayList(0, nil, &count) == .success else { return false }
        guard count > 0 else { return true }
        var ids = [CGDirectDisplayID](repeating: 0, count: Int(count))
        guard CGGetOnlineDisplayList(count, &ids, &count) == .success else { return false }
        return ids.prefix(Int(count)).allSatisfy { CGDisplayIsAsleep($0) != 0 }
    }
}

/// Which hangs are worth an "App Hanging" event.
///
/// Every hang event seen in production landed while the displays were asleep.
/// macOS slows the whole process then (stalls run 5-10x as often) and nobody is
/// looking, yet those events spent the per-Mac daily hang cap and sent alert
/// emails. They are counted instead, drained into the daily check-in.
public enum HangReportPolicy {
    /// Counter for hangs not sent because every display was asleep.
    public static let asleepCounter = "main_thread.hang_displays_asleep"

    public static func shouldSend(displaysAsleep: Bool) -> Bool { !displaysAsleep }

    /// Whether the displays are asleep for this decision: the watchdog's flag,
    /// confirmed live when it says asleep (see
    /// `DisplaySleepState.allDisplaysAsleepNow`). Only the asleep case pays
    /// for the query, and it is the one a missed wake would get wrong.
    public static func displaysAsleepNow() -> Bool {
        DisplaySleepState.isAsleep && DisplaySleepState.allDisplaysAsleepNow()
    }

    /// Decide and, when the hang is not sent, count it. True: send it.
    public static func admit(displaysAsleep: Bool = displaysAsleepNow()) -> Bool {
        if shouldSend(displaysAsleep: displaysAsleep) { return true }
        TelemetryCounters.add(asleepCounter)
        return false
    }
}

/// The Mac's state at the time of a hang, so a report can tell "Pacer is slow"
/// from "the Mac is saturated". Pure: the caller reads the machine (all of it
/// safe off the main thread) and passes it in.
public enum HangMacState {
    /// Sentry tags are strings. `mac.*` is `MachineLoad.attributes` (banded,
    /// already approved for telemetry), `hang.displays` is asleep/awake, and
    /// `hang.verdict` is present only when a span was measured.
    public static func tags(load: MachineLoad, pressure: MemoryPressure.Level,
                            displaysAsleep: Bool, verdict: WorkVerdict? = nil,
                            thermal: ProcessInfo.ThermalState = ProcessInfo.processInfo.thermalState,
                            lowPower: Bool = ProcessInfo.processInfo.isLowPowerModeEnabled) -> [String: String] {
        var tags: [String: String] = [:]
        for (key, value) in load.attributes(pressure: pressure, thermal: thermal, lowPower: lowPower) {
            switch value {
            case .string(let s): tags["mac.\(key)"] = s
            case .int(let i): tags["mac.\(key)"] = String(i)
            case .double(let d): tags["mac.\(key)"] = String(d)
            case .bool(let b): tags["mac.\(key)"] = b ? "true" : "false"
            }
        }
        tags["hang.displays"] = displaysAsleep ? "asleep" : "awake"
        if let verdict { tags["hang.verdict"] = verdict.rawValue }
        return tags
    }

    /// Whether macOS had napped Pacer, and what of it anyone could see (#598):
    /// `nap` is yes/partly/no/unknown, `visible` is dashboard/menubar/none, or
    /// unknown with no reading. Fixed words, so they can be tags and metric
    /// attributes. `prefix` is `hang.` for the event's tags and empty for the
    /// end-of-hang metric.
    public static func scheduling(_ tally: HangSchedulingTally, prefix: String = "") -> [String: String] {
        ["\(prefix)nap": tally.napAttribute, "\(prefix)visible": tally.visible?.rawValue ?? "unknown"]
    }

    /// ` · load 2_4 · pressure warning · verdict starved · displays awake`
    public static func logSuffix(load: MachineLoad, pressure: MemoryPressure.Level,
                                 displaysAsleep: Bool, verdict: WorkVerdict? = nil) -> String {
        var parts = ["load \(MachineLoad.loadBand(load.loadPerCore))", "pressure \(pressure.name)"]
        if let verdict { parts.append("verdict \(verdict.rawValue)") }
        parts.append("displays \(displaysAsleep ? "asleep" : "awake")")
        return " · " + parts.joined(separator: " · ")
    }
}
