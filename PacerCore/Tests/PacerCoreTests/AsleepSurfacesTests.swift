import Foundation
import SwiftData
import Testing
@testable import PacerCore
@testable import PacerUI
import PacerTestSandbox

/// #428, second pass: what else stops while every display sleeps. The menu
/// bar's label and dropdown key on the gated write signals, widget reload
/// requests wait for the wake, and the minute clock every age is drawn on
/// holds. Each is held asleep, delivered once on wake, and never held for
/// the data path: the raw signals alerts, the live meter and the API read
/// keep moving.
@MainActor
@Suite("Surfaces held while every display sleeps")
struct AsleepSurfacesTests {

    /// A gate on its own center, with displays the test drives, and signals
    /// that go through it rather than the app's.
    @MainActor
    final class Rig {
        let center = NotificationCenter()
        var allAsleep = false
        /// What the window server's session says (#616).
        var locked: Bool? = false
        private(set) var gate: ViewRefreshGate!
        private(set) var samples: SampleWriteSignal!
        private(set) var rateLimits: RateLimitWriteSignal!

        init() {
            gate = ViewRefreshGate(center: center,
                                   allDisplaysAsleep: { [unowned self] in self.allAsleep },
                                   screenLocked: { [unowned self] in self.locked },
                                   log: { _ in })
            samples = SampleWriteSignal(center: center)
            rateLimits = RateLimitWriteSignal(gate: gate)
        }

        func sleep() {
            allAsleep = true
            gate.displaysReported(asleep: true)
        }

        func wake() {
            allAsleep = false
            gate.displaysReported(asleep: false)
        }

        /// The screen locks with the displays lit (#616).
        func lock() {
            locked = true
            gate.screenLockReported(locked: true)
        }

        func unlock() {
            locked = false
            gate.screenLockReported(locked: false)
        }

        func scanWroteSamples() {
            center.post(name: .pacerScanCycleDidComplete, object: ScanCycleSummary(samplesChanged: true))
        }
    }

    // MARK: - The data path never waits

    @Test func aRateLimitWriteMovesTheRawGenerationAsleepAndTheGatedOneOnceOnWake() {
        let rig = Rig()
        rig.sleep()
        for _ in 0..<4 { rig.rateLimits.note(Date(), account: "orgA") }
        // Alerts, the live meter and the API read this: it never waits.
        #expect(rig.rateLimits.generation == 4)
        #expect(rig.rateLimits.generation(of: "orgA") == 4)
        #expect(rig.rateLimits.dashboardGeneration == 0)

        rig.wake()
        #expect(rig.rateLimits.dashboardGeneration == 1)
        rig.gate.displaysReported(asleep: false)
        #expect(rig.rateLimits.dashboardGeneration == 1)

        // Awake: in step with every write.
        rig.rateLimits.note(Date(), account: "orgB")
        #expect(rig.rateLimits.dashboardGeneration == 2)
    }

    /// Behind a locked screen (#616) as asleep: alerts, the live meter and
    /// the API keep reading every write, and only what is drawn waits.
    @Test func aRateLimitWriteMovesTheRawGenerationWhileLockedAndTheGatedOneOnceOnUnlock() {
        let rig = Rig()
        rig.wake()
        rig.lock()
        #expect(rig.gate.isHolding)
        for _ in 0..<4 {
            rig.rateLimits.note(Date(), account: "orgA")
            rig.scanWroteSamples()
        }
        #expect(rig.rateLimits.generation == 4)
        #expect(rig.rateLimits.generation(of: "orgA") == 4)
        #expect(rig.samples.generation == 4)
        #expect(rig.rateLimits.dashboardGeneration == 0)
        #expect(rig.samples.dashboardGeneration == 0)

        rig.unlock()
        #expect(rig.rateLimits.dashboardGeneration == 1)
        #expect(rig.samples.dashboardGeneration == 1)
        rig.gate.screenLockReported(locked: false)
        #expect(rig.rateLimits.dashboardGeneration == 1)
    }

