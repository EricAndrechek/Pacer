import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// Whose doing an early fall was (#594): Anthropic resetting everyone (the
/// "reset early" banner), a limit reset the account's owner spent (no
/// banner), or a fall nothing can attribute (a plain banner naming no cause).
@Suite("GlobalRateLimitReset.cause")
struct GlobalResetCauseTests {

    private let now = Date(timeIntervalSince1970: 1_790_000_000)
    private var anchor: Date { now.addingTimeInterval(3 * 24 * 3600) }
    private let window = RateLimitWindowName.sevenDay

    private static func makeContext() throws -> ModelContext {
        ModelContext(try ModelContainer(
            for: RateLimitSample.self, Account.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true)))
    }

    private func addAccount(_ context: ModelContext, _ id: String, active: Bool = false) {
        context.insert(Account(id: id, organizationId: id, displayName: id, isActive: active,
                               firstSeenAt: now, lastSeenAt: now))
    }

    private func insert(_ context: ModelContext, _ account: String, minutesAgo: Double, pct: Double,
                        keepsAnchor: Bool = true) {
        context.insert(RateLimitSample(
            sampledAt: now.addingTimeInterval(-minutesAgo * 60), window: window,
            usedPercentage: pct, resetsAt: keepsAnchor ? anchor : nil,
            source: RateLimitSource.oauth, accountId: account))
    }

    /// `account` at 60%, then at zero for the last ten minutes.
    private func fall(_ context: ModelContext, _ account: String, keepsAnchor: Bool = true) {
        insert(context, account, minutesAgo: 15, pct: 60)
        insert(context, account, minutesAgo: 10, pct: 0, keepsAnchor: keepsAnchor)
        insert(context, account, minutesAgo: 5, pct: 0, keepsAnchor: keepsAnchor)
        insert(context, account, minutesAgo: 0, pct: 0, keepsAnchor: keepsAnchor)
    }

    private func detect(_ context: ModelContext, _ account: String?) -> GlobalRateLimitReset.Detection? {
        GlobalRateLimitReset.detectRecent(
            in: context, account: account, window: window, lookback: (7 * 24 + 1) * 3600,
            highWatermark: 15, minAnchorLead: 30 * 60, now: now)
    }

    // MARK: - What a detection now carries

    @MainActor
    @Test("a detection says when the fall was seen, and whether the reset time was cleared")
    func detectionCarriesTheFall() throws {
        let kept = try Self.makeContext()
        fall(kept, "orgA")
        try kept.save()
        let found = try #require(detect(kept, "orgA"))
        #expect(found.droppedAt == now.addingTimeInterval(-10 * 60))
        #expect(found.confirmedAt == now)
        #expect(!found.anchorCleared)

        let cleared = try Self.makeContext()
        fall(cleared, "orgA", keepsAnchor: false)
        try cleared.save()
        let nulled = try #require(detect(cleared, "orgA"))
        #expect(nulled.anchorCleared)
    }

    // MARK: - The rule

    private func detection(cleared: Bool = false) -> GlobalRateLimitReset.Detection {
        GlobalRateLimitReset.Detection(
            droppedFrom: 98, droppedTo: 0, resetsAt: anchor, confirmedAt: now,
            droppedAt: now.addingTimeInterval(-600), anchorCleared: cleared)
    }

    @Test("company within the hour or a cleared reset time is Anthropic's; a witness makes it the owner's; else unclear")
    func rule() {
        typealias G = GlobalRateLimitReset
        let fall = detection()
        let droppedAt = fall.droppedAt
        func cause(_ elsewhere: G.Elsewhere, at: Date? = nil) -> G.Cause {
            G.cause(of: fall, elsewhere: elsewhere, window: RateLimitWindowName.sevenDay, now: at ?? now)
        }
        // Another account fell within the hour, either side: Anthropic's,
        // whatever any witness says.
        #expect(cause(.init(falls: [droppedAt.addingTimeInterval(59 * 60)], witnesses: 2)) == .anthropic)
        #expect(cause(.init(falls: [droppedAt.addingTimeInterval(-59 * 60)])) == .anthropic)
        // A fall over an hour away is not company.
        #expect(cause(.init(falls: [droppedAt.addingTimeInterval(61 * 60)], witnesses: 1)) == .usedReset)
        #expect(cause(.init(witnesses: 1)) == .usedReset)
        // Nobody to compare with: unclear.
        #expect(cause(.init()) == .unclear)
        #expect(cause(.init(falls: [droppedAt.addingTimeInterval(61 * 60)])) == .unclear)
        // Someone who could tell, not read since: wait, then unclear.
        #expect(cause(.init(awaiting: 1)) == .undecided)
        #expect(cause(.init(awaiting: 1), at: droppedAt.addingTimeInterval(G.witnessWait)) == .unclear)
        // A spent reset never clears the reset time: that one is Anthropic's
        // whoever else was read.
        #expect(G.cause(of: detection(cleared: true), elsewhere: .init(witnesses: 3),
                        window: RateLimitWindowName.sevenDay, now: now) == .anthropic)
        // The 5-hour window reports no reset time when empty, so the owner's
        // own used reset can clear it: no proof there. The others decide.
        let fiveHour = RateLimitWindowName.fiveHour
        #expect(G.cause(of: detection(cleared: true), elsewhere: .init(), window: fiveHour, now: now) == .unclear)
        #expect(G.cause(of: detection(cleared: true), elsewhere: .init(witnesses: 1), window: fiveHour,
                        now: now) == .usedReset)
        #expect(G.cause(of: detection(cleared: true),
                        elsewhere: .init(falls: [fall.droppedAt]), window: fiveHour, now: now) == .anthropic)
        #expect(G.cause(of: detection(cleared: true), elsewhere: .init(), window: RateLimitWindowName.sevenDay,
                        now: now) == .anthropic)
    }

    @Test("an account testifies only when it stood high enough before and was read again after")
    func testimony() {
        typealias G = GlobalRateLimitReset
        let at = now
        func reading(_ minutes: Double, _ percent: Double) -> LimitResetUse.Reading {
            .init(at: at.addingTimeInterval(minutes * 60), percent: percent, resetsAt: anchor)
        }
        #expect(G.testimony(of: [reading(-20, 40), reading(5, 41)], at: at) == .witness)
        #expect(G.testimony(of: [reading(5, 41), reading(-20, 40)], at: at) == .witness, "any order")
        #expect(G.testimony(of: [reading(-20, 40), reading(5, 20)], at: at) == .witness, "half is enough")
        #expect(G.testimony(of: [reading(-20, 40)], at: at) == .awaiting)
        // Fell (or nearly): not a witness, and not counted as a fall here.
        #expect(G.testimony(of: [reading(-20, 40), reading(5, 3)], at: at) == .nothing)
        // Too low for a reset to show, or no reading in the hour before.
        #expect(G.testimony(of: [reading(-20, 9), reading(5, 9)], at: at) == .nothing)
        #expect(G.testimony(of: [reading(-61, 40), reading(5, 41)], at: at) == .nothing)
        #expect(G.testimony(of: [], at: at) == .nothing)
        // Only the reading just before counts: a high one earlier, then a low one, says nothing.
        #expect(G.testimony(of: [reading(-40, 50), reading(-10, 2), reading(5, 3)], at: at) == .nothing)
        // A reading after the hour is not "after".
        #expect(G.testimony(of: [reading(-20, 40), reading(61, 41)], at: at) == .awaiting)
    }

    // MARK: - The banners

    @Test("the unclear banner states the fact with the account caption and names no cause")
    func unclearBanner() throws {
        typealias G = GlobalRateLimitReset
        let fall = detection()
        let plain = try #require(G.banner(for: .unclear, windowLabel: "7-day", label: "7-day · Work", detection: fall))
        #expect(plain.title == "Pacer 7-day · Work limit reset")
        #expect(plain.body == "Usage went from 98% to 0% before the scheduled reset, which hasn't moved.")
        for word in ["Anthropic", "used", "early"] {
            #expect(!plain.title.contains(word) && !plain.body.contains(word), "\(word)")
        }
        let single = try #require(G.banner(for: .unclear, windowLabel: "7-day", label: "7-day", detection: fall))
        #expect(single.title == "Pacer 7-day limit reset")
        // Anthropic's keeps its words; the owner's own and an undecided one post nothing.
        let anthropic = try #require(G.banner(for: .anthropic, windowLabel: "7-day", label: "7-day · Work", detection: fall))
        #expect(anthropic.title == "Pacer: 7-day limit reset early")
        #expect(anthropic.body.hasPrefix("Anthropic appears to have reset limits ahead of schedule — 7-day usage dropped from 98% to 0%"))
        #expect(G.banner(for: .usedReset, windowLabel: "7-day", label: "7-day", detection: fall) == nil)
        #expect(G.banner(for: .undecided, windowLabel: "7-day", label: "7-day", detection: fall) == nil)
    }

    // MARK: - Against the store

    private func cause(_ found: GlobalRateLimitReset.Detection, _ context: ModelContext,
                       account: String? = "orgA", at: Date? = nil) -> GlobalRateLimitReset.Cause {
        GlobalRateLimitReset.cause(of: found, account: account, window: window, in: context, now: at ?? now)
    }

    @MainActor
    @Test("one account falls and another, read across it, does not: a used reset, so no banner")
    func oneAccountAlone() throws {
        let context = try Self.makeContext()
        addAccount(context, "orgA", active: true)
        addAccount(context, "orgB")
        fall(context, "orgA")
        // orgB only climbs through the same hour.
        insert(context, "orgB", minutesAgo: 30, pct: 40)
        insert(context, "orgB", minutesAgo: 8, pct: 41)
        insert(context, "orgB", minutesAgo: 3, pct: 42)
        try context.save()
        let found = try #require(detect(context, "orgA"))
        #expect(cause(found, context) == .usedReset)
    }

    @MainActor
    @Test("a Mac with a single account cannot tell: unclear, so the plain banner")
    func theOnlyAccount() throws {
        let context = try Self.makeContext()
        addAccount(context, "orgA", active: true)
        fall(context, "orgA")
        try context.save()
        let found = try #require(detect(context, "orgA"))
        #expect(!found.anchorCleared, "the reset time is unchanged")
        let unclear = cause(found, context)
        #expect(unclear == .unclear)
        let banner = try #require(GlobalRateLimitReset.banner(
            for: unclear, windowLabel: "7-day", label: "7-day", detection: found))
        #expect(banner.title == "Pacer 7-day limit reset")
        #expect(banner.body == "Usage went from 60% to 0% before the scheduled reset, which hasn't moved.")
    }

    @MainActor
    @Test("other accounts near zero cannot tell either: unclear")
    func idleOthers() throws {
        let context = try Self.makeContext()
        addAccount(context, "orgA", active: true)
        addAccount(context, "orgB")
        fall(context, "orgA")
        insert(context, "orgB", minutesAgo: 30, pct: 2)
        insert(context, "orgB", minutesAgo: 5, pct: 2)
        try context.save()
        let found = try #require(detect(context, "orgA"))
        #expect(cause(found, context) == .unclear)
    }

    @MainActor
    @Test("another account that could tell, not read since: undecided, then unclear once the wait is over")
    func awaitingAnother() throws {
        let context = try Self.makeContext()
        addAccount(context, "orgA", active: true)
        addAccount(context, "orgB")
        fall(context, "orgA")
        insert(context, "orgB", minutesAgo: 15, pct: 40)
        try context.save()
        let found = try #require(detect(context, "orgA"))
        #expect(cause(found, context) == .undecided)
        #expect(cause(found, context, at: now.addingTimeInterval(15 * 60)) == .unclear)
    }

    @MainActor
    @Test("two accounts fall within the hour: Anthropic reset everyone, and the alert stands")
    func severalAccounts() throws {
        let context = try Self.makeContext()
        addAccount(context, "orgA", active: true)
        addAccount(context, "orgB")
        fall(context, "orgA")
        insert(context, "orgB", minutesAgo: 30, pct: 70)
        insert(context, "orgB", minutesAgo: 8, pct: 0)
        insert(context, "orgB", minutesAgo: 3, pct: 0)
        try context.save()
        let found = try #require(detect(context, "orgA"))
        #expect(cause(found, context) == .anthropic)
    }

    @MainActor
    @Test("another account's fall a day earlier is not company")
    func anotherDay() throws {
        let context = try Self.makeContext()
        addAccount(context, "orgA", active: true)
        addAccount(context, "orgB")
        fall(context, "orgA")
        insert(context, "orgB", minutesAgo: 1500, pct: 70)
        insert(context, "orgB", minutesAgo: 1440, pct: 0)
        insert(context, "orgB", minutesAgo: 1435, pct: 0)
        // And read across this fall, at 11% and 12%: a witness.
        insert(context, "orgB", minutesAgo: 20, pct: 11)
        insert(context, "orgB", minutesAgo: 5, pct: 12)
        try context.save()
        let found = try #require(detect(context, "orgA"))
        #expect(cause(found, context) == .usedReset)
    }

    @MainActor
    @Test("a cleared reset time is Anthropic's, alone or not; and with no account to leave out, the alert is as it was")
    func theOldBehaviourWhereItCannotTell() throws {
        let cleared = try Self.makeContext()
        addAccount(cleared, "orgA", active: true)
        fall(cleared, "orgA", keepsAnchor: false)
        try cleared.save()
        let nulled = try #require(detect(cleared, "orgA"))
        #expect(nulled.anchorCleared)
        #expect(cause(nulled, cleared) == .anthropic)

        // Rows read without an account (from before they were stamped).
        let unscoped = try Self.makeContext()
        addAccount(unscoped, "orgA", active: true)
        fall(unscoped, "orgA")
        try unscoped.save()
        let found = try #require(detect(unscoped, nil))
        #expect(cause(found, unscoped, account: nil) == .anthropic)
    }
}
