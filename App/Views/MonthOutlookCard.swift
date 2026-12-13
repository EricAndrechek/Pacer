import SwiftUI
import SwiftData
import PacerCore
import PacerUI

/// "This month": month-to-date spend with the engine's month-end projection,
/// the labelled spent → projected bar, the month's tokens and active days,
/// and the shared breakdown. Drawn by `PacerMonthSummary`, which takes a
/// plain value, so the render suite draws the real card.
///
/// Its own card under "Last 30 days" again. For a round the two were one
/// card, reading the same rows; but they are different periods, and the
/// owner chose two cards.
struct MonthOutlookCard: View {
    /// The account the card counts; nil for every account. Passed in by
    /// `DashboardView`, which reads the scope in its `body`.
    let scopeAccountId: String?

    init(scopeAccountId: String? = nil) {
        self.scopeAccountId = scopeAccountId
    }

    @State private var scope = UsageScope.shared

    /// The month so far, read off the main actor on the gated write signal,
    /// the scope and the day, not through `@Query` (#428;
    /// `DashboardRollupKey`).
    @Environment(\.modelContext) private var modelContext
    /// Which read is on screen (`DashboardReadLedger`). Never read in `body`.
    @State private var reads = DashboardReadLedger<DashboardRollupKey>()

    @Environment(\.usageEngines) private var engines

    @State private var cached = MonthTotals()
    /// The engine's month-end cost for this card's scope; `nil` until it
    /// answers.
    @State private var projection: Estimate?

    /// The month so far, summed once per refresh rather than on every body
    /// pass.
    ///
    /// The clock is an input (the month, its days left, the day of the month
    /// the pace hint divides by), read at each refresh and nowhere else. The
    /// refresh is keyed on the day (`PacerToday`), so the month rolls over at
    /// midnight even before `ContentView`'s `.id(dayKey)` rebuilds the page.
    struct MonthTotals: Equatable, Sendable {
        var breakdown = CostBreakdown.zero
        var activeDays = 0
        var dayOfMonth = 1
        var daysInMonth = 30
        /// "October"
        var name = ""

        var cost: Double { breakdown.total }
        var daysLeft: Int { max(0, daysInMonth - dayOfMonth) }
    }

    /// From the 1st of the month, on the `(date)` index: ≤ 31 days × N
    /// models.
    /// Nil when the read failed.
    private nonisolated static func derive(_ context: ModelContext, _ key: DashboardRollupKey) -> MonthTotals? {
        let now = Date()
        let cal = Calendar.pacerGregorian
        let today = TokenSample.formatDate(now)
        let monthStart = TokenSample.formatDate(cal.dateInterval(of: .month, for: now)?.start ?? now)
        var month = MonthTotals()
        var monthDays = Set<String>()
        guard let rows = RollupRows.daily(in: context, account: key.account, from: monthStart, through: today)
        else { return nil }
        for row in rows {
            month.breakdown += row.costBreakdown
            monthDays.insert(row.date)
        }
        month.activeDays = monthDays.count
        month.dayOfMonth = cal.component(.day, from: now)
        month.daysInMonth = cal.range(of: .day, in: .month, for: now)?.count ?? 30
        return month
    }

    private func apply(_ read: MonthTotals) {
        var month = read
        // Named here: the formatter is the main actor's.
        month.name = Self.monthName.string(from: Date())
        // A read that moved nothing drawn redraws nothing.
        if month != cached { cached = month }
    }

    private func refreshProjection() async {
        // This card's scope, so the month-end projection is the account the
        // rest of the card is counting.
        let account = scope.accountId
        guard let engine = engines?.engine(forAccount: account) else { return }
        let answer = await askEngine { await engine.ask(.projectedCost(.thisMonth)) }
        // An ask queues behind a refit and can take seconds. One for a scope
        // the user has since left must not land over the new scope's answer.
        guard account == scope.accountId else { return }
        projection = answer
    }

