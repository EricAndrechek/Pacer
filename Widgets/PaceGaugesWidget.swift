import WidgetKit
import SwiftUI
import PacerCore
import PacerUI

/// At-a-glance rate-limit gauges. Small family: just the 5h gauge.
/// Medium: 5h + 7d side by side. Both surface the same data the
/// dashboard's `PaceChartCard` does, just compressed for widget canvas.
///
/// Color band tracks `PacerCore.UsageBand` (green/yellow/orange/red at
/// 50/75/90 thresholds) so the visual matches the menu-bar glyph and
/// Settings-tab thresholds.

struct PaceGaugesWidgetView: View {
    let entry: LimitsEntry
    /// Screenshot/preview override — `widgetFamily` is read-only at runtime, so
    /// the headless capture harness can't inject a family. nil in the real
    /// widget, where the environment drives the layout.
    var forcedFamily: WidgetFamily? = nil
    @Environment(\.widgetFamily) private var family

    var body: some View {
        switch forcedFamily ?? family {
        case .systemSmall: small
        case .systemLarge: large
        default:           medium
        }
    }

    /// Up to four per-model windows beside 5h and 7d: a clean 3×2 grid at most.
    private static let largeGaugeCap = 6

    @ViewBuilder
    private var large: some View {
        let cells = entry.limits.all.prefix(Self.largeGaugeCap)
        // Anthropic reports a handful of windows, not a dozen: the common
        // shape is 5h + 7d, sometimes with one per-model cap. At three or
        // fewer the grid is a single row, and sizing every ring for the
        // crowded case left that row hugging the top of the widget with two
        // thirds of it empty — a card that looks like it failed to load.
        //
        // So the rings take the room they are given. Same layout, same grid,
        // one number that follows the window count.
        // 92 is the largest ring that still lets three sit across a large
        // widget (3 × 92 + 2 × 12 of spacing clears the content width). Going
        // bigger reflowed them to 2 + 1 and looked worse than the problem.
        let singleRow = cells.count <= 3
        let ring: CGFloat = singleRow ? 92 : 74
        VStack(alignment: .leading, spacing: 10) {
            WidgetTitleBar(title: "RATE LIMITS")
            LazyVGrid(
                columns: [GridItem(.adaptive(minimum: 92, maximum: .infinity), spacing: 12)],
                alignment: .leading, spacing: 14
            ) {
                ForEach(cells) { gaugeCell($0, ring: ring) }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity,
                   alignment: singleRow ? .center : .top)
        }
        .padding(WidgetStyle.largePad)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .containerBackground(widgetCardBackground, for: .widget)
        .pacerWidgetTapURL(WidgetKinds.paceGauges)
    }

    @ViewBuilder
    private func gaugeCell(_ limit: WidgetLimit, ring: CGFloat) -> some View {
        VStack(spacing: 6) {
            HStack(spacing: 4) {
                // Accent dot marks the scoped window currently in effect; the
                // others have the band color. No jargon label.
                Circle()
                    .fill(limit.isScoped && limit.isActive ? Color.accentColor : dotColor(for: limit) ?? .secondary)
                    .frame(width: 6, height: 6)
                Text(limit.label)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                readLabel(limit)
            }
            ringGauge(for: limit, lineWidth: ring > 80 ? 10 : 8, labelSize: ring > 80 ? 24 : 20)
                .frame(width: ring, height: ring)
            resetCaption(limit)
        }
        .frame(maxWidth: .infinity)
    }

    @ViewBuilder
    private var small: some View {
        // Small can't fit two ring gauges legibly, so it renders the single
        // primary window (default 5-hour ⇒ unchanged).
        let target = entry.left
        VStack(alignment: .leading, spacing: 0) {
            WidgetTitleBar(title: "\(target.label.uppercased()) LIMIT", dotColor: dotColor(for: target))
            Spacer(minLength: 4)
            // Bigger gauge to claim the small canvas — was 70x70, now
            // expands with the available width and keeps a tight 6pt
            // ring stroke for readability.
            HStack {
                Spacer()
                ringGauge(for: target, lineWidth: 9, labelSize: 26)
                    .frame(width: 96, height: 96)
                Spacer()
            }
            Spacer(minLength: 2)
            resetCaption(target)
                .frame(maxWidth: .infinity, alignment: .center)
        }
        .padding(WidgetStyle.smallPad)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .containerBackground(widgetCardBackground, for: .widget)
        .pacerWidgetTapURL(WidgetKinds.paceGauges)
    }

