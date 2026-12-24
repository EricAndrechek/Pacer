import Foundation
import Synchronization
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

        /// `gap`: how often at most the refreshes behind a lock ask the window server.
        init(gap: TimeInterval = ViewRefreshGate.lockLookGap) {
            gate = ViewRefreshGate(allDisplaysAsleep: { [unowned self] in allAsleep },
                                   screenLocked: { [unowned self] in lockReads += 1; return locked },
                                   now: { [unowned self] in clock },
                                   log: { [unowned self] in lines.append($0) },
                                   lockLookGap: gap)
        }

        /// Until `what` is so, for a few seconds at most.
        func until(_ what: () -> Bool) async -> Bool {
            for _ in 0..<600 where !what() { try? await Task.sleep(for: .milliseconds(10)) }
            return what()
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
        rig.clock += ViewRefreshGate.lockLookGap
        rig.offer(.day, "day")
        #expect(rig.lockReads == reads + 1)
        #expect(rig.delivered.isEmpty)
        rig.locked = false
        rig.clock += ViewRefreshGate.lockLookGap
        rig.offer(.changes, "changes")
        #expect(rig.delivered == ["day", "changes"])
        #expect(rig.lines.last?.hasPrefix("screen unlocked (window server, at a refresh) — delivered day") == true)
    }

    /// The ask is a round trip to the window server on a napped main thread, and an engine at
    /// work offers a refresh every few seconds all night: the locked hangs were in that call.
    @Test func refreshesBehindALockAskTheWindowServerOnceInAGap() {
        let rig = Rig()
        rig.lock()
        let reads = rig.lockReads
        // The lock itself was the window server's word.
        for second in 0..<5 {
            rig.clock = Date(timeIntervalSince1970: 1_000_000 + Double(second))
            rig.offer(.changes, "a")
            rig.offer(.day, "day")
        }
        #expect(rig.lockReads == reads)
        rig.clock = Date(timeIntervalSince1970: 1_000_005)
        rig.offer(.changes, "b")
        #expect(rig.lockReads == reads + 1)
        rig.clock += 4.9
        rig.offer(.changes, "c")
        #expect(rig.lockReads == reads + 1)
        // A minute of an offer a second: twelve asks, where there were sixty.
        for second in 0..<60 {
            rig.clock = Date(timeIntervalSince1970: 1_000_010 + Double(second))
            rig.offer(.changes, "d")
        }
        #expect(rig.lockReads == reads + 1 + 12)
        #expect(rig.delivered.isEmpty)
        rig.unlock()
        #expect(rig.delivered == ["d", "day"])
    }

    /// A refresh that was held without asking is not left to the next one, which may never come:
    /// the window server is asked once when the gap is over, and an unlock nobody told of
    /// delivers then.
    @Test func aRefreshHeldWithoutAskingIsLookedAtWhenTheGapIsOver() async {
        let rig = Rig(gap: 0.05)
        rig.lock()
        let reads = rig.lockReads
        rig.offer(.changes, "a")
        rig.offer(.day, "day")
        #expect(rig.lockReads == reads)
        #expect(rig.delivered.isEmpty)
        rig.locked = false
        #expect(await rig.until { rig.delivered == ["a", "day"] })
        #expect(rig.lockReads == reads + 1)
        #expect(!rig.gate.isHolding)
        #expect(rig.lines.last?.hasPrefix("screen unlocked (window server, after a refresh) — delivered changes, day") == true)
    }

    /// Still locked when the gap is over: nothing is delivered, and the next refresh waits a gap
    /// from that look.
    @Test func theLookAfterAGapFindsARealLock() async {
        let rig = Rig(gap: 0.05)
        rig.lock()
        let reads = rig.lockReads
        rig.offer(.changes, "a")
        #expect(await rig.until { rig.lockReads == reads + 1 })
        #expect(rig.gate.isHolding)
        #expect(rig.delivered.isEmpty)
        rig.unlock()
        #expect(rig.delivered == ["a"])
    }

    /// The unlock came by itself: the look that waited has nothing left to ask.
    @Test func anUnlockEndsTheLookThatWaited() async {
        let rig = Rig(gap: 0.05)
        rig.lock()
        rig.offer(.changes, "a")
        rig.unlock()
        let reads = rig.lockReads
        try? await Task.sleep(for: .milliseconds(200))
        #expect(rig.lockReads == reads)
        #expect(rig.delivered == ["a"])
    }

    /// Someone may be back: that asks at once, however lately a refresh did.
    @Test func activityAsksAtOnceInsideAGap() {
        let rig = Rig()
        rig.lock()
        let reads = rig.lockReads
        rig.offer(.changes, "a")
        #expect(rig.lockReads == reads)
        rig.locked = false
        rig.gate.screenMayBeUnlocked("app visible")
        #expect(rig.lockReads == reads + 1)
        #expect(rig.delivered == ["a"])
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

    // MARK: - The window server answers later

    /// A gate whose window server answers when the test lets it: the app's asks away from the main
    /// thread, and is answered a turn of it later (`ViewRefreshGate.askingOffMain`).
    @MainActor
    private final class LateRig {
        /// What the window server's session says when it is read.
        var locked: Bool? = false
        var asked = 0
        var clock = Date(timeIntervalSince1970: 1_000_000)
        var lines: [String] = []
        var delivered: [String] = []
        private var waiting: [@MainActor (Bool?) -> Void] = []
        private(set) var gate: ViewRefreshGate!

        init(gap: TimeInterval = ViewRefreshGate.lockLookGap) {
            gate = ViewRefreshGate(allDisplaysAsleep: { false },
                                   askLock: { [unowned self] answer in asked += 1; waiting.append(answer) },
                                   now: { [unowned self] in clock },
                                   log: { [unowned self] in lines.append($0) },
                                   lockLookGap: gap)
        }

        var onTheirWay: Int { waiting.count }

        /// The oldest ask gets its answer: what the session says now, or what it said when it was
        /// read, before something changed.
        func answer(readBefore: Bool?? = nil) {
            guard !waiting.isEmpty else {
                Issue.record("the window server was not asked")
                return
            }
            let one = waiting.removeFirst()
            one(readBefore ?? locked)
        }

        func until(_ what: () -> Bool) async -> Bool {
            for _ in 0..<600 where !what() { try? await Task.sleep(for: .milliseconds(10)) }
            return what()
        }

        func offer(_ signal: ViewRefreshSignal, _ name: String) {
            gate.offer(signal) { self.delivered.append(name) }
        }

        /// A lock that holds: the notice, and the window server's word for it.
        func lock() {
            locked = true
            gate.screenLockReported(locked: true)
            answer()
        }
    }

    /// The notice alone holds nothing, as before: until the window server says so too, somebody
    /// may be looking.
    @Test func aLockHoldsOnceTheAnswerIsIn() {
        let rig = LateRig()
        rig.locked = true
        rig.gate.screenLockReported(locked: true)
        #expect(rig.asked == 1)
        #expect(!rig.gate.isHolding)
        rig.offer(.changes, "before")
        #expect(rig.delivered == ["before"])
        rig.answer()
        #expect(rig.gate.isHoldingForLock)
        #expect(rig.lines == ["screen locked — holding view refreshes"])
        rig.offer(.changes, "behind")
        #expect(rig.delivered == ["before"])
        // The unlock notice delivers in its own turn, and asks nothing.
        rig.locked = false
        rig.gate.screenLockReported(locked: false)
        #expect(rig.delivered == ["before", "behind"])
        #expect(rig.asked == 1)
    }

    @Test func aLockTheAnswerDoesNotConfirmHoldsNothing() {
        let rig = LateRig()
        rig.gate.screenLockReported(locked: true)
        rig.answer()
        #expect(!rig.gate.isHolding)
        #expect(rig.lines == ["screen reported locked, but the window server does not say so — not holding for it"])
    }

    /// The unlock notice never came. The refresh that asks is held until the answer, and
    /// delivered by it.
    @Test func aRefreshBehindALockIsDeliveredByTheAnswer() {
        let rig = LateRig()
        rig.lock()
        rig.clock += ViewRefreshGate.lockLookGap
        rig.locked = false
        rig.offer(.changes, "a")
        #expect(rig.asked == 2)
        #expect(rig.delivered.isEmpty)
        rig.answer()
        #expect(rig.delivered == ["a"])
        #expect(!rig.gate.isHolding)
        #expect(rig.lines.last?.hasPrefix("screen unlocked (window server, at a refresh) — delivered changes") == true)
    }

    /// However many refreshes come while the window server takes its time.
    @Test func oneAnswerIsOnItsWayAtATime() {
        let rig = LateRig()
        rig.lock()
        rig.clock += ViewRefreshGate.lockLookGap
        for second in 0..<30 {
            rig.clock += Double(second)
            rig.offer(.changes, "a")
            rig.offer(.day, "day")
        }
        #expect(rig.asked == 2)
        #expect(rig.onTheirWay == 1)
        #expect(rig.delivered.isEmpty)
    }

    /// An answer that says locked may have been read before the screen was unlocked. A refresh
    /// that came while it was on its way is not left to the next one: the window server is asked
    /// once more when the gap is over.
    @Test func aRefreshThatCameWhileAnAnswerWasOnItsWayIsLookedAtAfterTheGap() async {
        let rig = LateRig(gap: 0.05)
        rig.lock()
        rig.clock += 1
        rig.offer(.changes, "a")
        // Read now, while it is locked; then it is unlocked, with no notice, and a refresh comes.
        rig.locked = false
        rig.offer(.day, "day")
        #expect(rig.asked == 2)
        rig.answer(readBefore: true)
        #expect(rig.gate.isHolding)
        #expect(rig.delivered.isEmpty)
        #expect(await rig.until { rig.onTheirWay == 1 })
        #expect(rig.asked == 3)
        rig.answer()
        #expect(rig.delivered == ["a", "day"])
        #expect(rig.lines.last?.hasPrefix("screen unlocked (window server, after a refresh) — delivered changes, day") == true)
    }

    /// With no refresh meanwhile, a "locked" is the end of it until the next refresh.
    @Test func anAnswerOfLockedAsksNothingMoreByItself() async {
        let rig = LateRig(gap: 0.05)
        rig.lock()
        rig.clock += 1
        rig.offer(.changes, "a")
        rig.answer()
        try? await Task.sleep(for: .milliseconds(200))
        #expect(rig.asked == 2)
        #expect(rig.onTheirWay == 0)
        #expect(rig.gate.isHolding)
    }

    /// Pacer turns visible while an answer is on its way that was read before the unlock: the
    /// window server is asked again as soon as it is in, and not when a gap is over.
    @Test func somebodyBackWhileAnAnswerIsOnItsWayAsksAgainAtOnce() {
        let rig = LateRig()
        rig.lock()
        rig.clock += ViewRefreshGate.lockLookGap
        rig.offer(.changes, "a")
        rig.locked = false
        rig.gate.screenMayBeUnlocked("app visible")
        rig.gate.screenMayBeUnlocked("window key")
        #expect(rig.asked == 2)
        rig.answer(readBefore: true)
        #expect(rig.gate.isHolding)
        #expect(rig.asked == 3)
        rig.answer()
        #expect(rig.delivered == ["a"])
        #expect(rig.lines.last?.hasPrefix("screen unlocked (window server, window key) — delivered changes") == true)
        #expect(rig.onTheirWay == 0)
    }

    /// An answer asked for before a notice is of a screen as it was: the notice stands.
    @Test func anAnswerFromBeforeAnUnlockNoticeIsDropped() {
        // Of the lock notice's own question.
        let early = LateRig()
        early.locked = true
        early.gate.screenLockReported(locked: true)
        early.gate.screenLockReported(locked: false)
        early.answer(readBefore: true)
        #expect(!early.gate.isHolding)
        #expect(early.lines.isEmpty)

        // Of a refresh behind a lock that held.
        let rig = LateRig()
        rig.lock()
        rig.clock += ViewRefreshGate.lockLookGap
        rig.offer(.changes, "a")
        rig.locked = false
        rig.gate.screenLockReported(locked: false)
        #expect(rig.delivered == ["a"])
        rig.answer(readBefore: true)
        #expect(!rig.gate.isHolding)
        rig.offer(.changes, "b")
        #expect(rig.delivered == ["a", "b"])
        #expect(rig.onTheirWay == 0)
    }

    /// Locked, unlocked and locked again while the first question is on its way: the lock holds
    /// by the answer to its own question, and not by the one to the first.
    @Test func aNewLockNoticeIsConfirmedByItsOwnAnswer() {
        let rig = LateRig()
        rig.locked = true
        rig.gate.screenLockReported(locked: true)
        rig.gate.screenLockReported(locked: false)
        rig.gate.screenLockReported(locked: true)
        #expect(rig.asked == 1)
        rig.answer(readBefore: true)
        #expect(!rig.gate.isHolding)
        #expect(rig.asked == 2)
        rig.answer()
        #expect(rig.gate.isHoldingForLock)
    }

    /// Nobody opens the menu behind a lock, whatever an answer on its way says.
    @Test func theMenuOpeningStandsAgainstAnAnswerOnItsWay() {
        let rig = LateRig()
        rig.lock()
        rig.clock += ViewRefreshGate.lockLookGap
        rig.offer(.changes, "a")
        rig.gate.someoneIsLooking()
        #expect(rig.delivered == ["a"])
        rig.answer(readBefore: true)
        #expect(!rig.gate.isHolding)
        #expect(rig.onTheirWay == 0)
    }

    /// A launch behind a locked screen gets no notice of its own.
    @Test func theLaunchHoldsWhenTheWindowServerSaysLocked() {
        let rig = LateRig()
        rig.locked = true
        rig.gate.seedScreenLock()
        #expect(!rig.gate.isHolding)
        rig.answer()
        #expect(rig.gate.isHoldingForLock)
        #expect(rig.lines == ["screen locked — holding view refreshes"])
        rig.offer(.changes, "a")
        rig.locked = false
        rig.gate.screenLockReported(locked: false)
        #expect(rig.delivered == ["a"])

        // Unlocked, or no session to read: nothing is held, and nothing said.
        for said in [false, nil] as [Bool?] {
            let open = LateRig()
            open.locked = said
            open.gate.seedScreenLock()
            open.answer()
            #expect(!open.gate.isHolding)
            #expect(open.lines.isEmpty)
        }

        // A notice that came before the answer stands.
        let noticed = LateRig()
        noticed.locked = true
        noticed.gate.seedScreenLock()
        noticed.gate.screenLockReported(locked: false)
        noticed.answer(readBefore: true)
        #expect(!noticed.gate.isHolding)
    }

    /// The app's own way of asking: the session is read away from the main thread, where the
    /// round trip to the window server hung it behind a lock, and the answer comes back to it.
    @Test func theWindowServerIsAskedAwayFromTheMainThread() async {
        let readOnMain = Mutex<[Bool]>([])
        let locked = Mutex<Bool?>(true)
        var lines: [String] = []
        let gate = ViewRefreshGate(
            allDisplaysAsleep: { false },
            askLock: ViewRefreshGate.askingOffMain {
                readOnMain.withLock { $0.append(Thread.isMainThread) }
                return locked.withLock { $0 }
            },
            log: { lines.append($0) }, lockLookGap: 0)
        gate.screenLockReported(locked: true)
        // Not in this turn: the answer is not in yet.
        #expect(!gate.isHolding)
        for _ in 0..<600 where !gate.isHolding { try? await Task.sleep(for: .milliseconds(10)) }
        #expect(gate.isHoldingForLock)
        var delivered = 0
        locked.withLock { $0 = false }
        gate.offer(.changes) { delivered += 1 }
        #expect(delivered == 0)
        for _ in 0..<600 where delivered == 0 { try? await Task.sleep(for: .milliseconds(10)) }
        #expect(delivered == 1)
        #expect(!gate.isHolding)
        #expect(readOnMain.withLock { $0 } == [false, false])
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
        rig.clock += ViewRefreshGate.lockLookGap
        await rig.gate.untilAwake()
        #expect(!rig.gate.isHolding)
    }

    /// Inside a gap it waits for the look that ends it.
    @Test func aClockInsideAGapGoesOnWithTheLookAfterIt() async {
        let rig = Rig(gap: 0.05)
        rig.lock()
        rig.locked = false
        await rig.gate.untilAwake()
        #expect(!rig.gate.isHolding)
        #expect(rig.lines.last?.contains("minute tick ×1") == true)
    }

    @Test func durationsReadShort() {
        #expect(ViewRefreshGate.duration(42) == "42s")
        #expect(ViewRefreshGate.duration(725) == "12m 5s")
        #expect(ViewRefreshGate.duration(6 * 3600 + 180) == "6h 3m")
    }
}
