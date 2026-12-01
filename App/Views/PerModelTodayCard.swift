import SwiftUI
import SwiftData
import PacerCore
import PacerUI

/// Today's per-model breakdown: the shared donut card (`PacerDonutListCard`),
/// the ring beside the list every donut card has: Mix, Tokens, Cost and Share
/// (`PacerShareListColumn.standard`). Pulls from
/// `DailyAggregate` filtered to today — same source as `TodayDetailsCard` but
/// kept as its own card so the @Query stays scoped (a model-only view
/// doesn't need to invalidate when the total-cost number changes).
///
/// Clicking a column title sorts the list, and the ring measures that column
/// (cost by default, or tokens) and names it in its centre; Share is each
/// model's share of what the ring measures. A hovered wedge shows its share
/// and name there instead. Hit % and Out %, which round 4 listed here, are
/// not shares of anything and are in no donut list (`UsageAmount`); a sort
/// stored by one of them sorts by cost.
struct PerModelTodayCard: View {
    /// The account the card counts; nil for every account. Passed in by
    /// `DashboardView`, which reads the scope in its `body`.
    let scopeAccountId: String?
    /// Models with no price yet: their rows' costs carry the mark.
    @State private var pricePending = PricePending.shared

    /// Today's rows, costliest first, read off the main actor on the gated
    /// write signal, the scope and the day, not through `@Query` (#428;
    /// `DashboardRollupKey`).
    @Environment(\.modelContext) private var modelContext
    @State private var todayRows: [DailyRow] = []
    /// The key `todayRows` was read for; nil until the first read.
    @State private var loaded: DashboardRollupKey?
    /// The table's rows, built from `todayRows` when they or the price marks
    /// change. A handful of models, so on the main actor.
    @State private var rows: [PacerUsageRow<PacerUsageNoExtra>] = []

    @AppStorage("pacer.todayByModel.sortField", store: PacerSettings.store)
    private var sortRaw: String = UsageColumn.cost.rawValue

    @AppStorage("pacer.todayByModel.sortDescending", store: PacerSettings.store)
    private var sortDescending: Bool = true

    init(scopeAccountId: String? = nil) {
        self.scopeAccountId = scopeAccountId
    }

    private nonisolated static func read(_ context: ModelContext, _ key: DashboardRollupKey) -> [DailyRow] {
        RollupRows.daily(in: context, account: key.account, from: key.day, through: key.day)
            // Ties by model, so two reads of the same rows compare equal.
            .sorted { ($0.totalCostUSD, $1.model) > ($1.totalCostUSD, $0.model) }
    }

    private func refreshRows() {
        rows = todayRows.map { agg in
            PacerUsageRow(
                id: agg.model,
                label: pacerModelDisplayName(agg.model),
                color: pacerModelColor(agg.model),
                tokens: agg.tokens,
                costParts: agg.cost,
                cost: agg.totalCostUSD,
                pricePendingModels: pricePending.pending(in: [agg.model]))
        }
    }

    private func apply(_ next: [DailyRow], for key: DashboardRollupKey) {
        loaded = key
        // A read that moved nothing drawn redraws nothing.
        guard next != todayRows else { return }
        todayRows = next
        refreshRows()
    }

    var body: some View {
        let key = DashboardRollupKey(account: scopeAccountId)
        let rows = self.rows
        let sort = PacerUsageSort(column: sortRaw, descending: sortDescending)
        // Built in the body: a day has a handful of models, and the ring
        // must follow the sort the moment a title is clicked. The hover
        // lives inside the donut, so it does not run this again.
        let data = PacerShareListData(rows: rows, sort: sort, maxSlices: 8)
        Group {
            if rows.isEmpty {
                PacerCard("Today by model") {
                    Text("No usage logged today yet.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            } else {
                PacerDonutListCard(
                    "Today by model",
                    data: data,
                    labelTitle: "Model",
                    accessibilityLabel: "Today's \(data.donut.metric.title.lowercased()) by model",
                    onSort: { sortRaw = $0.column; sortDescending = $0.descending })
            }
        }
        // The first frame draws the table, as the `@Query` did.
        .onAppear {
            guard loaded == nil else { return }
            apply(key.loadNow(modelContext.container, Self.read), for: key)
        }
        // Every input is in the key: the scope (#141), the day and the gated
        // write signal.
        .task(id: key) {
            guard key != loaded else { return }
            let next = await key.load(modelContext.container, Self.read)
            guard !Task.isCancelled else { return }
            apply(next, for: key)
        }
        // A price arriving changes no row's numbers until the next scan, but
        // the mark must go when it does (and come when a model turns up
        // without one).
        .onChange(of: pricePending.models) { _, _ in refreshRows() }
    }
}
