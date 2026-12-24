import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The Models tab: how much each model was used in a range, day by day, and all of them as a
/// table. Versions can be taken together as a class.
struct ModelsView: View {
    @AppStorage("pacer.models.range", store: PacerSettings.store) private var range = TimeRange.ninetyDays
    @AppStorage("pacer.models.grouping", store: PacerSettings.store) private var grouping = ModelGrouping.none
    @State private var used = Answer<ModelsUsed>()
    @State private var modalRoot: PacerModalDestination?

    var body: some View {
        // Read here and captured, not read inside the scaffold's stored closure (AGENTS.md).
        let range = self.range, grouping = self.grouping, used = self.used
        PageScaffold(
            "Models",
            subtitle: "How traffic splits across Claude models.",
            trailing: {
                HStack(spacing: 10) {
                    Picker("Group by", selection: $grouping) {
                        ForEach(ModelGrouping.allCases) { Text($0.label).tag($0) }
                    }
                    Picker("Time range", selection: $range) {
                        ForEach(TimeRange.allCases) { Text($0.shortLabel).tag($0) }
                    }
                }
                .pickerStyle(.segmented)
                .pacerDenseControl()
                .labelsHidden()
            }
        ) {
            if let shown = used.shown {
                ModelsCards(split: shown.split(grouping), grouping: grouping) { day in
                    Log.write("Navigation", "open day \(day)")
                    modalRoot = .day(day)
                }
                .opacity(used.isOfAnother ? 0.5 : 1)
            } else {
                FirstAnswer(trouble: used.trouble)
            }
        }
        .pacerModalNavigation(modalRoot, root: $modalRoot)
        // Days of every model, of which a request moves the last one by a hair: asked every half
        // minute while agents work, as History and Projects are (12 times a minute before). Whose
        // the days are is there at once.
        .reads($used, on: [.usage, .accounts],
               for: ModelsUsed.Question(account: UsageScope.shared.accountId, range: range),
               atMostEvery: .seconds(30), butSoonOn: [.accounts]) {
            try await ModelsUsed($0, $1)
        }
    }
}

private struct ModelsCards: View {
    let split: ModelsUsed.Split
    let grouping: ModelGrouping
    let openDay: (String) -> Void

    /// The ring measures what its list is sorted by. The key is that of the picker it had once,
    /// whose "tokens" and "cost" are columns.
    @AppStorage("pacer.models.metric", store: PacerSettings.store)
    private var shareColumn = UsageColumn.tokens.rawValue
    @AppStorage("pacer.models.shareSortDescending", store: PacerSettings.store)
    private var shareDescending = true
    @AppStorage("pacer.models.sortField", store: PacerSettings.store)
    private var tableColumn = UsageColumn.cost.rawValue
    @AppStorage("pacer.models.sortDescending", store: PacerSettings.store)
    private var tableDescending = true

    var body: some View {
        if split.rows.isEmpty {
            PacerCard {
                Text("No model activity in the selected range.")
                    .font(.body)
                    .foregroundStyle(.secondary)
            }
        } else {
            VStack(alignment: .leading, spacing: PacerDesign.sectionSpacing) {
                share
                ModelsTrendCard(trend: split.trend, openDay: openDay)
                table
            }
        }
    }

    private var share: some View {
        let data = PacerShareListData(
            rows: split.rows, sort: PacerUsageSort(column: shareColumn, descending: shareDescending), maxSlices: 8)
        return PacerDonutListCard(
            "Share", data: data, labelTitle: grouping.label,
            accessibilityLabel: "\(data.donut.metric.title) across models",
            onSort: { (shareColumn, shareDescending) = ($0.column, $0.descending) })
    }

    private var table: some View {
        let noun = grouping == .none ? "model" : "group", count = split.rows.count
        return PacerTableCard("All models", trailing: {
            Text("\(count) \(noun)\(count == 1 ? "" : "s")")
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
        }) {
            PacerUsageTable(
                rows: split.rows,
                tableId: "models",
                labelTitle: grouping.label,
                sort: PacerUsageSort(column: tableColumn, descending: tableDescending),
                onSort: { (tableColumn, tableDescending) = ($0.column, $0.descending) },
                extraColumns: {
                    PacerUsageColumns.extra(
                        ModelTableExtra.days, title: "Days", of: ModelTableExtra.self,
                        minWidth: 28, idealWidth: 36, visibleByDefault: false
                    ) { row in
                        Text("\(row.extra.activeDays)")
                            .font(.system(size: 12))
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                            .lineLimit(1)
                    }
                    // Of the two, this one is there at first: it says more in a list that keeps
                    // models nobody has used for long. "Today" is of the day that was asked on.
                    PacerUsageColumns.extra(
                        ModelTableExtra.lastSeen, title: "Last active", of: ModelTableExtra.self,
                        minWidth: 36, idealWidth: 70
                    ) { row in
                        let day = pacerLastActiveDay(row.extra.lastSeen)
                        Text(day.text)
                            .help(day.help)
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                },
                rowMenu: { row in
                    if !row.extra.model.isEmpty {
                        Button("Copy model name") { pacerCopyToPasteboard(row.extra.model) }
                    }
                    Button("Copy display name") { pacerCopyToPasteboard(row.label) }
                    Divider()
                    // To the cent and to the token, for a spreadsheet.
                    Button("Copy cost") { pacerCopyToPasteboard(pacerCostExact(row.cost)) }
                    Button("Copy token total") { pacerCopyToPasteboard(pacerTokensExact(row.tokens.all)) }
                })
        }
    }
}
