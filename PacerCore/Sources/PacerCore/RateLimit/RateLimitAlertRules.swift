import Foundation

/// What the 50/75/90% rate-limit threshold alerts judge (#318), from
/// Settings → Notifications → "Alert from".
public enum RateLimitAlertSource: String, Sendable, CaseIterable {
    /// Anthropic's readings only: the default.
    case readings
    /// Readings, and the live meter's estimate between them. Warns up to one
    /// poll earlier; an estimate can cross a line and step back at the next
    /// reading (5% of busy readings on the one-login replay), so each such
    /// banner says it is an estimate.
    case readingsAndEstimates

    public static func current(from store: UserDefaults = PacerPreferences.store) -> Self {
        store.string(forKey: PacerPreferenceKeys.alertSource).flatMap(Self.init(rawValue:)) ?? .readings
    }
}

/// The decisions behind the rate-limit banners, pure so both paths (readings
/// and estimates) share them and tests can hold them to "nothing alerts
/// twice" and "only readings announce a reset".
public enum RateLimitAlertRules {

    /// The dedup keys for one threshold of one window's cycle: the one
    /// written now first, then the one written before it existed.
    ///
    /// The cycle is the reset instant to the minute. The server re-serializes
    /// `resets_at` with every response and it jitters in the milliseconds
    /// (AGENTS.md rule 9), so the old key, the instant to the second, could
    /// name one cycle two ways. Readings alone rarely met that: a threshold
    /// is crossed once a cycle. With estimates on, the estimate and the next
    /// reading each cross it, from two readings' `resets_at`, and must find
    /// one key. The old form is still checked, so a threshold notified
    /// before this shipped is not notified again in the same cycle.
    public static func thresholdKeys(windowKey: String, threshold: Int, resetsAt: Date?) -> [String] {
        let base = "notif.\(windowKey).\(threshold)."
        guard let resetsAt else { return [base + "noreset"] }
        let minute = Date(timeIntervalSince1970: (resetsAt.timeIntervalSince1970 / 60).rounded() * 60)
        let stable = base + "cycle-" + stamp(minute)
        let legacy = base + stamp(resetsAt)
        return stable == legacy ? [stable] : [stable, legacy]
    }

    /// The thresholds to post now, each with the key to mark: the ones
    /// crossed upward since `previous` that no key of theirs has notified.
    public static func toPost(windowKey: String, previous: Double?, current: Double, thresholds: [Int],
                              resetsAt: Date?, notified: (String) -> Bool) -> [(threshold: Int, key: String)] {
        RateLimitThresholdPolicy.crossedThresholds(previous: previous, current: current, thresholds: thresholds)
            .compactMap { t in
                let keys = thresholdKeys(windowKey: windowKey, threshold: t, resetsAt: resetsAt)
                return keys.contains(where: notified) ? nil : (t, keys[0])
            }
    }

    /// Previous at or above this, and…
    public static let resetPreviousHigh: Double = 50
    /// …current at or below this, with the reset instant moved on: a window
    /// rolled over. Judged on readings only; no estimate is ever passed here.
    public static let resetCurrentLow: Double = 10

    /// Whether two consecutive **readings** say the window reset.
    public static func isReset(previousPct: Double?, currentPct: Double,
                               previousResetsAt: Date?, resetsAt: Date?) -> Bool {
        guard let previousPct, previousPct >= resetPreviousHigh, currentPct <= resetCurrentLow,
              let resetsAt, let previousResetsAt, resetsAt > previousResetsAt else { return false }
        return true
    }

    /// A reading that landed after a gap in coverage (#422): where the window
    /// stood at the last reading, and when. The climb in between happened
    /// while Pacer was not reading, so the banner says that rather than
    /// announcing a crossing as if it had just happened.
    public struct CatchUp: Equatable, Sendable {
        public let previousPercent: Double
        public let previousAt: Date
        public let at: Date

        /// Nil when the two readings were close enough to be one watched
        /// stretch (`ReadingCoverage.isGap`).
        public init?(previousPercent: Double, previousAt: Date, at: Date) {
            guard ReadingCoverage.isGap(from: previousAt, to: at) else { return nil }
            self.previousPercent = previousPercent
            self.previousAt = previousAt
            self.at = at
        }

        /// "40%, 2 days ago", the age counted to the new reading.
        var earlier: String {
            "\(Int(previousPercent.rounded()))%, \(Self.age(at.timeIntervalSince(previousAt)))"
        }

        /// "45 min ago", "5 hr ago", "3 days ago". The unit is chosen from
        /// the rounded number, so a count never reaches the next unit's
        /// threshold: 59.5 minutes is "1 hr ago", not "60 min ago", and 47.5
        /// hours "2 days ago", not "48 hr ago". Never less than a minute.
        static func age(_ seconds: TimeInterval) -> String {
            let minutes = max(1, Int((seconds / 60).rounded()))
            if minutes < 60 { return "\(minutes) min ago" }
            let hours = Int((seconds / 3600).rounded())
            if hours < 48 { return "\(hours) hr ago" }
            return "\(Int((seconds / 86400).rounded())) days ago"
        }
    }

    /// The banner's sentence: "5-hour usage hit 75% (threshold 75%)." or,
    /// from an estimate, "5-hour usage is estimated at 75% (threshold 75%)."
    /// After a gap in coverage, a catch-up instead: "7-day usage reached 99%
    /// while Pacer wasn't reading (40%, 2 days ago)." An estimate is never
    /// a catch-up: it is made from live readings.
    public static func thresholdBody(label: String, percent: Double, threshold: Int, estimated: Bool,
                                     catchUp: CatchUp? = nil) -> String {
        let pct = Int(percent.rounded(.down))
        if estimated { return "\(label) usage is estimated at \(pct)% (threshold \(threshold)%)." }
        if let catchUp {
            return "\(label) usage reached \(Int(percent.rounded()))% while Pacer wasn't reading (\(catchUp.earlier))."
        }
        return "\(label) usage hit \(Int(percent.rounded()))% (threshold \(threshold)%)."
    }

    nonisolated(unsafe) private static let iso = ISO8601DateFormatter()
    private static func stamp(_ date: Date) -> String { iso.string(from: date) }
}
