import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// A year of days as GitHub draws its contributions: a column for each week, Monday at the top and
/// this week at the right, the greener the more. A click opens the day.
struct HeatmapCard: View {
    let year: Heatmap
    let openDay: (String) -> Void
    /// The day under the pointer, for a render.
    var hovered: String?

    @AppStorage("pacer.heatmap.metric", store: PacerSettings.store) private var metric = Heatmap.Metric.cost

    var body: some View {
        // Once for all 365 cells. Each of them reading the defaults hung here (PACER-1A).
        let metric = self.metric, scale = year.scale(metric)
        PacerCard("Activity heatmap", trailing: {
            Picker("Heatmap metric", selection: $metric) {
                ForEach(Heatmap.Metric.allCases) { Text($0.label).tag($0) }
            }
            .pickerStyle(.segmented)
            .pacerDenseControl()
            .labelsHidden()
        }) {
            VStack(alignment: .leading, spacing: 8) {
                HeatmapGrid(year: year, metric: metric, scale: scale, openDay: openDay, hovered: hovered)
                footer(metric, scale)
            }
        }
    }

    /// "$6,123 cost across 47 days in the last year"
    private func footer(_ metric: Heatmap.Metric, _ scale: Heatmap.Scale) -> some View {
        HStack(spacing: 4) {
            Text(metric.text(scale.total))
                .font(.system(size: 12, weight: .semibold, design: .rounded))
                .monospacedDigit()
                .foregroundStyle(.primary)
                .help(metric.exactText(scale.total))
            if metric == .cost { PacerPricePendingMark(models: year.pricePendingModels) }
            Text("\(metric.label.lowercased()) across \(scale.days) day\(scale.days == 1 ? "" : "s") in the last year")
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
            Spacer()
            Text("Less")
                .font(.system(size: 10))
                .foregroundStyle(.tertiary)
            ForEach(1...5, id: \.self) { level in
                HeatmapLegendSwatch(level: level, metric: metric, cap: scale.cap)
            }
            Text("More")
                .font(.system(size: 10))
                .foregroundStyle(.tertiary)
        }
        .padding(.top, 4)
    }
}

/// One colour of the legend. What it stands for follows the numbers of the year, so it says so
/// under the pointer.
private struct HeatmapLegendSwatch: View {
    let level: Int
    let metric: Heatmap.Metric
    let cap: Double
    @State private var isHovered = false

    var body: some View {
        let bound = metric.text(Double(level) / 5 * cap)
        RoundedRectangle(cornerRadius: 2)
            .fill(Heatmap.color(level))
            .frame(width: 10, height: 10)
            .overlay {
                RoundedRectangle(cornerRadius: 2)
                    .stroke(Color.primary.opacity(isHovered ? 0.4 : 0), lineWidth: 1)
            }
            .onHover { isHovered = $0 }
            .help(level == 5 ? "≥ \(bound) \(metric.label.lowercased())" : "up to \(bound) \(metric.label.lowercased())")
    }
}

extension Heatmap {
    /// Of a level from 0, nothing, to 5.
    static func color(_ level: Int) -> Color {
        switch level {
        case 0:  Color.secondary.opacity(0.12)
        case 1:  Color.green.opacity(0.20)
        case 2:  Color.green.opacity(0.45)
        case 3:  Color.green.opacity(0.65)
        case 4:  Color.green.opacity(0.85)
        default: Color.green
        }
    }
}

extension Heatmap.Metric {
    func text(_ value: Double) -> String {
        switch self {
        case .cost:     pacerCost(value)
        case .tokens:   pacerTokens(Int64(value))
        case .sessions: "\(Int(value))"
        }
    }

    /// For a tooltip.
    func exactText(_ value: Double) -> String {
        switch self {
        case .cost:     pacerCostExact(value)
        case .tokens:   "\(pacerTokensExact(Int64(value))) tokens"
        case .sessions: "\(Int(value))"
        }
    }
}
