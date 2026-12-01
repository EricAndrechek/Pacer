import SwiftUI
import SwiftData
import PacerCore
import PacerUI

/// 24-hour timeline of today's spend. Shows when during the day you
/// were spending — useful for spotting "I had a 4-hour deep
/// session this afternoon" or "early morning was unusually quiet."
///
/// Buckets today's `HourlyAggregate` rows by hour-of-day in the user's
/// local zone and draws them with the shared `PacerStackedPartChart`: each
/// hour stacked by priced part, the costliest hour labelled, and a hover
/// card with the hour's cost, tokens, breakdown and top models.
struct TodayTimelineCard: View {
    /// Optional click handler — clicking any hour drills into today's
    /// day modal. Wired by DashboardView; nil for any other surface.
    let onTodayTap: (() -> Void)?
    /// The account the timeline counts; nil for every account. Passed in by
    /// `DashboardView`, which reads the scope in its `body`.
    let scopeAccountId: String?

    init(onTodayTap: (() -> Void)? = nil, scopeAccountId: String? = nil) {
        self.onTodayTap = onTodayTap
        self.scopeAccountId = scopeAccountId
    }

    /// Today's `HourlyAggregate` rows (at most 24 × N models, typically under
    /// 100), read off the main actor on the gated write signal, the scope
    /// and the day, not through `@Query` (#428; `DashboardRollupKey`). The
    /// recomputer applies the cost mode at write time, so this is a
    /// sum-by-hour over the prebuilt rollup.
    @Environment(\.modelContext) private var modelContext
    @State private var cached = Cached()
    /// Which read is on screen (`DashboardReadLedger`). Never read in `body`.
    @State private var reads = DashboardReadLedger<DashboardRollupKey>()

    private struct Cached: Sendable, Equatable {
        /// All 24 hours, quiet ones as empty bars, each with its breakdown
        /// and top models precomputed for the hover card.
        var buckets: [PacerChartBucket] = PacerChartBucket.allHourKeys.map {
            PacerChartBucket(id: $0, breakdown: .zero)
        }
        var peakHour: Int?
        var totalTokens: Int64 = 0
    }

    /// Nil when the read failed.
    private nonisolated static func derive(_ context: ModelContext, _ key: DashboardRollupKey) -> Cached? {
        // Sum across models per hour. Each row is one (today, hour, model)
        // bucket pre-applied with the user's current cost mode.
        guard let rows = RollupRows.hourly(in: context, account: key.account, date: key.day) else {
            return nil
        }
        var builder = PacerChartBucketBuilder()
        var total: Int64 = 0
        for row in rows {
            builder.add(PacerChartBucket.hourKey(row.hour), row.costBreakdown, model: row.model)
            total += row.tokens.all
        }
        let buckets = builder.buckets(keys: PacerChartBucket.allHourKeys)
        // The costliest hour, ties to the later one — the same bar the chart
        // labels, so the chip and the label point at one hour.
        let peak = buckets.filter { $0.total > 0 }.max { a, b in
            a.total != b.total ? a.total < b.total : a.id < b.id
        }
        return Cached(
            buckets: buckets,
            peakHour: peak.flatMap { Int($0.id) },
            totalTokens: total
        )
    }

    var body: some View {
        let key = DashboardRollupKey(account: scopeAccountId)
        // Read here as well as inside `PacerCard`'s stored closures, so a
        // refresh redraws this view, not only the card it hands them to
        // (#140; AGENTS.md, "SwiftUI state and data flow").
        let cached = self.cached
        PacerCard("Today by hour", trailing: {
            // The hovered hour's numbers are in the card floating over the
            // chart; this slot keeps the peak chip and never swaps.
            if let peak = cached.peakHour {
                Chip(
                    text: "peak \(hourLabel(peak, style: .compact))",
                    systemImage: "chart.bar.fill",
                    tint: .accentColor,
                    size: .compact
                )
            }
        }) {
            if cached.totalTokens == 0 {
                Text("No activity logged today yet.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .frame(height: 100)
            } else {
                // Clicking any hour drills into today's day modal.
                PacerStackedPartChart(
                    cached.buckets, kind: .hour, annotating: 1,
                    onTap: onTodayTap.map { tap in { (_: String) in tap() } }
                )
                .accessibilityLabel("Today's cost by hour")
                .accessibilityHint(onTodayTap != nil ? "Opens today's detailed breakdown" : "")
            }
        }
        // The first frame draws the hours, as the `@Query` did.
        .onAppear {
            guard reads.shown == nil, let ticket = reads.begin(key) else { return }
            guard let next = key.loadNow(modelContext.container, Self.derive) else {
                // Nothing shown yet; the task below tries again.
                if reads.failed(ticket) { self.cached = Cached() }
                return
            }
            guard reads.land(ticket) else { return }
            if next != self.cached { self.cached = next }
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
                if reads.failed(ticket) { self.cached = Cached() }
                return
            }
            guard reads.land(ticket) else { return }
            if next != self.cached { self.cached = next }
        }
    }

    /// Wrapper that builds a Date for hour-of-day h on today, then
    /// runs it through the shared `pacerHour` helper. Lets the chip
    /// pick up the locale's clock format without re-implementing it.
    private func hourLabel(_ h: Int, style: PacerHourStyle) -> String {
        var components = Calendar.current.dateComponents([.year, .month, .day], from: Date())
        components.hour = h
        components.minute = 0
        let date = Calendar.current.date(from: components) ?? Date()
        return pacerHour(date, style: style)
    }
}
