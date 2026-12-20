import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// "This week": the last seven days beside the seven before, and what they were made of.
struct WeeklyComparisonCard: View {
    /// Nil until the engine answered.
    let days: LastDays?

    var body: some View {
        PacerCard("This week") {
            if let days, days.thisWeek.tokens > 0 || days.weekBefore.tokens > 0 {
                VStack(alignment: .leading, spacing: 18) {
                    tiles(days.thisWeek, days.weekBefore)
                    if PacerCostBreakdownView.hasContent(days.thisWeek.whole) {
                        PacerCostBreakdownView(days.thisWeek.whole)
                    }
                }
            } else {
                Text("No usage in the last 14 days. Once Pacer has data for both this week and the prior week, comparisons appear here.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .opacity(days == nil ? 0 : 1)
            }
        }
    }

    private func tiles(_ week: LastDays.Week, _ before: LastDays.Week) -> some View {
        let column = GridItem(.flexible(), spacing: 16, alignment: .topLeading)
        return LazyVGrid(columns: Array(repeating: column, count: 4), alignment: .leading, spacing: 12) {
            tile("cost", week.costUSD, before.costUSD, pending: week.pricePendingModels, pacerCost, exact: pacerCostExact)
            tile("tokens", Double(week.tokens), Double(before.tokens),
                 { pacerTokens(Int64($0)) }, exact: { pacerTokensExact(Int64($0)) })
            MetricTile(value: "\(week.activeDays)", label: "active days",
                       hint: before.activeDays == 0 ? nil : "vs \(before.activeDays) prior")
            if let cost = week.costPerMillionTokens {
                MetricTile(value: pacerCost(cost), label: "per 1M tokens", tooltip: pacerCostExact(cost))
            } else {
                MetricTile(value: "—", label: "per 1M tokens")
            }
        }
    }

    private func tile(_ label: String, _ now: Double, _ before: Double, pending: [String] = [],
                      _ short: (Double) -> String, exact: (Double) -> String) -> MetricTile {
        MetricTile(value: short(now), label: label, hint: hint(now, before, short), pricePending: pending,
                   tooltip: before > 0 ? "\(exact(before)) → \(exact(now))" : exact(now))
    }

    /// "↑ 12% (vs $4.20)".
    private func hint(_ now: Double, _ before: Double, _ short: (Double) -> String) -> String? {
        guard before > 0 else { return now > 0 ? "first 7 days" : nil }
        let ratio = now / before
        let arrow = ratio >= 1.05 ? "↑" : ratio <= 0.95 ? "↓" : "≈"
        return String(format: "%@ %.0f%% (vs %@)", arrow, abs(ratio - 1) * 100, short(before))
    }
}