    var body: some View {
        // Read here, not only inside `PacerCard`'s stored closures (#140).
        let month = cached
        let projection = self.projection
        // The day is in the key, so the month, its days left and the pace
        // hint's day roll over at midnight (see `MonthTotals`).
        let key = DashboardRollupKey(account: scopeAccountId)
        let day = key.day
        PacerMonthSummary(monthModel(month, projection: projection))
            // The first frame draws the month, as the `@Query` did.
            .onAppear {
                guard reads.shown == nil, let ticket = reads.begin(key) else { return }
                guard let next = key.loadNow(modelContext.container, Self.derive) else {
                    // Nothing shown yet; the task below tries again.
                    if reads.failed(ticket) { apply(MonthTotals()) }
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
                    if reads.failed(ticket) { apply(MonthTotals()) }
                    return
                }
                guard reads.land(ticket) else { return }
                apply(next)
            }
            // Keyed on the scope too: the month-end projection is that
            // account's engine's, and kept the old one's until a refit. And on
            // the day: a new month is a new question.
            .task(id: ProjectionKey(account: scope.accountId, day: day)) {
                self.projection = nil
                await refreshProjection()
            }
            .onReceive(ViewRefreshGate.shared.engineRecomputes) { _ in
                Task { await refreshProjection() }
            }
    }

    /// What the projection task is keyed on.
    private struct ProjectionKey: Equatable {
        let account: String?
        let day: String
    }

    /// The card's plain value: the cached totals and the engine's answer,
    /// formatted. O(1), so it is built in `body`.
    private func monthModel(_ month: MonthTotals, projection p: Estimate?) -> PacerMonthSummary.Model {
        let state: PacerMonthSummary.Projection
        if let p, !p.isInsufficient {
            // A point value, never below what the month has already spent.
            let usd = max(p.value, month.cost)
            state = .estimate(
                usd: usd,
                label: "≈\(IntelligenceFormatting.approxCost(usd))",
                help: projectionHelp(p, usd: usd, month: month))
        } else if p != nil {
            state = .unavailable(help: "Not enough of this month yet to project")
        } else {
            state = .pending
        }
        return PacerMonthSummary.Model(
            name: month.name,
            daysLeft: month.daysLeft,
            breakdown: month.breakdown,
            activeDays: month.activeDays,
            projection: state)
    }

    /// The exact projection, its calibrated range and how it compares with
    /// the month's pace so far.
    private func projectionHelp(_ p: Estimate, usd: Double, month: MonthTotals) -> String {
        var parts: [String] = [pacerCostExact(usd)]
        if let band = p.interval80 {
            parts.append(IntelligenceFormatting.anchors(band))
        }
        if let hint = paceHint(p, month: month) { parts.append(hint) }
        return parts.joined(separator: " · ")
    }

    /// "↑ 18% above pace" — the engine's projection vs a pure linear
    /// forward-fill of the current run rate. Only meaningful past the
    /// first few days. The day of the month is the cached one, so no clock
    /// is read here.
    private func paceHint(_ p: Estimate, month: MonthTotals) -> String? {
        guard month.dayOfMonth >= 3 else { return "if rate holds" }
        let purePace = month.cost / Double(month.dayOfMonth) * Double(month.daysInMonth)
        guard purePace > 0.01 else { return "if rate holds" }
        let ratio = p.value / purePace
        if ratio > 1.05 {
            return String(format: "↑ %.0f%% above pace", (ratio - 1) * 100)
        }
        if ratio < 0.95 {
            return String(format: "↓ %.0f%% below pace", (1 - ratio) * 100)
        }
        return "on pace"
    }

    /// Built once: the card used to allocate a formatter on every body pass.
    private static let monthName: DateFormatter = {
        let f = DateFormatter()
        f.setLocalizedDateFormatFromTemplate("MMMM")
        return f
    }()
}
