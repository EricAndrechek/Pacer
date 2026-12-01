import SwiftUI
import SwiftData
import PacerCore
import PacerUI

/// The last 30 days as a chart. "This month" is its own card under it
/// (`MonthOutlookCard`): the two were one card for a round, but they are
/// different periods, and the owner chose two cards.
///
/// The chart is the shared `PacerStackedPartChart`: each bar stacked by
/// priced part (#225), coloured by part only, with a hover card over the
/// chart that gives the day's cost, tokens, breakdown and top models. One
/// encoding per chart: the split by model lives on the Models tab. Click a
/// bar to drill into the per-day modal (same view the History tab's heatmap
/// opens).
struct DailyCostChartCard: View {
    /// Optional callback fired when the user clicks a bar. Wiring is
    /// at the parent (DashboardView), so each surface can decide whether to
    /// open the day modal locally or stay quiet.
    let onDayTap: ((String) -> Void)?
    /// The account the chart counts; nil for every account. Passed in by
    /// `DashboardView`, which reads the scope in its `body`.
    let scopeAccountId: String?

    init(scopeAccountId: String? = nil, onDayTap: ((String) -> Void)? = nil) {
        self.onDayTap = onDayTap
        self.scopeAccountId = scopeAccountId
    }

    /// Read off the main actor on the gated write signal, the scope and the
    /// day, not through `@Query` (#428; `DashboardRollupKey`).
    @Environment(\.modelContext) private var modelContext
    @State private var cachedDerived = Derived()
    /// Which read is on screen (`DashboardReadLedger`). Never read in `body`.
    @State private var reads = DashboardReadLedger<DashboardRollupKey>()

    /// The bars and the header's total. Each bucket carries its breakdown
    /// and top models, built here, so hovering a bar reads precomputed
    /// numbers and never re-sums the rows.
    private struct Derived: Sendable, Equatable {
        var buckets: [PacerChartBucket] = []
        var totalCost: Double = 0
    }

    /// The chart's window: from 30 days back, about 150 rows on the `(date)`
    /// index. Nil when the read failed.
    private nonisolated static func derive(_ context: ModelContext, _ key: DashboardRollupKey) -> Derived? {
        guard let rows = RollupRows.daily(
            in: context, account: key.account,
            from: DashboardRollupKey.date(daysBack: 30, from: Date())) else { return nil }
        var builder = PacerChartBucketBuilder()
        for row in rows {
            builder.add(row.date, row.costBreakdown, model: row.model)
        }
        let buckets = builder.buckets(last: 30)
        return Derived(
            buckets: buckets,
            // The chart's days, not every row fetched: the header total is
            // the last 30 bars' sum.
            totalCost: buckets.reduce(0) { $0 + $1.total }
        )
    }

    var body: some View {
        let key = DashboardRollupKey(account: scopeAccountId)
        // Read here as well as inside `PacerCard`'s stored closures (#140).
        let d = cachedDerived
        PacerCard("Last 30 days", trailing: {
            // The hovered day's numbers are in the card floating over the
            // chart, so this slot no longer swaps on hover and the header
            // never moves.
            if d.totalCost > 0 {
                Text("total \(pacerCost(d.totalCost))")
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(.secondary)
                    .help(pacerCostExact(d.totalCost))
            }
        }) {
            if d.buckets.isEmpty {
                Text("No usage in the last 30 days.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .frame(height: 220)
            } else {
                PacerStackedPartChart(d.buckets, kind: .day, onTap: onDayTap)
                    .accessibilityLabel("Daily cost by part over the last 30 days")
                    .accessibilityHint(onDayTap != nil ? "Click a bar to drill into that day" : "")
            }
        }
        // The first frame draws the bars, as the `@Query` did.
        .onAppear {
            guard reads.shown == nil, let ticket = reads.begin(key) else { return }
            guard let next = key.loadNow(modelContext.container, Self.derive) else {
                // Nothing shown yet; the task below tries again.
                if reads.failed(ticket) { cachedDerived = Derived() }
                return
            }
            guard reads.land(ticket) else { return }
            if next != cachedDerived { cachedDerived = next }
        }
        // Every input is in the key: the scope, the day and the gated write
        // signal. A read is dropped only when a newer one landed or the scope
        // or day moved on, never because a newer write arrived (a burst of
        // scans faster than a read would otherwise keep the card where it was).
        .task(id: key) {
            guard let ticket = reads.begin(key) else { return }
            guard let next = await key.load(modelContext.container, Self.derive) else {
                // Failed: keep this scope's and day's rows, never show another's
                // under its name (`DashboardReadLedger.failed`).
                if reads.failed(ticket) { cachedDerived = Derived() }
                return
            }
            guard reads.land(ticket) else { return }
            if next != cachedDerived { cachedDerived = next }
        }
    }
}
