import SwiftUI
import SwiftData
import PacerCore
import PacerUI

/// "Today's traffic" — what the day's cost and tokens were made of. The Now
/// strip's Today tile carries the headline (today's cost and today's total
/// tokens), so this card prints neither: it answers the next question, which
/// of the five priced parts they came from, through the shared
/// `PacerCostBreakdownView` — each part's dollars, share and tokens — and
/// the day's cache hit rate under them.
struct TodayDetailsCard: View {
    /// The account the card counts; nil for every account. Passed in by
    /// `DashboardView`, which reads the scope in its `body`.
    let scopeAccountId: String?

    /// Today's rows folded into what the card shows, read off the main actor
    /// on the gated write signal, the scope and the day, not through
    /// `@Query` (#428; `DashboardRollupKey`). The body folded the rows on
    /// every pass before; it reads this now.
    @Environment(\.modelContext) private var modelContext
    @State private var totals = Totals(rows: [])
    /// Which read is on screen (`DashboardReadLedger`). Never read in `body`.
    @State private var reads = DashboardReadLedger<DashboardRollupKey>()

    init(scopeAccountId: String? = nil) {
        self.scopeAccountId = scopeAccountId
    }

    /// Nil when the read failed.
    private nonisolated static func derive(_ context: ModelContext, _ key: DashboardRollupKey) -> Totals? {
        RollupRows.daily(in: context, account: key.account, from: key.day, through: key.day)
            .map { Totals(rows: $0) }
    }

    private func apply(_ next: Totals) {
        // A read that moved nothing drawn redraws nothing.
        if next != totals { totals = next }
    }

    var body: some View {
        let key = DashboardRollupKey(account: scopeAccountId)
        // Read here as well as inside `PacerCard`'s stored closures (#140).
        let totals = totals
        return PacerCard("Today's traffic", trailing: {
            HStack(spacing: 8) {
                if !totals.isEmpty {
                    // Today's total tokens are on the Now strip's Today tile;
                    // here they are the tooltip, not a second printed copy.
                    Text("\(totals.distinctModels) model\(totals.distinctModels == 1 ? "" : "s")")
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.secondary)
                        .help("\(pacerTokensExact(totals.breakdown.tokens.all)) tokens across \(totals.distinctModels) model\(totals.distinctModels == 1 ? "" : "s")")
                }
                Text(key.day)
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(.secondary)
            }
        }) {
            if totals.isEmpty {
                Text("No usage logged today yet. Pacer will write within seconds of any Claude Code activity.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                PacerCostBreakdownView(totals.breakdown)
            }
        }
        // The first frame draws the day, as the `@Query` did.
        .onAppear {
            guard reads.shown == nil, let ticket = reads.begin(key) else { return }
            guard let next = key.loadNow(modelContext.container, Self.derive) else {
                // Nothing shown yet; the task below tries again.
                if reads.failed(ticket) { apply(Totals(rows: [])) }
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
                if reads.failed(ticket) { apply(Totals(rows: [])) }
                return
            }
            guard reads.land(ticket) else { return }
            apply(next)
        }
    }
}

/// The day's rows folded into what the card shows.
private struct Totals: Sendable, Equatable {
    /// The day's cost by priced part with the tokens behind each (#225),
    /// summed from the rows the card already holds — no extra query. Its
    /// hit rate is the shared `TokenBreakdown.cacheHitRatio`, so Today and
    /// Day detail show the same number for the same day.
    let breakdown: CostBreakdown
    let distinctModels: Int

    init(rows: [DailyRow]) {
        self.breakdown = CostBreakdown.sum(rows, \.costBreakdown)
        self.distinctModels = Set(rows.map(\.model)).count
    }

    var isEmpty: Bool {
        let t = breakdown.tokens
        return t.inputTokens == 0 && t.outputTokens == 0 && t.cacheReadTokens == 0
    }
}
