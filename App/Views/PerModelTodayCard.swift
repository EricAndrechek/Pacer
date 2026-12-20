import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// "Today by model": a ring beside the list, as everywhere. The ring shows the column that the
/// list is sorted by.
struct PerModelTodayCard: View {
    /// Nil until the engine answered.
    let today: TodaysParts?

    @AppStorage("pacer.todayByModel.sortField", store: PacerPreferences.store)
    private var sortColumn = UsageColumn.cost.rawValue
    @AppStorage("pacer.todayByModel.sortDescending", store: PacerPreferences.store)
    private var sortDescending = true

    var body: some View {
        let models = today?.models ?? []
        if models.isEmpty {
            PacerCard("Today by model") {
                Text("No usage logged today yet.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .opacity(today == nil ? 0 : 1)
            }
        } else {
            let data = PacerShareListData(
                rows: models, sort: PacerUsageSort(column: sortColumn, descending: sortDescending), maxSlices: 8)
            PacerDonutListCard(
                "Today by model", data: data, labelTitle: "Model",
                accessibilityLabel: "Today's \(data.donut.metric.title.lowercased()) by model",
                onSort: { sortColumn = $0.column; sortDescending = $0.descending })
        }
    }
}
