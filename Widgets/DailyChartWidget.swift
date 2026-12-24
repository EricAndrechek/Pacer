import WidgetKit
import SwiftUI
import Charts
import PacerCore
import PacerUI

/// Two-week daily-cost chart. Medium family shows the bar chart;
/// large adds a stat row with today/avg/total for the period above
/// the chart. Today's bar is rendered in full tint so the right edge
/// reads as "where I am now" instead of just another stripe.

struct DailyChartEntry: TimelineEntry {
    let date: Date
    let cost: WidgetUsage.Days
    let isKnown: Bool
    /// Lookback range chosen by the user. Drives the header label and the
    /// stat-row "N-day avg" copy.
    let range: LookbackRangeOption

    init(_ usage: WidgetUsage, range: LookbackRangeOption, at date: Date) {
        self.date = date
        self.range = range
        cost = usage.days(range.days)
        isKnown = usage.isKnown
    }
}

struct DailyChartProvider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> DailyChartEntry {
        let now = PacerClock.now
        return DailyChartEntry(WidgetUsage(.invented(at: now), account: nil, at: now), range: .days14, at: now)
    }

    func snapshot(for configuration: DailyChartConfigurationIntent, in context: Context) async -> DailyChartEntry {
        let drawing = WidgetDrawing()
        return drawing.snapshot(of: WidgetKinds.dailyChart, context) {
            DailyChartEntry(drawing.usage(at: $0), range: configuration.range, at: $0)
        }
    }

    func timeline(for configuration: DailyChartConfigurationIntent, in context: Context) async -> Timeline<DailyChartEntry> {
        let drawing = WidgetDrawing()
        let widget = PlacedWidget(
            kind: WidgetKinds.dailyChart, size: WidgetSize(context.family), days: configuration.range.days)
        return drawing.timeline(of: widget, context, again: 900) {
            DailyChartEntry(drawing.usage(at: $0), range: configuration.range, at: $0)
        }
    }
}

struct DailyChartWidgetView: View {
    var entry: DailyChartEntry
    /// For a render off-screen, where the environment has none.
    var forcedFamily: WidgetFamily? = nil
    @Environment(\.widgetFamily) private var widgetFamily

    private var family: WidgetFamily { forcedFamily ?? widgetFamily }

    var body: some View {
        VStack(alignment: .leading, spacing: family == .systemLarge ? 10 : 6) {
            header
            if entry.cost.days.isEmpty {
                WidgetEmptyState(message: entry.isKnown ? "No usage logged in the \(entry.range.longLabel)." : "No data yet.")
            } else {
                chart
                if family == .systemLarge {
                    statRow
                }
            }
        }
        .padding(family == .systemLarge ? WidgetStyle.largePad : WidgetStyle.mediumPad)
        .containerBackground(widgetCardBackground, for: .widget)
        .pacerWidgetTapURL(WidgetKinds.dailyChart)
    }

    @ViewBuilder
    private var header: some View {
        // Title adapts to the chosen range so the user always sees a
        // matching label for whatever they picked in the intent ("LAST
        // 7 DAYS", "LAST 30 DAYS", etc.).
        WidgetTitleBar(title: "LAST \(entry.range.shortLabel.uppercased())") {
            Text(entry.isKnown ? pacerCost(entry.cost.totalUSD) : "—")
                .font(.system(family == .systemLarge ? .title3 : .headline, design: .rounded).weight(.semibold))
                .monospacedDigit()
        }
    }

    private var chart: some View {
        Chart(entry.cost.days) { d in
            BarMark(
                x: .value("Date", d.date),
                y: .value("Cost", d.costUSD),
                width: .ratio(0.7)
            )
            // Today's bar full-tint, everything else dimmed so the
            // current day reads as "this is now" instead of a stripe
            // among many.
            .foregroundStyle(d.isToday ? Color.accentColor : Color.accentColor.opacity(0.55))
            .cornerRadius(2)
        }
        .chartYAxis {
            AxisMarks(position: .leading) { value in
                AxisGridLine().foregroundStyle(.secondary.opacity(0.18))
                AxisValueLabel {
                    if let v = value.as(Double.self) {
                        Text(pacerCost(v))
                            .font(.system(size: 8, design: .monospaced))
                            .foregroundStyle(.secondary)
                    }
                }
            }
        }
        .chartXAxis(.hidden)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    @ViewBuilder
    private var statRow: some View {
        HStack(spacing: 0) {
            stat(label: "today", value: pacerCost(entry.cost.todayUSD))
            Divider().frame(height: 24)
            stat(label: "\(entry.range.shortLabel) avg", value: pacerCost(entry.cost.averageUSD))
            Divider().frame(height: 24)
            stat(label: "peak day", value: pacerCost(entry.cost.dearestUSD))
        }
    }

    private func stat(label: String, value: String) -> some View {
        VStack(spacing: 2) {
            Text(value)
                .font(.system(.subheadline, design: .rounded).weight(.semibold))
                .monospacedDigit()
            Text(label)
                .font(.caption2)
                .foregroundStyle(.tertiary)
        }
        .frame(maxWidth: .infinity)
    }

}

struct DailyChartWidget: Widget {
    let kind: String = WidgetKinds.dailyChart

    var body: some WidgetConfiguration {
        AppIntentConfiguration(
            kind: kind,
            intent: DailyChartConfigurationIntent.self,
            provider: DailyChartProvider()
        ) { entry in
            DailyChartWidgetView(entry: entry)
        }
        .configurationDisplayName("Daily cost")
        // Description stays generic — the actual range is user-picked.
        .description("Daily Claude Code spend over a configurable lookback window.")
        .supportedFamilies([.systemMedium, .systemLarge])
        // See `PaceChartWidget` for the rationale: drops the system's
        // ~16pt default content margin so `WidgetStyle.*Pad` is the
        // only inset.
        .contentMarginsDisabled()
    }
}
