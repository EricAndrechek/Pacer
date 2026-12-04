import Foundation

/// The bands the allowance detector's telemetry is sent in (#227, #332). No
/// rate, cost, token count or exact percentage leaves the Mac: only these
/// words. docs/telemetry-plan.md, "Allowance detector", lists them.
///
/// **Edges.** Every inner band is closed at its outer edge and every outer
/// band is strict, so each label reads exactly: +5% is `-5..5`, +5.01% is
/// `5..10`, +35% is `20..35`, and only above 35% is `>35`.

/// A change against a baseline, in percent.
public enum AllowanceDriftBand: String, Sendable, CaseIterable {
    case below35 = "<-35"
    case minus35to20 = "-35..-20"
    case minus20to10 = "-20..-10"
    case minus10to5 = "-10..-5"
    case within5 = "-5..5"
    case plus5to10 = "5..10"
    case plus10to20 = "10..20"
    case plus20to35 = "20..35"
    case above35 = ">35"

    /// Nil for a value that is not a number.
    public init?(percent p: Double) {
        guard p.isFinite else { return nil }
        switch p {
        case ..<(-35): self = .below35
        case ..<(-20): self = .minus35to20
        case ..<(-10): self = .minus20to10
        case ..<(-5): self = .minus10to5
        case ...5: self = .within5
        case ...10: self = .plus5to10
        case ...20: self = .plus10to20
        case ...35: self = .plus20to35
        default: self = .above35
        }
    }

    /// From a ratio's fractional change (`0.12` is +12%).
    public init?(fraction f: Double) { self.init(percent: f * 100) }
}

/// A day's meter rise, in points.
public enum AllowanceVolumeBand: String, Sendable, CaseIterable {
    case oneToFour = "1-4"
    case fiveTo19 = "5-19"
    case twentyTo49 = "20-49"
    case fiftyPlus = "50+"

    /// Rise is fractional (a pair across an hour is split by time), so the
    /// edges are on the value: 4.99 points is `1-4`, 5 is `5-19`.
    public init(points: Double) {
        switch points {
        case ..<5: self = .oneToFour
        case ..<20: self = .fiveTo19
        case ..<50: self = .twentyTo49
        default: self = .fiftyPlus
        }
    }
}

/// An alarm's estimated size, by magnitude, in percent.
public enum AllowanceSizeBand: String, Sendable, CaseIterable {
    /// Below the smallest band the research named: a CUSUM on the low-noise
    /// ratio can alarm on a run this small.
    case upTo5 = "0-5"
    case fiveTo10 = "5-10"
    case tenTo20 = "10-20"
    case twentyTo35 = "20-35"
    case above35 = ">35"

    public init?(percent p: Double) {
        guard p.isFinite else { return nil }
        switch abs(p) {
        case ...5: self = .upTo5
        case ...10: self = .fiveTo10
        case ...20: self = .tenTo20
        case ...35: self = .twentyTo35
        default: self = .above35
        }
    }

    public init?(fraction f: Double) { self.init(percent: f * 100) }
}
