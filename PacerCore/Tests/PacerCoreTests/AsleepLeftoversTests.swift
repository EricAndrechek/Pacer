import Foundation
import Testing
@testable import PacerCore

/// #505: the last view reads that followed raw signals while every display
/// slept. The token pool (republished on every poll) and the account totals
/// (every ten minutes) get gated copies; the closed status menu's dropdown
/// stops drawing. Each copy is held asleep and delivered once on wake, and
/// the published values the data path reads never wait.
@MainActor
@Suite("Asleep leftovers")
struct AsleepLeftoversTests {

    @MainActor
    final class Rig {
        let center = NotificationCenter()
        var allAsleep = false
        private(set) var gate: ViewRefreshGate!

        init() {
            gate = ViewRefreshGate(center: center,
                                   allDisplaysAsleep: { [unowned self] in self.allAsleep },
                                   log: { _ in })
        }

        func sleep() {
            allAsleep = true
            gate.displaysReported(asleep: true)
        }

        func wake() {
            allAsleep = false
            gate.displaysReported(asleep: false)
        }
    }

    // MARK: - Token pool

    @Test func theTokenPoolsCopyFollowsEveryPublishWhileAwake() {
        let rig = Rig()
        rig.wake()
        let copy = TokenPoolStatus(dashboardCopy: nil, gate: rig.gate)
        let pool = TokenPoolStatus(dashboardCopy: copy, gate: rig.gate)
        pool.publish(lanes: [], accounts: [], isActive: true, effectiveIntervalSeconds: 40)
        #expect(copy.hasLoaded)
        #expect(copy.isActive)
        #expect(copy.effectiveIntervalSeconds == 40)
    }

    @Test func theTokenPoolsCopyHoldsAsleepAndTakesTheNewestOnWake() {
        let rig = Rig()
        let copy = TokenPoolStatus(dashboardCopy: nil, gate: rig.gate)
        let pool = TokenPoolStatus(dashboardCopy: copy, gate: rig.gate)
        rig.sleep()
        for seconds in [30.0, 45, 60] {
            pool.publish(lanes: [], accounts: [], isActive: seconds < 60,
                         effectiveIntervalSeconds: seconds)
            // The poller's own pool never waits.
            #expect(pool.effectiveIntervalSeconds == seconds)
        }
        #expect(!copy.hasLoaded)
        #expect(copy.effectiveIntervalSeconds == nil)

        rig.wake()
        #expect(copy.hasLoaded)
        #expect(copy.effectiveIntervalSeconds == 60)
        #expect(!copy.isActive)
    }

    // MARK: - Account totals

    @Test func accountTotalsHoldAsleepForViewsAndNeverForTheirPublisher() {
        let rig = Rig()
        let status = AccountTotalsStatus(gate: rig.gate)
        let first = [AccountTotals(accountId: "orgA", turns: 3, firstTurnAt: nil, lastTurnAt: nil)]
        let latest = [AccountTotals(accountId: "orgA", turns: 9, firstTurnAt: nil, lastTurnAt: nil)]
        rig.wake()
        status.publish(first)
        #expect(status.dashboardTotals == first)

        rig.sleep()
        status.publish([])
        status.publish(latest)
        #expect(status.totals == latest)
        #expect(status.dashboardTotals == first)

        rig.wake()
        #expect(status.dashboardTotals == latest)
    }

    // MARK: - The closed dropdown

    @Test func theDropdownDrawsWhileOpenOnceAsItClosesAndNeverWhileClosed() {
        let opening = StatusMenuOpening()
        func drawing() -> MenuDropdownDrawing {
            MenuDropdownDrawing(isOpen: opening.isOpen, opening: opening.count)
        }
        let launch = drawing()
        // Closed: any number of passes (reads landing, a wake delivering
        // what it held) draw nothing.
        #expect(drawing() == launch)

        opening.willOpen()
        let open = drawing()
        #expect(open != launch)
        // Open: every pass draws.
        #expect(drawing() != open)

        opening.didClose()
        let closed = drawing()
        // The closing pass draws once, then holds.
        #expect(closed != open)
        #expect(drawing() == closed)

        // The next opening draws again, from what the reads kept current.
        opening.willOpen()
        #expect(drawing() != closed)
    }

    /// The dropdown's reads are keyed on the opening, so each opening reads
    /// both halves again: the menu is current whenever it opens.
    @Test func everyOpeningIsANewReadKey() {
        let opening = StatusMenuOpening()
        let todayBefore = MenuBarLabelFeed.UsageKey(day: "2026-12-02", account: nil, writes: 1,
                                                    today: true, model: false, opening: opening.count)
        let limitsBefore = MenuDropdownFeed.LimitsKey(writes: 1, scope: nil, active: nil,
                                                      clients: 0, opening: opening.count)
        opening.willOpen()
        #expect(MenuBarLabelFeed.UsageKey(day: "2026-12-02", account: nil, writes: 1, today: true,
                                          model: false, opening: opening.count) != todayBefore)
        #expect(MenuDropdownFeed.LimitsKey(writes: 1, scope: nil, active: nil, clients: 0,
                                           opening: opening.count) != limitsBefore)
    }
}

/// The App Group defaults' change observers read off the main thread, one
/// read at a time: a burst of writes (the telemetry send budget's, all night)
/// is two reads, and the last change is never missed.
@MainActor
@Suite("Coalesced defaults read")
struct CoalescedReadTests {
    final class Box: @unchecked Sendable {
        let lock = NSLock()
        private var _value = 0
        var value: Int {
            get { lock.withLock { _value } }
            set { lock.withLock { _value = newValue } }
        }
    }

    @Test func aBurstOfRequestsIsTwoReadsAndTheLastValueLands() async {
        let source = Box()
        var applied: [Int] = []
        let read = CoalescedRead(read: { source.value }, apply: { applied.append($0) })
        source.value = 1
        read.request()
        for v in 2...6 {
            source.value = v
            read.request()
        }
        for _ in 0..<200 {
            if read.reads == 2 { break }
            try? await Task.sleep(for: .milliseconds(5))
        }
        for _ in 0..<20 { await Task.yield() }
        #expect(read.reads == 2)
        #expect(applied.last == 6)
    }

    @Test func theReadIsOffTheMainThread() async {
        let onMain = Box()
        let read = CoalescedRead(read: { onMain.value = Thread.isMainThread ? 1 : 2; return 0 },
                                 apply: { _ in })
        read.request()
        for _ in 0..<200 {
            if read.reads == 1 { break }
            try? await Task.sleep(for: .milliseconds(5))
        }
        #expect(onMain.value == 2)
    }
}
