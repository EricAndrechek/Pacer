import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// "Last 30 days": what each day cost, and of which kinds of token.
struct DailyCostChartCard: View {
    /// Nil until the engine answered.
    let last: LastDays?
    let onDay: (String) -> Void

    var body: some View {
        PacerCard("Last 30 days", trailing: {
            if let last, last.costUSD > 0 {
                HStack(spacing: 4) {
                    PacerPricePendingMark(models: last.days.pricePendingModels)
                    Text("total \(pacerCost(last.costUSD))")
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.secondary)
                        .help(pacerCostExact(last.costUSD))
                }
            }
        }) {
            if let last, !last.days.isEmpty {
                PacerStackedPartChart(last.days, kind: .day, onTap: onDay)
                    .accessibilityLabel("Daily cost by part over the last 30 days")
                    .accessibilityHint("Click a bar to drill into that day")
            } else {
                Text("No usage in the last 30 days.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .frame(height: 220)
                    .opacity(last == nil ? 0 : 1)
            }
        }
    }
}
