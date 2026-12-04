import Foundation

/// A two-sided CUSUM change detector over one daily series (#227, phase 2):
/// the port of `cusum_replay` in `research/allowance/scripts/analyze.py`,
/// which `AllowanceCusumTests` holds it to on the script's own output.
///
/// **Baseline.** The mean of the first `baselineDays` values, and again after
/// every alarm. The value that completes a baseline is not scored, and the
/// alarm day itself starts the next one, exactly as the script does.
///
/// **Scoring.** `z = (y − baseline) ÷ σ`, clipped to ±`zClip`, then
/// `up = max(0, up + z − k)` and `down = max(0, down − z − k)`. An alarm is
/// either sum past `h`. The clip is the one addition to the script: the
/// single-meter series has heavy tails (FINDINGS, Q3), and one wild day must
/// not be able to raise an alarm alone. The script's replay never scored a
/// |z| above 3 on the fixture, so the clip does not change its days there.
///
/// **Size.** While a side's sum is above zero it is in a run; the run's mean
/// deviation from the baseline is the change's estimated size, sent banded
/// with an alarm and never as a number.
///
/// Pure and `Codable`: the detector keeps one per series in private defaults
/// (`AllowanceStateStore`), never in the store.
public struct AllowanceCusum: Codable, Sendable, Equatable {

    /// Slack, in σ: the drift a day must show before it counts.
    public static let k = 0.5
    /// Each day's z is clipped to this.
    public static let zClip = 3.0
    /// Days averaged into a baseline: the script's `n_base`.
    public static let baselineDays = 7
    /// About one false alarm per 250 active days at the noise the research
    /// measured (FINDINGS, Q3): the two-meter ratio, and a single meter
    /// against its fit, whose tails are heavier.
    public static let ratioThreshold = 8.0
    public static let meterThreshold = 16.0

    /// Values gathered toward the next baseline.
    public private(set) var learning: [Double] = []
    /// Nil until `baselineDays` values have arrived.
    public private(set) var baseline: Double?
    public private(set) var up = 0.0
    public private(set) var down = 0.0
    /// The current runs: summed deviation and days, per side.
    private var upSum = 0.0, upDays = 0
    private var downSum = 0.0, downDays = 0

    public init() {}

    /// Which way the series moved.
    public enum Direction: String, Sendable, Equatable { case up, down }

    public struct Alarm: Sendable, Equatable {
        public let direction: Direction
        /// The run's mean change from the baseline, as a fraction
        /// (`exp(mean deviation) − 1`): +0.18 is 18% higher.
        public let size: Double
        /// The baseline the run moved away from, in the series' own units.
        public let baseline: Double
    }

    public enum Step: Sendable, Equatable {
        /// Still gathering a baseline (`n` of `baselineDays`).
        case learning(Int)
        /// This value completed the baseline; it is not scored.
        case baselineSet
        case scored(z: Double)
        case alarm(Alarm)
        /// A value that is not a number: ignored.
        case ignored
    }

    /// Take one day's value. `startNextBaselineWithAlarmDay` is the script's
    /// behaviour (the alarm day opens the next baseline); the single-meter
    /// series passes false and holds its relearning elsewhere
    /// (`AllowanceDetector.SeriesState`).
    public mutating func observe(_ y: Double, sigma: Double, threshold h: Double,
                                 startNextBaselineWithAlarmDay: Bool = true) -> Step {
        guard y.isFinite, sigma.isFinite, sigma > 0 else { return .ignored }
        guard let base = baseline else {
            learning.append(y)
            guard learning.count >= Self.baselineDays else { return .learning(learning.count) }
            baseline = learning.reduce(0, +) / Double(learning.count)
            learning = []
            return .baselineSet
        }
        let z = min(max((y - base) / sigma, -Self.zClip), Self.zClip)
        up = max(0, up + z - Self.k)
        down = max(0, down - z - Self.k)
        if up > 0 { upSum += y - base; upDays += 1 } else { upSum = 0; upDays = 0 }
        if down > 0 { downSum += y - base; downDays += 1 } else { downSum = 0; downDays = 0 }
        guard up > h || down > h else { return .scored(z: z) }

        // `up` first when both cross, as the script's `"+" if sp > h`.
        let rising = up > h
        let (sum, days) = rising ? (upSum, upDays) : (downSum, downDays)
        let alarm = Alarm(direction: rising ? .up : .down,
                          size: days > 0 ? exp(sum / Double(days)) - 1 : 0,
                          baseline: base)
        self = AllowanceCusum()
        if startNextBaselineWithAlarmDay { learning = [y] }
        return .alarm(alarm)
    }

    /// Start over: the next values build a new baseline.
    public mutating func relearn() { self = AllowanceCusum() }

    /// "learning 3/7" or "+1.20/−0.00 of 8": for the log line.
    public func summary(threshold h: Double) -> String {
        guard baseline != nil else { return "learning \(learning.count)/\(Self.baselineDays)" }
        return String(format: "+%.2f/-%.2f of %.0f", up, down, h)
    }
}
