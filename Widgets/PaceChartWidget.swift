import WidgetKit
import SwiftUI
import PacerCore
import PacerUI

/// Cycle-anchored pace chart widget. The chart itself is the shared
/// `PacerUI.PaceChartView` — exact same SwiftUI view the dashboard's
/// `PaceChartCard` renders, so the widgets are pixel-identical to the
/// app card. This file is just family-aware layout scaffolding.

private extension WidgetLimit {
    /// Of the number shown: an estimate's, while it holds.
    var band: PaceBand? {
        guard case .running = state, let shown else { return nil }
        return PaceBand(usedPct: shown, paceEndPct: evenPercent)
    }
}

struct PaceChartWidgetView: View {
    let entry: LimitsEntry
    /// Screenshot/preview override — `widgetFamily` is a read-only environment
    /// value at runtime, so the headless capture harness can't inject a family.
    /// Left nil in the real widget, where the environment drives the layout.
    var forcedFamily: WidgetFamily? = nil
    @Environment(\.widgetFamily) private var family

    var body: some View {
        switch forcedFamily ?? family {
        case .systemSmall:  small
        case .systemLarge:  large
        default:            medium
        }
    }

    /// Title for the dual-window header / fallback. Single-window
    /// configurations use a tighter title in the small/medium layouts
    /// where the title bar IS the only header.
    private var dualTitle: String { "RATE-LIMIT PACE" }

    /// No window has anything to show — neither a chart nor an idle
    /// reading. Drives the single cold-start empty state in medium/large.
    private var hasNoReadings: Bool {
        entry.limits.all.allSatisfy { $0.state == .unread }
    }

    /// Max window rows the large canvas renders legibly. 5h + 7d + up to two
    /// scoped windows; charts stay readable at this density and beyond it the
    /// per-row height collapses.
    private static let largeRowCap = 4

    /// The bare used % shown for an idle window — a reading exists but no
    /// pace target to divide against (no anchored cycle), so just the
    /// number, in `paceFraction`'s numeral styling. See #100.
    @ViewBuilder
    private func idleNumber(_ used: Double, large: Bool = false) -> some View {
        Text(pacerWholePercent(used))
            .font(.system(size: large ? 22 : 16, weight: .semibold, design: .rounded))
            .monospacedDigit()
            .foregroundStyle(.secondary)
    }

    @ViewBuilder
    private var small: some View {
        // Small physically can't fit two charts, so it renders the single
        // primary window. Default primary is 5-hour — the cycle people hit
        // first and watch most.
        let target = entry.left
        VStack(alignment: .leading, spacing: 4) {
            WidgetTitleBar(
                title: "\(target.label.uppercased()) PACE",
                dotColor: target.state == .over ? .secondary : target.band?.color
            ) {
                switch target.state {
                case .running:
                    paceFraction(target, compact: true)
                case .idle(let percent): idleNumber(percent)
                case .over, .unread: EmptyView()
                }
            }
            switch target.state {
            case .running(_, let resetsAt, _):
                // Caption sits between the title bar and the chart so it
                // gets the full column width (~134pt) instead of fighting
                // for space below the chart's `maxHeight: .infinity`.
                // `compact: true` shortens "in 2 hr. · 10:23 AM" to
                // "in 2h · 10p" so the 7-day form (~22 chars) clears the
                // single-line budget on a 158pt small canvas.
                pacerWidgetResetCaption(resetsAt: resetsAt, durationSeconds: target.duration, compact: true,
                                        at: target.moment)
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
                    .lineLimit(2)
                chart(target, style: .compact)
            case .over:
                WidgetEmptyState(message: "Cycle reset. Awaiting fresh sample.")
            case .idle:
                WidgetEmptyState(message: "No usage yet. The window starts when you next use Claude.")
            case .unread:
                WidgetEmptyState(message: "Waiting for the first rate-limit reading.")
            }
        }
        .padding(WidgetStyle.smallPad)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .containerBackground(widgetCardBackground, for: .widget)
        .pacerWidgetTapURL(WidgetKinds.paceChart)
    }

    @ViewBuilder
    private var medium: some View {
        VStack(alignment: .leading, spacing: 6) {
            WidgetTitleBar(title: dualTitle)
            if hasNoReadings {
                WidgetEmptyState(message: "Waiting for the first rate-limit reading.")
            } else {
                // Medium is the two-card layout: the primary and secondary
                // windows side by side. Pick e.g. 5h + Fable to swap the second card.
                HStack(alignment: .top, spacing: 12) {
                    column(entry.left)
                    if let right = entry.right {
                        Divider()
                        column(right)
                    }
                }
            }
        }
        .padding(WidgetStyle.mediumPad)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .containerBackground(widgetCardBackground, for: .widget)
        .pacerWidgetTapURL(WidgetKinds.paceChart)
    }

