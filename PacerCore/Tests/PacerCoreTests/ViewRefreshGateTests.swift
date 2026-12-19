import Foundation
import Testing
@testable import PacerCore

/// What is drawn on a display waits only while every display is asleep (#407) or the screen is
/// locked (#616), and each refresh that waited is delivered once, the newest of its kind, when
/// someone can see again. Nothing may be left stale, and nothing may wait while anyone could be
/// looking.
@Suite("View refresh gate")
@MainActor
struct ViewRefreshGateTests {

    /// A gate whose displays and lock the test controls.
    @MainActor
    private final class Rig {
        var allAsleep = false
        /// What the window server's session says (`ScreenLock.isLocked`).
        var locked: Bool? = false
        var lockReads = 0
        var clock = Date(timeIntervalSince1970: 1_000_000)
        var lines: [String] = []
        var delivered: [String] = []
        private(set) var gate: ViewRefreshGate!

        init() {
            gate = ViewRefreshGate(allDisplaysAsleep: { [unowned self] in allAsleep },
                                   screenLocked: { [unowned self] in lockReads += 1; return locked },
                                   now: { [unowned self] in clock },
                                   log: { [unowned self] in lines.append($0) })
        }

        func offer(_ signal: ViewRefreshSignal, _ name: String) {
            gate.offer(signal) { self.delivered.append(name) }
        }
        func sleep() { allAsleep = true; gate.displaysReported(asleep: true) }
        func wake() { allAsleep = false; gate.displaysReported(asleep: false) }
        func lock() { locked = true; gate.screenLockReported(locked: true) }
        func unlock() { locked = false; gate.screenLockReported(locked: false) }
    }

    @Test func beforeAnyReportEverythingIsDeliveredAtOnce() {
        let rig = Rig()
        rig.allAsleep = true
        rig.locked = true
        rig.offer(.changes, "a")
        // Within the call: no latency is added.
        #expect(rig.delivered == ["a"])
        #expect(rig.lockReads == 0)
    }

    @Test func asleepHoldsAndTheWakeDeliversTheNewestOfEachOnce() {
        let rig = Rig()
        rig.sleep()
        #expect(rig.gate.isHolding)
        #expect(rig.lines == ["displays asleep — holding view refreshes"])
        rig.offer(.changes, "old changes")
        rig.offer(.day, "day")
        rig.offer(.changes, "changes")
        #expect(rig.delivered.isEmpty)

        rig.clock += 725
        rig.wake()
        #expect(!rig.gate.isHolding)
        #expect(rig.delivered == ["changes", "day"])
        #expect(rig.lines.last == "displays awake — delivered changes, day · held 12m 5s")

        // A second report of a wake has nothing left to deliver.
        rig.wake()
        #expect(rig.delivered.count == 2)
    }

    @Test func aWakeWithNothingHeldDeliversNothing() {
        let rig = Rig()
        rig.sleep()
        rig.wake()
        #expect(rig.delivered.isEmpty)
        #expect(rig.lines.last == "displays awake — delivered nothing · held 0s")
    }

    /// The system said "asleep", but a display (an external one, Sidecar) is still on.
    @Test func aSleepThatNotEveryDisplayConfirmsDoesNotHold() {
        let rig = Rig()
        rig.gate.displaysReported(asleep: true)
        #expect(!rig.gate.isHolding)
        rig.offer(.changes, "a")
        #expect(rig.delivered == ["a"])
        #expect(rig.lines == ["screens reported asleep, but a display is still awake — not holding"])
    }

    /// A display that wakes without saying so is noticed at the next refresh.
    @Test func aSilentWakeIsCaughtByTheNextRefresh() {
        let rig = Rig()
        rig.sleep()
        rig.offer(.day, "day")
        rig.allAsleep = false
        rig.offer(.changes, "changes")
        #expect(!rig.gate.isHolding)
        #expect(rig.delivered == ["day", "changes"])
    }

    @Test func aDisplayPluggedInOrOutIsLookedAtAgain() {
        let rig = Rig()
        rig.sleep()
        rig.offer(.changes, "a")
        rig.allAsleep = false
        rig.gate.displaysMayHaveChanged()
        #expect(rig.delivered == ["a"])
        rig.allAsleep = true
        rig.gate.displaysMayHaveChanged()
        #expect(rig.gate.isHolding)
    }

    @Test func eachSleepDeliversOnlyWhatItHeld() {
        let rig = Rig()
        rig.sleep()
        rig.offer(.changes, "first night")
        rig.wake()
        rig.offer(.changes, "awake")
        rig.sleep()
        rig.offer(.day, "second night")
        rig.wake()
        #expect(rig.delivered == ["first night", "awake", "second night"])
    }

    // MARK: - The lock

    @Test func aLockedScreenHoldsUntilTheUnlock() {
        let rig = Rig()
        rig.lock()
        #expect(rig.gate.isHolding)
        #expect(rig.gate.isHoldingForLock)
        #expect(rig.lines == ["screen locked — holding view refreshes"])
        rig.offer(.changes, "old")
        rig.offer(.changes, "new")
        #expect(rig.delivered.isEmpty)
        rig.unlock()
        #expect(!rig.gate.isHoldingForLock)
        #expect(rig.delivered == ["new"])
        rig.unlock()
        #expect(rig.delivered == ["new"])
    }

