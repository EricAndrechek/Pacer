import Foundation

/// Tells a MetricKit CPU-exception report the forecast grader plausibly
/// caused from one that is a real regression (PACER-Z, PACER-C).
///
/// The grader uses one whole core when plugged in and idle (`full`), more
/// under Speed up (`multi`), by design, so macOS files an `MXCPUException`
/// ("90 s of CPU in about 120 s") for it every so often. Those reports are
/// worth keeping as a count, not as an email: the Sentry alert rules mail on
/// `level >= warning`.
///
/// Evidence reachable in `beforeSend`: the mechanism, the event's timestamp,
/// when the arena was in which mode (`ArenaBusyModes`), and the exception value
/// ("totalCPUTime:90 sec totalSampledTime:144.765 sec"). Frames are NOT usable:
/// sentry-cocoa builds them from MetricKit's call-stack tree with only a binary
/// name, an instruction address and an image address. Function and file names
/// are added by Sentry's server-side symbolication, so an "is this frame in the
/// arena" check cannot run on the device. The CPU rate stands in for it: a
/// grader in `full` mode is one thread, so a report averaging well over one
/// core was not the grader.
///
/// **What counts is how long the arena was busy in the report's own minutes**
/// (`window`), not its mode when the report is sent. macOS hands a report over
/// some seconds after those minutes, sometimes after a relaunch, and the arena
/// leaves `full` the moment someone touches the Mac: for PACER-4K that was one
/// second before the report arrived, and it alerted as `fifth` (#670). Nor is
/// it the busiest mode of the last day: a plugged-in Mac reaches `full`
/// whenever it is left alone, so that would excuse every one-core report it
/// ever sends. Nor is any overlap enough: the arena leaves `full` a second or
/// two after someone returns, and CPU burned from that moment on would hide
/// behind those two seconds. The report is the arena's only if the arena was
/// allowed that much CPU in that time (`allowance`).
///
/// Whatever is not known (no timestamp, no record of those minutes) leaves the
/// report as it is. The cost is an email nobody needed, the safe direction.
public enum MetricKitCPUClassifier {
    public static let mechanism = "mx_cpu_exception"
    /// The one group these reports share, so a hundred of them are one issue
    /// that is not "new" or "returning" each time a stack shifts.
    public static let fingerprint = ["metrickit-cpu", "arena"]

    public enum Decision: Equatable, Sendable {
        /// Leave the event's level and grouping as they are.
        case unchanged
        /// Level `info`, grouped under `fingerprint`.
        case demoteAsArena
    }

    /// The CPU seconds used and the seconds sampled, from the exception value;
    /// nil when it does not say.
    static func seconds(exceptionValue: String?) -> (cpu: Double, sampled: Double)? {
        guard let value = exceptionValue else { return nil }
        func seconds(after label: String) -> Double? {
            guard let range = value.range(of: label) else { return nil }
            let rest = value[range.upperBound...]
            let number = rest.prefix { $0.isNumber || $0 == "." }
            return Double(number)
        }
        guard let cpu = seconds(after: "totalCPUTime:"),
              let sampled = seconds(after: "totalSampledTime:"), sampled > 0 else { return nil }
        return (cpu, sampled)
    }

    /// Which end of the report's minutes macOS stamps it with.
    public enum Stamp: Sendable {
        /// macOS 27: the start. Every CPU report seen from it arrived later
        /// than its timestamp by its sampled time and a few seconds more (once
        /// ten minutes).
        case start
        /// Before macOS 27: the delivery, rounded down to the minute. macOS
        /// 26's reports say so (one CPU report was stamped 31 s before it
        /// arrived and covered 97 s); none has come from macOS 15 yet.
        case delivery

        public static var current: Stamp {
            if #available(macOS 27, *) { return .start }
            return .delivery
        }
    }

    /// The minutes a report is about.
    static func window(timestamp: Date, sampledSeconds: Double, stamp: Stamp) -> DateInterval {
        switch stamp {
        case .start:
            DateInterval(start: timestamp, duration: sampledSeconds)
        case .delivery:
            // Rounded down, so the delivery was up to a minute later than it
            // says, and the minutes ended some seconds before that. A longer
            // wait than 15 s can only make an arena report alert; more time
            // before the minutes would count busy spells they never saw.
            DateInterval(start: timestamp.addingTimeInterval(-sampledSeconds - 15),
                         end: timestamp.addingTimeInterval(60))
        }
    }

    /// The most CPU seconds the arena could have used in a report's minutes:
    /// a core in `full`, every core in `multi` (more than its workers take), a
    /// fifth of one otherwise, with some slack (MetricKit's sampled window is
    /// approximate, and PACER-4K fits by half a second without it). 0 when it
    /// was in neither busy mode: its everyday share never excuses a report.
    static func allowance(in window: DateInterval, sampledSeconds: Double,
                          modes: ArenaBusyModes, cores: Int) -> Double {
        // The window can be wider than the minutes sampled (`Stamp.delivery`).
        let multi = min(modes.seconds(of: "multi", in: window), sampledSeconds)
        let full = min(modes.seconds(of: "full", in: window), sampledSeconds - multi)
        guard multi + full > 0 else { return 0 }
        return multi * Double(max(1, cores)) + full * 1.25 + (sampledSeconds - multi - full) * 0.25
    }

    /// - Parameters:
    ///   - mechanism: the first exception's mechanism type.
    ///   - exceptionValue: the first exception's value.
    ///   - timestamp: the event's.
    ///   - modes: when the arena was in a busy mode.
    ///   - cores: the Mac's active core count, the most `multi` can use.
    public static func decide(mechanism: String?, exceptionValue: String?, timestamp: Date?,
                              stamp: Stamp = .current, modes: ArenaBusyModes, cores: Int) -> Decision {
        guard mechanism == Self.mechanism, let timestamp,
              let (cpu, sampled) = seconds(exceptionValue: exceptionValue) else { return .unchanged }
        let window = window(timestamp: timestamp, sampledSeconds: sampled, stamp: stamp)
        let allowed = allowance(in: window, sampledSeconds: sampled, modes: modes, cores: cores)
        return allowed >= cpu ? .demoteAsArena : .unchanged
    }
}
