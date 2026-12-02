import Foundation

/// The last few things that started work on the main thread, so a
/// `[MainThread] stalled` line can say what ran in it (#428).
///
/// The stall watchdog sees how long the main thread was busy and how much of
/// that was its own CPU, never why. The asleep stalls after #428's first pass
/// were attributed by whichever log line came just before each one, and the
/// line before was mostly a widget reload that happens every 15 s whatever
/// else runs: a neighbour, not a cause. A time profile then put most of that
/// main-thread time in the menu-bar status item re-laying itself out after
/// its label redrew, which no log line names.
///
/// So the entry points that start main-thread work Pacer owns mark it here,
/// and the watchdog lists the marks that fall inside each stall it reports.
///
/// **Cheap enough for a hot path.** A mark writes a `StaticString` and a
/// timestamp into a fixed ring: no allocation, no lock (main actor only), no
/// log line. Only reporting a stall, which already writes a line, builds a
/// string. Nothing here is sent anywhere: the tags go into the local log.
@MainActor
public enum MainThreadTrail {

    /// How many marks are kept. A stall's window rarely holds more than a
    /// handful of distinct causes; older marks are overwritten.
    static let capacity = 16

    private static var tags = [StaticString](repeating: "", count: capacity)
    private static var times = [TimeInterval](repeating: -.infinity, count: capacity)
    private static var next = 0

    /// Note that `tag`'s work starts now. `time` is seconds on the stall
    /// watchdog's clock (system uptime); tests pass their own.
    ///
    /// The same tag twice in a row moves the newest mark's time rather than
    /// taking a slot: one status-item layout asks for its size many times,
    /// and those marks alone would push every other cause out of the ring.
    public static func mark(_ tag: StaticString,
                            at time: TimeInterval = ProcessInfo.processInfo.systemUptime) {
        let newest = (next + capacity - 1) % capacity
        if same(tags[newest], tag) {
            times[newest] = time
            return
        }
        tags[next] = tag
        times[next] = time
        next = (next + 1) % capacity
    }

    /// The same literal: compared by its address and length, so a hot path
    /// never builds a `String` to ask.
    private static func same(_ a: StaticString, _ b: StaticString) -> Bool {
        guard a.hasPointerRepresentation, b.hasPointerRepresentation else { return false }
        return a.utf8CodeUnitCount == b.utf8CodeUnitCount && a.utf8Start == b.utf8Start
    }

    /// The distinct tags marked from `start` to `end`, oldest first: what ran
    /// in a stall that began at `start` and was reported at `end`.
    public static func tags(from start: TimeInterval, to end: TimeInterval) -> [String] {
        var out: [String] = []
        for offset in 0..<capacity {
            let i = (next + offset) % capacity
            guard times[i] >= start, times[i] <= end else { continue }
            let tag = tags[i].description
            if !out.contains(tag) { out.append(tag) }
        }
        return out
    }

    /// For tests: forget every mark.
    static func reset() {
        for i in 0..<capacity {
            tags[i] = ""
            times[i] = -.infinity
        }
        next = 0
    }
}