    @ViewBuilder
    private var large: some View {
        let shown = entry.limits.all.prefix(Self.largeRowCap)
        // >2 rows can't each keep the full detailed-chart height, so the whole
        // stack goes compact.
        let dense = shown.count > 2
        let overflow = entry.limits.all.count - shown.count
        VStack(alignment: .leading, spacing: dense ? 6 : 10) {
            WidgetTitleBar(title: dualTitle) {
                if overflow > 0 {
                    Text("+\(overflow)")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.secondary)
                }
            }
            if hasNoReadings {
                WidgetEmptyState(message: "Waiting for the first rate-limit reading.")
            } else {
                ForEach(shown) { limit in
                    if limit.id != shown.first?.id { Divider() }
                    largeRow(limit, dense: dense)
                }
            }
        }
        .padding(WidgetStyle.largePad)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .containerBackground(widgetCardBackground, for: .widget)
        .pacerWidgetTapURL(WidgetKinds.paceChart)
    }

    @ViewBuilder
    private func column(_ limit: WidgetLimit) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 4) {
                Circle()
                    .fill(limit.band?.color ?? .secondary)
                    .frame(width: 6, height: 6)
                Text(limit.label)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Spacer()
            }
            switch limit.state {
            case .running(_, let resetsAt, _):
                paceFraction(limit, compact: true, read: limit.readBeside)
                // Caption goes above the chart so it has the column's
                // full width (~148pt at medium) instead of being squeezed
                // by the chart filling vertically below. Compact format
                // keeps the 7-day form ("resets in 4d · Mon 3p", ~22
                // chars) inside the column width budget.
                pacerWidgetResetCaption(resetsAt: resetsAt, durationSeconds: limit.duration, compact: true,
                                        at: limit.moment)
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
                    .lineLimit(2)
                chart(limit, style: .compact)
            case .over:
                Text("cycle reset · awaiting sample")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                Spacer(minLength: 0)
            case .idle(let percent):
                idleNumber(percent)
                Text("idle · no usage yet")
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
                    .lineLimit(2)
                Spacer(minLength: 0)
            case .unread:
                Text("collecting…")
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
                Spacer(minLength: 0)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private func largeRow(_ limit: WidgetLimit, dense: Bool) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                // The active scoped window's dot is drawn in the accent color so it
                // reads as "in effect" without a jargon label; the band-coloured %
                // beside it still carries urgency.
                Circle()
                    .fill(limit.isScoped && limit.isActive ? Color.accentColor : limit.band?.color ?? .secondary)
                    .frame(width: 7, height: 7)
                Text(limit.label)
                    .font((dense ? Font.caption : Font.subheadline).weight(.semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                Spacer()
                switch limit.state {
                case .running:
                    paceFraction(limit, compact: dense, read: limit.readBeside)
                case .idle(let percent): idleNumber(percent, large: !dense)
                case .over, .unread: EmptyView()
                }
            }
            switch limit.state {
            case .running(_, let resetsAt, _):
                // Large widget gets the dashboard treatment — axes and
                // full label typography. With `.detailed` the chart
                // looks identical to the app card; dense stacks drop to
                // `.compact` so every row keeps a legible height.
                chart(limit, style: dense ? .compact : .detailed)
                pacerWidgetResetCaption(resetsAt: resetsAt, durationSeconds: limit.duration, compact: dense,
                                        at: limit.moment)
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            case .over:
                Text("Cycle reset · awaiting first sample")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                Spacer(minLength: 0)
            case .idle:
                Text("No usage yet — the window starts when you next use Claude.")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                Spacer(minLength: 0)
            case .unread:
                Text("collecting…")
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
            }
        }
        .frame(maxHeight: .infinity)
    }

    @ViewBuilder
    private func chart(_ limit: WidgetLimit, style: PaceChartView.Style) -> some View {
        if let line = PaceChartView.Data(limit) {
            PaceChartView(data: line, style: style)
                .frame(maxHeight: .infinity)
        }
    }

    /// "38% / 45%" — used vs theoretical pace endpoint, color-banded. An estimate is whole too
    /// (`WidgetLimit.estimate`), and `read` ("read 37%") follows it, muted, where the caller has room.
    @ViewBuilder
    private func paceFraction(_ limit: WidgetLimit, compact: Bool, read: String? = nil) -> some View {
        let used = limit.shown ?? 0
        let pace = limit.evenPercent
        HStack(alignment: .firstTextBaseline, spacing: 2) {
            PacerMeterValue(used, isEstimate: false, color: PaceBand(usedPct: used, paceEndPct: pace).color)
                .font(.system(size: compact ? 16 : 22, weight: .semibold, design: .rounded))
            Text("/")
                .font(.system(size: compact ? 11 : 14))
                .foregroundStyle(.tertiary)
            Text(pacerWholePercent(pace))
                .font(.system(size: compact ? 11 : 14, weight: .medium, design: .rounded))
                .monospacedDigit()
                .foregroundStyle(.secondary)
            if let read {
                Text(read)
                    .font(.caption2)
                    .monospacedDigit()
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .padding(.leading, 3)
            }
        }
        // Beside a title that is too long for both, the title gives way: "25%" on two lines reads
        // as another number.
        .fixedSize()
    }
}

// MARK: - Configuration

struct PaceChartWidget: Widget {
    let kind: String = WidgetKinds.paceChart

    var body: some WidgetConfiguration {
        // `AppIntentConfiguration` swaps the static layout for a user-
        // editable one: long-press the widget → "Edit Widget" → window
        // picker.
        AppIntentConfiguration(
            kind: kind,
            intent: PaceChartConfigurationIntent.self,
            provider: LimitsProvider<PaceChartConfigurationIntent>(kind: WidgetKinds.paceChart)
        ) { entry in
            PaceChartWidgetView(entry: entry)
        }
        // Display name matches the dashboard card's title verbatim
        // ("Rate-limit pace") so the picker hits the user's existing
        // mental model — this is the dashboard's signature view, not
        // a separate concept.
        .configurationDisplayName("Rate-limit pace")
        // Literal description — no interpolation; learned the hard way
        // that LocalizedStringKey + interpolation crashes the bundle on
        // launch. See `Widgets/TopProjectsWidget.swift` history.
        .description("Your usage line traced against the dashed pace target. The 5-hour and 7-day windows, plus any per-model windows in the large size.")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
        // Opt out of the system's default ~16pt content margin so our
        // own `WidgetStyle.*Pad` is the only inset. Without this, every
        // widget got system-padding + ours stacked, leaving content
        // visibly cramped vs first-party widgets that hug the canvas.
        .contentMarginsDisabled()
    }
}
