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

/// Review fix-ups for #505: the closed dropdown still draws a change of size,
/// a copy's actions reach the poller, a change made while Usage data was off
/// is never sent, and a write landing mid-read is read again.
@MainActor
@Suite("Asleep leftovers, review")
struct AsleepLeftoversReviewTests {

    private func block(_ id: String, header: Bool = true, windows: [String] = ["five_hour", "seven_day"],
                       caption: Bool = false) -> MenuDropdownDrawing.Block {
        .init(id: id, header: header, windows: windows, caption: caption)
    }

    /// The menu is measured as it opens, from whatever was last drawn: a
    /// closed pass that changes the size must be drawn, one that only moves
    /// a number must not.
    @Test func aClosedDropdownRedrawsOnlyForAChangeOfSize() {
        let base = [block("work")]
        let closed = MenuDropdownDrawing(isOpen: false, opening: 3, layout: base)
        // Same shape: skipped, however many reads land.
        #expect(MenuDropdownDrawing(isOpen: false, opening: 3, layout: [block("work")]) == closed)
        // A new account block.
        #expect(MenuDropdownDrawing(isOpen: false, opening: 3,
                                    layout: base + [block("personal")]) != closed)
        // A new window row.
        #expect(MenuDropdownDrawing(isOpen: false, opening: 3,
                                    layout: [block("work", windows: ["five_hour", "seven_day", "model|fable|"])])
                != closed)
        // A caption line appears.
        #expect(MenuDropdownDrawing(isOpen: false, opening: 3, layout: [block("work", caption: true)]) != closed)
        // The name line appears.
        #expect(MenuDropdownDrawing(isOpen: false, opening: 3, layout: [block("work", header: false)]) != closed)
        // Before the first read: the launch layout differs from the read one,
        // so the first opening is measured from the read data.
        let launch = MenuDropdownDrawing(isOpen: false, opening: 0, layout: [block("scope", header: false)])
        #expect(MenuDropdownDrawing(isOpen: false, opening: 0, layout: [block("scope", header: false,
                                    windows: ["seven_day"])]) != launch)
    }

    final class Poller: TokenPoolTesting, @unchecked Sendable {
        let lock = NSLock()
        private var _calls: [String] = []
        var calls: [String] { lock.withLock { _calls } }
        private func note(_ s: String) { lock.withLock { _calls.append(s) } }
        func testLane(id: String) async -> TokenTestResult { note("test \(id)"); return .unavailable }
        func testAdHoc(token: String) async -> TokenTestResult { note("adhoc"); return .unavailable }
        func addManualToken(_ token: String) async -> TokenTestResult { note("add"); return .unavailable }
        func removeManualToken(id: String) async { note("remove \(id)") }
        func setActiveAccount(id: String) async { note("activate \(id)") }
        func renameAccount(id: String, to name: String) async { note("rename \(id) \(name)") }
        func rediscoverTokens() async { note("rediscover") }
    }

    @Test func aDashboardCopysActionsReachItsSourcesPoller() async {
        let copy = TokenPoolStatus(dashboardCopy: nil, gate: nil)
        let pool = TokenPoolStatus(dashboardCopy: copy, gate: nil)
        let poller = Poller()
        pool.tester = poller
        _ = await copy.testLane(id: "lane-1")
        await copy.renameAccount(id: "orgA", to: "work")
        await copy.setActiveAccount(id: "orgA")
        await copy.removeManualToken(id: "lane-2")
        await copy.rediscoverTokens()
        #expect(poller.calls == ["test lane-1", "rename orgA work", "activate orgA",
                                 "remove lane-2", "rediscover"])
    }

    @Test func aSettingChangedWhileUsageDataWasOffIsNeverSent() {
        guard let watched = AnalyticsSettings.watched.first else {
            Issue.record("no watched settings")
            return
        }
        let before = [watched.key: "0"], after = [watched.key: "1"]
        // Changed while off, read while off.
        #expect(AnalyticsSettings.changesToSend(from: before, to: after,
                                                usageWasOn: false, usageIsOn: false).isEmpty)
        // Changed while off, then Usage data turned on before the read.
        #expect(AnalyticsSettings.changesToSend(from: before, to: after,
                                                usageWasOn: false, usageIsOn: true).isEmpty)
        // Turned off before the read.
        #expect(AnalyticsSettings.changesToSend(from: before, to: after,
                                                usageWasOn: true, usageIsOn: false).isEmpty)
        // On throughout: sent, as before.
        #expect(AnalyticsSettings.changesToSend(from: before, to: after,
                                                usageWasOn: true, usageIsOn: true).count == 1)
    }

    final class Source: @unchecked Sendable {
        let lock = NSLock()
        private var _value = 1
        private var _blockFirst = true
        let proceed = DispatchSemaphore(value: 0)
        private var _started = false
        var started: Bool { lock.withLock { _started } }
        var value: Int {
            get { lock.withLock { _value } }
            set { lock.withLock { _value = newValue } }
        }
        /// The first read takes its value, then waits: a write lands mid-read.
        func read() -> Int {
            let v = value
            let block = lock.withLock { () -> Bool in defer { _blockFirst = false }; return _blockFirst }
            if block {
                lock.withLock { _started = true }
                proceed.wait()
            }
            return v
        }
    }

    @Test func aWriteLandingMidReadIsReadAgain() async {
        let source = Source()
        var applied: [Int] = []
        let read = CoalescedRead(read: { source.read() }, apply: { applied.append($0) })
        read.request()
        // Wait for the first read to have taken its value.
        for _ in 0..<400 where !source.started {
            try? await Task.sleep(for: .milliseconds(5))
        }
        #expect(source.started)
        source.value = 2
        read.request()
        source.proceed.signal()
        for _ in 0..<400 {
            if read.reads == 2 { break }
            try? await Task.sleep(for: .milliseconds(5))
        }
        #expect(applied == [1, 2])
    }
}
