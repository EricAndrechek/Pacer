import SwiftUI
import SwiftData
import PacerCore
import PacerUI

/// "This 7 days vs the 7 before that" — a behavioral signal the
/// dashboard otherwise lacks. The hero strip's trend chip uses the
/// same week, but as a single ratio; this card breaks it down into
/// cost, tokens, active days and cost per million tokens, then splits
/// the week's cost by priced part (the shared `PacerCostBreakdownView`,
/// with each part's tokens and the cache hit rate) so the user can see
/// *why* the trend chip moved.
///
/// Sources from `DailyAggregate` rolled up into two 7-day buckets.
/// We pull a 14-day predicate from SwiftData; the in-view group is
/// over ≤70 rows (14 × ~5 models/day) so it stays sub-millisecond.
struct WeeklyComparisonCard: View {
    /// The account the card counts; nil for every account. Passed in by
    /// `DashboardView`, which reads the scope in its `body`.
    let scopeAccountId: String?

    /// Both weeks' totals, read off the main actor on the gated write signal,
    /// the scope and the day, not through `@Query` (#428;
    /// `DashboardRollupKey`). The body only reads them.
    @Environment(\.modelContext) private var modelContext
    @State private var cachedThisWeek = WeekTotals()
    @State private var cachedLastWeek = WeekTotals()
    /// Which read is on screen (`DashboardReadLedger`). Never read in `body`.
    @State private var reads = DashboardReadLedger<DashboardRollupKey>()

    init(scopeAccountId: String? = nil) {
        self.scopeAccountId = scopeAccountId
    }

    private struct WeekTotals: Sendable, Equatable {
        var cost: Double = 0
        var tokens = TokenBreakdown.zero
        /// The week's cost by priced part, with each part's tokens (#225),
        /// summed from the same rows as `cost` and `tokens`.
        var breakdown = CostBreakdown.zero
        var distinctDates: Set<String> = []

        /// All five parts (#215). This was input + output, which left out the
        /// cache reads and writes that are most of a week's tokens.
        var totalTokens: Int64 { tokens.all }
        var activeDays: Int { distinctDates.filter { _ in true }.count }
        /// Cost per million tokens, every token counted — the blended rate
        /// the week paid. Cache reads are most of the volume and the
        /// cheapest part, so this sits well under a model's input rate; it
        /// was per million input + output once, which priced the week's
        /// cache bill against a fraction of its tokens.
        var costPerMillionTokens: Double? {
            guard totalTokens > 0 else { return nil }
            return cost / (Double(totalTokens) / 1_000_000)
        }
    }

    /// Both weeks from the 14-day window (≤70 rows, on the `(date)` index).
    /// Anchored on the date string format (`YYYY-MM-DD`), which sorts and
    /// compares lexicographically. Nil when the read failed.
    private nonisolated static func derive(
        _ context: ModelContext, _ key: DashboardRollupKey
    ) -> (this: WeekTotals, last: WeekTotals)? {
        let now = Date()
        let todayStr = TokenSample.formatDate(now)
        let weekAgoStr = DashboardRollupKey.date(daysBack: 6, from: now)
        let twoWeeksAgoStr = DashboardRollupKey.date(daysBack: 13, from: now)

        var this = WeekTotals()
        var last = WeekTotals()
        guard let rows = RollupRows.daily(in: context, account: key.account, from: twoWeeksAgoStr) else {
            return nil
        }
        for row in rows {
            let bucket: WeekTotalsKeyPath
            if row.date >= weekAgoStr && row.date <= todayStr {
                bucket = .thisWeek
            } else if row.date >= twoWeeksAgoStr && row.date < weekAgoStr {
                bucket = .lastWeek
            } else {
                continue
            }
            func add(to t: inout WeekTotals) {
                t.cost += row.totalCostUSD
                t.tokens += row.tokens
                t.breakdown += row.costBreakdown
                t.distinctDates.insert(row.date)
            }
            switch bucket {
            case .thisWeek: add(to: &this)
            case .lastWeek: add(to: &last)
            }
        }
        return (this, last)
    }

    private func apply(_ weeks: (this: WeekTotals, last: WeekTotals)) {
        // A read that moved nothing drawn redraws nothing.
        if weeks.this != cachedThisWeek { cachedThisWeek = weeks.this }
        if weeks.last != cachedLastWeek { cachedLastWeek = weeks.last }
    }

    private enum WeekTotalsKeyPath: Sendable { case thisWeek, lastWeek }

