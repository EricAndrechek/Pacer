import Foundation

/// The pure parts of the daily check-in's fields, apart from the app target so
/// they can be tested (docs/telemetry-plan.md, "Check-in core").
public enum CheckInFields {

    /// The distinct plan tiers on this Mac, sorted and joined with `+`, the
    /// `default_claude_` prefix dropped: `max_20x`, `max_5x+max_20x`. `none`
    /// when there are no accounts. Input is the already-sanitized tier.
    public static func plans(tiers: [String]) -> String {
        let prefix = "default_claude_"
        let names = Set(tiers.map { $0.hasPrefix(prefix) ? String($0.dropFirst(prefix.count)) : $0 })
        return names.isEmpty ? "none" : names.sorted().joined(separator: "+")
    }

    /// How many project collections this Mac has, exactly, never below 0: the
    /// daily check-in's `collections.count`. Exact, like `accounts.count`: a
    /// count of collections identifies no one, and the opt-in toggle allows
    /// useful numbers (owner, 2026-12-11). The name is from when it was banded.
    public static func collectionsBand(_ count: Int) -> Int { max(0, count) }

    /// Whether the 5-hour window exists for the scope being reported: for one
    /// account its own flag (`scoped`, nil when that account is unknown), for
    /// all accounts only when not every one lacks it. No accounts yet is
    /// "unknown", so the window is kept.
    public static func reportsFiveHour(scopedHasNoFiveHour scoped: Bool?, allHaveNoFiveHour flags: [Bool],
                                       scopedToAccount: Bool) -> Bool {
        if scopedToAccount { return !(scoped ?? false) }
        return flags.isEmpty || flags.contains(false)
    }

    /// A server string (plan tier, subscription type) cut to a safe, short
    /// metric-key alphabet: lowercased, anything but letters, digits and `_`
    /// as `_`, at most 40 characters.
    public static func sanitized(_ raw: String) -> String {
        let allowed = raw.lowercased().map { $0.isLetter || $0.isNumber || $0 == "_" ? $0 : "_" }
        return String(String(allowed).prefix(40))
    }

    /// An account's plan as telemetry labels it (`plan` on the forecast
    /// metrics and the allowance events): its sanitized rate-limit tier, or
    /// `unknown`.
    public static func planTier(_ rateLimitTier: String?) -> String {
        sanitized(rateLimitTier ?? "unknown")
    }

    // MARK: - Install date

    /// The day this install was first seen, "YYYY-MM-DD" in local time.
    /// - `stored` is what an earlier launch saved; it wins unless it is not a
    ///   plausible Gregorian day (before Pacer existed, or more than a year
    ///   ahead of `now`), as a pre-#650 value written in another calendar is.
    /// - Otherwise the earliest evidence the store holds (`earliestEvidence`,
    ///   e.g. the oldest account's `firstSeenAt`), else `now`.
    /// Returns the day and whether it must be saved.
    public static func installFirstSeen(stored: String?, earliestEvidence: Date?, now: Date,
                                        calendar: Calendar = .pacerGregorian) -> (day: String, save: Bool) {
        if let stored, let d = parse(stored, calendar: calendar), isPlausible(d, calendar: calendar, now: now) {
            return (stored, false)
        }
        let basis = min(earliestEvidence ?? now, now)
        return (format(basis, calendar: calendar), true)
    }

    /// Whole days from the first-seen day to `now`; never negative.
    public static func installAgeDays(firstSeen: String, now: Date,
                                   calendar: Calendar = .pacerGregorian) -> Int {
        guard let start = parse(firstSeen, calendar: calendar) else { return 0 }
        let g = gregorian(like: calendar)
        let days = g.dateComponents([.day], from: start, to: g.startOfDay(for: now)).day ?? 0
        return max(days, 0)
    }

    /// Pacer's first release is after 2024; a day a year past `now` is a clock
    /// or calendar error. Either way the stored value is re-derived once.
    static func isPlausible(_ day: Date, calendar: Calendar, now: Date) -> Bool {
        let g = gregorian(like: calendar)
        guard let floor = g.date(from: DateComponents(year: 2024, month: 1, day: 1)),
              let ceiling = g.date(byAdding: .year, value: 1, to: now) else { return false }
        return day >= floor && day <= ceiling
    }

    /// A day string is a key and a sent value: whatever calendar the caller
    /// holds (a Mac's current one may be Islamic, Buddhist, Japanese, #650),
    /// only its time zone is used, and the year, month and day are Gregorian.
    private static func gregorian(like calendar: Calendar) -> Calendar {
        var g = Calendar(identifier: .gregorian)
        g.timeZone = calendar.timeZone
        return g
    }

    static func format(_ date: Date, calendar: Calendar) -> String {
        let c = gregorian(like: calendar).dateComponents([.year, .month, .day], from: date)
        return String(format: "%04d-%02d-%02d", c.year ?? 0, c.month ?? 0, c.day ?? 0)
    }

    static func parse(_ day: String, calendar: Calendar) -> Date? {
        let parts = day.split(separator: "-").compactMap { Int($0) }
        guard parts.count == 3, parts[0] > 2000 else { return nil }
        return gregorian(like: calendar).date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2]))
    }
}
