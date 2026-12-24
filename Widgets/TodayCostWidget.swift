import WidgetKit
import SwiftUI
import PacerCore
import PacerUI

/// Compact "what did I spend today" widget. Hero is the cost in USD, sub-line is today's tokens,
/// of every kind. Asked for anew every 5 minutes — fast enough that an active session moves the
/// number visibly, slow enough to fit comfortably inside the OS's widget refresh budget.

struct TodayCostEntry: TimelineEntry {
    let date: Date
    /// Nil where nothing is known of the account that the app shows.
    let today: WidgetUsage.Today?

    init(_ usage: WidgetUsage, at date: Date) {
        self.date = date
        today = usage.today
    }
}

struct TodayCostProvider: TimelineProvider {
    func placeholder(in context: Context) -> TodayCostEntry {
        let now = PacerClock.now
        return TodayCostEntry(WidgetUsage(.invented(at: now), account: nil, at: now), at: now)
    }

    func getSnapshot(in context: Context, completion: @escaping (TodayCostEntry) -> Void) {
        let drawing = WidgetDrawing()
        completion(drawing.snapshot(of: WidgetKinds.todayCost, context) {
            TodayCostEntry(drawing.usage(at: $0), at: $0)
        })
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<TodayCostEntry>) -> Void) {
        let drawing = WidgetDrawing()
        let widget = PlacedWidget(kind: WidgetKinds.todayCost, size: WidgetSize(context.family))
        completion(drawing.timeline(of: widget, context, again: 300) {
            TodayCostEntry(drawing.usage(at: $0), at: $0)
        })
    }
}

struct TodayCostWidgetView: View {
    var entry: TodayCostEntry

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            WidgetTitleBar(title: "TODAY") {
                Text(pacerWeekdayShort(entry.date))
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(.tertiary)
            }
            Spacer(minLength: 6)
            // Hero cost — bumped from 28pt to 32pt with a tighter
            // line-height so it dominates the small canvas.
            Text(entry.today.map { pacerCost($0.costUSD) } ?? "—")
                .font(.system(size: 32, weight: .semibold, design: .rounded))
                .monospacedDigit()
                .lineLimit(1)
                .minimumScaleFactor(0.6)
                .foregroundStyle(entry.today == nil ? .tertiary : .primary)
            Text(entry.today.map { "\(pacerTokens($0.tokens)) tokens" } ?? " ")
                .font(.system(.subheadline, design: .rounded))
                .monospacedDigit()
                .foregroundStyle(.secondary)
            Spacer(minLength: 0)
            footer
        }
        .padding(WidgetStyle.smallPad)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .containerBackground(widgetCardBackground, for: .widget)
        .pacerWidgetTapURL(WidgetKinds.todayCost)
    }

    @ViewBuilder
    private var footer: some View {
        if entry.today == nil {
            Text("no data yet")
                .font(.caption2)
                .foregroundStyle(.tertiary)
        } else if let models = entry.today?.models, models > 0 {
            HStack(spacing: 4) {
                Image(systemName: "circle.grid.2x2.fill")
                    .font(.system(size: 8))
                    .foregroundStyle(.tertiary)
                Text("\(models) model\(models == 1 ? "" : "s")")
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
            }
        } else {
            Text("nothing logged today")
                .font(.caption2)
                .foregroundStyle(.tertiary)
        }
    }
}

struct TodayCostWidget: Widget {
    let kind: String = WidgetKinds.todayCost

    var body: some WidgetConfiguration {
        StaticConfiguration(kind: kind, provider: TodayCostProvider()) { entry in
            TodayCostWidgetView(entry: entry)
        }
        .configurationDisplayName("Today")
        .description("Today's Claude Code spend at a glance.")
        .supportedFamilies([.systemSmall])
        .contentMarginsDisabled()
    }
}
