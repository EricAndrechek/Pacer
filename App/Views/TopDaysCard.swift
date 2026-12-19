import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The first ten days of a range by whatever column the table is sorted by, or the first hundred.
struct TopDaysCard: View {
    /// Of the whole range.
    let days: [ModelUsageRow]
    let openDay: (String) -> Void

    @AppStorage("pacer.history.topDaysSort", store: PacerSettings.store)
    private var sortRaw = TopDaysSort.cost.rawValue
    @AppStorage("pacer.history.topDaysSortDescending", store: PacerSettings.store)
    private var descending = true
    @State private var showsMore = false

    var body: some View {
        let by = TopDaysSort(stored: sortRaw)
        let sort = PacerUsageSort(by.column, descending: descending)
        // Sorted before they are cut, and by the table's own rule: so it shows these, in this order.
        let visible = Array(days.sortedForUsageTable(sort).prefix(showsMore ? 100 : 10))
        let title = by.title(descending: descending)
        let count = Text(days.isEmpty ? "" : "showing \(visible.count) of \(days.count)")
            .font(.system(size: 11))
            .foregroundStyle(.secondary)
        if days.isEmpty {
            PacerCard(title, trailing: { count }) {
                Text("No data yet.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
        } else {
            PacerTableCard(title, trailing: { count }) {
                PacerUsageTable(
                    rows: visible,
                    tableId: "topDays",
                    labelTitle: "Date",
                    sort: sort,
                    onSort: { new in
                        sortRaw = TopDaysSort(column: UsageColumn(rawValue: new.column) ?? .cost).rawValue
                        descending = new.descending
                    },
                    onOpen: { openDay($0.id) },
                    rowMenu: { row in
                        Button("Open day") { openDay(row.id) }
                        Divider()
                        Button("Copy date") { pacerCopyToPasteboard(row.id) }
                        // To the cent, where the row says "$10.8k".
                        Button("Copy cost") { pacerCopyToPasteboard(pacerCostExact(row.cost)) }
                    })
            } footer: {
                if days.count > 10 { more }
            }
        }
    }

    private var more: some View {
        HStack {
            Spacer()
            Button {
                withAnimation(.easeInOut(duration: 0.18)) { showsMore.toggle() }
            } label: {
                HStack(spacing: 4) {
                    Text(showsMore ? "Show top 10" : "Show top 100")
                    Image(systemName: showsMore ? "chevron.up" : "chevron.down")
                        .font(.system(size: 9, weight: .semibold))
                }
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.tint)
            }
            .buttonStyle(.plain)
            Spacer()
        }
        .padding(.top, 4)
    }
}