    @ViewBuilder
    private var medium: some View {
        // Medium is the two-gauge layout: the primary and secondary windows
        // side by side. Pick e.g. 5h + Fable to swap the second gauge.
        VStack(alignment: .leading, spacing: 6) {
            WidgetTitleBar(title: "RATE LIMITS")
            HStack(spacing: 14) {
                gaugeColumn(entry.left)
                if let right = entry.right {
                    Divider()
                    gaugeColumn(right)
                }
            }
            .frame(maxHeight: .infinity)
        }
        .padding(WidgetStyle.mediumPad)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .containerBackground(widgetCardBackground, for: .widget)
        .pacerWidgetTapURL(WidgetKinds.paceGauges)
    }

    @ViewBuilder
    private func gaugeColumn(_ limit: WidgetLimit) -> some View {
        VStack(spacing: 6) {
            HStack(spacing: 4) {
                Circle()
                    .fill(dotColor(for: limit) ?? .secondary)
                    .frame(width: 6, height: 6)
                Text(limit.label)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                readLabel(limit)
            }
            ringGauge(for: limit, lineWidth: 8, labelSize: 22)
                .frame(width: 78, height: 78)
            resetCaption(limit)
        }
        .frame(maxWidth: .infinity)
    }

    /// Shared `PacerUI.CircularGauge` — same primitive the dashboard
    /// uses, identical geometry/coloring per UsageBand. No reading draws its
    /// "—" state, not a dimmed 0%: an account seen before its first reading
    /// has not used nothing (#241). An estimate draws the reading solid and
    /// itself as a lighter tail, the label its number, whole as every number
    /// of a widget (`WidgetLimit.estimate`).
    private func ringGauge(for limit: WidgetLimit, lineWidth: CGFloat, labelSize: CGFloat) -> some View {
        CircularGauge(
            reading: limit.percent, estimate: limit.estimate, lineWidth: lineWidth,
            labelFont: .system(size: labelSize, weight: .semibold, design: .rounded),
            estimateIsWhole: true)
    }

    /// "· read 42%" after a limit's name, muted, when its number is an estimate (#318). Not on the
    /// small canvas, whose title bar has no room.
    @ViewBuilder
    private func readLabel(_ limit: WidgetLimit) -> some View {
        if let read = limit.readBeside {
            Text("· \(read)")
                .font(.caption2)
                .monospacedDigit()
                .foregroundStyle(.tertiary)
                .lineLimit(1)
        }
    }

    /// Of the number shown.
    private func dotColor(for limit: WidgetLimit) -> Color? {
        limit.shown.map { UsageBand(percentage: $0).color }
    }

    /// Via the shared `pacerWidgetResetCaption`: the countdown keeps itself
    /// current between timeline refreshes (#318).
    private func caption(_ limit: WidgetLimit, compact: Bool) -> Text {
        switch limit.state {
        case .unread: Text("no reading yet")
        // The server names no reset until the window is used.
        case .idle: Text("no data")
        case .over: Text("cycle reset")
        case .running(_, let resetsAt, _):
            pacerWidgetResetCaption(resetsAt: resetsAt, durationSeconds: limit.duration, compact: compact,
                                    at: limit.moment)
        }
    }

    /// The caption at whichever detail level survives the width on offer: the
    /// large widget's three-across grid has room for the compact one only.
    @ViewBuilder
    private func resetCaption(_ limit: WidgetLimit) -> some View {
        ViewThatFits(in: .horizontal) {
            ForEach([false, true], id: \.self) { compact in
                caption(limit, compact: compact)
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .fixedSize(horizontal: true, vertical: false)
            }
        }
    }
}

struct PaceGaugesWidget: Widget {
    let kind: String = WidgetKinds.paceGauges

    var body: some WidgetConfiguration {
        AppIntentConfiguration(
            kind: kind,
            intent: PaceGaugesConfigurationIntent.self,
            provider: LimitsProvider<PaceGaugesConfigurationIntent>(kind: WidgetKinds.paceGauges)
        ) { entry in
            PaceGaugesWidgetView(entry: entry)
        }
        .configurationDisplayName("Rate limits")
        .description("Claude Code rate-limit usage — the 5-hour and 7-day windows, plus any per-model windows in the large size.")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
        .contentMarginsDisabled()
    }
}
