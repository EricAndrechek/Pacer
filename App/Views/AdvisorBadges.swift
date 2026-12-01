import SwiftUI
import SwiftData
import PacerCore
import PacerUI

/// Lightweight "things to notice today" badge strip, rendered in the
/// Dashboard page header's trailing slot (zero vertical cost — it used to
/// own a whole card row). Shows 1–2 hints from `UsageHints.compute` —
/// heavy premium-model share, low cache hit rate — plus engine notices,
/// when the underlying conditions are clearly true. Hidden entirely when
/// no hints fire, so the header stays calm in the common case.
struct AdvisorBadges: View {
    /// The account the hints describe; nil for every account. A "spending
    /// faster than usual" notice about usage the user has scoped out of view
    /// would be noise. Passed in by `DashboardView`, which reads the scope in
    /// its `body`.
    let scopeAccountId: String?
    @State private var scope = UsageScope.shared

    /// Hints from today's and this week's rows, read off the main actor on
    /// the gated write signal, the scope and the day, not through `@Query`
    /// (#428; `DashboardRollupKey`). The header strip is mounted with the
    /// dashboard, so its five queries re-ran on every scan cycle's save.
    @Environment(\.modelContext) private var modelContext
    @State private var cachedHints: [UsageHints.Hint] = []
    /// Which read is on screen (`DashboardReadLedger`). Never read in `body`.
    @State private var reads = DashboardReadLedger<DashboardRollupKey>()

    /// Engine-sourced notices (yesterday was one of your highest days; you're
    /// on your heaviest pace in weeks). Counting statements against the
    /// user's own history — they only fire when clearly notable, matching
    /// this card's hidden-when-calm contract.
    @Environment(\.usageEngines) private var engines
    @State private var engineHints: [EngineHint] = []

    struct EngineHint: Identifiable {
        let id: String
        let icon: String
        let tint: Color
        let title: String
        let detail: String
    }

    init(scopeAccountId: String? = nil) {
        self.scopeAccountId = scopeAccountId
    }

    /// Nil when the read failed.
    private nonisolated static func derive(
        _ context: ModelContext, _ key: DashboardRollupKey
    ) -> [UsageHints.Hint]? {
        guard let week = RollupRows.daily(
            in: context, account: key.account,
            from: DashboardRollupKey.date(daysBack: 6, from: Date()), through: key.day) else { return nil }
        return UsageHints.compute(
            todayByModel: week.filter { $0.date == key.day }.map(toTotals),
            thisWeekByModel: week.map(toTotals)
        )
    }

    private nonisolated static func toTotals(_ row: DailyRow) -> UsageHints.ModelTotals {
        UsageHints.ModelTotals(model: row.model, costUSD: row.totalCostUSD, tokens: row.tokens)
    }

    private func apply(_ hints: [UsageHints.Hint]) {
        // A read that moved nothing drawn redraws nothing.
        if hints != cachedHints { cachedHints = hints }
    }

    var body: some View {
        let key = DashboardRollupKey(account: scopeAccountId)
        // One wrapping flow for the whole header strip. The data-source chip
        // is the last element of the SAME flow (not a sibling), so when
        // several notices fire the pills stay atomic — each sized to its own
        // text, never wrapping mid-phrase — and gracefully spill onto a second
        // right-aligned row instead of clipping or squeezing. Notices still
        // appear only when notable; the source chip is always present, so the
        // view always renders (which also keeps its read and the .onChange
        // observer at a stable identity — the reason the strip was previously
        // kept in a single non-EmptyView container).
        FlowLayout(spacing: 8, rowSpacing: 6, alignment: .trailing) {
            ForEach(engineHints) { hint in
                engineBadge(hint)
            }
            ForEach(cachedHints.indices, id: \.self) { idx in
                hintBadge(cachedHints[idx])
            }
            RateLimitSourceChip(limitAccountId: scope.limitAccountId)
        }
        // The first frame draws the hints, as the `@Query` did.
        .onAppear {
            guard reads.shown == nil, let ticket = reads.begin(key) else { return }
            guard let next = key.loadNow(modelContext.container, Self.derive) else {
                // Nothing shown yet; the task below tries again.
                if reads.failed(ticket) { apply([]) }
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
                if reads.failed(ticket) { apply([]) }
                return
            }
            guard reads.land(ticket) else { return }
            apply(next)
        }
        // The engine's notices are the scope's own fit's, so they follow it
        // too.
        .onChange(of: scope.accountId) { _, _ in
            Task { await refreshEngineHints() }
        }
        .task { await refreshEngineHints() }
        .onReceive(ViewRefreshGate.shared.engineRecomputes) { _ in
            Task { await refreshEngineHints() }
        }
    }

