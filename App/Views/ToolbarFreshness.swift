import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The pill in the window's toolbar: "active", "live" or "3m ago".
struct ToolbarFreshness: View {
    @State private var heard = Answer<LastHeard>()

    var body: some View {
        let account = UsageScope.shared.accountId
        let known = heard.isOfAnother ? nil : heard.value
        Pill(shows: FreshnessPill(known, now: PacerViewClock.minute.now)).equatable()
            // It says "active", "live" or minutes, of moments kept to the minute (`LastHeard`), and
            // while an agent works there is news each second: asked every half minute then. The
            // first news after a quiet time is asked for at once, as with every pace.
            .reads($heard, on: [.usage, .limits], for: account, atMostEvery: .seconds(30)) {
                try await LastHeard($0, account: $1)
            }
    }

    /// Apart, and compared: a toolbar item that is drawn again has the whole toolbar laid out
    /// again (docs/perf-tuning.md).
    private struct Pill: View, Equatable {
        nonisolated let shows: FreshnessPill

        nonisolated static func == (a: Pill, b: Pill) -> Bool { a.shows == b.shows }

        var body: some View {
            HStack(spacing: 5) {
                FreshnessPulse(state: shows.state)
                Text(shows.text)
                    .font(.subheadline)
                    .fontWeight(.medium)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .monospacedDigit()
            }
            // Within the capsule that macOS 26 draws around a toolbar's item.
            .padding(.horizontal, 10)
            .padding(.vertical, 3)
            // Or the toolbar squeezes it when the window is opened from the menu bar (#1).
            .fixedSize()
            .background(ToolbarSlotProbe(name: "freshness", label: shows.text))
            .help(shows.help)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Activity status: \(shows.text)")
            .accessibilityHint(shows.help)
        }
    }
}
