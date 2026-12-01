import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// The wiring a Dashboard card reads its rollups through (#428), without a
/// window: the key a card builds in `body`, which read it shows, and the
/// off-main load. The SwiftUI half (`.task(id:)` re-running on the key) is the
/// framework's; what decides what lands on screen is here.
@Suite("Dashboard reads")
@MainActor
struct DashboardReadTests {

    private func key(_ account: String?, _ day: String, _ writes: UInt64) -> DashboardRollupKey {
        DashboardRollupKey(account: account, day: day, writes: writes)
    }

    // MARK: - The key

    /// A gate and a samples signal on their own center, displays driven here.
    @MainActor
    private final class Rig {
        let center = NotificationCenter()
        var allAsleep = false
        private(set) var gate: ViewRefreshGate!
        private(set) var signal: SampleWriteSignal!

        init() {
            gate = ViewRefreshGate(center: center,
                                   allDisplaysAsleep: { [unowned self] in self.allAsleep },
                                   log: { _ in })
            signal = SampleWriteSignal(center: center)
        }

        func scan() {
            center.post(name: .pacerScanCycleDidComplete, object: ScanCycleSummary(samplesChanged: true))
        }
    }

    /// The key a card builds in `body` moves with every samples cycle while
    /// awake (so its task re-runs), not at all while every display sleeps,
    /// and once on wake (one read per card, not one per held cycle).
    @Test func theKeyFollowsTheGatedSignal() {
        let rig = Rig()
        rig.gate.displaysReported(asleep: false)
        let first = DashboardRollupKey(account: "work", signal: rig.signal)
        #expect(first.day == PacerToday.shared.key)
        rig.scan()
        let awake = DashboardRollupKey(account: "work", signal: rig.signal)
        #expect(awake != first)
        #expect(awake.sameView(as: first))

        rig.allAsleep = true
        rig.gate.displaysReported(asleep: true)
        for _ in 0..<3 { rig.scan() }
        #expect(DashboardRollupKey(account: "work", signal: rig.signal) == awake)

        rig.allAsleep = false
        rig.gate.displaysReported(asleep: false)
        let woken = DashboardRollupKey(account: "work", signal: rig.signal)
        #expect(woken.writes == awake.writes + 1)
    }

    @Test func aScopeOrADayIsAnotherView() {
        let a = key("work", "2026-12-01", 3)
        #expect(a.sameView(as: key("work", "2026-12-01", 9)))
        #expect(!a.sameView(as: key("home", "2026-12-01", 3)))
        #expect(!a.sameView(as: key(nil, "2026-12-01", 3)))
        #expect(!a.sameView(as: key("work", "2026-12-02", 3)))
    }

    // MARK: - Which read lands
    //
    // `begin` and `land` are mutating, which `#expect` and `#require` cannot
    // call: each is taken first.

    private func begin(_ ledger: inout DashboardReadLedger<DashboardRollupKey>,
                       _ key: DashboardRollupKey) throws -> DashboardReadLedger<DashboardRollupKey>.Ticket {
        let ticket = ledger.begin(key)
        return try #require(ticket)
    }

    @Test func aKeyAlreadyShownReadsNothing() throws {
        var ledger = DashboardReadLedger<DashboardRollupKey>()
        let k = key("work", "2026-12-01", 1)
        let ticket = try begin(&ledger, k)
        let landed = ledger.land(ticket)
        #expect(landed)
        #expect(ledger.shown == k)
        // The task's first run after the first frame's read, or a body pass
        // that rebuilt an equal key.
        let again = ledger.begin(k)
        #expect(again == nil)
    }

    /// Scans faster than a read: each write starts a newer read before the
    /// last lands. Every read that lands in order is shown; the card keeps
    /// moving through the burst instead of waiting for it to end.
    @Test func aBurstOfWritesStillLandsEachReadInOrder() throws {
        var ledger = DashboardReadLedger<DashboardRollupKey>()
        let one = try begin(&ledger, key("work", "d", 1))
        let two = try begin(&ledger, key("work", "d", 2))
        let three = try begin(&ledger, key("work", "d", 3))
        let landed = [ledger.land(one), ledger.land(two), ledger.land(three)]
        // The first is older than asked for, but the newest landed so far.
        #expect(landed == [true, true, true])
        #expect(ledger.shown?.writes == 3)
    }

    /// Newest wins: an older read landing after a newer one would put older
    /// rows back.
    @Test func anOlderReadAfterANewerOneIsDropped() throws {
        var ledger = DashboardReadLedger<DashboardRollupKey>()
        let older = try begin(&ledger, key("work", "d", 1))
        let newer = try begin(&ledger, key("work", "d", 2))
        let landed = [ledger.land(newer), ledger.land(older)]
        #expect(landed == [true, false])
        #expect(ledger.shown?.writes == 2)
    }

