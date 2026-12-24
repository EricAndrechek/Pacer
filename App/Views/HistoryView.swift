import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The History tab: what was used in a range, the last year as a heatmap, the last twelve months,
/// and the most expensive days.
///
/// The range in the header is that of the first card and of the top days. A year of days and a
/// year of months are what the two cards between them are for, so those stay what they are.
struct HistoryView: View {
    @AppStorage("pacer.history.range", store: PacerSettings.store) private var range = TimeRange.all
    @State private var page = ProjectsPageState.shared
    @State private var history = Answer<History>()
    @State private var modalRoot: PacerModalDestination?
    @State private var collectionsSheet: CollectionsSheet?

    var body: some View {
        // Read here and captured, not read inside the scaffold's stored closure (AGENTS.md).
        let range = self.range, filter = page.collectionFilter, history = self.history
        let _ = collectionsSheet?.id
        PageScaffold(
            "History",
            subtitle: "Totals, activity, and your most expensive days.",
            trailing: {
                Picker("Time range", selection: $range) {
                    ForEach(TimeRange.allCases) { Text($0.shortLabel).tag($0) }
                }
                .pickerStyle(.segmented)
                .pacerDenseControl()
                .labelsHidden()
            }
        ) {
            if let shown = history.shown {
                HistoryCards(
                    history: shown, filter: filter, isOfAnother: history.isOfAnother,
                    openCollections: { collectionsSheet = .init(mode: $0) },
                    openDay: { day in
                        Log.write("Navigation", "open day \(day)")
                        modalRoot = .day(day)
                    })
            } else {
                FirstAnswer(trouble: history.trouble)
            }
        }
        .pacerModalNavigation(modalRoot, root: $modalRoot)
        .collectionsSheet($collectionsSheet)
        .reads(
            $history, on: [.usage, .accounts, .projects, .settings],
            for: History.Question(
                account: UsageScope.shared.accountId, range: range, collection: filter.isEmpty ? nil : filter),
            // Nobody sees a year move from one second to the next: a request moves the last day
            // of it by a hair, and all of it is 630 kB to ask for and to draw. What somebody
            // changed here (a collection) is a setting, and that is there at once.
            atMostEvery: .seconds(30), butSoonOn: [.settings]
        ) { try await History($0, $1) }
    }
}

private struct HistoryCards: View {
    let history: History
    let filter: String
    let isOfAnother: Bool
    let openCollections: (CollectionsSheet.Mode) -> Void
    let openDay: (String) -> Void

    var body: some View {
        // One that is gone counts as none. The daemon answers for all projects then.
        let selected = history.collections.contains { $0.id == filter } ? filter : ""
        PacerCollectionFilterBar(
            chips: history.collections, selection: selected,
            onSelect: { ProjectsPageState.shared.collectionFilter = $0 },
            onNew: { openCollections(.new) }, onManage: { openCollections(.manage) })
        Group {
            summary
            HeatmapCard(year: history.year, openDay: openDay)
            months
            TopDaysCard(days: history.days, openDay: openDay)
        }
        .opacity(isOfAnother ? 0.5 : 1)
    }

    @ViewBuilder
    private var summary: some View {
        if let model = history.summary {
            PacerSummaryCard(title, model: model)
        } else {
            PacerCard(title) {
                Text(history.range == .all
                     ? "No history yet — start using Claude Code and Pacer will catch up."
                     : "No activity in this range. Try widening the time window.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
        }
    }

    /// Of the answer and not of the picker, which is ahead of it for a moment.
    private var title: String {
        switch history.range {
        case .sevenDays:  "Last 7 days"
        case .thirtyDays: "Last 30 days"
        case .ninetyDays: "Last 90 days"
        case .oneYear:    "Last 12 months"
        case .all:        "Lifetime"
        }
    }

    private var months: some View {
        PacerCard("Last 12 months", trailing: {
            if !history.months.isEmpty {
                HStack(spacing: 4) {
                    PacerPricePendingMark(models: history.months.pricePendingModels)
                    Text("total \(pacerCost(history.monthsCost))")
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.secondary)
                        .help(pacerCostExact(history.monthsCost))
                }
            }
        }) {
            if history.months.isEmpty {
                Text("No monthly history yet.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .frame(height: 200)
            } else {
                // A dozen have room for their totals, and from month to month is what one reads.
                PacerStackedPartChart(history.months, kind: .month, annotating: history.months.count)
                    .accessibilityLabel("Cost by month for the last 12 months")
            }
        }
    }
}
