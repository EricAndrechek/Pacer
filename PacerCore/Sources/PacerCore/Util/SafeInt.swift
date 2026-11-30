import Foundation

/// `Int(Double)` traps on NaN, infinity and anything outside `Int`'s range
/// (PACER-32: macOS 27 delivered a mouse event with a non-finite
/// `locationInWindow`, and the click probe's `Int(p.x)` crashed the app). Use
/// these wherever the Double comes from the system or from data rather than
/// from our own arithmetic on small `Int`s.
extension Int {
    /// `nil` for NaN, ±infinity and values that do not fit in `Int` after
    /// rounding. `rule` is explicit: the default truncates, like `Int(_:)`.
    public init?(safe value: Double, rounding rule: FloatingPointRoundingRule = .towardZero) {
        //MUT
        let r = value.rounded(rule)
        // `Double(Int.max)` is 2^63, which is itself out of range, hence `<`.
        guard r >= -9_223_372_036_854_775_808.0, r < 9_223_372_036_854_775_808.0 else { return nil }
        self = Int(r)
    }
}

public enum SafeInt {
    /// `Int(safe:)` with a caller-chosen fallback for a value that cannot be one.
    public static func value(_ d: Double, rounding rule: FloatingPointRoundingRule = .towardZero,
                             orElse fallback: Int = 0) -> Int {
        Int(safe: d, rounding: rule) ?? fallback
    }

    /// Log text: the integer, or `nan` / `inf` / `-inf` (`out of range` for a
    /// finite value that does not fit).
    public static func text(_ d: Double, rounding rule: FloatingPointRoundingRule = .towardZero) -> String {
        if d.isNaN { return "nan" }
        if d.isInfinite { return d < 0 ? "-inf" : "inf" }
        return Int(safe: d, rounding: rule).map(String.init) ?? "out of range"
    }
}