    /// Notable-only engine notices. Yesterday gets a counting statement when
    /// it ranked in the user's top few; today's pace fires only at the
    /// ladder's top rungs (≥85th percentile of their own days).
    private func refreshEngineHints() async {
        let account = scope.accountId
        guard let engine = engines?.engine(forAccount: account) else { return }
        var next: [EngineHint] = []

        // Both notices come from this scope's own fit, so they describe the
        // account on screen rather than a blend of every account.
        let ranked = await askEngine { await engine.yesterdayRank() }
        if let y = ranked, y.rankFromTop <= max(3, y.of / 10), y.of >= 14 {
            let weeks = max(1, SafeInt.value((Double(y.of) / 7.0), rounding: .toNearestOrAwayFromZero))
            next.append(EngineHint(
                id: "yesterday-high",
                icon: "chart.bar.fill",
                tint: y.rankFromTop == 1 ? .orange : .secondary,
                title: "Yesterday: \(IntelligenceFormatting.ordinal(y.rankFromTop))-highest in \(weeks)w",
                detail: "\(pacerCostExact(y.cost)) — higher than \(y.of - y.rankFromTop) of your \(y.of) tracked days."))
        }
        let pace = await askEngine { await engine.ask(.pace) }
        if !pace.isInsufficient, IntelligenceFormatting.ladderIndex(pace.value) >= 3 {
            let dayName = Date().formatted(.dateTime.weekday(.wide))
            next.append(EngineHint(
                id: "pace-heavy",
                icon: "speedometer",
                tint: .orange,
                title: pace.value >= 0.95 ? "Heaviest pace in weeks" : "Heavier day than usual",
                detail: "Today's projected total sits at the \(SafeInt.value((pace.value * 100), rounding: .toNearestOrAwayFromZero))th percentile of your \(dayName)s."))
        }
        // Asks queue behind refits and are not cancelled, so one started for
        // a scope the user has since left can finish last. It must not land
        // over the new scope's hints.
        guard account == scope.accountId else { return }
        engineHints = next
    }

    @ViewBuilder
    private func engineBadge(_ hint: EngineHint) -> some View {
        Chip(text: hint.title, systemImage: hint.icon, tint: hint.tint)
            .help(hint.detail)
    }

    @ViewBuilder
    private func hintBadge(_ hint: UsageHints.Hint) -> some View {
        Chip(text: shortTitle(for: hint), systemImage: icon(for: hint), tint: tint(for: hint))
            .help(detail(for: hint))
    }

    private func icon(for hint: UsageHints.Hint) -> String {
        switch hint {
        case .heavyPremiumShare: return "cpu"
        case .lowCacheHitRate: return "bolt.horizontal"
        }
    }

    private func tint(for hint: UsageHints.Hint) -> Color {
        switch hint {
        case .heavyPremiumShare: return .orange
        case .lowCacheHitRate: return .yellow
        }
    }

    private func shortTitle(for hint: UsageHints.Hint) -> String {
        switch hint {
        case .heavyPremiumShare:
            return "Mostly premium models"
        case .lowCacheHitRate:
            return "Low cache hit rate"
        }
    }

    private func detail(for hint: UsageHints.Hint) -> String {
        switch hint {
        case .heavyPremiumShare(_, let cost):
            return "Sonnet 4.6 handles most coding tasks at a fraction of the per-token cost of Opus, Fable, or Mythos. Today's premium-model spend so far: \(pacerCost(cost))."
        case .lowCacheHitRate:
            return "The cache expires after 5 idle minutes (an hour on the 1-hour tier), so long pauses between turns write the whole context again."
        }
    }
}
