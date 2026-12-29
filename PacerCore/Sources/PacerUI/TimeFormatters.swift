import Foundation
import SwiftUI
import PacerCore

/// Locale-aware time formatting helpers used by chart axes and reset
/// captions across the dashboard, MenuBarExtra, and widgets.
///
/// All cached `DateFormatter`s live as static lets on a private type
/// namespace so they're lazy on first access (not file-scope) — that's
/// the only form that survived the widget-bundle crash investigation.

// MARK: - Hour-of-day labels

public enum PacerHourStyle {
    case compact, regular
}

/// Compact hour-of-day label, locale-aware.
///   - `.compact` → `"3p"` / `"15"` (tight axes like the 5h pace chart)
///   - `.regular` → `"3 PM"` / `"15:00"` (wider axes like today-by-hour)
public func pacerHour(_ date: Date, style: PacerHourStyle = .compact) -> String {
    let cal = Calendar.current
    let h24 = cal.component(.hour, from: date)
    if pacerUses24HourClock {
        switch style {
        case .compact: return String(format: "%d", h24)
        case .regular: return String(format: "%02d:00", h24)
        }
    }
    let h12 = ((h24 + 11) % 12) + 1
    let suffix = h24 < 12 ? "AM" : "PM"
    switch style {
    case .compact:
        return "\(h12)\(suffix == "PM" ? "p" : "a")"
    case .regular:
        return "\(h12) \(suffix)"
    }
}

/// `true` when the user's locale uses a 24-hour clock. Cached on first
/// read; the system locale rarely changes mid-session and we don't
/// want to re-derive on every chart axis tick.
public let pacerUses24HourClock: Bool = {
    let template = DateFormatter.dateFormat(fromTemplate: "j", options: 0, locale: .current) ?? ""
    return !template.contains("a")
}()

// MARK: - Clock-time labels

/// Wall-clock time. Locale-aware: 12h locales get `"3:47 PM"`, 24h
/// locales get `"15:47"`. Used in pace-chart "resets at" labels.
public func pacerClockTime(_ date: Date) -> String {
    Cached.clockTime.string(from: date)
}

/// Short weekday + time, used by the 7-day pace chart's reset label.
/// Returns e.g. `"Mon 3 PM"` / `"Mon 15:00"` depending on locale.
public func pacerWeekdayClock(_ date: Date) -> String {
    let f = pacerUses24HourClock ? Cached.weekdayClock24 : Cached.weekdayClock12
    return f.string(from: date)
}

/// Compact `pacerWeekdayClock` for narrow widget canvases: weekday plus
/// `pacerHour(.compact)` — `"Mon 3p"` / `"Mon 15"`. Saves ~3 chars vs.
/// `"Mon 3 PM"` / `"Mon 15:00"` so the 7-day reset caption fits inside
/// a small/medium widget column without truncation.
public func pacerWeekdayClockCompact(_ date: Date) -> String {
    "\(pacerWeekdayShort(date)) \(pacerHour(date, style: .compact))"
}

/// Three-letter weekday abbreviation, locale-aware. `"Mon"`, `"Tue"`.
public func pacerWeekdayShort(_ date: Date) -> String {
    Cached.weekday.string(from: date)
}

/// Month and day, locale-aware: `"Jan 14"`, `"14 Jan"`. For a day within the next weeks, which
/// needs no year.
public func pacerMonthDay(_ date: Date) -> String {
    Cached.monthDay.string(from: date)
}

// MARK: - Relative time

/// Relative time string that avoids `RelativeDateTimeFormatter`'s
/// default "in 0 seconds" / "0 seconds ago" output near zero. Anything
/// within 5 seconds clamps to a single reader-friendly word: future →
/// "now", past → "just now". Used by every freshness/reset chip.
///
/// `RelativeDateTimeFormatter` is genuinely expensive to construct
/// (locale + calendar + ICU formatter init); on a list view that
/// re-evaluated this per row per scroll frame it was a measurable
/// scroll-lag contributor. Cached per `UnitsStyle` so the hot calls
/// reuse the same instance.
///
/// `now` is the instant shown: a label drawn on `PacerMinuteTimeline`
/// passes its date, so a countdown moves with every age beside it.
public func pacerRelative(
    _ date: Date,
    style: RelativeDateTimeFormatter.UnitsStyle = .abbreviated,
    now: Date = PacerClock.now
) -> String {
    let interval = date.timeIntervalSince(now)
    if abs(interval) < 5 {
        return interval >= 0 ? "now" : "just now"
    }
    return Cached.relativeFormatter(for: style)
        .localizedString(for: date, relativeTo: now)
}