    /// The notice alone is not enough: the window server's session must say locked too.
    @Test func aLockTheWindowServerDoesNotConfirmHoldsNothing() {
        let rig = Rig()
        rig.gate.screenLockReported(locked: true)
        #expect(!rig.gate.isHolding)
        rig.offer(.changes, "a")
        #expect(rig.delivered == ["a"])
        #expect(rig.lines == ["screen reported locked, but the window server does not say so — not holding for it"])
    }

    @Test func anythingUnclearCountsAsUnlocked() {
        let rig = Rig()
        rig.locked = nil
        rig.gate.screenLockReported(locked: nil)
        #expect(!rig.gate.isHolding)
        rig.gate.screenLockReported(locked: true)
        #expect(!rig.gate.isHolding)
    }

    /// The unlock notice never came: the next refresh asks the window server.
    @Test func aStaleLockIsCaughtByTheNextRefresh() {
        let rig = Rig()
        rig.lock()
        let reads = rig.lockReads
        rig.offer(.day, "day")
        #expect(rig.lockReads == reads + 1)
        #expect(rig.delivered.isEmpty)
        rig.locked = false
        rig.offer(.changes, "changes")
        #expect(rig.delivered == ["day", "changes"])
        #expect(rig.lines.last?.hasPrefix("screen unlocked (window server, at a refresh) — delivered day") == true)
    }

    /// Pacer turning visible, active or key: someone may be back at the screen.
    @Test func activityClearsAStaleLockButNotARealOne() {
        let rig = Rig()
        rig.lock()
        rig.offer(.changes, "a")
        rig.gate.screenMayBeUnlocked("window key")
        #expect(rig.gate.isHolding)
        rig.locked = false
        rig.gate.screenMayBeUnlocked("app visible")
        #expect(rig.delivered == ["a"])
        #expect(rig.lines.last?.hasPrefix("screen unlocked (window server, app visible) — delivered changes") == true)
    }

    @Test func activityWithNoLockHeldAsksNothing() {
        let rig = Rig()
        rig.gate.screenMayBeUnlocked("app active")
        #expect(rig.lockReads == 0)
    }

    /// Nobody can open the status menu at the lock screen.
    @Test func theMenuOpeningDeliversWhateverIsHeld() {
        let rig = Rig()
        rig.lock()
        rig.offer(.changes, "a")
        rig.gate.someoneIsLooking()
        #expect(!rig.gate.isHolding)
        #expect(rig.delivered == ["a"])
        // The next lock holds again.
        rig.lock()
        #expect(rig.gate.isHolding)
    }

    /// Lock, sleep, wake at the lock screen, unlock: one delivery, at the unlock.
    @Test func aDisplayWakingBehindTheLockDeliversNothingYet() {
        let rig = Rig()
        rig.lock()
        rig.sleep()
        rig.offer(.changes, "a")
        rig.wake()
        #expect(rig.gate.isHolding)
        #expect(rig.delivered.isEmpty)
        rig.unlock()
        #expect(rig.delivered == ["a"])
        #expect(Array(rig.lines.prefix(3)) == [
            "screen locked — holding view refreshes",
            "displays asleep, screen locked — still holding view refreshes",
            "screen locked — still holding view refreshes",
        ])
        #expect(rig.lines.count == 4)
    }

    // MARK: - A view's clock

    @Test func aClockWaitsForTheWakeAndGoesOnOnce() async {
        let rig = Rig()
        await rig.gate.untilAwake()
        rig.sleep()
        var resumed = 0
        let one = Task { @MainActor in await rig.gate.untilAwake(); resumed += 1 }
        let other = Task { @MainActor in await rig.gate.untilAwake(); resumed += 1 }
        for _ in 0..<10 { await Task.yield() }
        #expect(resumed == 0)
        rig.wake()
        await one.value
        await other.value
        #expect(resumed == 2)
        #expect(rig.lines.last?.contains("minute tick ×2") == true)
    }

    @Test func cancellingAWaitingClockEndsItsWait() async {
        let rig = Rig()
        rig.sleep()
        let clock = Task { @MainActor in await rig.gate.untilAwake() }
        for _ in 0..<10 { await Task.yield() }
        clock.cancel()
        await clock.value
        #expect(rig.gate.isHolding)
    }

    @Test func aClockLooksAgainBeforeItWaits() async {
        let rig = Rig()
        rig.lock()
        rig.locked = false
        await rig.gate.untilAwake()
        #expect(!rig.gate.isHolding)
    }

    @Test func durationsReadShort() {
        #expect(ViewRefreshGate.duration(42) == "42s")
        #expect(ViewRefreshGate.duration(725) == "12m 5s")
        #expect(ViewRefreshGate.duration(6 * 3600 + 180) == "6h 3m")
    }
}
