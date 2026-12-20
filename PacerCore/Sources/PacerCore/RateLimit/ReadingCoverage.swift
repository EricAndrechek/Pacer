import Foundation

/// When a window's readings show it continuously, and when they do not (#421).
///
/// Nothing is read while the Mac sleeps, while a login has lapsed or while an account is not
/// used; the server's meter keeps counting all the while. The next reading then lands the whole
/// climb at once: one weekly window went from 0% to 23% across fourteen hours. A line drawn
/// between the two would say that it climbed evenly, which nobody saw.
public enum ReadingCoverage {
    /// Readings further apart than this leave a gap. An account that is not in use is read every
    /// five to ten minutes, so the gaps are few.
    public static let maxGap: TimeInterval = 30 * 60

    public static func isGap(from earlier: Date, to later: Date) -> Bool {
        later.timeIntervalSince(earlier) > maxGap
    }

    /// Whether a line drawn from one reading to the next could say something that was not so. Within
    /// its window a limit only rises: where it stands (nearly) as high after a gap as before it,
    /// nothing happened in between that a line would get wrong. So a week that only sessions tell of
    /// is a line, and not a dash for each session. The daemon's `afterGap` in the widgets' file goes
    /// by the same rule.
    public static func hidesChange(
        from earlier: (at: Date, percent: Double), to later: (at: Date, percent: Double)
    ) -> Bool {
        isGap(from: earlier.at, to: later.at) && abs(later.percent - earlier.percent) >= 2
    }
}
