import WidgetKit
import SwiftUI
import Charts
import PacerCore
import PacerUI

/// Top projects by cost over the last N days, rendered as a horizontal
/// bar chart with cost labels. Answers "where's my Claude budget
/// actually going" at a glance — the existing daily-cost widget shows
/// the *what* (a sum), this surfaces the *where*.
///
/// Bars are normalized against the top project's
/// cost so a heavy week stays readable.
///
/// 30-min refresh: this view rarely changes inside a single hour, so a
/// shorter cadence would just burn the widget budget for visually
/// identical updates.

// Constants inside the struct namespace rather than at file scope —
// file-scope `private let`s referenced from a Widget's `body` getter
// crashed the extension on launch (every Pacer widget invisible in
// the gallery, multiple PacerWidgets-*.ips reports all pinned to
// `TopProjectsWidget.body.getter`). Static constants nested in the
// struct sidestep whatever runtime path the file-scoped-let was
// tripping in the sandboxed extension's `body` evaluation, and we
// don't lose anything by scoping them to the widget that uses them.
private enum K {
    static let mediumRowCount = 4
    static let largeRowCount = 6
}

struct TopProjectsEntry: TimelineEntry {
    enum Content {
        /// All that cost anything, the dearest first.
        case top([WidgetUsage.Project])
        /// The one that the widget was set to.
        case one(name: String, WidgetUsage.Days)
        /// It was set by Pacer 0.9, and nobody can tell which of several it meant.
        case several(name: String)
    }

    let date: Date
    let range: LookbackRangeOption
    let content: Content
    let isKnown: Bool

    init(_ drawing: WidgetDrawing, range: LookbackRangeOption, project: String?, at date: Date) {
        self.date = date
        self.range = range
        let usage = drawing.usage(at: date)
        isKnown = usage.isKnown
        content = switch project.map({ WidgetProjectChoice($0, in: drawing.file) }) {
        case .one(let project): .one(name: project.name, usage.days(range.days, of: project.id))
        case .several(let name): .several(name: name)
        case .gone, nil: .top(usage.projects(inLast: range.days))
        }
    }
}

struct TopProjectsProvider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> TopProjectsEntry {
        let now = PacerClock.now
        return TopProjectsEntry(
            WidgetDrawing(file: .invented(at: now), account: nil, now: now), range: .days7, project: nil, at: now)
    }

    func snapshot(for configuration: TopProjectsConfigurationIntent, in context: Context) async -> TopProjectsEntry {
        let drawing = WidgetDrawing()
        return drawing.snapshot(of: WidgetKinds.topProjects, context) {
            TopProjectsEntry(drawing, range: configuration.range, project: configuration.pinnedProject?.id, at: $0)
        }
    }

    func timeline(for configuration: TopProjectsConfigurationIntent, in context: Context) async -> Timeline<TopProjectsEntry> {
        let drawing = WidgetDrawing()
        let widget = PlacedWidget(
            kind: WidgetKinds.topProjects, size: WidgetSize(context.family), days: configuration.range.days,
            project: configuration.pinnedProject?.id)
        return drawing.timeline(of: widget, context, again: 1800) {
            TopProjectsEntry(drawing, range: configuration.range, project: configuration.pinnedProject?.id, at: $0)
        }
    }
}

// MARK: - Views

struct TopProjectsWidgetView: View {
    let entry: TopProjectsEntry
    /// For a render off-screen, where the environment has none.
    var forcedFamily: WidgetFamily? = nil
    @Environment(\.widgetFamily) private var widgetFamily

    private var family: WidgetFamily { forcedFamily ?? widgetFamily }

    var body: some View {
        Group {
            switch entry.content {
            case .top(let projects): topNList(projects)
            case .one(let name, let cost): focusCard(name, cost)
            case .several(let name):
                VStack(alignment: .leading, spacing: 6) {
                    WidgetTitleBar(title: name.uppercased())
                    WidgetEmptyState(message: "Several projects have this name. Edit the widget to choose one.")
                }
            }
        }
        .padding(family == .systemLarge ? WidgetStyle.largePad : WidgetStyle.mediumPad)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .containerBackground(widgetCardBackground, for: .widget)
        .pacerWidgetTapURL(WidgetKinds.topProjects)
    }

    // MARK: Top-N (no project pinned)

