import PacerCore
import SwiftUI

/// "This month": what it cost so far as one big figure, its tokens and active days beside it, and
/// what it was made of.
///
/// A card of its own under "Last 30 days": the two are different periods. Every number is drawn from
/// the 1st on, when it is 0, so that the card is never blank.
public struct PacerMonthSummary: View {
    public struct Model: Equatable, Sendable {
        /// "October"
        public var name: String
        public var daysLeft: Int
        /// The month so far. Its total is the big figure.
        public var breakdown: CostBreakdown
        public var activeDays: Int
        /// The models in it that have no price yet.
        public var pricePendingModels: [String]

        public init(name: String, daysLeft: Int, breakdown: CostBreakdown, activeDays: Int,
                    pricePendingModels: [String] = []) {
            self.name = name
            self.daysLeft = daysLeft
            self.breakdown = breakdown
            self.activeDays = activeDays
            self.pricePendingModels = pricePendingModels
        }

        public var cost: Double { breakdown.total }
        public var tokens: Int64 { breakdown.tokens.all }
        public var averageActiveDayCost: Double { activeDays > 0 ? cost / Double(activeDays) : 0 }
    }

    /// Nil until it is known.
    private let model: Model?

    public init(_ model: Model?) { self.model = model }

    public var body: some View {
        let m = model
        PacerCard("This month", trailing: {
            if let m {
                Text("\(m.name) · \(m.daysLeft) day\(m.daysLeft == 1 ? "" : "s") left")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
            }
        }) {
            VStack(alignment: .leading, spacing: 18) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(m.map { pacerCost($0.cost) } ?? " ")
                        .font(.system(size: 26, weight: .semibold, design: .rounded))
                        .monospacedDigit()
                        .help(m.map { pacerCostExact($0.cost) } ?? "")
                    if let m {
                        PacerPricePendingMark(models: m.pricePendingModels, size: 13)
                        Spacer(minLength: 8)
                        detail(m)
                    }
                }
                if let m, PacerCostBreakdownView.hasContent(m.breakdown) {
                    PacerCostBreakdownView(m.breakdown)
                }
            }
        }
    }

    /// "1.1B tokens · avg $25.0 per active day (22)".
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
