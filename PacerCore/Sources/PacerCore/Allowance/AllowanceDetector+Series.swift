import Foundation

/// The CUSUMs behind the allowance detector, one per account and series,
/// and the day's log lines.
extension AllowanceDetector {

    /// One series' detector. Kept between days in private defaults
    /// (`AllowanceStateStore`), never in the store.
    public struct SeriesState: Codable, Sendable, Equatable {
        public var cusum = AllowanceCusum()
        /// Set by a single-meter alarm to the day it fell on. That series is
        /// measured against a fit from 14 days earlier, which keeps the old
        /// allowance for up to four weeks after a change; a baseline learned
        /// in that time would sit on the old level and, once the fits caught
        /// up, raise a second alarm the other way. So the next baseline
        /// waits for a reference fit whose span starts on or after this day.
        /// Ratios need no fit and relearn at once, as the research's replay.
        public var holdUntil: String?

        public init() {}
    }

    /// Everything the detector keeps between days.
    public struct State: Codable, Sendable, Equatable {
        /// Bumped when what is stored changes meaning: an older state is
        /// dropped, and every series learns again.
        public static let currentVersion = 1
        public var version = State.currentVersion
        /// The last local day measured.
        public var lastDay: String?
        /// `"<account>|meter|<window>"`, `"<account>|ratio|<pair>"`.
        public var series: [String: SeriesState] = [:]

        public init() {}
    }

    /// What an alarm is put down to: a change in the allowance, or a model
    /// the reference fit does not cover carrying a real share of the day
    /// (priced at the pooled rate, which can be wrong for it).
    public enum Cause: String, Sendable, CaseIterable {
        case step
        case newModel = "new_model"
    }

    public struct Alarm: Sendable, Equatable {
        public let accountId: String
        public let day: String
        /// The telemetry name of the window (a meter alarm) or the pair (a
        /// ratio alarm); the other is nil.
        public let window: String?
        public let pair: String?
        public let direction: AllowanceCusum.Direction
        public let size: Double
        public let cause: Cause

        /// A series that rose means each point now buys less.
        public var perPoint: AllowancePerPoint { direction == .up ? .less : .more }
    }

    /// One account's day after its CUSUMs saw it.
    public struct DayOutcome: Sendable {
        public let account: AccountDay
        public let alarms: [Alarm]
        /// One `[Allowance]` line per window, pair, reset and alarm, plus
        /// the cost rate. No dollars.
        public let lines: [String]
    }

    static func meterKey(_ account: String, _ window: String) -> String { "\(account)|meter|\(window)" }
    static func ratioKey(_ account: String, _ pair: String) -> String { "\(account)|ratio|\(pair)" }

