import SwiftUI
import SwiftData
import PacerCore

/// What a dashboard card drawn from the daily or hourly rollups reads again
/// on, and how it reads (#428).
///
/// **Why not `@Query`.** SwiftData re-fetches a `@Query` on the main thread
/// after every save that touches its table, and re-runs the view; a model
/// object read in `body` re-runs it again for each property. Nothing holds
/// that while every display sleeps: `ViewRefreshGate` (#407) holds signals,
/// and SwiftData is not one. On a day with the displays off for 22 hours the
/// main thread still logged 7,260 stalls asleep, 634 s of CPU, against 367
/// and 28 s in the hour and a half they were on, and 95% of it came right
/// after a store save: a scan cycle's (the rollup cards and their scan-meta
/// probes), a poll's (the pace card's accounts) or the engine's.
///
/// **The shape** (AGENTS.md, "Every cached value needs an explicit trigger"):
/// the card builds this in `body`, which reads every input, so a change to any
/// of them re-runs its `.task(id:)`:
///
/// - `account`: the scope, passed in by `DashboardView`;
/// - `day`: the local day (`PacerToday`), so midnight moves "today" on an idle
///   machine;
/// - `writes`: `SampleWriteSignal.dashboardGeneration`, which moves on every
///   scan cycle that wrote samples or rollups while any display is awake, and
///   once on wake for everything held. Only a scan cycle writes the daily and
///   hourly rollups (cost-mode and price rebuilds included), so nothing that
///   changes them is missed.
///
/// The task reads on a context of its own off the main actor (`load`) and the
/// card assigns the result in one turn, derived values included. The first
/// frame reads at once (`loadNow`), as the `@Query` did, so a card never draws
/// an empty state over data it has.
struct DashboardRollupKey: Equatable, Sendable {
    /// The account the card counts; nil for every account.
    let account: String?
    let day: String
    let writes: UInt64

    /// Reads the day and the gated write signal, so the `body` building this
    /// depends on both.
    @MainActor
    init(account: String?) {
        self.account = account
        day = PacerToday.shared.key
        writes = SampleWriteSignal.shared.dashboardGeneration
    }

    /// `read` off the main actor, on a context of its own. Tracked by
    /// `RenderReadiness`, so a headless render waits for it.
    func load<Value: Sendable>(
        _ container: ModelContainer,
        _ read: @escaping @Sendable (ModelContext, DashboardRollupKey) -> Value
    ) async -> Value {
        let key = self
        return await RenderReadiness.task("dashboard-rollups", priority: .userInitiated) {
            read(ModelContext(container), key)
        }.value
    }

    /// `read` on the calling thread: only for a card's first frame, which the
    /// `@Query` it replaces also fetched on the main thread.
    func loadNow<Value>(_ container: ModelContainer, _ read: (ModelContext, DashboardRollupKey) -> Value) -> Value {
        read(ModelContext(container), self)
    }

    /// `days` back from `now` as a rollup date key ("2026-11-24").
    nonisolated static func date(daysBack days: Int, from now: Date) -> String {
        TokenSample.formatDate(Calendar.current.date(byAdding: .day, value: -days, to: now) ?? now)
    }
}
