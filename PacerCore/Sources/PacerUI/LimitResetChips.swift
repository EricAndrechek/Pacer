import SwiftUI
import PacerCore

/// The words for an account's limit resets (#594), in one place: the count
/// in an account's header, its hover, and "limit reset used" on a window.
///
/// "Limit reset" is Anthropic's term, and the kinds are the ones Claude Code
/// names. A count is only ever written from a status the usage endpoint
/// gave (`LimitResetStatus`); "used" comes from stored readings
/// (`LimitResetUse`) and needs no status.
public enum PacerLimitResets {

    /// `"1 limit reset"` / `"2 limit resets"`.
    public static func countText(_ count: Int) -> String {
        count == 1 ? "1 limit reset" : "\(count) limit resets"
    }

    /// `"limit reset used Tue 11 AM"`: the weekday and hour the meter was
    /// first read back at zero.
    public static func usedText(at: Date) -> String {
        "limit reset used \(pacerWeekdayClock(at))"
    }

    /// The same without the time, for a column too narrow for it.
    public static let usedShortText = "limit reset used"

    /// The hover on "limit reset used": when, and how Pacer knows.
    public static func usedHelp(at: Date) -> String {
        "Used \(pacerWeekdayClock(at)): the meter fell to zero mid-cycle with its reset time unchanged."
    }

    /// What a kind refills, as a name.
    public static func name(_ kind: LimitResetStatus.Kind) -> String {
        switch kind {
        case .session: return "5-hour limit reset"
        case .weekly: return "Weekly limit reset"
        case .fable: return "Fable limit reset"
        case .full: return "Full limit reset"
        }
    }

    /// When a grant lapses: `"Thu 5 PM"` inside the coming week, where a
    /// weekday names one day; `"Mar 8"` beyond it.
    public static func useByText(_ date: Date, now: Date) -> String {
        date.timeIntervalSince(now) < 7 * 86400 ? pacerWeekdayClock(date) : pacerMonthDay(date)
    }

    /// One line for a kind: `"Weekly limit reset · 1 left · use by Thu 5 PM"`,
    /// without the last part when the server gave no end.
    public static func line(_ summary: LimitResetStatus.KindSummary, now: Date) -> String {
        var parts = [name(summary.kind), "\(summary.left) left"]
        if let useBy = summary.useBy { parts.append("use by \(useByText(useBy, now: now))") }
        return parts.joined(separator: " · ")
    }

    /// The hover's lines: one per kind held at `now`, in Claude Code's order.
    public static func helpLines(_ status: LimitResetStatus, now: Date) -> [String] {
        status.heldByKind(at: now).map { line($0, now: now) }
    }
}

/// An account's limit resets as one chip: `"2 limit resets"`, with each
/// kind, how many are left and when they lapse on hover.
///
/// Draws nothing unless `status` holds a reset that can still be used at
/// `now`, so an account without one, or one nobody has read, looks as it
/// did.
public struct PacerLimitResetsChip: View {
    public let status: LimitResetStatus
    public let now: Date

    public init(status: LimitResetStatus, now: Date) {
        self.status = status
        self.now = now
    }

    public var body: some View {
        let count = status.heldCount(at: now)
        if count > 0 {
            Chip(text: PacerLimitResets.countText(count), tint: .secondary, size: .compact)
                .fixedSize()
                .help(PacerLimitResets.helpLines(status, now: now).joined(separator: "\n"))
        }
    }
}

/// `"limit reset used Tue 11 AM"` on the window whose meter fell.
///
/// Beside two other chips in a narrow column the whole of it may not fit:
/// then it says `"limit reset used"` and leaves the time to the ring's place
/// on the chart and to the hover. With no room for that either it draws
/// nothing, and the ring alone marks the use: better than a chip cut off
/// mid-word, or a row that wraps and moves the chart.
public struct PacerLimitResetUsedChip: View {
    public let at: Date

    public init(at: Date) { self.at = at }

    public var body: some View {
        ViewThatFits(in: .horizontal) {
            Chip(text: PacerLimitResets.usedText(at: at), tint: .secondary, size: .compact)
                .fixedSize()
                .help(PacerLimitResets.usedHelp(at: at))
            Chip(text: PacerLimitResets.usedShortText, tint: .secondary, size: .compact)
                .fixedSize()
                .help(PacerLimitResets.usedHelp(at: at))
            EmptyView()
        }
    }
}