/// Absolute timestamp companion to `pacerRelative`, for the `.help(…)`
/// tooltip that sits on the same label.
///
/// `pacerRelative` trades precision for scannability — "3m ago",
/// "yesterday", "2w ago". That is the right call for the label, but it
/// leaves the reader unable to answer "which Tuesday?" without going to
/// another source. Pairing every relative label with
/// `.help(pacerRelativeExact(date))` puts the exact instant one hover
/// away — the same compact/exact split `pacerCost` / `pacerCostExact`
/// already use for money.
///
/// Medium date + medium time ("May 20, 2026 at 2:47:32 PM" in en_US,
/// locale-aware elsewhere). Both halves earn their place: the date
/// disambiguates a week-old "2w ago", and the seconds disambiguate a
/// freshness pill that has been reading "3m ago" across two refresh
/// cycles. Formatter is cached with the rest — see the note on
/// `Cached.relativeFormatter(for:)` for why building one per call is
/// not free on a per-row surface.
public func pacerRelativeExact(_ date: Date) -> String {
    Cached.absoluteTimestamp.string(from: date)
}

/// "Dec 24, 2026 at 10:03 AM": the hover on an age whose moment is kept to the minute
/// (`Date.toTheMinute`), which has no seconds to say.
public func pacerMinuteExact(_ date: Date) -> String {
    Cached.minuteTimestamp.string(from: date)
}

// MARK: - Reset caption

/// "resets in 2 hr. · 9:14 PM" (5h cycle) / "resets in 4 days · Mon 3 PM"
/// (7d cycle). The dashboard pace-card's reset line — promoted into a
/// shared helper so the gauge widget, the pace-chart widget, and any
/// future menu-bar surface all print the same string.
///
/// Pass `compact: true` for narrow widget contexts (~150pt column or
/// less) — outputs `"resets in 2h · 9p"` / `"resets in 4d · Mon 3p"`,
/// roughly two-thirds the width of the default. Saves the small and
/// medium pace-chart widget columns from truncating the reset label.
public func pacerResetCaption(
    resetsAt: Date,
    durationSeconds: TimeInterval,
    compact: Bool = false,
    now: Date = PacerClock.now
) -> String {
    let rel = pacerRelative(resetsAt, style: compact ? .abbreviated : .short, now: now)
    return "resets \(rel) · \(pacerResetClock(resetsAt, durationSeconds: durationSeconds, compact: compact))"
}

/// The clock half of a reset caption: "9:14 PM" / "Mon 3 PM", or "9p" /
/// "Mon 3p" compact.
public func pacerResetClock(_ resetsAt: Date, durationSeconds: TimeInterval, compact: Bool) -> String {
    if durationSeconds <= 6 * 3600 {
        return compact ? pacerHour(resetsAt, style: .compact) : pacerClockTime(resetsAt)
    }
    return compact ? pacerWeekdayClockCompact(resetsAt) : pacerWeekdayClock(resetsAt)
}

/// `pacerResetCaption` for a widget: "resets in 2h · 9p", its countdown
/// kept current by the system between timeline refreshes (a widget cannot
/// run `PacerMinuteTimeline`). What is left is rounded down, as in the string
/// form: "6 days" on the dashboard was "7d" here (#893), as the system's
/// relative styles round up.
///
/// The styles that round down have no unit that changes by itself, so it is
/// the one of `moment`, for which this is drawn, and the widget is drawn
/// again when that is another one (`PacerCountdownUnit.steps`).
///
/// In the README screenshot build the widget clock is pinned (`PacerClock`)
/// and self-updating text would read the real clock, so the countdown is
/// written out as of the pinned instant instead (#154).
public func pacerWidgetResetCaption(
    resetsAt: Date,
    durationSeconds: TimeInterval,
    compact: Bool = false,
    at moment: Date
) -> Text {
    let countdown = PacerCountdownUnit(from: moment, to: resetsAt).style(compact: compact)
    let clock = pacerResetClock(resetsAt, durationSeconds: durationSeconds, compact: compact)
    if let now = PacerClock.pinned {
        return Text(verbatim: "resets in \(countdown.format(min(now, resetsAt)..<resetsAt)) · \(clock)")
    }
    return Text("resets in \(Text(.dateRange(endingAt: resetsAt), format: countdown)) · \(clock)")
}

