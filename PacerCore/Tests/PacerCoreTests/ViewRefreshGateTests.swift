import Foundation
import Testing
@testable import PacerCore

/// `ViewRefreshCoalescer` and `ViewRefreshGate` (#407): dashboard refresh
/// signals are held only while every display is asleep, and each one held is
/// delivered exactly once on wake. Nothing may be left stale and nothing may
/// wait while anyone could be looking.
@Suite("View refresh coalescer")
struct ViewRefreshCoalescerTests {

    private let t0 = Date(timeIntervalSince1970: 1_000_000)
    // `offer` is mutating, which `#expect` cannot call: each is taken first.

    @Test func unknownStatePassesEverythingThrough() {
        var c = ViewRefreshCoalescer()
        #expect(c.displays == .unknown)
        for signal in ViewRefreshSignal.allCases {
            do { let passed = c.offer(signal); #expect(passed) }
        }
        #expect(c.held.isEmpty)
        // Leaving unknown is not a wake: nothing to flush.
        #expect(c.setDisplays(.awake, now: t0) == nil)
    }

    @Test func awakePassesStraightThrough() {
        var c = ViewRefreshCoalescer()
        _ = c.setDisplays(.awake, now: t0)
        do { let passed = c.offer(.scanCycle, summary: ScanCycleSummary(samplesChanged: true)); #expect(passed) }
        do { let passed = c.offer(.rateLimitWrite); #expect(passed) }
        #expect(c.held.isEmpty)
        #expect(c.heldScan == nil)
    }

    @Test func asleepHoldsAndWakeDeliversEachDistinctSignalOnce() {
        var c = ViewRefreshCoalescer()
        _ = c.setDisplays(.asleep, now: t0)
        do { let passed = c.offer(.rateLimitWrite); #expect(!passed) }
        do { let passed = c.offer(.scanCycle, summary: ScanCycleSummary(samplesChanged: true)); #expect(!passed) }
        do { let passed = c.offer(.rateLimitWrite); #expect(!passed) }
        do { let passed = c.offer(.engineRecompute); #expect(!passed) }
        do { let passed = c.offer(.scanCycle, summary: ScanCycleSummary(projectAttributionChanged: true)); #expect(!passed) }
        do { let passed = c.offer(.minuteTick); #expect(!passed) }
        do { let passed = c.offer(.minuteTick); #expect(!passed) }

        let flush = c.setDisplays(.awake, now: t0.addingTimeInterval(3600))
        #expect(flush?.signals == [.rateLimitWrite, .scanCycle, .engineRecompute, .minuteTick])
        #expect(flush?.scanSummary == ScanCycleSummary(samplesChanged: true, projectAttributionChanged: true))
        #expect(flush?.heldFor == 3600)
        // Cleared: the next wake has nothing left over.
        #expect(c.held.isEmpty)
        #expect(c.heldScan == nil)
    }

    @Test func aWakeWithNothingHeldDeliversNothing() {
        var c = ViewRefreshCoalescer()
        _ = c.setDisplays(.asleep, now: t0)
        let flush = c.setDisplays(.awake, now: t0.addingTimeInterval(5))
        #expect(flush?.signals == [])
        #expect(flush?.scanSummary == nil)
    }

    @Test func aRepeatedSleepReportKeepsTheFirstStartAndTheHeld() {
        var c = ViewRefreshCoalescer()
        _ = c.setDisplays(.asleep, now: t0)
        do { let passed = c.offer(.engineRecompute); #expect(!passed) }
        #expect(c.setDisplays(.asleep, now: t0.addingTimeInterval(60)) == nil)
        let flush = c.setDisplays(.awake, now: t0.addingTimeInterval(120))
        #expect(flush?.signals == [.engineRecompute])
        #expect(flush?.heldFor == 120)
    }

    @Test func sleepWakeSleepNeitherDropsNorDuplicates() {
        var c = ViewRefreshCoalescer()
        _ = c.setDisplays(.asleep, now: t0)
        do { let passed = c.offer(.scanCycle, summary: ScanCycleSummary(samplesChanged: true)); #expect(!passed) }
        let first = c.setDisplays(.awake, now: t0.addingTimeInterval(10))
        #expect(first?.signals == [.scanCycle])

        // Awake: straight through, not added to anything.
        do { let passed = c.offer(.rateLimitWrite); #expect(passed) }

        _ = c.setDisplays(.asleep, now: t0.addingTimeInterval(20))
        do { let passed = c.offer(.liveMeter); #expect(!passed) }
        let second = c.setDisplays(.awake, now: t0.addingTimeInterval(30))
        // Only what was held in the second sleep: the first's scan cycle was
        // already delivered, and the awake write never held.
        #expect(second?.signals == [.liveMeter])
        #expect(second?.scanSummary == nil)
        #expect(second?.heldFor == 10)
    }

    @Test func goingUnknownFromAsleepFlushes() {
        var c = ViewRefreshCoalescer()
        _ = c.setDisplays(.asleep, now: t0)
        do { let passed = c.offer(.engineRecompute); #expect(!passed) }
        #expect(c.setDisplays(.unknown, now: t0)?.signals == [.engineRecompute])
        do { let passed = c.offer(.engineRecompute); #expect(passed) }
    }

    @Test func aHeldScanWithoutASummaryMeansEverything() {
        var c = ViewRefreshCoalescer()
        _ = c.setDisplays(.asleep, now: t0)
        do { let passed = c.offer(.scanCycle, summary: ScanCycleSummary(samplesChanged: true)); #expect(!passed) }
        do { let passed = c.offer(.scanCycle, summary: nil); #expect(!passed) }
        let flush = c.setDisplays(.awake, now: t0)
        #expect(flush?.scanSummary == .everything)
    }

    @Test func mergingKeepsTheAccountOnlyWhenEveryWriterAgrees() {
        let a = ScanCycleSummary(rateLimitsChanged: true, rateLimitAccountId: "A")
        let a2 = ScanCycleSummary(rateLimitsChanged: true, rateLimitAccountId: "A")
        let b = ScanCycleSummary(rateLimitsChanged: true, rateLimitAccountId: "B")
        let unknown = ScanCycleSummary(rateLimitsChanged: true)
        let samples = ScanCycleSummary(samplesChanged: true)

        #expect(a.merged(with: a2).rateLimitAccountId == "A")
        #expect(a.merged(with: b).rateLimitAccountId == nil)
        #expect(a.merged(with: unknown).rateLimitAccountId == nil)
        // A summary that wrote no rate limits says nothing about whose.
        #expect(samples.merged(with: a).rateLimitAccountId == "A")
        #expect(a.merged(with: samples) == ScanCycleSummary(
            samplesChanged: true, rateLimitsChanged: true, rateLimitAccountId: "A"))
    }

    // MARK: Screen lock (#616)

    @Test func anUnknownOrUnlockedScreenPassesEverythingThrough() {
        var c = ViewRefreshCoalescer()
        #expect(c.lock == .unknown)
        _ = c.setDisplays(.awake, now: t0)
        do { let passed = c.offer(.liveMeter); #expect(passed) }
        #expect(c.setLock(.unlocked, now: t0) == nil)
        do { let passed = c.offer(.liveMeter); #expect(passed) }
        #expect(c.held.isEmpty)
    }

    @Test func lockedHoldsAndUnlockDeliversEachDistinctSignalOnce() {
        var c = ViewRefreshCoalescer()
        _ = c.setDisplays(.awake, now: t0)
        #expect(c.setLock(.locked, now: t0) == nil)
        #expect(c.isHolding)
        do { let passed = c.offer(.liveMeter); #expect(!passed) }
        do { let passed = c.offer(.scanCycle, summary: ScanCycleSummary(samplesChanged: true)); #expect(!passed) }
        do { let passed = c.offer(.liveMeter); #expect(!passed) }
        let flush = c.setLock(.unlocked, now: t0.addingTimeInterval(600))
        #expect(flush?.signals == [.liveMeter, .scanCycle])
        #expect(flush?.scanSummary == ScanCycleSummary(samplesChanged: true))
        #expect(flush?.heldFor == 600)
        #expect(c.held.isEmpty)
        #expect(!c.isHolding)
    }

    /// Both reasons must end before anything is delivered: a display waking
    /// at the lock screen shows nobody Pacer.
    @Test func aWakeBehindTheLockDeliversNothingUntilTheUnlock() {
        var c = ViewRefreshCoalescer()
        _ = c.setLock(.locked, now: t0)
        _ = c.setDisplays(.asleep, now: t0.addingTimeInterval(300))
        do { let passed = c.offer(.rateLimitWrite); #expect(!passed) }
        #expect(c.setDisplays(.awake, now: t0.addingTimeInterval(3600)) == nil)
        #expect(c.isHolding)
        do { let passed = c.offer(.tokenPool); #expect(!passed) }
        let flush = c.setLock(.unlocked, now: t0.addingTimeInterval(3700))
        #expect(flush?.signals == [.rateLimitWrite, .tokenPool])
        // From the lock, the first reason to hold.
        #expect(flush?.heldFor == 3700)
    }

    @Test func endingBothReasonsAtOnceDeliversOnce() {
        var c = ViewRefreshCoalescer()
        _ = c.setDisplays(.asleep, now: t0)
        _ = c.setLock(.locked, now: t0)
        do { let passed = c.offer(.accountTotals); #expect(!passed) }
        let flush = c.move(displays: .awake, lock: .unlocked, now: t0.addingTimeInterval(5))
        #expect(flush?.signals == [.accountTotals])
        #expect(c.move(displays: .awake, lock: .unlocked, now: t0.addingTimeInterval(6)) == nil)
    }

    @Test func quitWhileLockedDropsWhatWasHeldAndDeliversNothingOnUnlock() {
        var c = ViewRefreshCoalescer()
        _ = c.setLock(.locked, now: t0)
        do { let passed = c.offer(.engineRecompute); #expect(!passed) }
        c.beginTermination()
        #expect(c.setLock(.unlocked, now: t0) == nil)
        do { let passed = c.offer(.engineRecompute); #expect(!passed) }
    }
}

@Suite("View refresh gate")
@MainActor
struct ViewRefreshGateTests {

    /// A gate on its own center, with a display probe the test controls.
    @MainActor
    private final class Rig {
        let center = NotificationCenter()
        var allAsleep = true
        /// What the window server's session says (`ScreenLock.isLocked`).
        var locked: Bool? = true
        var lockReads = 0
        var lines: [String] = []
        var scans: [ScanCycleSummary?] = []
        var engines = 0
        var observers: [NSObjectProtocol] = []
        private(set) var gate: ViewRefreshGate!

        init() {
            gate = ViewRefreshGate(center: center,
                                   allDisplaysAsleep: { [unowned self] in self.allAsleep },
                                   screenLocked: { [unowned self] in self.lockReads += 1; return self.locked },
                                   log: { [unowned self] in self.lines.append($0) })
            observers = [
                center.addObserver(forName: .pacerViewScanCycleDidComplete, object: nil, queue: nil) { [unowned self] note in
                    let summary = note.object as? ScanCycleSummary
                    MainActor.assumeIsolated { self.scans.append(summary) }
                },
                center.addObserver(forName: .pacerViewEngineDidRecompute, object: nil, queue: nil) { [unowned self] _ in
                    MainActor.assumeIsolated { self.engines += 1 }
                },
            ]
        }

        func postScan(_ summary: ScanCycleSummary?) {
            center.post(name: .pacerScanCycleDidComplete, object: summary)
        }
        func postEngine() { center.post(name: .pacerEngineDidRecompute, object: nil) }
    }

    @Test func beforeAnyReportEverythingPassesThroughSynchronously() {
        let rig = Rig()
        rig.postScan(ScanCycleSummary(samplesChanged: true))
        // Delivered within the post: no added latency.
        #expect(rig.scans == [ScanCycleSummary(samplesChanged: true)])
        rig.postEngine()
        #expect(rig.engines == 1)
        var delivered = 0
        rig.gate.offer(.rateLimitWrite) { _ in delivered += 1 }
        #expect(delivered == 1)
    }

    @Test func awakePassesTheOriginalObjectThrough() {
        let rig = Rig()
        rig.gate.displaysReported(asleep: false)
        rig.postScan(nil)
        // A post without a summary stays one: consumers decide what that means.
        #expect(rig.scans.count == 1)
        #expect(rig.scans[0] == nil)
    }

    @Test func asleepHoldsUntilWakeThenDeliversEachOnceMerged() {
        let rig = Rig()
        rig.gate.displaysReported(asleep: true)
        #expect(rig.gate.isHolding)
        #expect(rig.lines == ["displays asleep — holding view refreshes"])

        rig.postScan(ScanCycleSummary(samplesChanged: true))
        rig.postScan(ScanCycleSummary(rateLimitsChanged: true, rateLimitAccountId: "A"))
        rig.postEngine()
        rig.postEngine()
        var writes = 0
        rig.gate.offer(.rateLimitWrite) { _ in writes += 1 }
        rig.gate.offer(.rateLimitWrite) { _ in writes += 1 }
        #expect(rig.scans.isEmpty)
        #expect(rig.engines == 0)
        #expect(writes == 0)

        rig.allAsleep = false
        rig.gate.displaysReported(asleep: false)
        #expect(!rig.gate.isHolding)
        #expect(rig.scans == [ScanCycleSummary(samplesChanged: true, rateLimitsChanged: true,
                                               rateLimitAccountId: "A")])
        #expect(rig.engines == 1)
        #expect(writes == 1)
        #expect(rig.lines.last?.hasPrefix(
            "displays awake — delivered 3 held signal(s): scan cycle, engine recompute, rate-limit write · held ") == true)

        // A second wake report delivers nothing again.
        rig.gate.displaysReported(asleep: false)
        #expect(rig.scans.count == 1)
        #expect(rig.engines == 1)
        #expect(writes == 1)
    }

    @Test func aWakeWithNothingHeldDeliversNothing() {
        let rig = Rig()
        rig.gate.displaysReported(asleep: true)
        rig.gate.displaysReported(asleep: false)
        #expect(rig.scans.isEmpty)
        #expect(rig.engines == 0)
        #expect(rig.lines.last?.hasPrefix("displays awake — delivered 0 held signal(s) · held ") == true)
    }

    /// The system said "asleep", but a display (an external one, Sidecar)
    /// is still on: nothing is held.
    @Test func aSleepReportNotEveryDisplayConfirmsDoesNotHold() {
        let rig = Rig()
        rig.allAsleep = false
        rig.gate.displaysReported(asleep: true)
        #expect(!rig.gate.isHolding)
        rig.postEngine()
        #expect(rig.engines == 1)
        #expect(rig.lines == ["screens reported asleep, but a display is still awake — not holding"])
    }

    /// A display that wakes without a wake notification is noticed at the
    /// next signal, which is delivered with everything held.
    @Test func aSilentWakeIsCaughtByTheNextSignal() {
        let rig = Rig()
        rig.gate.displaysReported(asleep: true)
        rig.postScan(ScanCycleSummary(samplesChanged: true))
        #expect(rig.scans.isEmpty)
        rig.allAsleep = false
        rig.postEngine()
        #expect(!rig.gate.isHolding)
        #expect(rig.scans == [ScanCycleSummary(samplesChanged: true)])
        #expect(rig.engines == 1)
    }

    @Test func aDisplayChangeReevaluates() {
        let rig = Rig()
        rig.gate.displaysReported(asleep: true)
        rig.postEngine()
        rig.allAsleep = false
        rig.gate.displaysMayHaveChanged()
        #expect(!rig.gate.isHolding)
        #expect(rig.engines == 1)
        // Back to every display asleep while the system still says asleep.
        rig.allAsleep = true
        rig.gate.displaysMayHaveChanged()
        #expect(rig.gate.isHolding)
    }

    @Test func sleepWakeSleepWakeDeliversEachHoldOnce() {
        let rig = Rig()
        rig.gate.displaysReported(asleep: true)
        rig.postEngine()
        rig.gate.displaysReported(asleep: false)
        #expect(rig.engines == 1)
        rig.postEngine()
        #expect(rig.engines == 2)
        rig.gate.displaysReported(asleep: true)
        rig.postScan(ScanCycleSummary(samplesChanged: true))
        rig.gate.displaysReported(asleep: false)
        #expect(rig.engines == 2)
        #expect(rig.scans == [ScanCycleSummary(samplesChanged: true)])
    }

    @Test func untilAwakeReturnsAtOnceWhileAwake() async {
        let rig = Rig()
        await rig.gate.untilAwake()
        rig.gate.displaysReported(asleep: false)
        await rig.gate.untilAwake()
    }

    @Test func untilAwakeWaitsForTheWakeAndResumesOnce() async {
        let rig = Rig()
        rig.gate.displaysReported(asleep: true)
        var resumed = 0
        let loopA = Task { @MainActor in await rig.gate.untilAwake(); resumed += 1 }
        let loopB = Task { @MainActor in await rig.gate.untilAwake(); resumed += 1 }
        // Let both reach their wait.
        for _ in 0..<10 { await Task.yield() }
        #expect(resumed == 0)
        rig.allAsleep = false
        rig.gate.displaysReported(asleep: false)
        await loopA.value
        await loopB.value
        #expect(resumed == 2)
        #expect(rig.lines.last?.contains("minute tick ×2") == true)
    }

    @Test func cancellingAWaitingLoopResumesIt() async {
        let rig = Rig()
        rig.gate.displaysReported(asleep: true)
        let loop = Task { @MainActor in await rig.gate.untilAwake() }
        for _ in 0..<10 { await Task.yield() }
        loop.cancel()
        await loop.value
        #expect(rig.gate.isHolding)
    }

    // MARK: Screen lock (#616)

    @Test func aLockedScreenHoldsUntilTheUnlockThenDeliversEachOnceMerged() {
        let rig = Rig()
        rig.allAsleep = false
        rig.gate.displaysReported(asleep: false)
        rig.gate.screenLockReported(locked: true)
        #expect(rig.gate.isHolding)
        #expect(rig.gate.isHoldingForLock)
        #expect(rig.lines == ["screen locked — holding view refreshes"])

        rig.postScan(ScanCycleSummary(samplesChanged: true))
        rig.postScan(ScanCycleSummary(projectAttributionChanged: true))
        rig.postEngine()
        var writes = 0
        rig.gate.offer(.rateLimitWrite) { _ in writes += 1 }
        rig.gate.offer(.rateLimitWrite) { _ in writes += 1 }
        #expect(rig.scans.isEmpty)
        #expect(rig.engines == 0)
        #expect(writes == 0)

        rig.locked = false
        rig.gate.screenLockReported(locked: false)
        #expect(!rig.gate.isHolding)
        #expect(!rig.gate.isHoldingForLock)
        #expect(rig.scans == [ScanCycleSummary(samplesChanged: true, projectAttributionChanged: true)])
        #expect(rig.engines == 1)
        #expect(writes == 1)
        #expect(rig.lines.last?.hasPrefix(
            "screen unlocked — delivered 3 held signal(s): scan cycle, engine recompute, rate-limit write · held ") == true)

        // A second unlock notice delivers nothing again, and awake and
        // unlocked everything is synchronous once more.
        rig.gate.screenLockReported(locked: false)
        #expect(rig.scans.count == 1)
        rig.postEngine()
        #expect(rig.engines == 2)
    }

    /// The notice alone is not enough: the window server's session must say
    /// locked too, or nothing is held.
    @Test func aLockNoticeTheWindowServerDoesNotConfirmHoldsNothing() {
        let rig = Rig()
        rig.allAsleep = false
        rig.locked = false
        rig.gate.screenLockReported(locked: true)
        #expect(!rig.gate.isHolding)
        rig.postEngine()
        #expect(rig.engines == 1)
        #expect(rig.lines == ["screen reported locked, but the window server does not say so — not holding for it"])
    }

    /// Unclear is unlocked: a launch whose seed had no session, a lock notice
    /// the window server cannot answer, and a launch with no seed at all.
    @Test func anythingUnclearCountsAsUnlocked() {
        let seedless = Rig()
        seedless.allAsleep = false
        seedless.postEngine()
        #expect(seedless.engines == 1)
        #expect(seedless.lockReads == 0)

        let noSession = Rig()
        noSession.allAsleep = false
        noSession.locked = nil
        noSession.gate.screenLockReported(locked: nil)
        #expect(!noSession.gate.isHolding)
        noSession.gate.screenLockReported(locked: true)
        #expect(!noSession.gate.isHolding)
        noSession.postEngine()
        #expect(noSession.engines == 1)
    }

    /// The unlock notice never came: the next refresh offered asks the window
    /// server, finds the screen unlocked, and delivers everything held with it.
    @Test func aStaleLockIsCaughtByTheNextRefresh() {
        let rig = Rig()
        rig.allAsleep = false
        rig.gate.screenLockReported(locked: true)
        rig.postScan(ScanCycleSummary(samplesChanged: true))
        #expect(rig.scans.isEmpty)
        // Still locked: asked, and held.
        let readsBefore = rig.lockReads
        var meter = 0
        rig.gate.offer(.liveMeter) { _ in meter += 1 }
        #expect(rig.lockReads == readsBefore + 1)
        #expect(meter == 0)

        rig.locked = false
        rig.postEngine()
        #expect(!rig.gate.isHolding)
        #expect(rig.scans == [ScanCycleSummary(samplesChanged: true)])
        #expect(meter == 1)
        #expect(rig.engines == 1)
        #expect(rig.lines.last?.hasPrefix(
            "screen unlocked (window server, at a refresh) — delivered 2 held signal(s): scan cycle, live meter") == true)
    }

    /// Someone back at the screen (Pacer turning visible, active or key)
    /// clears a stale lock at once; at a real lock screen it changes nothing.
    @Test func activityClearsAStaleLockButNotARealOne() {
        let rig = Rig()
        rig.allAsleep = false
        rig.gate.screenLockReported(locked: true)
        var writes = 0
        rig.gate.offer(.rateLimitWrite) { _ in writes += 1 }

        // Programmatic, behind a real lock: the window server still says so.
        rig.gate.screenMayBeUnlocked("window key")
        #expect(rig.gate.isHolding)
        #expect(writes == 0)

        rig.locked = false
        rig.gate.screenMayBeUnlocked("app visible")
        #expect(!rig.gate.isHolding)
        #expect(writes == 1)
        #expect(rig.lines.last?.hasPrefix("screen unlocked (window server, app visible) — delivered 1 held signal(s)")
                == true)
    }

    @Test func activityWithNoLockHeldAsksNothing() {
        let rig = Rig()
        rig.allAsleep = false
        rig.gate.displaysReported(asleep: false)
        rig.gate.screenMayBeUnlocked("app active")
        rig.postEngine()
        #expect(rig.lockReads == 0)
        #expect(rig.engines == 1)
    }

    /// Nobody can open the status menu at the lock screen: its opening
    /// delivers whatever a lost unlock left held, whatever anyone says.
    @Test func theMenuOpeningDeliversALockHoldOutright() {
        let rig = Rig()
        rig.allAsleep = false
        rig.gate.screenLockReported(locked: true)
        rig.postEngine()
        #expect(rig.engines == 0)
        rig.gate.someoneIsLooking()
        #expect(!rig.gate.isHolding)
        #expect(rig.engines == 1)
        #expect(rig.lines.last?.hasPrefix("someone is looking — delivered 1 held signal(s): engine recompute") == true)
        // The next lock notice holds again.
        rig.gate.screenLockReported(locked: true)
        #expect(rig.gate.isHolding)
    }

    /// Lock, sleep, wake at the lock screen, unlock: one delivery, at the
    /// unlock, and a log line at each step.
    @Test func aDisplayWakingBehindTheLockDeliversNothingUntilTheUnlock() {
        let rig = Rig()
        rig.allAsleep = false
        rig.gate.displaysReported(asleep: false)
        rig.gate.screenLockReported(locked: true)
        rig.allAsleep = true
        rig.gate.displaysReported(asleep: true)
        rig.postEngine()
        rig.allAsleep = false
        rig.gate.displaysReported(asleep: false)
        #expect(rig.gate.isHolding)
        #expect(rig.engines == 0)
        rig.postScan(ScanCycleSummary(samplesChanged: true))
        #expect(rig.scans.isEmpty)

        rig.locked = false
        rig.gate.screenLockReported(locked: false)
        #expect(rig.engines == 1)
        #expect(rig.scans == [ScanCycleSummary(samplesChanged: true)])
        #expect(rig.lines.count == 4)
        #expect(Array(rig.lines.prefix(3)) == [
            "screen locked — holding view refreshes",
            "displays asleep, screen locked — still holding view refreshes",
            "screen locked — still holding view refreshes",
        ])
        #expect(rig.lines[3].hasPrefix("screen unlocked — delivered 2 held signal(s): engine recompute, scan cycle · held "))
    }

    @Test func untilAwakeWaitsForTheUnlockAndResumesOnce() async {
        let rig = Rig()
        rig.allAsleep = false
        rig.gate.screenLockReported(locked: true)
        var resumed = 0
        let loop = Task { @MainActor in await rig.gate.untilAwake(); resumed += 1 }
        for _ in 0..<10 { await Task.yield() }
        #expect(resumed == 0)
        rig.locked = false
        rig.gate.screenLockReported(locked: false)
        await loop.value
        #expect(resumed == 1)
        // Unlocked: straight through.
        await rig.gate.untilAwake()
        #expect(rig.lines.last?.contains("minute tick") == true)
    }

    /// A clock loop arriving after a lost unlock looks before it waits.
    @Test func untilAwakeChecksAStaleLockBeforeWaiting() async {
        let rig = Rig()
        rig.allAsleep = false
        rig.gate.screenLockReported(locked: true)
        rig.locked = false
        await rig.gate.untilAwake()
        #expect(!rig.gate.isHolding)
    }

    @Test func aQuitWhileLockedSaysWhatHeld() {
        let rig = Rig()
        rig.allAsleep = false
        rig.gate.screenLockReported(locked: true)
        rig.gate.beginTermination()
        #expect(rig.lines.last == "quit began — dashboard refreshes stop (they were held: screen locked)")
        #expect(!rig.gate.isHoldingForLock)
    }

    @Test func durationsReadShort() {
        #expect(ViewRefreshGate.duration(42) == "42s")
        #expect(ViewRefreshGate.duration(725) == "12m 5s")
        #expect(ViewRefreshGate.duration(6 * 3600 + 180) == "6h 3m")
    }
}
