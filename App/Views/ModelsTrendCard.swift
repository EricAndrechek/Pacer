import Charts
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Each day's tokens as a bar, stacked by model. A click on one opens the day.
struct ModelsTrendCard: View {
    let trend: ModelsUsed.Trend
    let openDay: (String) -> Void

    /// Under the pointer as the chart tells it, with each of its movements: for the click.
    @State private var pointed: String?
    /// The one that is drawn. The whole chart is laid out for it, so it waits until the pointer
    /// rests: a scroll across the bars drew all of it once for each. Given from outside only by a
    /// render, which has no pointer.
    @State var hovered: String?
    @State private var settling: Task<Void, Never>?

    var body: some View {
        let hovered = self.hovered
        let day = hovered.flatMap { trend.days[$0] }
        PacerCard("Trend", trailing: {
            if let hovered, let day {
                HStack(spacing: 8) {
                    Text(hovered)
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(.secondary)
                    Text("\(pacerTokens(Int64(day.tokens))) tokens")
                        .font(.system(size: 12, weight: .semibold, design: .rounded))
                        .monospacedDigit()
                        .help("\(pacerTokensExact(Int64(day.tokens))) tokens")
                }
            }
        }) {
            VStack(alignment: .leading, spacing: 8) {
                chart(hovered: day == nil ? nil : hovered)
                if let day { parts(of: day) }
            }
        }
    }

    private func chart(hovered: String?) -> some View {
        Chart { marks(hovered: hovered) }
        .frame(height: 200)
        .chartForegroundStyleScale(domain: trend.names, range: trend.colors)
        .chartYAxis { tokenAxis }
        .chartXAxis { dayAxis(trend.axis) }
        .chartXSelection(value: $pointed)
        .onChange(of: pointed) { _, day in
            settling?.cancel()
            settling = Task {
                try? await Task.sleep(for: .milliseconds(40))
                if !Task.isCancelled { self.hovered = day }
            }
        }
        .contentShape(Rectangle())
        .onTapGesture { if let pointed { openDay(pointed) } }
        .accessibilityLabel("Daily token mix by model")
        .accessibilityHint("Click a bar to drill into that day")
    }

    // In parts, as no compiler gets through the chart as one expression.

    @ChartContentBuilder
    private func marks(hovered: String?) -> some ChartContent {
        let width = PacerSparseBars.width(count: trend.days.count)
        ForEach(trend.marks) { mark in
            BarMark(x: .value("Date", mark.day), y: .value("Tokens", mark.tokens), width: width)
                .foregroundStyle(by: .value("Model", mark.name))
                .cornerRadius(1.5)
        }
        if let hovered {
            RuleMark(x: .value("Selected", hovered))
                .foregroundStyle(Color.secondary.opacity(0.5))
                .lineStyle(StrokeStyle(lineWidth: 1, dash: [2, 2]))
        }
    }

    @AxisContentBuilder
    private var tokenAxis: some AxisContent {
        AxisMarks(position: .leading) { value in
            AxisGridLine().foregroundStyle(Color.secondary.opacity(0.18))
            AxisValueLabel {
                if let tokens = value.as(Double.self) {
                    Text(pacerTokens(Int64(tokens))).help(pacerTokensExact(Int64(tokens)))
                        .font(.system(size: 9))
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    @AxisContentBuilder
    private func dayAxis(_ axis: PacerDateAxis) -> some AxisContent {
        AxisMarks(values: axis.values) { value in
            AxisValueLabel {
                // macOS 26 marks every day here, whatever `values` says.
                if let day = value.as(String.self), let text = axis.labelIfMarked(day) {
                    Text(text)
                        .font(.system(size: 9))
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    private func parts(of day: ModelsUsed.Trend.Day) -> some View {
        HStack(spacing: 16) {
            ForEach(day.parts.prefix(6)) { part in
                HStack(spacing: 5) {
                    Text(part.name)
                        .font(.system(size: 11, weight: .medium))
                    Text(pacerTokens(Int64(part.tokens))).help(pacerTokensExact(Int64(part.tokens)))
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(.secondary)
                }
            }
        }
        .padding(.top, 2)
    }
}