/// What a countdown of one number is counted in: the largest unit of which one is left.
public enum PacerCountdownUnit: String, CaseIterable, Sendable {
    case day, hour, minute, second

    public init(from moment: Date, to end: Date) {
        self = Self.allCases.first { $0.begins(before: end) >= moment } ?? .second
    }

    /// When the countdown to `end` goes on in the next smaller unit. A second later, so that no
    /// rounding has it a moment early, when it would say "0 days".
    public static func steps(to end: Date) -> [Date] {
        [day, hour, minute].map { $0.begins(before: end).addingTimeInterval(1) }
    }

    /// The last moment with a whole one left. By the calendar, as the styles count: a day on
    /// which the clocks change is no 24 hours.
    private func begins(before end: Date) -> Date {
        let component: Calendar.Component = switch self {
        case .day: .day
        case .hour: .hour
        case .minute: .minute
        case .second: .second
        }
        return Calendar.current.date(byAdding: component, value: -1, to: end) ?? end
    }

    /// "6d" and "6 days", "2h" and "2 hr", of what is left whole.
    func style(compact: Bool) -> Date.ComponentsFormatStyle {
        let field: Date.ComponentsFormatStyle.Field = switch self {
        case .day: .day
        case .hour: .hour
        case .minute: .minute
        case .second: .second
        }
        return Date.ComponentsFormatStyle(style: compact ? .narrow : .abbreviated, fields: [field])
    }
}

// MARK: - Cached formatters

private enum Cached {
    static let weekday: DateFormatter = {
        let f = DateFormatter()
        f.locale = .current
        f.dateFormat = "EEE"
        return f
    }()
    /// Absolute "when exactly" formatter behind `pacerRelativeExact`.
    /// Medium/medium so the string carries year, day and seconds
    /// without spelling the weekday out.
    static let absoluteTimestamp: DateFormatter = {
        let f = DateFormatter()
        f.locale = .current
        f.dateStyle = .medium
        f.timeStyle = .medium
        return f
    }()
    static let minuteTimestamp: DateFormatter = {
        let f = DateFormatter()
        f.locale = .current
        f.dateStyle = .medium
        f.timeStyle = .short
        return f
    }()
    static let monthDay: DateFormatter = {
        let f = DateFormatter()
        f.locale = .current
        f.setLocalizedDateFormatFromTemplate("MMM d")
        return f
    }()
    static let clockTime: DateFormatter = {
        let f = DateFormatter()
        f.locale = .current
        f.timeStyle = .short
        f.dateStyle = .none
        return f
    }()
    static let weekdayClock12: DateFormatter = {
        let f = DateFormatter()
        f.locale = .current
        f.dateFormat = "EEE h a"
        return f
    }()
    static let weekdayClock24: DateFormatter = {
        let f = DateFormatter()
        f.locale = .current
        f.dateFormat = "EEE H:mm"
        return f
    }()
    /// One formatter per `UnitsStyle` Pacer uses. The `pacerRelative`
    /// hot path was constructing a fresh `RelativeDateTimeFormatter`
    /// on every call (~ms-level cost from locale + calendar + ICU
    /// init), which shows up as a real per-row scroll cost on the
    /// Projects list. Cached on first access.
    nonisolated(unsafe) private static let relativeAbbreviated: RelativeDateTimeFormatter = {
        let f = RelativeDateTimeFormatter()
        f.unitsStyle = .abbreviated
        return f
    }()
    nonisolated(unsafe) private static let relativeShort: RelativeDateTimeFormatter = {
        let f = RelativeDateTimeFormatter()
        f.unitsStyle = .short
        return f
    }()
    nonisolated(unsafe) private static let relativeFull: RelativeDateTimeFormatter = {
        let f = RelativeDateTimeFormatter()
        f.unitsStyle = .full
        return f
    }()
    nonisolated(unsafe) private static let relativeSpellOut: RelativeDateTimeFormatter = {
        let f = RelativeDateTimeFormatter()
        f.unitsStyle = .spellOut
        return f
    }()
    static func relativeFormatter(for style: RelativeDateTimeFormatter.UnitsStyle) -> RelativeDateTimeFormatter {
        switch style {
        case .abbreviated: return relativeAbbreviated
        case .short:       return relativeShort
        case .full:        return relativeFull
        case .spellOut:    return relativeSpellOut
        @unknown default:  return relativeAbbreviated
        }
    }
}