    @ViewBuilder
    private func topNList(_ projects: [WidgetUsage.Project]) -> some View {
        let shown = projects.prefix(family == .systemLarge ? K.largeRowCount : K.mediumRowCount)
        VStack(alignment: .leading, spacing: family == .systemLarge ? 8 : 6) {
            header(projects.reduce(0) { $0 + $1.costUSD })
            if shown.isEmpty {
                WidgetEmptyState(message: entry.isKnown ? "No project activity in the \(entry.range.longLabel)." : "No data yet.")
            } else {
                VStack(spacing: family == .systemLarge ? 6 : 5) {
                    ForEach(shown) { project in
                        bar(for: project, of: max(shown[0].costUSD, 1))
                    }
                }
                .frame(maxHeight: .infinity, alignment: .top)
                if family == .systemLarge {
                    Spacer(minLength: 0)
                    Divider()
                    footer(projects.count, more: projects.count - shown.count)
                }
            }
        }
    }

    @ViewBuilder
    private func header(_ totalUSD: Double) -> some View {
        WidgetTitleBar(title: "TOP PROJECTS · \(entry.range.shortLabel)") {
            Text(entry.isKnown ? pacerCost(totalUSD) : "—")
                .font(.system(family == .systemLarge ? .title3 : .subheadline, design: .rounded).weight(.semibold))
                .monospacedDigit()
        }
    }

    @ViewBuilder
    private func footer(_ count: Int, more: Int) -> some View {
        HStack {
            Text("\(count) active project\(count == 1 ? "" : "s")")
                .font(.caption2)
                .foregroundStyle(.secondary)
            Spacer()
            if more > 0 {
                Text("+\(more) more")
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
            }
        }
    }

    private func bar(for project: WidgetUsage.Project, of dearestUSD: Double) -> some View {
        HStack(spacing: 8) {
            Text(project.name)
                .font(.caption.weight(.medium))
                .lineLimit(1)
                .truncationMode(.middle)
                .frame(width: WidgetStyle.labelColumnWidth, alignment: .leading)
            WidgetProgressBar(fraction: project.costUSD / dearestUSD, height: family == .systemLarge ? 9 : 8)
            Text(pacerCost(project.costUSD))
                .font(.caption.weight(.medium))
                .monospacedDigit()
                .foregroundStyle(.secondary)
                .frame(minWidth: WidgetStyle.costColumnWidth, alignment: .trailing)
        }
    }

    // MARK: Pinned-project focus card

    @ViewBuilder
    private func focusCard(_ name: String, _ cost: WidgetUsage.Days) -> some View {
        let dayCount = cost.days.count { $0.costUSD > 0 }
        VStack(alignment: .leading, spacing: family == .systemLarge ? 10 : 6) {
            // Tight header: project name on top, range chip on the
            // right, headline total below — mirrors the dashboard
            // detail-card hierarchy.
            WidgetTitleBar(title: name.uppercased()) {
                Text(entry.range.shortLabel)
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(.tertiary)
            }
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(pacerCost(cost.totalUSD))
                    .font(.system(family == .systemLarge ? .largeTitle : .title2, design: .rounded).weight(.semibold))
                    .monospacedDigit()
                Text(dayCount == 1 ? "/ 1 active day" : "/ \(dayCount) active days")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            // Sparkline of per-day spend across the range. Bars only —
            // no axes — to read at a glance like a usage pulse.
            if !cost.days.isEmpty {
                Chart(cost.days) { d in
                    BarMark(
                        x: .value("Date", d.date),
                        y: .value("Cost", d.costUSD),
                        width: .ratio(0.7)
                    )
                    .foregroundStyle(Color.accentColor.opacity(0.8))
                    .cornerRadius(2)
                }
                .chartXAxis(.hidden)
                .chartYAxis(.hidden)
                .frame(maxHeight: .infinity)
            } else {
                Text("No activity in the \(entry.range.longLabel).")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .frame(maxHeight: .infinity, alignment: .top)
            }
        }
    }
}

// MARK: - Configuration

struct TopProjectsWidget: Widget {
    let kind: String = WidgetKinds.topProjects

    var body: some WidgetConfiguration {
        AppIntentConfiguration(
            kind: kind,
            intent: TopProjectsConfigurationIntent.self,
            provider: TopProjectsProvider()
        ) { entry in
            TopProjectsWidgetView(entry: entry)
        }
        .configurationDisplayName("Top projects")
        // Literal string — no interpolation. `WidgetConfiguration.description(_:)`
        // takes `LocalizedStringKey`, and interpolating into it asserts
        // at extension launch.
        .description("Project breakdown over a configurable lookback. Pin a single project to focus on its daily spend.")
        .supportedFamilies([.systemMedium, .systemLarge])
        .contentMarginsDisabled()
    }
}
