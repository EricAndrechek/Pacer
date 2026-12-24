import Foundation

/// How every surface writes a limit's current % (#318): the provider's reading as a whole number,
/// the daemon's live estimate with one decimal.
///
///     42%     a reading
///     42.6%   an estimate, built on that reading and what this computer spent since
///
/// **Why the decimal is the mark.** Readings are whole numbers, so a decimal can only have come
/// from Pacer. The number says which it is on every surface and at any size, without a hover or a
/// legend, and in plain text too (the window title, a tooltip). An estimate keeps its decimal on a
/// whole number ("43.0%"), so the rule has no exception to learn.
///
/// Not "≈": that already means a forecast ("≈52% at reset"). Not "~" either, which reads as the
/// same thing. Every digit is set alike: an estimate that crosses into a new whole number has
/// estimated its whole digits too, so a lighter decimal (tried in 0.9, and rejected) marked the
/// wrong part as the soft one. What was last read is said beside the number instead.
public enum PacerMeterFormat {
    /// `value` cut to one decimal: never rounded up, so 42.96 is 42.9 and the shown number is never
    /// a point ahead of the whole one the alerts judge. The daemon cuts it already; this only keeps
    /// a float a hair under a tenth (42.59999999) from losing it.
    public static func tenths(_ value: Double) -> Double {
        (value * 10 + 1e-6).rounded(.down) / 10
    }

    /// "42" for a reading, "42.6" for an estimate.
    public static func number(_ percent: Double, isEstimate: Bool) -> String {
        guard isEstimate else { return String(SafeInt.value(percent, rounding: .toNearestOrAwayFromZero)) }
        return String(format: "%.1f", tenths(percent))
    }

    /// "42%" for a reading, "42.6%" for an estimate.
    public static func percent(_ percent: Double, isEstimate: Bool) -> String {
        number(percent, isEstimate: isEstimate) + "%"
    }
}

/// What the daemon says of a limit between two readings (`core/docs/live-estimate.md`), as plain
/// values: `livePercentage` and the fields beside it of a window of `/v1/limits`, or of the
/// widgets' file. Nothing of it is worked out here.
public struct LiveEstimate: Equatable, Sendable {
    /// With `isEstimate`, cut to a tenth; else the reading, whole.
    public let percent: Double
    public let isEstimate: Bool
    /// Past it the reading is what holds, also where nothing new was said: the widgets' file is not
    /// written again only because an estimate stopped. Nil where the daemon gave no end.
    public let until: Date?
    /// Where the next reading will likely be, in whole points. Nil until there is a record.
    public let low: Double?
    public let high: Double?
    /// How far what was spent is in it (`liveAsOf`). Nil where the source does not say: the
    /// widgets' file, an engine from before it.
    public let asOf: Date?

    /// Nil where nothing usable was said.
    public init?(percent: Double?, isEstimate: Bool?, until: Date?, low: Double? = nil, high: Double? = nil,
                 asOf: Date? = nil) {
        guard let percent, percent.isFinite else { return nil }
        self.percent = percent
        self.isEstimate = isEstimate ?? false
        self.until = until
        self.low = low
        self.high = high
        self.asOf = asOf
    }

    /// The same estimate with its moments as far as anything drawn tells them apart, so that one
    /// that says the same number is the same value. For a window that resets at `resetsAt`.
    ///
    /// Both move with every reading and every request, by seconds, and `asOf` back and forth:
    /// `until` is an hour after the reading, `asOf` how far what was spent is in it. `until` is
    /// kept to the nearest minute, like the reading's own moment (`Date.toTheMinute`). Of `asOf`
    /// one thing is asked, whether it is at or after that reset (`LiveReadout`): it is that reset
    /// when it is, and nil when it is not, which is asked the same and answers the same.
    public func asDrawn(resetsAt: Date?) -> LiveEstimate {
        let after = resetsAt.flatMap { reset in asOf.flatMap { $0 >= reset ? reset : nil } }
        return LiveEstimate(percent: percent, isEstimate: isEstimate, until: until?.toTheMinute, low: low, high: high,
                            asOf: after) ?? self
    }

    /// Whether it is still to be shown at `now`.
    public func holds(at now: Date) -> Bool {
        guard isEstimate else { return false }
        return until.map { now < $0 } ?? true
    }
}

