import SwiftUI
import PacerCore

/// The words for a used limit reset (#594), in one place. "Limit reset" is
/// Anthropic's term. "Used" comes from stored readings (`LimitResetUse`).
public enum PacerLimitResets {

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
