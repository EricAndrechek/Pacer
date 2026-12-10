import SwiftUI
import PacerCore

/// The words for a mid-cycle limit reset (#594), in one place. "Limit reset"
/// is Anthropic's term. Pacer sees only the meter fall (`LimitResetUse`), and
/// cannot tell a reset the owner used from one Anthropic made, for this
/// account or for everyone, so the chip says what it saw: "reset early".
public enum PacerLimitResets {

    /// `"reset early Tue 11 AM"`: the weekday and hour the meter was first
    /// read back at zero.
    public static func earlyText(at: Date) -> String {
        "reset early \(pacerWeekdayClock(at))"
    }

    /// The same without the time, for a column too narrow for it.
    public static let earlyShortText = "reset early"

    /// The hover on "reset early": when, how Pacer knows, and what it cannot
    /// tell.
    public static func earlyHelp(at: Date) -> String {
        "Reset before its scheduled time, \(pacerWeekdayClock(at)): the meter fell to zero mid-cycle with its reset time unchanged. Pacer can't tell a limit reset you used from one Anthropic made."
    }
}

/// `"reset early Tue 11 AM"` on the window whose meter fell.
///
/// Beside two other chips in a narrow column the whole of it may not fit:
/// then it says `"reset early"` and leaves the time to the ring's place
/// on the chart and to the hover. With no room for that either it draws
/// nothing, and the ring alone marks the reset: better than a chip cut off
/// mid-word, or a row that wraps and moves the chart.
public struct PacerLimitResetEarlyChip: View {
    public let at: Date

    public init(at: Date) { self.at = at }

    public var body: some View {
        ViewThatFits(in: .horizontal) {
            Chip(text: PacerLimitResets.earlyText(at: at), tint: .secondary, size: .compact)
                .fixedSize()
                .help(PacerLimitResets.earlyHelp(at: at))
            Chip(text: PacerLimitResets.earlyShortText, tint: .secondary, size: .compact)
                .fixedSize()
                .help(PacerLimitResets.earlyHelp(at: at))
            EmptyView()
        }
    }
}