    /// A read for the scope the user has left would draw one account's
    /// numbers under the other's name, even when it is the newest to land.
    @Test func aReadForAScopeOrDayLeftBehindIsDropped() throws {
        var ledger = DashboardReadLedger<DashboardRollupKey>()
        let work = try begin(&ledger, key("work", "d", 1))
        let home = try begin(&ledger, key("home", "d", 1))
        let landed = [ledger.land(work), ledger.land(home)]
        #expect(landed == [false, true])

        var midnight = DashboardReadLedger<DashboardRollupKey>()
        let yesterday = try begin(&midnight, key(nil, "2026-11-30", 4))
        _ = midnight.begin(key(nil, "2026-12-01", 4))
        let stale = midnight.land(yesterday)
        #expect(!stale)
    }

    /// Switching away and straight back while the away read runs: the card is
    /// already showing the scope it came back to, so the away read is dropped
    /// and nothing is read again.
    @Test func backToTheShownScopeDropsTheAwayRead() throws {
        var ledger = DashboardReadLedger<DashboardRollupKey>()
        let first = try begin(&ledger, key("work", "d", 1))
        _ = ledger.land(first)
        let away = try begin(&ledger, key("home", "d", 1))
        let back = ledger.begin(key("work", "d", 1))
        #expect(back == nil)
        let landed = ledger.land(away)
        #expect(!landed)
        #expect(ledger.shown == key("work", "d", 1))
    }

    // MARK: - A read that fails

    /// Switched from work to home and home's read failed: the card still
    /// holds work's rows, and must not show them under home's name. It
    /// clears, and the next key for home reads again.
    @Test func aFailedReadAfterAScopeSwitchClears() throws {
        var ledger = DashboardReadLedger<DashboardRollupKey>()
        let work = try begin(&ledger, key("work", "d", 1))
        _ = ledger.land(work)
        let home = try begin(&ledger, key("home", "d", 1))
        let cleared = ledger.failed(home)
        #expect(cleared)
        #expect(ledger.shown == nil)
        let retry = ledger.begin(key("home", "d", 1))
        #expect(retry != nil, "nothing shown, so the same key reads again")

        // Midnight is another view too.
        var day = DashboardReadLedger<DashboardRollupKey>()
        let yesterday = try begin(&day, key(nil, "2026-11-30", 1))
        _ = day.land(yesterday)
        let today = try begin(&day, key(nil, "2026-12-01", 1))
        let clearedDay = day.failed(today)
        #expect(clearedDay)
    }

    /// A newer write's read for the view on screen failed: what is shown is
    /// this view's, a write older, and stays.
    @Test func aFailedReadForTheSameViewKeepsWhatIsShown() throws {
        var ledger = DashboardReadLedger<DashboardRollupKey>()
        let first = try begin(&ledger, key("work", "d", 1))
        _ = ledger.land(first)
        let newer = try begin(&ledger, key("work", "d", 2))
        let cleared = ledger.failed(newer)
        #expect(!cleared)
        #expect(ledger.shown == key("work", "d", 1))
    }

    /// A read that is no longer the newest asked for says nothing about
    /// what to show, however it ends.
    @Test func aStaleFailedReadIsIgnored() throws {
        var ledger = DashboardReadLedger<DashboardRollupKey>()
        let work = try begin(&ledger, key("work", "d", 1))
        _ = ledger.land(work)
        let home = try begin(&ledger, key("home", "d", 1))
        _ = try begin(&ledger, key(nil, "d", 1))
        let cleared = ledger.failed(home)
        #expect(!cleared, "superseded by the all-accounts read")
        #expect(ledger.shown == key("work", "d", 1))

        // Away and straight back: the way back asked for nothing to read
        // (work is on screen), so the away read is not the newest wanted.
        var back = DashboardReadLedger<DashboardRollupKey>()
        let shown = try begin(&back, key("work", "d", 1))
        _ = back.land(shown)
        let away = try begin(&back, key("home", "d", 1))
        let returned = back.begin(key("work", "d", 1))
        #expect(returned == nil)
        let clearedBack = back.failed(away)
        #expect(!clearedBack)
        #expect(back.shown == key("work", "d", 1))
    }

    /// The first frame's read failed: nothing is shown either way, and the
    /// task's read for the same key goes ahead.
    @Test func aFailedFirstReadLeavesTheKeyToReadAgain() throws {
        var ledger = DashboardReadLedger<DashboardRollupKey>()
        let first = try begin(&ledger, key("work", "d", 1))
        let cleared = ledger.failed(first)
        #expect(cleared)
        let again = ledger.begin(key("work", "d", 1))
        #expect(again != nil)
    }

    // MARK: - The read

    @Test func loadReadsOffTheMainActorOnAContextOfItsOwn() async throws {
        let container = try ModelContainer(
            for: DailyAggregate.self, AccountDailyAggregate.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container)
        context.insert(DailyAggregate(date: "2026-12-01", model: "m", totalCostUSD: 3))
        try context.save()
        let k = key(nil, "2026-12-01", 0)
        let read: @Sendable (ModelContext, DashboardRollupKey) -> (rows: [DailyRow]?, onMain: Bool) = { context, key in
            (RollupRows.daily(in: context, account: key.account, from: key.day, through: key.day),
             Thread.isMainThread)
        }
        let loaded = await k.load(container, read)
        #expect(loaded.rows?.map(\.totalCostUSD) == [3])
        #expect(!loaded.onMain)
        // The first frame's read is the same rows, here and now.
        #expect(k.loadNow(container, read).rows == loaded.rows)
    }
}
