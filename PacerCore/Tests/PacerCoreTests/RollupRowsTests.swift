import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// `RollupRows` is what the dashboard's rollup cards read in place of their
/// `@Query`s (#428). Each read must return exactly the rows the query it
/// replaces did: the same table for the scope, the same dates, nothing from
/// another account.
@Suite("Rollup rows")
struct RollupRowsTests {

    private static func makeContainer() throws -> ModelContainer {
        try ModelContainer(
            for: DailyAggregate.self, AccountDailyAggregate.self, HourlyAggregate.self,
            AccountHourlyAggregate.self, TokenSample.self, RateLimitSample.self, Account.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
    }

    private static func seed(_ context: ModelContext) throws {
        for (date, model, cost) in [("2026-11-28", "b", 1.0), ("2026-11-29", "a", 2.0),
                                    ("2026-11-30", "b", 3.0), ("2026-11-30", "a", 4.0),
                                    ("2026-12-01", "a", 5.0)] {
            context.insert(DailyAggregate(date: date, model: model, inputTokens: 10,
                                          totalCostUSD: cost))
        }
        for (account, date, model, cost) in [("work", "2026-11-30", "a", 0.5),
                                             ("work", "2026-12-01", "a", 0.25),
                                             ("home", "2026-11-30", "a", 9.0)] {
            context.insert(AccountDailyAggregate(
                accountId: account, date: date, model: model,
                inputTokens: 1, outputTokens: 0, cacheReadTokens: 0,
                cacheCreation5mTokens: 0, cacheCreation1hTokens: 0, totalCostUSD: cost))
        }
        for (date, hour, model) in [("2026-11-30", 9, "b"), ("2026-11-30", 9, "a"),
                                    ("2026-11-30", 3, "a"), ("2026-11-29", 9, "a")] {
            context.insert(HourlyAggregate(date: date, hour: hour, model: model,
                                           inputTokens: 1, totalCostUSD: 1, sampleCount: 1))
        }
        context.insert(AccountHourlyAggregate(
            accountId: "work", date: "2026-11-30", hour: 10, model: "a",
            inputTokens: 1, outputTokens: 0, cacheReadTokens: 0,
            cacheCreation5mTokens: 0, cacheCreation1hTokens: 0, totalCostUSD: 2))
        context.insert(AccountHourlyAggregate(
            accountId: "home", date: "2026-11-30", hour: 11, model: "a",
            inputTokens: 1, outputTokens: 0, cacheReadTokens: 0,
            cacheCreation5mTokens: 0, cacheCreation1hTokens: 0, totalCostUSD: 3))
        try context.save()
    }

    @Test func everyAccountReadsTheGlobalTableInclusiveOfBothEnds() throws {
        let container = try Self.makeContainer()
        try Self.seed(ModelContext(container))
        let rows = RollupRows.daily(in: ModelContext(container), account: nil,
                                    from: "2026-11-29", through: "2026-11-30")
        #expect(rows?.map(\.id) == ["2026-11-29|a", "2026-11-30|a", "2026-11-30|b"])
        #expect(rows?.map(\.totalCostUSD) == [2, 4, 3])
        // No upper bound: everything from the first day on.
        let since = RollupRows.daily(in: ModelContext(container), account: nil, from: "2026-11-30")
        #expect(since?.map(\.id) == ["2026-11-30|a", "2026-11-30|b", "2026-12-01|a"])
        // One day is a range of one.
        let today = RollupRows.daily(in: ModelContext(container), account: nil,
                                     from: "2026-12-01", through: "2026-12-01")
        #expect(today?.map(\.id) == ["2026-12-01|a"])
    }

    @Test func oneAccountReadsOnlyItsOwnRows() throws {
        let container = try Self.makeContainer()
        try Self.seed(ModelContext(container))
        let work = RollupRows.daily(in: ModelContext(container), account: "work",
                                    from: "2026-11-01", through: "2026-12-31")
        #expect(work?.map(\.id) == ["2026-11-30|a", "2026-12-01|a"])
        #expect(work?.map(\.totalCostUSD) == [0.5, 0.25])
        // No end date, as the 30-day chart and the week card read a scoped
        // account: everything of its own from the first day on.
        let since = RollupRows.daily(in: ModelContext(container), account: "work", from: "2026-12-01")
        #expect(since?.map(\.id) == ["2026-12-01|a"])
        let home = RollupRows.daily(in: ModelContext(container), account: "home", from: "2026-11-01")
        #expect(home?.map(\.totalCostUSD) == [9])
        // An account with no rows is empty, never the global table.
        let none = RollupRows.daily(in: ModelContext(container), account: "nobody",
                                    from: "2026-11-01", through: "2026-12-31")
        #expect(none == [])
    }

    @Test func hourlyReadsOneDayForTheScopeInHourOrder() throws {
        let container = try Self.makeContainer()
        try Self.seed(ModelContext(container))
        let all = RollupRows.hourly(in: ModelContext(container), account: nil, date: "2026-11-30")
        #expect(all?.map(\.id) == ["2026-11-30|3|a", "2026-11-30|9|a", "2026-11-30|9|b"])
        let work = RollupRows.hourly(in: ModelContext(container), account: "work", date: "2026-11-30")
        #expect(work?.map(\.id) == ["2026-11-30|10|a"])
        #expect(work?.first?.totalCostUSD == 2)
    }

    @Test func hasAnyDataAnswersForEitherKindOfRow() throws {
        let empty = try Self.makeContainer()
        #expect(RollupRows.hasAnyData(in: ModelContext(empty)) == false)

        let limitsOnly = try Self.makeContainer()
        let context = ModelContext(limitsOnly)
        context.insert(RateLimitSample(sampledAt: Date(), window: "five_hour", usedPercentage: 1,
                                       resetsAt: nil, source: "oauth", accountId: "work"))
        try context.save()
        #expect(RollupRows.hasAnyData(in: ModelContext(limitsOnly)) == true)
    }

    /// The pace card's accounts, read from the container it is hosted in:
    /// what its `@Query<Account>` gave it, as values.
    @Test func accountHeadingsCarryWhatThePaceCardNames() throws {
        let container = try Self.makeContainer()
        let context = ModelContext(container)
        let now = Date()
        context.insert(Account(
            id: "org-work", organizationId: "org-work", displayName: "Claude account (max)",
            isActive: true, firstSeenAt: now, lastSeenAt: now, subscriptionType: "max",
            emailAddress: "dev@acme.example"))
        try context.save()
        let entries = try #require(AccountHeading.all(in: ModelContext(container)))
        #expect(entries.count == 1)
        let entry = try #require(entries.first)
        #expect(entry.id == "org-work")
        #expect(entry.label == "dev@acme.example")
        #expect(entry.shortLabel == "dev")
        #expect(entry.isActive)
        #expect(entry.planLabel == PlanLabel.describe(subscriptionType: "max", rateLimitTier: nil))

        // A schema without accounts answers empty rather than failing.
        let bare = try ModelContainer(for: DailyAggregate.self,
                                      configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        #expect(AccountHeading.all(in: ModelContext(bare)) == [])
    }
}
