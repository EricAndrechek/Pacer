import Foundation
import SwiftData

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
public enum RollupRows {

    /// Daily rows dated `from` through `through` (inclusive, `yyyy-MM-dd`;
    /// nil for no upper bound), for `account`, or every account when nil.
    public static func daily(
        in context: ModelContext, account: String?, from: String, through: String? = nil
    ) -> [DailyRow] {
        let rows: [DailyRow]
        switch (account, through) {
        case let (account?, through?):
            rows = fetch(context, #Predicate<AccountDailyAggregate> {
                $0.accountId == account && $0.date >= from && $0.date <= through
            }).map(\.dailyRow)
        case let (account?, nil):
            rows = fetch(context, #Predicate<AccountDailyAggregate> {
                $0.accountId == account && $0.date >= from
            }).map(\.dailyRow)
        case let (nil, through?):
            rows = fetch(context, #Predicate<DailyAggregate> {
                $0.date >= from && $0.date <= through
            }).map(\.dailyRow)
        case (nil, nil):
            rows = fetch(context, #Predicate<DailyAggregate> { $0.date >= from }).map(\.dailyRow)
        }
        return rows.sorted { ($0.date, $0.model) < ($1.date, $1.model) }
    }

    private static func fetch<T: PersistentModel>(_ context: ModelContext, _ predicate: Predicate<T>) -> [T] {
        (try? context.fetch(FetchDescriptor<T>(predicate: predicate))) ?? []
    }

    /// One day's hourly rows, for `account` or every account.
    public static func hourly(in context: ModelContext, account: String?, date: String) -> [HourlyRow] {
        let rows: [HourlyRow]
        if let account {
            rows = ((try? context.fetch(FetchDescriptor<AccountHourlyAggregate>(
                predicate: #Predicate { $0.accountId == account && $0.date == date }))) ?? [])
                .map(\.hourlyRow)
        } else {
            rows = ((try? context.fetch(FetchDescriptor<HourlyAggregate>(
                predicate: #Predicate { $0.date == date }))) ?? [])
                .map(\.hourlyRow)
        }
        return rows.sorted { ($0.hour, $0.model) < ($1.hour, $1.model) }
    }

    /// Whether the store holds any turn or any rate-limit reading: the
    /// first-run banner's question. Two one-row fetches, not counts: a count
    /// walks a million-row table.
    public static func hasAnyData(in context: ModelContext) -> Bool {
        var turns = FetchDescriptor<TokenSample>()
        turns.fetchLimit = 1
        if let found = try? context.fetch(turns), !found.isEmpty { return true }
        var limits = FetchDescriptor<RateLimitSample>()
        limits.fetchLimit = 1
        return !((try? context.fetch(limits)) ?? []).isEmpty
    }
}
