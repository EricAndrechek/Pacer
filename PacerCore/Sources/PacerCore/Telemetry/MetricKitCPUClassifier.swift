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
/// **The mode is the busiest one during the report's own minutes** (`window`),
/// not the one when it is sent. macOS hands a report over some seconds after
/// those minutes, sometimes after a relaunch, and the arena leaves `full` the
/// moment someone touches the Mac: for PACER-4K that was one second before the
/// report arrived, and it alerted as `fifth` (#670). Nor is it the busiest mode
/// of the last day: a plugged-in Mac reaches `full` whenever it is left alone,
/// so that would excuse every one-core report it ever sends.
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
        /// Before macOS 27: the delivery, rounded down to the minute (the
        /// disk-write reports from macOS 26 all say so; no CPU report has come
        /// from one yet).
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
            // A minute either side: the rounding, and the wait before delivery.
            DateInterval(start: timestamp.addingTimeInterval(-sampledSeconds - 60),
                         end: timestamp.addingTimeInterval(60))
        }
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
        let average = cpu / sampled
        // Slack over the exact limit: MetricKit's sampled window is approximate.
        switch modes.busiest(in: window(timestamp: timestamp, sampledSeconds: sampled, stamp: stamp)) {
        case "full": return average <= 1.25 ? .demoteAsArena : .unchanged
        case "multi": return average <= Double(max(1, cores)) ? .demoteAsArena : .unchanged
        default: return .unchanged
        }
    }
}
