import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// The per-account totals are counted from every row once, then kept up by
/// adding the rows written since, and counted again whenever rows already
/// counted change (`AccountTotalsStore.invalidate`) or a day has passed.
@Suite("Account totals: incremental")
@ScanActor
struct AccountTotalsIncrementalTests {

    static func at(_ offset: TimeInterval) -> Date { Date(timeIntervalSince1970: 1_780_000_000 + offset) }

    static func container() throws -> ModelContainer {
        try ModelContainer(for: TokenSample.self, Account.self, AccountActivation.self,
                           configurations: ModelConfiguration(isStoredInMemoryOnly: true))
    }

    static func sample(_ when: Date, account: String?) -> TokenSample {
        let s = TokenSample(sampledAt: when, date: TokenSample.formatDate(when), model: "claude-opus-5",
                            inputTokens: 1, outputTokens: 1, cacheReadTokens: 0,
                            cacheCreation5mTokens: 0, cacheCreation1hTokens: 0)
        s.accountId = account
        return s
    }

    static func seed(_ c: ModelContainer, _ rows: [(TimeInterval, String?)]) throws {
        let ctx = ModelContext(c)
        for (t, a) in rows { ctx.insert(sample(at(t), account: a)) }
        try ctx.save()
    }

    static func accounts(_ c: ModelContainer, _ ids: [String]) throws {
        let ctx = ModelContext(c)
        for id in ids {
            ctx.insert(Account(id: id, organizationId: id, displayName: id, isActive: true,
                               firstSeenAt: at(0), lastSeenAt: at(0), latestPolledAt: at(0)))
        }
        try ctx.save()
    }

    @Test func rowsWrittenSinceAreAddedWithoutCountingAgain() throws {
        let c = try Self.container()
        try Self.accounts(c, ["a", "b"])
        try Self.seed(c, [(100, "a"), (200, "a"), (300, "b"), (400, nil)])
        let store = AccountTotalsStore()
        #expect(store.refreshIfNeeded(container: c, force: true, now: Self.at(1000)))
        #expect(store.exactCounts == 1)
        #expect(store.snapshot() == AccountTotalsStore.compute(container: c))

        // New turns, one older than any counted (a transcript scanned late),
        // one for an account with none yet, one unattributed.
        try Self.accounts(c, ["c"])
        try Self.seed(c, [(50, "a"), (500, "b"), (600, "c"), (700, nil)])
        #expect(store.refreshIfNeeded(container: c, force: true, now: Self.at(2000)))
        #expect(store.exactCounts == 1)
        #expect(store.snapshot() == AccountTotalsStore.compute(container: c))

        // Nothing new: the same answer, still not counted again.
        store.refreshIfNeeded(container: c, force: true, now: Self.at(3000))
        #expect(store.exactCounts == 1)
        #expect(store.snapshot() == AccountTotalsStore.compute(container: c))
    }

    @Test func restampedTurnsAreCountedAgain() throws {
        let c = try Self.container()
        try Self.accounts(c, ["solo"])
        try Self.seed(c, [(100, nil), (200, nil), (300, "solo")])
        let store = AccountTotalsStore()
        store.refreshIfNeeded(container: c, force: true, now: Self.at(1000))
        let ctx = ModelContext(c)
        _ = try AccountBackfill.assign(accountId: "solo", from: nil, through: Self.at(1000), context: ctx,
                                       evidence: "test", source: AccountActivation.sourceBackfill)
        // `assign` reports to the app's store; this one is told the same.
        store.invalidate()
        store.refreshIfNeeded(container: c, force: true, now: Self.at(2000))
        #expect(store.exactCounts == 2)
        #expect(store.snapshot() == AccountTotalsStore.compute(container: c))
        #expect(store.snapshot().first?.turns == 3)
    }

    /// Every way rows already counted can change reports it: a restamp, and
    /// duplicates removed. Checked on the app's store in one stretch on its
    /// actor, so no other refresh can run between.
    @Test func everyRestampReportsItself() throws {
        let c = try Self.container()
        try Self.accounts(c, ["solo"])
        try Self.seed(c, [(100, nil)])
        let shared = AccountTotalsStore.shared
        shared.refreshIfNeeded(container: c, force: true)
        shared.refreshIfNeeded(container: c, force: true)
        _ = try AccountBackfill.assign(accountId: "solo", from: nil, through: Self.at(1000),
                                       context: ModelContext(c), evidence: "test",
                                       source: AccountActivation.sourceBackfill)
        #expect(shared.exactOwed == 2)
    }

    @Test func aDayLaterEverythingIsCountedAgain() throws {
        let c = try Self.container()
        try Self.accounts(c, ["a"])
        try Self.seed(c, [(100, "a")])
        let store = AccountTotalsStore()
        store.refreshIfNeeded(container: c, force: true, now: Self.at(0))
        store.refreshIfNeeded(container: c, force: true, now: Self.at(AccountTotalsStore.exactInterval - 60))
        #expect(store.exactCounts == 1)
        store.refreshIfNeeded(container: c, force: true, now: Self.at(AccountTotalsStore.exactInterval + 60))
        #expect(store.exactCounts == 2)
    }
}
