import Foundation
import SwiftData
import Synchronization

/// The daily and hourly rollups a dashboard card draws, read as plain values
/// for every account or one (#428).
///
/// The cards held these as `@Query`s, one pair per card (the global table and
/// the per-account one, both live). SwiftData re-fetches a `@Query` on the
/// main thread after every save that touches its table and re-runs the view,
/// and nothing can hold that while every display sleeps (`ViewRefreshGate`
/// holds signals, not SwiftData). So a card reads through this instead, on a
/// context of its own off the main actor, when `SampleWriteSignal.
/// dashboardGeneration`, the scope or the day moves.
///
/// Rows come back sorted by date, then model (then hour), so the same store
/// reads the same way twice and a card can compare what it read with what it
/// shows.
///
/// **A failed read is nil, never empty.** Empty means "no usage", which a card
/// draws as its empty state; a fetch that failed (the store busy migrating, a
/// context error) says nothing about usage, so the card keeps what it shows,
/// as `AccountList` does. The first failure is logged; the rest are not, so a
/// store that keeps failing cannot fill the log from seven cards a cycle.
public enum RollupRows {

    /// Daily rows dated `from` through `through` (inclusive, `yyyy-MM-dd`;
    /// nil for no upper bound), for `account`, or every account when nil.
    /// Nil when the fetch failed.
    public static func daily(
        in context: ModelContext, account: String?, from: String, through: String? = nil
    ) -> [DailyRow]? {
        let rows: [DailyRow]?
        switch (account, through) {
        case let (account?, through?):
            rows = fetch(context, #Predicate<AccountDailyAggregate> {
                $0.accountId == account && $0.date >= from && $0.date <= through
            })?.map(\.dailyRow)
        case let (account?, nil):
            rows = fetch(context, #Predicate<AccountDailyAggregate> {
                $0.accountId == account && $0.date >= from
            })?.map(\.dailyRow)
        case let (nil, through?):
            rows = fetch(context, #Predicate<DailyAggregate> {
                $0.date >= from && $0.date <= through
            })?.map(\.dailyRow)
        case (nil, nil):
            rows = fetch(context, #Predicate<DailyAggregate> { $0.date >= from })?.map(\.dailyRow)
        }
        return rows?.sorted { ($0.date, $0.model) < ($1.date, $1.model) }
    }

    /// One day's hourly rows, for `account` or every account. Nil when the
    /// fetch failed.
    public static func hourly(in context: ModelContext, account: String?, date: String) -> [HourlyRow]? {
        let rows: [HourlyRow]?
        if let account {
            rows = fetch(context, #Predicate<AccountHourlyAggregate> {
                $0.accountId == account && $0.date == date
            })?.map(\.hourlyRow)
        } else {
            rows = fetch(context, #Predicate<HourlyAggregate> { $0.date == date })?.map(\.hourlyRow)
        }
        return rows?.sorted { ($0.hour, $0.model) < ($1.hour, $1.model) }
    }

    /// Whether the store holds any turn or any rate-limit reading: the
    /// first-run banner's question. Two one-row fetches, not counts: a count
    /// walks a million-row table. Nil when a fetch failed.
    public static func hasAnyData(in context: ModelContext) -> Bool? {
        var turns = FetchDescriptor<TokenSample>()
        turns.fetchLimit = 1
        var limits = FetchDescriptor<RateLimitSample>()
        limits.fetchLimit = 1
        guard let found = fetch(context, turns) else { return nil }
        if !found.isEmpty { return true }
        return fetch(context, limits).map { !$0.isEmpty }
    }

    private static func fetch<T: PersistentModel>(_ context: ModelContext, _ predicate: Predicate<T>) -> [T]? {
        fetch(context, FetchDescriptor<T>(predicate: predicate))
    }

    private static func fetch<T: PersistentModel>(_ context: ModelContext, _ descriptor: FetchDescriptor<T>) -> [T]? {
        do {
            return try context.fetch(descriptor)
        } catch {
            noteFailure(error, entity: String(describing: T.self))
            return nil
        }
    }

    private static let loggedFailure = Mutex(false)

    /// Domain and code only: a description can carry a store path.
    private static func noteFailure(_ error: any Error, entity: String) {
        let first = loggedFailure.withLock { logged in
            defer { logged = true }
            return !logged
        }
        guard first else { return }
        let ns = error as NSError
        Log.write("Dashboard", "rollup read failed (\(entity), \(ns.domain) \(ns.code)); "
                  + "cards keep what they show. Later failures are not logged.")
    }
}
