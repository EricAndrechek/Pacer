import SwiftUI
import PacerCore

/// The dashboard's "This month" card: the month so far as one big figure, its tokens and active
/// days, then the shared breakdown.
///
/// Every number is always drawn, from the 1st on: before any use it reads $0, 0 tokens and 0
/// active days rather than going blank.
public struct PacerMonthSummary: View {
    /// What the card shows, as plain values.
    public struct Model: Equatable, Sendable {
        /// "October"
        public var name: String
        public var daysLeft: Int
        /// The month so far, by priced part; its total is the big figure.
        public var breakdown: CostBreakdown
        public var activeDays: Int

        public init(
            name: String, daysLeft: Int, breakdown: CostBreakdown, activeDays: Int
        ) {
            self.name = name
            self.daysLeft = daysLeft
            self.breakdown = breakdown
            self.activeDays = activeDays
        }

        public var cost: Double { breakdown.total }
        public var tokens: Int64 { breakdown.tokens.all }
        public var averageActiveDayCost: Double {
            activeDays > 0 ? cost / Double(activeDays) : 0
        }
    }

    private let model: Model

    public init(_ model: Model) {
        self.model = model
    }

    public var body: some View {
        let m = model
        PacerCard("This month", trailing: {
            Text("\(m.name) · \(m.daysLeft) day\(m.daysLeft == 1 ? "" : "s") left")
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
        }) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    Text(pacerCost(m.cost))
                        .font(.system(size: 26, weight: .semibold, design: .rounded))
                        .monospacedDigit()
                        .help(pacerCostExact(m.cost))
                    Spacer(minLength: 8)
                    detail(m)
                }
                if PacerCostBreakdownView.hasContent(m.breakdown) {
                    PacerCostBreakdownView(m.breakdown)
                }
            }
        }
    }

    /// "1.1B tokens · avg $25.0 per active day (22)": the month's other
    /// numbers, quiet, on the big figure's line.
    private func detail(_ m: Model) -> some View {
        HStack(spacing: 0) {
            Text("\(pacerTokens(m.tokens)) tokens")
                .help("\(pacerTokensExact(m.tokens)) tokens")
            Text(" · ")
            if m.activeDays > 0 {
                Text("avg \(pacerCost(m.averageActiveDayCost)) per active day (\(m.activeDays))")
                    .help("\(pacerCostExact(m.averageActiveDayCost)) per active day, \(m.activeDays) active day\(m.activeDays == 1 ? "" : "s")")
            } else {
                Text("0 active days")
            }
        }
        .font(.system(size: 11))
        .foregroundStyle(.secondary)
        .monospacedDigit()
        .lineLimit(1)
    }
}
