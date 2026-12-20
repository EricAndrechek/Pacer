import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// "Today by hour": what each hour cost, and of which kinds of token.
struct TodayTimelineCard: View {
    /// Nil until the engine answered.
    let today: TodaysParts?
    let onToday: () -> Void

    var body: some View {
        PacerCard("Today by hour", trailing: {
            if let peak = today?.peakHour {
                Chip(text: "peak \(Self.name(ofHour: peak))", systemImage: "chart.bar.fill",
                     tint: .accentColor, size: .compact)
            }
        }) {
            if let today, !today.isEmpty {
                PacerStackedPartChart(today.hours, kind: .hour, annotating: 1) { _ in onToday() }
                    .accessibilityLabel("Today's cost by hour")
                    .accessibilityHint("Opens today's detailed breakdown")
            } else {
                Text("No activity logged today yet.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .frame(height: 100)
                    .opacity(today == nil ? 0 : 1)
            }
        }
    }

    /// As this Mac writes a time, "2 PM" or "14".
    private static func name(ofHour hour: Int) -> String {
        let now = PacerClock.now
        let date = Calendar.current.date(bySettingHour: hour, minute: 0, second: 0, of: now) ?? now
        return pacerHour(date, style: .compact)
    }
}