/// One limit's number as a surface shows it at an instant: the daemon's estimate while it holds,
/// else the reading (#318). The menu bar, its menu, the pace card, the window's title and the
/// widgets all go through this, so no two of them can disagree about which number is current.
public struct LiveReadout: Equatable, Sendable {
    /// What was last read, 0 to 100.
    public let reading: Double
    /// When, where the surface knows it. The widgets' file does not say.
    public let readAt: Date?
    /// The estimate, when the number shown is one.
    public let estimate: Double?
    /// The estimate is of the window after the reading's: that one has reset since, so the reading
    /// is of the window before and the estimate starts from nothing.
    public let restarted: Bool
    /// Where the next reading will likely be, whole: only beside an estimate, and only where the
    /// two ends differ. One step in, never on a glanceable surface.
    public let likely: ClosedRange<Double>?

    /// - Parameters:
    ///   - resetsAt: the reset of the window that was read.
    ///   - now: the moment shown.
    public init(reading: Double, readAt: Date? = nil, resetsAt: Date?, live: LiveEstimate?, now: Date) {
        self.reading = reading
        self.readAt = readAt
        guard let live, live.holds(at: now) else {
            (estimate, restarted, likely) = (nil, false, nil)
            return
        }
        // Never under the reading it is built on, but from 0 after a reset. Past the reset of the
        // window that was read, an estimate is of the new window only where it was made after
        // that reset (or is under the reading, which only the new window's can be): one made
        // before it is the old window's number, and is not shown as the new one's.
        let hasReset = resetsAt.map { $0 <= now } == true
        let isOfNewWindow: Bool
        if let asOf = live.asOf, let resetsAt { isOfNewWindow = asOf >= resetsAt } else { isOfNewWindow = false }
        let restarted = live.percent < reading || hasReset && isOfNewWindow
        guard restarted || !hasReset else {
            (estimate, self.restarted, likely) = (nil, false, nil)
            return
        }
        // At the limit nothing spent since adds anything: "100.0%" under "estimate · Anthropic
        // read 100%" was an estimate of a number that cannot move (0.9, owner's report).
        guard restarted || reading < 100 else {
            (estimate, self.restarted, likely) = (nil, false, nil)
            return
        }
        estimate = live.percent
        self.restarted = restarted
        if let low = live.low, let high = live.high, low != high {
            likely = min(low, high)...max(low, high)
        } else {
            likely = nil
        }
    }

    public var isEstimate: Bool { estimate != nil }

    /// The number shown: the estimate, else the reading.
    public var percent: Double { estimate ?? reading }

    /// "42%" for a reading, "42.6%" for an estimate.
    public var text: String { PacerMeterFormat.percent(percent, isEstimate: isEstimate) }

    /// "read 42%": what was last read.
    public var readPercentText: String { "read \(PacerMeterFormat.percent(reading, isEstimate: false))" }

    /// "read 42%" beside an estimate where there is room for only that (the menu's rows, the
    /// widgets). Nil beside a reading, which needs no echo, and beside an estimate that restarted
    /// after a reset, whose reading is of the window before and would read as this one's.
    public var readBeside: String? { isEstimate && !restarted ? readPercentText : nil }

    /// "read 42% 3m ago", always of the reading; ", reset since" where the estimate restarted
    /// after that reading's reset. `age` is the surface's own (`PacerReadAge`), so that a hover and
    /// the caption beside it never disagree.
    public func readText(age: String) -> String {
        "\(readPercentText) \(age)" + (restarted ? ", reset since" : "")
    }

    /// The caption under a card's number around the reading's age: under an estimate "estimate ·
    /// Anthropic read 42%" then the age (then ", reset since"); under a reading "read" then the
    /// age, as the number above it is that reading.
    public var captionParts: (lead: String, trail: String) {
        guard isEstimate else { return ("read", "") }
        return ("estimate · Anthropic \(readPercentText)", restarted ? ", reset since" : "")
    }

    /// "estimate · Anthropic read 42% 3m ago", "read 3m ago".
    public func caption(age: String) -> String {
        let parts = captionParts
        return "\(parts.lead) \(age)\(parts.trail)"
    }

    /// "likely 42–44%". Nil where there is no range, or it is one point.
    public var likelyText: String? {
        likely.map { range in
            let low = SafeInt.value(range.lowerBound, rounding: .toNearestOrAwayFromZero)
            let high = SafeInt.value(range.upperBound, rounding: .toNearestOrAwayFromZero)
            return "likely \(low)–\(high)%"
        }
    }

    /// The hover on the number, one step in: "read 42% 3m ago", and of an estimate "read 42% 3m
    /// ago · estimate 42.6% · likely 42–44%".
    public func help(age: String) -> String {
        guard isEstimate else { return readText(age: age) }
        return ([readText(age: age), "estimate \(text)"] + [likelyText].compactMap { $0 }).joined(separator: " · ")
    }
}