    /// Feed one account's day to its series, in a fixed order (windows as
    /// read, then pairs), and say what happened.
    public static func advance(_ state: inout State, _ d: AccountDay) -> DayOutcome {
        var alarms: [Alarm] = []
        var lines: [String] = []
        let who = "\(d.day) \(d.accountId.suffix(4))"
        let resetWindows = Set(d.resets.map(\.window))
        // A ratio alarm's cause: the weekly meter's mix that day.
        let weekShare = d.meters.first { $0.window == RateLimitWindowKind.sevenDay.rawValue }?.uncoveredShare ?? 0

        for m in d.meters {
            let key = meterKey(d.accountId, m.window)
            var s = state.series[key] ?? SeriesState()
            let head = "\(who) \(m.window):"
            if let skip = m.skip {
                lines.append("\(head) skipped, \(skip.text)")
                continue
            }
            let measured = String(format: "%.1f pts vs %.1f predicted by the fit of %@, drift %+.1f%% (%@) · top %@ · %@",
                                  m.rise, m.predicted, m.reference?.fittedDay ?? "?",
                                  100 * (m.drift ?? 0), AllowanceDriftBand(fraction: m.drift ?? 0)?.rawValue ?? "?",
                                  m.topModel ?? "none", m.mix.rawValue)
            if resetWindows.contains(m.window) {
                lines.append("\(head) \(measured) · early reset today, not scored")
                continue
            }
            if let hold = s.holdUntil {
                guard let ref = m.reference, ref.spanStartDay >= hold else {
                    lines.append("\(head) \(measured) · relearning waits for a fit made after the alarm of \(hold)")
                    continue
                }
                s.holdUntil = nil
            }
            let step = s.cusum.observe(m.y, sigma: m.sigma, threshold: AllowanceCusum.meterThreshold,
                                       startNextBaselineWithAlarmDay: false)
            if case .alarm(let a) = step {
                s.holdUntil = d.day
                let alarm = Alarm(accountId: d.accountId, day: d.day, window: m.name, pair: nil,
                                  direction: a.direction, size: a.size,
                                  cause: m.mix == .newModel ? .newModel : .step)
                alarms.append(alarm)
                lines.append("\(head) \(measured) · ALARM \(describe(alarm))")
            } else {
                lines.append("\(head) \(measured) · cusum \(s.cusum.summary(threshold: AllowanceCusum.meterThreshold))")
            }
            state.series[key] = s
        }

        for r in d.ratios {
            let key = ratioKey(d.accountId, r.pair)
            var s = state.series[key] ?? SeriesState()
            let head = "\(who) \(r.name):"
            if let skip = r.skip {
                lines.append("\(head) skipped, \(skip.text)")
                continue
            }
            let drift = r.drift.map {
                String(format: "drift %+.1f%% (%@) vs %.3f", 100 * $0,
                       AllowanceDriftBand(fraction: $0)?.rawValue ?? "?", r.referenceRatio ?? 0)
            } ?? "no two-week reference"
            let measured = String(format: "ratio %.3f over %.1f/%.1f pts, %@",
                                  r.ratio, r.numerator, r.denominator, drift)
            if !resetWindows.isDisjoint(with: r.windows) {
                lines.append("\(head) \(measured) · early reset today, not scored")
                continue
            }
            let step = s.cusum.observe(r.y, sigma: r.sigma, threshold: AllowanceCusum.ratioThreshold)
            if case .alarm(let a) = step {
                let alarm = Alarm(accountId: d.accountId, day: d.day, window: nil, pair: r.name,
                                  direction: a.direction, size: a.size,
                                  cause: weekShare >= newModelShare ? .newModel : .step)
                alarms.append(alarm)
                lines.append("\(head) \(measured) · ALARM \(describe(alarm))")
            } else {
                lines.append("\(head) \(measured) · cusum \(s.cusum.summary(threshold: AllowanceCusum.ratioThreshold))")
            }
            state.series[key] = s
        }

        let clock = DateFormatter.allowanceClock
        for e in d.resets {
            lines.append(String(format: "%@ %@: early reset %.0f%% → %.0f%% at %@, within one cycle",
                                who, e.window, e.from, e.to, clock.string(from: e.at)))
        }
        if let c = d.costRate {
            let drift = c.drift.map {
                String(format: "%+.1f%% (%@)", 100 * $0, AllowanceDriftBand(fraction: $0)?.rawValue ?? "?")
            } ?? "no use in the 14 days before"
            lines.append("\(who) cost rate: \(drift) $/Mtok against the 14 days before · top \(c.topModel ?? "none")")
        }
        return DayOutcome(account: d, alarms: alarms, lines: lines)
    }

    static func describe(_ a: Alarm) -> String {
        String(format: "each point buys %@, about %+.0f%% (%@), cause %@",
               a.perPoint.rawValue, 100 * a.size,
               AllowanceSizeBand(fraction: a.size)?.rawValue ?? "?", a.cause.rawValue)
    }
}

/// Which way an alarm moved what a point buys.
public enum AllowancePerPoint: String, Sendable, CaseIterable {
    case more, less
}

extension DateFormatter {
    /// `HH:mm`, local. Built once: log lines only.
    nonisolated(unsafe) static let allowanceClock: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "HH:mm"
        return f
    }()
}
