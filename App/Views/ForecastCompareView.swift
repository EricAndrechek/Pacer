import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// 0.9's "Compare models", opened from a limit's forecast chip: the limit's line as the pace card
/// draws it, each drawn model's line from now to where it has the limit at the reset, and every
/// model in one list, best first, each a row that draws or hides its line.
///
/// Its whole job is how sure each one is, so the ranges stand here directly (AGENTS.md, "Forecasts
/// and estimates"). Every number is the daemon's (`ForecastComparison`).
struct ForecastCompareView: View {
    let account: String?
    let window: String

    @State private var said = Answer<ForecastComparison>()
    /// Nothing shows it: it is what the limit's line need not ask for again, as the card's.
    @State private var lines = PaceLines()
    /// The models drawn: this sheet's only, never kept.
    @State private var drawn = ForecastComparison.Lines.Selection()

    private var question: ForecastComparison.Question { .init(account: account, window: window) }

    var body: some View {
        // Read here, by value, and handed in: the frame's content is a closure that it calls later,
        // and a read in there would not redraw the sheet (AGENTS.md, "SwiftUI state and data flow").
        let question = self.question, drawn = self.drawn, trouble = said.trouble
        let now = PacerViewClock.minute.now
        // An answer about another limit is never drawn as this one's.
        let comparison = said.isOfAnother ? nil : said.shown.flatMap { $0.question == question ? $0 : nil }
        PacerModalContent(
            title: comparison?.title ?? ForecastComparison.title(nil),
            subtitle: comparison?.subtitle,
            minWidth: 600, idealWidth: 660, minHeight: 480, idealHeight: 620
        ) {
            if let comparison {
                ComparedModels(comparison: comparison, drawn: drawn, now: now) { id in
                    self.drawn.toggle(id)
                }
            } else {
                FirstAnswer(trouble: trouble)
            }
        }
        .reads($said, on: [.limits], for: question, atMostEvery: .seconds(5)) {
            try await ForecastComparison($0, $1, lines: lines)
        }
        // The defaults follow the list until a click; after it, the clicks stay.
        .onChange(of: comparison?.rules, initial: true) { _, rules in
            if let rules { self.drawn.follow(rules, key: question.key) }
        }
    }
}

/// The chart, the line about it, and the list.
private struct ComparedModels: View {
    let comparison: ForecastComparison
    let drawn: ForecastComparison.Lines.Selection
    let now: Date
    let onToggle: (String) -> Void

    var body: some View {
        if comparison.rules.isEmpty {
            Text(comparison.whyNothing)
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, minHeight: 200)
        } else {
            VStack(alignment: .leading, spacing: 16) {
                if let chart = comparison.chart(at: now, drawing: drawn.ids) {
                    PaceChartView(data: chart, style: .detailed).frame(height: 240)
                }
                if let why = comparison.whyNoneShown {
                    Text(why)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                // Above the list: it is about the lines.
                Text(comparison.legend)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                list
            }
        }
    }

    private static let atResetWidth: CGFloat = 110
    private static let missWidth: CGFloat = 150

    private var list: some View {
        let rules = comparison.rules
        return VStack(alignment: .leading, spacing: 0) {
            if drawn.isFull {
                Text(ForecastComparison.Lines.capNote)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 10)
                    .padding(.bottom, 6)
            }
            // The right-hand heading names the cycles every number covers, once, so no row has to.
            HStack(spacing: 10) {
                Text("MODEL")
                Spacer(minLength: 8)
                Text(ForecastComparison.atResetTitle)
                    .frame(width: Self.atResetWidth, alignment: .trailing)
                    .help(ForecastComparison.atResetHelp)
                Text(comparison.missTitle)
                    .lineLimit(1)
                    .frame(width: Self.missWidth, alignment: .trailing)
                    .help(comparison.missHelp)
            }
            .font(.system(size: 9, weight: .semibold, design: .rounded))
            .foregroundStyle(.tertiary)
            .tracking(0.5)
            .padding(.horizontal, 10)
            .padding(.bottom, 4)

            ForEach(Array(rules.enumerated()), id: \.element.id) { index, rule in
                let isDrawn = drawn.contains(rule.id)
                RuleRow(
                    rule: rule, used: comparison.used, isDrawn: isDrawn,
                    help: ForecastComparison.Lines.rowHelp(isDrawn: isDrawn, isFull: drawn.isFull),
                    atResetWidth: Self.atResetWidth, missWidth: Self.missWidth,
                    onTap: rule.canDraw ? { onToggle(rule.id) } : nil)
                if index != rules.indices.last {
                    Divider().opacity(0.25).padding(.leading, 34)
                }
            }
        }
    }
}

/// One model: its swatch (whole when drawn, faint when not), its name and what it does, the "on
/// the dashboard" badge, where it has the limit at the reset and how far it was off before. A
/// click draws or hides its line. As 0.9's row.
private struct RuleRow: View {
    let rule: ForecastComparison.Rule
    let used: Double?
    let isDrawn: Bool
    let help: String
    let atResetWidth: CGFloat
    let missWidth: CGFloat
    let onTap: (() -> Void)?
    @State private var hovering = false

    var body: some View {
        if let onTap {
            row
                .background(hovering ? RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .fill(Color.primary.opacity(0.05)) : nil)
                .contentShape(Rectangle())
                .onTapGesture(perform: onTap)
                .onHover { hovering = $0 }
                .help(help)
                .accessibilityAddTraits(.isButton)
                .accessibilityValue(isDrawn ? "drawn" : "hidden")
                .accessibilityAction(named: help, onTap)
        } else {
            row
        }
    }

    @ViewBuilder
    private var marker: some View {
        if !rule.canDraw {
            Color.clear.frame(width: 14, height: 4)
        } else {
            RoundedRectangle(cornerRadius: 2)
                .fill(rule.color.opacity(isDrawn ? 1 : 0.2))
                .frame(width: 14, height: 4)
        }
    }

    private var row: some View {
        HStack(spacing: 10) {
            marker
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 8) {
                    Text(rule.name)
                        .font(.system(size: 13, weight: rule.isShown ? .semibold : .regular))
                    if rule.isShown {
                        Text("on the dashboard")
                            .font(.system(size: 10, weight: .semibold))
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(Capsule().fill(rule.color.opacity(0.18)))
                            .foregroundStyle(rule.color)
                    }
                }
                if let note = rule.note {
                    Text(note)
                        .font(.system(size: 10))
                        .foregroundStyle(.tertiary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 8)
            HStack(spacing: 4) {
                Text(rule.atResetText(used: used))
                    .foregroundStyle(.secondary)
                if let range = rule.rangeText {
                    Text(range).foregroundStyle(.tertiary)
                }
            }
            .font(.system(size: 12).monospacedDigit())
            .frame(width: atResetWidth, alignment: .trailing)
            Text(rule.missText)
                .font(.system(size: rule.hasRecord ? 12 : 11).monospacedDigit())
                .foregroundStyle(rule.hasRecord ? HierarchicalShapeStyle.secondary : .tertiary)
                .frame(width: missWidth, alignment: .trailing)
        }
        .padding(.vertical, 7)
        .padding(.horizontal, 10)
        .background(
            rule.isShown
                ? RoundedRectangle(cornerRadius: 7, style: .continuous).fill(rule.color.opacity(0.07))
                : nil
        )
    }
}