    @Test func theMenuBarKeysHoldWhileLockedAndMoveOnceOnUnlock() {
        let rig = Rig()
        rig.wake()
        rig.lock()
        func limits() -> MenuBarLabelFeed.LimitsKey {
            .current(scope: "orgA", active: "orgA", pinned: [], rateLimits: rig.rateLimits)
        }
        func usage() -> MenuBarLabelFeed.UsageKey {
            .current(day: "2026-12-11", account: "orgA", today: true, model: false, samples: rig.samples)
        }
        let before = (limits(), usage())
        for _ in 0..<3 {
            rig.scanWroteSamples()
            rig.rateLimits.note(Date(), account: "orgA")
        }
        // The status item lays nothing out for a lock screen.
        #expect(limits() == before.0)
        #expect(usage() == before.1)
        rig.unlock()
        #expect(limits().writes == before.0.writes &+ 1)
        #expect(usage().writes == before.1.writes &+ 1)
    }

    // MARK: - The menu bar's keys

    @Test func theMenuBarKeysFollowEveryWriteWhileAwake() {
        let rig = Rig()
        rig.wake()
        let usage = MenuBarLabelFeed.UsageKey.current(
            day: "2026-12-01", account: nil, today: true, model: false, samples: rig.samples)
        let limits = MenuBarLabelFeed.LimitsKey.current(
            scope: nil, active: "orgA", pinned: [], rateLimits: rig.rateLimits)
        let dropdown = MenuDropdownFeed.LimitsKey.current(
            scope: nil, active: "orgA", clients: 0, opening: 0, rateLimits: rig.rateLimits)

        rig.scanWroteSamples()
        rig.rateLimits.note(Date(), account: "orgA")

        #expect(MenuBarLabelFeed.UsageKey.current(
            day: "2026-12-01", account: nil, today: true, model: false, samples: rig.samples) != usage)
        #expect(MenuBarLabelFeed.LimitsKey.current(
            scope: nil, active: "orgA", pinned: [], rateLimits: rig.rateLimits) != limits)
        #expect(MenuDropdownFeed.LimitsKey.current(
            scope: nil, active: "orgA", clients: 0, opening: 0, rateLimits: rig.rateLimits) != dropdown)
    }

    @Test func theMenuBarKeysHoldAsleepAndMoveOnceOnWake() {
        let rig = Rig()
        rig.sleep()
        func usage() -> MenuBarLabelFeed.UsageKey {
            .current(day: "2026-12-01", account: "orgA", today: true, model: true, samples: rig.samples)
        }
        func limits() -> MenuBarLabelFeed.LimitsKey {
            .current(scope: "orgA", active: "orgA", pinned: ["orgB"], rateLimits: rig.rateLimits)
        }
        func dropdown() -> MenuDropdownFeed.LimitsKey {
            .current(scope: "orgA", active: "orgA", clients: 3, opening: 7, rateLimits: rig.rateLimits)
        }
        let before = (usage(), limits(), dropdown())

        for _ in 0..<3 {
            rig.scanWroteSamples()
            rig.rateLimits.note(Date(), account: "orgA")
        }
        // A night of scans and polls redraws nothing in the menu bar.
        #expect(usage() == before.0)
        #expect(limits() == before.1)
        #expect(dropdown() == before.2)
        // The raw signals moved all along.
        #expect(rig.samples.generation == 3)
        #expect(rig.rateLimits.generation == 3)

        rig.wake()
        // One read each on wake, not one per held write.
        #expect(usage().writes == before.0.writes &+ 1)
        #expect(limits().writes == before.1.writes &+ 1)
        #expect(dropdown().writes == before.2.writes &+ 1)
    }

    /// The status menu opening means a display is on: whatever a missed wake
    /// left held is delivered then, and the dropdown's Today row re-reads on
    /// every opening, as its blocks do.
    @Test func anOpeningDeliversWhatAMissedWakeLeftHeldAndRereadsToday() {
        let rig = Rig()
        rig.sleep()
        rig.scanWroteSamples()
        rig.rateLimits.note(Date(), account: "orgA")
        let before = MenuBarLabelFeed.UsageKey.current(
            day: "2026-12-01", account: nil, today: true, model: false, opening: 0, samples: rig.samples)
        let limitsBefore = rig.rateLimits.dashboardGeneration

        // No wake was reported; the menu opens anyway.
        rig.gate.someoneIsLooking()
        #expect(!rig.gate.isHolding)
        #expect(rig.rateLimits.dashboardGeneration == limitsBefore &+ 1)
        let after = MenuBarLabelFeed.UsageKey.current(
            day: "2026-12-01", account: nil, today: true, model: false, opening: 1, samples: rig.samples)
        #expect(after.writes == before.writes &+ 1)
        // An opening alone is a new key: Today is read again.
        #expect(MenuBarLabelFeed.UsageKey.current(
            day: "2026-12-01", account: nil, today: true, model: false, opening: 2, samples: rig.samples)
            != after)
        // The next sleep report holds again.
        rig.sleep()
        #expect(rig.gate.isHolding)
    }

    /// What the label waits for on wake: its readings come from one detached
    /// read keyed on the gated generation, which a wake moves once. Live
    /// estimates are copied at the wake itself, but they stand down an hour
    /// after their reading, so after a night the label shows its pre-sleep
    /// readings until this read lands. The read is timed here on an on-disk
    /// store with four accounts' worth of readings (both fetches indexed and
    /// capped), and printed rather than asserted: the full suite runs in
    /// parallel and starves any clock, which says nothing about the read.
    @Test func theLabelsWakeReadIsBoundedAndIndexed() async throws {
        let dir = TestSandbox.root
            .appendingPathComponent("pacer-428-wake-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let container = try PacerStore.makeModelContainer(at: dir.appendingPathComponent("pacer.sqlite"))
        let context = ModelContext(container)
        let t0 = Date(timeIntervalSince1970: 1_800_000_000)
        for account in 0..<4 {
            for i in 0..<3_000 {
                let at = t0.addingTimeInterval(Double(i) * 60)
                context.insert(RateLimitSample(
                    sampledAt: at, window: i % 2 == 0 ? "five_hour" : "seven_day",
                    usedPercentage: Double(i % 100), resetsAt: nil, source: "oauth",
                    accountId: "org-\(account)"))
                context.insert(UsageLimitSample(
                    sampledAt: at, identity: "model|fable|", kind: "model", group: "model",
                    label: "Fable", percent: Double(i % 100), resetsAt: nil, severity: "normal",
                    isActive: true, source: "oauth", accountId: "org-\(account)"))
            }
        }
        try context.save()

        let key = MenuBarLabelFeed.LimitsKey(writes: 1, scope: nil, active: "org-2", pinned: [])
        let clock = ContinuousClock()
        var read = MenuBarLabelFeed.Limits()
        let elapsed = clock.measure {
            read = MenuBarLabelFeed.readLimits(key, in: ModelContext(container))
        }
        #expect(read.account == "org-2")
        // The newest rows only, however long the history.
        #expect(!read.windows.fixed.isEmpty)
        #expect(read.windows.fixed.count <= 8)
        #expect(read.windows.scoped.count <= 64)
        print("[#428] label wake read: \(elapsed)")

        // And through the feed, as the label does it on wake.
        let feed = MenuBarLabelFeed()
        await feed.loadLimits(key, from: container)
        #expect(feed.limits == read)
    }

    // MARK: - Widget reloads

    @Test func aWidgetReloadGoesStraightThroughWhileAwake() {
        let rig = Rig()
        var sent: [String] = []
        let deferral = WidgetReloadDeferral(gate: rig.gate) { sent.append($0) }
        // Nobody has said anything yet: through.
        deferral.request("LiveSession")
        #expect(sent == ["LiveSession"])
        rig.wake()
        deferral.request("PaceGauges")
        deferral.request("PaceGauges")
        // Synchronously, and each request: the throttle behind it coalesces.
        #expect(sent == ["LiveSession", "PaceGauges", "PaceGauges"])
        #expect(deferral.held.isEmpty)
    }

    @Test func widgetReloadsAreHeldAsleepAndEachKindAskedOnceOnWake() {
        let rig = Rig()
        var sent: [String] = []
        let deferral = WidgetReloadDeferral(gate: rig.gate) { sent.append($0) }
        rig.sleep()
        for _ in 0..<20 { deferral.request("LiveSession") }
        deferral.request("PaceChart")
        deferral.request("LiveSession")
        deferral.request("TodayCost")
        #expect(sent.isEmpty)
        #expect(deferral.held == ["LiveSession", "PaceChart", "TodayCost"])

        rig.wake()
        #expect(sent == ["LiveSession", "PaceChart", "TodayCost"])
        #expect(deferral.held.isEmpty)
        // A second wake report asks for nothing again.
        rig.gate.displaysReported(asleep: false)
        #expect(sent.count == 3)
    }

    @Test func widgetReloadsAreHeldWhileLockedAndEachKindAskedOnceOnUnlock() {
        let rig = Rig()
        var sent: [String] = []
        let deferral = WidgetReloadDeferral(gate: rig.gate) { sent.append($0) }
        rig.wake()
        rig.lock()
        for _ in 0..<5 { deferral.request("LiveSession") }
        deferral.request("PaceGauges")
        #expect(sent.isEmpty)
        rig.unlock()
        #expect(sent == ["LiveSession", "PaceGauges"])
        #expect(deferral.held.isEmpty)
    }

    @Test func aSilentWakeSendsWhatWasHeldWithTheNextRequest() {
        let rig = Rig()
        var sent: [String] = []
        let deferral = WidgetReloadDeferral(gate: rig.gate) { sent.append($0) }
        rig.sleep()
        deferral.request("DailyChart")
        // A display came on without a wake notification.
        rig.allAsleep = false
        deferral.request("TopProjects")
        #expect(sent == ["DailyChart", "TopProjects"])
        #expect(!rig.gate.isHolding)
    }

    /// Quitting with the displays asleep: what the night held is asked for
    /// before the gate stops delivering, or every widget keeps the timeline
    /// it had when the displays slept.
    @Test func aQuitWhileAsleepSendsTheHeldWidgetReloads() {
        let rig = Rig()
        var sent: [String] = []
        let deferral = WidgetReloadDeferral(gate: rig.gate) { sent.append($0) }
        var dashboardWrites = 0
        rig.sleep()
        deferral.request("LiveSession")
        deferral.request("PaceGauges")
        rig.gate.offer(.rateLimitWrite) { _ in dashboardWrites += 1 }
        rig.gate.beginTermination()
        #expect(sent == ["LiveSession", "PaceGauges"])
        #expect(deferral.held.isEmpty)
        // View refreshes are still dropped at quit.
        #expect(dashboardWrites == 0)
        rig.wake()
        #expect(sent.count == 2)
        #expect(dashboardWrites == 0)
    }

    @Test func onceQuitHasBegunWidgetReloadsGoStraightThrough() {
        let rig = Rig()
        var sent: [String] = []
        let deferral = WidgetReloadDeferral(gate: rig.gate) { sent.append($0) }
        rig.sleep()
        rig.gate.beginTermination()
        // The gate delivers nothing from here; the last scan's widgets are
        // still asked for.
        deferral.request("LiveSession")
        #expect(sent == ["LiveSession"])
    }

    // MARK: - The minute clock

    /// Ticks the test hands out one at a time.
    @MainActor
    final class Ticks {
        private var waiting: CheckedContinuation<Bool, Never>?
        private(set) var asked = 0

        func next() async -> Bool {
            asked += 1
            return await withCheckedContinuation { waiting = $0 }
        }

        /// One tick comes due (`false` stops the clock).
        func fire(_ go: Bool = true) {
            let continuation = waiting
            waiting = nil
            continuation?.resume(returning: go)
        }
    }

    private func settle() async {
        for _ in 0..<20 { await Task.yield() }
    }

    @Test func theViewClockTracksTheAppsClockEachTickWhileAwake() async {
        let rig = Rig()
        rig.wake()
        let ticks = Ticks()
        let t0 = Date(timeIntervalSince1970: 1_800_000_000)
        var wall = t0
        let clock = PacerViewClock(start: t0, ticks: { await ticks.next() },
                                   source: { wall }, gate: rig.gate)
        await settle()
        #expect(clock.now == t0)
        wall = t0.addingTimeInterval(60.004)
        ticks.fire()
        await settle()
        #expect(clock.now == t0.addingTimeInterval(60.004))
        wall = t0.addingTimeInterval(120.002)
        ticks.fire()
        await settle()
        #expect(clock.now == t0.addingTimeInterval(120.002))
        // A clock set back never moves the drawn time backwards.
        wall = t0.addingTimeInterval(90)
        ticks.fire()
        await settle()
        #expect(clock.now == t0.addingTimeInterval(120.002))
        ticks.fire(false)
    }

    /// The README screenshots draw at one pinned instant (#154): however many
    /// ticks come, nothing drawn may move past it, or a PR with no visual
    /// change gets a screenshot commit ("read just now" became "read 1m ago").
    @Test func underAPinnedClockTheViewClockStaysAtThePin() async {
        let rig = Rig()
        rig.wake()
        let ticks = Ticks()
        let pin = Date(timeIntervalSince1970: 1_789_767_000)
        let clock = PacerViewClock(start: pin, ticks: { await ticks.next() },
                                   source: { pin }, gate: rig.gate)
        for _ in 0..<5 {
            await settle()
            ticks.fire()
        }
        await settle()
        #expect(clock.now == pin)
        // A wake publishes the clock's reading too: still the pin.
        rig.sleep()
        ticks.fire()
        await settle()
        rig.wake()
        await settle()
        #expect(clock.now == pin)
        ticks.fire(false)
    }

    /// The tick that came due as the displays slept is hours old by the
    /// wake: the clock publishes the time it is then, and every age, stale
    /// warning and countdown is drawn from that.
    @Test func theViewClockHoldsAsleepAndPublishesTheWakeTime() async {
        let rig = Rig()
        rig.wake()
        let ticks = Ticks()
        let t0 = Date(timeIntervalSince1970: 1_800_000_000)
        var wall = t0
        let clock = PacerViewClock(start: t0, ticks: { await ticks.next() },
                                   source: { wall }, gate: rig.gate)
        await settle()
        #expect(ticks.asked == 1)

        rig.sleep()
        wall = t0.addingTimeInterval(60)
        ticks.fire()
        await settle()
        // Held: no age on any screen moves, and the loop waits for the wake
        // rather than ticking on through the night.
        #expect(clock.now == t0)
        #expect(ticks.asked == 1)

        // A night passes.
        let wakeTime = t0.addingTimeInterval(8 * 3600 + 17)
        wall = wakeTime
        rig.wake()
        await settle()
        #expect(clock.now == wakeTime)
        // One move on wake, then back to waiting for the next tick.
        #expect(ticks.asked == 2)
        ticks.fire(false)
    }

    /// Locked with the displays lit (#616): no age moves behind the lock
    /// screen, and the unlock publishes the time it is then.
    @Test func theViewClockHoldsWhileLockedAndPublishesTheUnlockTime() async {
        let rig = Rig()
        rig.wake()
        let ticks = Ticks()
        let t0 = Date(timeIntervalSince1970: 1_800_000_000)
        var wall = t0
        let clock = PacerViewClock(start: t0, ticks: { await ticks.next() },
                                   source: { wall }, gate: rig.gate)
        await settle()
        rig.lock()
        wall = t0.addingTimeInterval(60)
        ticks.fire()
        await settle()
        #expect(clock.now == t0)
        #expect(ticks.asked == 1)

        let unlockTime = t0.addingTimeInterval(40 * 60 + 3)
        wall = unlockTime
        rig.unlock()
        await settle()
        #expect(clock.now == unlockTime)
        #expect(ticks.asked == 2)
        ticks.fire(false)
    }

    /// The real tick never lands before the instant it waits for, and under
    /// a pinned clock never lands at all.
    @Test func aTickWaitsForItsInstantOnTheAppsClock() async {
        let due = Date().addingTimeInterval(0.2)
        let tick = PacerViewClock.sleepUntil({ _ in due }, clock: { Date() })
        #expect(await tick())
        #expect(Date() >= due)

        let pin = Date(timeIntervalSince1970: 1_789_767_000)
        let pinnedTick = Task { @MainActor in
            await PacerViewClock.sleepUntil({ $0.addingTimeInterval(0.1) }, clock: { pin })()
        }
        try? await Task.sleep(for: .milliseconds(400))
        pinnedTick.cancel()
        // Cancelled while still waiting: the pinned instant never came.
        #expect(await pinnedTick.value == false)
    }

    // MARK: - Stall attribution

    @Test func theTrailListsWhatRanInAStallOldestFirstOnce() {
        MainThreadTrail.reset()
        MainThreadTrail.mark("before", at: 9.0)
        MainThreadTrail.mark("rate-limit write", at: 10.0)
        MainThreadTrail.mark("menu bar label", at: 10.1)
        MainThreadTrail.mark("rate-limit write", at: 10.2)
        MainThreadTrail.mark("status item layout", at: 10.3)
        MainThreadTrail.mark("after", at: 11.0)
        #expect(MainThreadTrail.tags(from: 10.0, to: 10.5)
                == ["rate-limit write", "menu bar label", "status item layout"])
        #expect(MainThreadTrail.tags(from: 20, to: 21).isEmpty)
        MainThreadTrail.reset()
    }

    /// One layout asks for the status item's size over and over: those marks
    /// must not push the cause that started the stretch out of the ring.
    @Test func aRepeatedMarkKeepsOneSlotAndTheCauseBeforeIt() {
        MainThreadTrail.reset()
        let layout: StaticString = "status item layout"
        MainThreadTrail.mark("rate-limit write", at: 10.0)
        for i in 0..<(MainThreadTrail.capacity * 4) {
            MainThreadTrail.mark(layout, at: 10.0 + Double(i) * 0.001)
        }
        MainThreadTrail.mark("menu bar label", at: 10.5)
        #expect(MainThreadTrail.tags(from: 10.0, to: 11.0)
                == ["rate-limit write", "status item layout", "menu bar label"])
        // The repeat carries the newest time, so a later stall still sees it.
        MainThreadTrail.reset()
        MainThreadTrail.mark(layout, at: 1.0)
        MainThreadTrail.mark(layout, at: 100.0)
        #expect(MainThreadTrail.tags(from: 99.0, to: 101.0) == ["status item layout"])
        MainThreadTrail.reset()
    }

    @Test func theTrailKeepsOnlyTheNewestMarks() {
        MainThreadTrail.reset()
        // Alternating, so no mark repeats the one before it.
        for i in 0..<(MainThreadTrail.capacity + 4) {
            if i < 4 {
                MainThreadTrail.mark(i % 2 == 0 ? "old A" : "old B", at: Double(i))
            } else {
                MainThreadTrail.mark(i % 2 == 0 ? "new A" : "new B", at: Double(i))
            }
        }
        #expect(MainThreadTrail.tags(from: 0, to: 1_000) == ["new A", "new B"])
        MainThreadTrail.reset()
    }
}
