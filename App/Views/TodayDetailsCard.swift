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
    /// The key `totals` was read for; nil until the first read.
    @State private var loaded: DashboardRollupKey?

    init(scopeAccountId: String? = nil) {
        self.scopeAccountId = scopeAccountId
    }

    private nonisolated static func derive(_ context: ModelContext, _ key: DashboardRollupKey) -> Totals {
        Totals(rows: RollupRows.daily(in: context, account: key.account, from: key.day, through: key.day))
    }

    private func apply(_ next: Totals, for key: DashboardRollupKey) {
        loaded = key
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
            guard loaded == nil else { return }
            apply(key.loadNow(modelContext.container, Self.derive), for: key)
        }
        // Every input is in the key: the scope, the day and the gated write
        // signal.
        .task(id: key) {
            guard key != loaded else { return }
            let next = await key.load(modelContext.container, Self.derive)
            guard !Task.isCancelled else { return }
            apply(next, for: key)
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