    var body: some View {
        let key = DashboardRollupKey(account: scopeAccountId)
        // Read here as well as inside `PacerCard`'s stored closure (#140).
        let _ = (cachedThisWeek, cachedLastWeek)
        PacerCard("This week") {
            if cachedThisWeek.cost == 0 && cachedLastWeek.cost == 0 {
                Text("No usage in the last 14 days. Once Pacer has data for both this week and the prior week, comparisons appear here.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                content(thisWeek: cachedThisWeek, lastWeek: cachedLastWeek)
            }
        }
        // The first frame draws the weeks, as the `@Query` did.
        .onAppear {
            guard reads.shown == nil, let ticket = reads.begin(key) else { return }
            guard let next = key.loadNow(modelContext.container, Self.derive) else {
                // Nothing shown yet; the task below tries again.
                if reads.failed(ticket) { apply((WeekTotals(), WeekTotals())) }
                return
            }
            guard reads.land(ticket) else { return }
            apply(next)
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
                if reads.failed(ticket) { apply((WeekTotals(), WeekTotals())) }
                return
            }
            guard reads.land(ticket) else { return }
            apply(next)
        }
    }

    @ViewBuilder
    private func content(thisWeek: WeekTotals, lastWeek: WeekTotals) -> some View {
        VStack(alignment: .leading, spacing: 18) {
            comparisonGrid(thisWeek: thisWeek, lastWeek: lastWeek)
            if PacerCostBreakdownView.hasContent(thisWeek.breakdown) {
                PacerCostBreakdownView(thisWeek.breakdown)
            }
        }
    }

    private func comparisonGrid(thisWeek: WeekTotals, lastWeek: WeekTotals) -> some View {
        LazyVGrid(
            columns: Array(
                repeating: GridItem(.flexible(), spacing: 16, alignment: .topLeading),
                count: 4
            ),
            alignment: .leading,
            spacing: 12
        ) {
            MetricTile(
                value: pacerCost(thisWeek.cost),
                label: "cost",
                hint: deltaHint(this: thisWeek.cost, last: lastWeek.cost, formatter: pacerCost),
                tooltip: deltaTooltip(this: thisWeek.cost, last: lastWeek.cost, exact: pacerCostExact)
            )
            MetricTile(
                value: pacerTokens(thisWeek.totalTokens),
                label: "tokens",
                hint: deltaHint(
                    this: Double(thisWeek.totalTokens),
                    last: Double(lastWeek.totalTokens),
                    formatter: { pacerTokens(Int64($0)) }
                ),
                tooltip: deltaTooltip(
                    this: Double(thisWeek.totalTokens),
                    last: Double(lastWeek.totalTokens),
                    exact: { pacerTokensExact(Int64($0)) }
                )
            )
            MetricTile(
                value: "\(thisWeek.distinctDates.count)",
                label: "active days",
                hint: lastWeek.distinctDates.isEmpty
                    ? nil
                    : "vs \(lastWeek.distinctDates.count) prior"
            )
            // No cache-hit hint under this tile any more: the breakdown below
            // prints the week's hit rate in its own row.
            if let cpmt = thisWeek.costPerMillionTokens {
                MetricTile(
                    value: pacerCost(cpmt),
                    label: "per 1M tokens",
                    tooltip: pacerCostExact(cpmt)
                )
            } else {
                MetricTile(
                    value: "—",
                    label: "per 1M tokens",
                    hint: nil
                )
            }
        }
    }

    /// Compact "↑ 12% (vs $4.20)" / "↓ 8% (vs $5.40)" / "first week"
    /// hint string. Returns nil when the prior week is zero (a "first
    /// week of usage" case) — the % delta would be infinite.
    private func deltaHint(
        this: Double,
        last: Double,
        formatter: (Double) -> String
    ) -> String? {
        guard last > 0 else {
            return this > 0 ? "first 7 days" : nil
        }
        let ratio = this / last
        let pct = abs((ratio - 1) * 100)
        let arrow: String = ratio >= 1.05 ? "↑" : ratio <= 0.95 ? "↓" : "≈"
        return String(format: "%@ %.0f%% (vs %@)", arrow, pct, formatter(last))
    }

    /// Both endpoints of the week-over-week comparison, exact —
    /// "$4,203.11 → $14,602.55". The tile already shows this week
    /// compact as its value and last week compact inside `deltaHint`,
    /// so the one thing hover can still add is the pair at full
    /// precision, in the order the change happened. Falls back to this
    /// week alone when there is no prior week, matching `deltaHint`'s
    /// own "first 7 days" case.
    private func deltaTooltip(
        this: Double,
        last: Double,
        exact: (Double) -> String
    ) -> String {
        guard last > 0 else { return exact(this) }
        return "\(exact(last)) → \(exact(this))"
    }
}
