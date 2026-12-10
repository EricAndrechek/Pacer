import Darwin
import Foundation
import Testing
@testable import PacerCore

@Suite("Scheduling snapshot (#598)")
struct SchedulingSnapshotTests {
    private let napped = SchedulingSnapshot(napped: true, role: "background", runState: .runnable,
                                            basePriority: 4, maxPriority: 4, qos: "user-interactive")
    private let awake = SchedulingSnapshot(napped: false, role: "background", runState: .runnable,
                                           basePriority: 46, maxPriority: 63, qos: "user-interactive")

    @Test("stall line: napped behind the lock screen")
    func stallFragmentLocked() {
        let presence = AppPresence(policy: "regular", active: false, dashboard: .occluded,
                                   appVisible: false, menuOpen: false)
        #expect(SchedulingLog.stallFragment(napped, presence: presence, screenLocked: true, dataPath: "idle",
                                            thermal: .nominal)
                == " · nap yes · main pri 4 max 4 qos user-interactive role background"
                + " · visible none · screen locked · data path idle"
                + " · app regular inactive · dashboard occluded · menu closed · thermal nominal")
    }

    @Test("stall line: in front of someone, and with nothing readable")
    func stallFragmentSeen() {
        let presence = AppPresence(policy: "regular", active: true, dashboard: .visible,
                                   appVisible: true, menuOpen: true)
        #expect(SchedulingLog.stallFragment(awake, presence: presence, screenLocked: false, dataPath: "held",
                                            thermal: .serious)
                == " · nap no · main pri 46 max 63 qos user-interactive role background"
                + " · visible dashboard · screen unlocked · data path held"
                + " · app regular active · dashboard visible · menu open · thermal serious")
        // Before the app's first report, with no word from the window server.
        #expect(SchedulingLog.stallFragment(SchedulingSnapshot(), presence: .unreported, screenLocked: nil,
                                            dataPath: "off", thermal: .nominal)
                == " · nap ? · main pri ? max ? qos ? role ?"
                + " · visible ? · screen ? · data path off"
                + " · app unknown inactive · dashboard closed · menu closed · thermal nominal")
    }

    @Test("the nap attribute is a fixed word")
    func napAttribute() {
        #expect(SchedulingSnapshot().napAttribute == "unknown")
        #expect(napped.napAttribute == "yes")
        #expect(awake.napAttribute == "no")
    }

    @Test("names are our own words")
    func names() {
        #expect(SchedulingSnapshot.roleName(TASK_FOREGROUND_APPLICATION.rawValue) == "foreground")
        #expect(SchedulingSnapshot.roleName(TASK_BACKGROUND_APPLICATION.rawValue) == "background")
        #expect(SchedulingSnapshot.roleName(TASK_DARWINBG_APPLICATION.rawValue) == "darwinbg")
        #expect(SchedulingSnapshot.roleName(99) == "other")
        #expect(SchedulingSnapshot.runState(TH_STATE_RUNNING) == .runnable)
        #expect(SchedulingSnapshot.runState(TH_STATE_WAITING) == .waiting)
        #expect(SchedulingSnapshot.runState(TH_STATE_STOPPED) == .other)
        #expect(SchedulingSnapshot.qosName(QOS_CLASS_USER_INTERACTIVE) == "user-interactive")
        #expect(SchedulingSnapshot.qosName(QOS_CLASS_UTILITY) == "utility")
    }

    @Test("a live read on the main thread finds the process and its main thread")
    @MainActor
    func liveRead() {
        MainThreadIdentity.capture()
        let s = SchedulingSnapshot.read()
        #expect(s.napped != nil)
        #expect(s.role != nil)
        #expect(s.basePriority != nil)
        #expect(s.maxPriority != nil)
        // Reading itself: the main thread is on a core.
        #expect(s.runState == .runnable)
        #expect(s.qos != nil)
    }

    @Test("a live read off the main thread still reads the process")
    func liveReadOffMain() async {
        let s = await Task.detached { SchedulingSnapshot.read() }.value
        #expect(s.napped != nil)
        #expect(s.role != nil)
    }
}

@Suite("Hang scheduling tally (#598)")
struct HangSchedulingTallyTests {
    private func snap(_ napped: Bool?, _ pri: Int?, run: SchedulingSnapshot.RunState? = .runnable,
                      role: String? = "background") -> SchedulingSnapshot {
        SchedulingSnapshot(napped: napped, role: role, runState: run, basePriority: pri,
                           maxPriority: pri.map { $0 == 4 ? 4 : 63 }, qos: "user-interactive")
    }

    private let behindLock = AppPresence(policy: "regular", active: false, dashboard: .occluded,
                                         appVisible: false, menuOpen: false)
    private let onScreen = AppPresence(policy: "regular", active: false, dashboard: .visible,
                                       appVisible: true, menuOpen: false)

    @Test("napped behind the lock screen all through: the #598 hang")
    func nappedThroughout() {
        var t = HangSchedulingTally()
        for _ in 0..<3 { t.add(snap(true, 4), presence: behindLock, screenLocked: true) }
        #expect(t.napAttribute == "yes")
        #expect(t.visible == .nothing)
        #expect(SchedulingLog.hangFragment(t, thermal: .nominal)
                == " · nap 3/3 · main runnable 3/3 pri 4 max 4 qos user-interactive role background"
                + " · visible none 3/3 · screen locked 3/3 · data path held 0/3"
                + " · app regular inactive · dashboard occluded · menu closed · thermal nominal")
    }

    @Test("starved in front of someone, never napped")
    func seenAndNotNapped() {
        var t = HangSchedulingTally()
        for _ in 0..<2 { t.add(snap(false, 46), presence: onScreen, screenLocked: false) }
        #expect(t.napAttribute == "no")
        #expect(t.visible == .dashboard)
        #expect(SchedulingLog.hangFragment(t, thermal: .serious)
                == " · nap 0/2 · main runnable 2/2 pri 46 max 63 qos user-interactive role background"
                + " · visible dashboard 2/2 · screen locked 0/2 · data path held 0/2"
                + " · app regular inactive · dashboard visible · menu closed · thermal serious")
    }

    @Test("the screen locks part of the way: partly napped, a priority range, seen for part of it")
    func partly() {
        var t = HangSchedulingTally()
        // Stuck first, then the screen locks: the mirror still says the
        // dashboard is on screen, and the lock overrides it.
        t.add(snap(false, 46), presence: onScreen, screenLocked: false)
        t.add(snap(true, 4), presence: onScreen, screenLocked: true)
        t.add(snap(true, 4, run: .waiting, role: "nonui"), presence: onScreen, screenLocked: true)
        #expect(t.napAttribute == "partly")
        // Someone could have seen the first seconds of it.
        #expect(t.visible == .dashboard)
        #expect(t.logFragment
                == " · nap 2/3 · main runnable 2/3 waiting 1 pri 4–46 max 4 qos user-interactive role background>nonui"
                + " · visible dashboard 1 none 2 · screen locked 2/3 · data path held 0/3"
                + " · app regular inactive · dashboard visible · menu closed")
    }

    @Test("only the menu bar item on screen")
    func menubarOnly() {
        var t = HangSchedulingTally()
        let closed = AppPresence(policy: "accessory", active: false, dashboard: .closed, appVisible: true, menuOpen: true)
        t.add(snap(false, 46), presence: closed, screenLocked: false)
        #expect(t.visible == .menubar)
        #expect(t.logFragment.hasSuffix(
            " · visible menubar 1/1 · screen locked 0/1 · data path held 0/1"
                + " · app accessory inactive · dashboard closed · menu open"))
    }

    @Test("napped while data work held the activity: it is not lifting the nap; and the activity turned off")
    func dataPath() {
        var held = HangSchedulingTally()
        held.add(snap(true, 4), presence: behindLock, screenLocked: true, dataPathHeld: true)
        held.add(snap(true, 4), presence: behindLock, screenLocked: true, dataPathHeld: true)
        held.add(snap(true, 4), presence: behindLock, screenLocked: true, dataPathHeld: false)
        #expect(held.logFragment.contains(" · nap 3/3 · "))
        #expect(held.logFragment.contains(" · screen locked 3/3 · data path held 2/3 · app "))
        var off = HangSchedulingTally()
        off.add(snap(true, 4), presence: behindLock, screenLocked: true, dataPathHeld: nil)
        #expect(off.logFragment.contains(" · screen locked 1/1 · data path off · app "))
    }

    @Test("the first reading's mirror is kept: it is the one from before the thread stuck")
    func firstPresenceKept() {
        var t = HangSchedulingTally()
        t.add(snap(true, 4), presence: behindLock, screenLocked: true)
        t.add(snap(true, 4), presence: onScreen, screenLocked: true)
        #expect(t.presence == behindLock)
    }

    @Test("no reading, and nothing readable")
    func unread() {
        var t = HangSchedulingTally()
        #expect(t.napAttribute == "unknown")
        #expect(t.visible == nil)
        #expect(t.logFragment == " · sched unread")
        // A hang at launch: the app has reported nothing yet, so what was
        // on screen is unknown, not "nothing".
        t.add(SchedulingSnapshot(), presence: .unreported, screenLocked: nil)
        #expect(t.napAttribute == "unknown")
        #expect(t.visible == nil)
        #expect(t.logFragment
                == " · nap ? · main runnable 0/1 pri ? max ? qos ? role ?"
                + " · visible ? 1/1 · screen ? · data path held 0/1"
                + " · app unknown inactive · dashboard closed · menu closed")
        #expect(HangMacState.scheduling(t) == ["nap": "unknown", "visible": "unknown"])
        // Unless the screen is locked: then nothing is, whoever reported what.
        t.add(SchedulingSnapshot(), presence: .unreported, screenLocked: true)
        #expect(t.visible == .nothing)
    }

    @Test("event tags are prefixed hang., metric attributes are bare, all fixed words")
    func tags() {
        var seen = HangSchedulingTally()
        seen.add(snap(false, 46), presence: onScreen, screenLocked: false)
        #expect(HangMacState.scheduling(seen, prefix: "hang.") == ["hang.nap": "no", "hang.visible": "dashboard"])
        var locked = HangSchedulingTally()
        locked.add(snap(true, 4), presence: behindLock, screenLocked: true)
        #expect(HangMacState.scheduling(locked) == ["nap": "yes", "visible": "none"])
        #expect(HangMacState.scheduling(HangSchedulingTally()) == ["nap": "unknown", "visible": "unknown"])
    }
}

@Suite("App presence (#598)")
struct AppPresenceTests {
    @Test("what is on screen: the dashboard, only the menu bar item, or nothing")
    func visible() {
        #expect(AppPresence(dashboard: .visible, appVisible: true).visible == .dashboard)
        // Dashboard covered or closed, status item still in a visible menu bar.
        #expect(AppPresence(dashboard: .occluded, appVisible: true).visible == .menubar)
        #expect(AppPresence(dashboard: .closed, appVisible: true).visible == .menubar)
        // Screen saver, lock screen or every display asleep: nothing.
        #expect(AppPresence(dashboard: .occluded, appVisible: false).visible == .nothing)
        #expect(AppPresence(dashboard: .closed, appVisible: false).visible == .nothing)
        // Before the app's first report the mirror claims nothing either way.
        #expect(AppPresence.unreported.visible(screenLocked: nil) == nil)
        #expect(AppPresence.unreported.visible(screenLocked: false) == nil)
        #expect(AppPresence.unreported.visible(screenLocked: true) == .nothing)
    }

    @Test("a locked screen means nothing is on screen, whatever the mirror last heard")
    func lockOverrides() {
        let seen = AppPresence(dashboard: .visible, appVisible: true)
        #expect(seen.visible(screenLocked: true) == .nothing)
        #expect(seen.visible(screenLocked: false) == .dashboard)
        #expect(seen.visible(screenLocked: nil) == .dashboard)
    }

    @Test("the lock is readable from any thread")
    func screenLock() async {
        // A test run has a window-server session or it does not; either way
        // the read returns and the word is one of three.
        let locked = await Task.detached { ScreenLock.isLocked() }.value
        #expect(["locked", "unlocked", "?"].contains(ScreenLock.word(locked)))
        #expect(ScreenLock.word(true) == "locked")
        #expect(ScreenLock.word(false) == "unlocked")
        #expect(ScreenLock.word(nil) == "?")
    }

    @Test("a pending lock reading never holds the caller past its timeout")
    func pendingLockRead() {
        #expect(ScreenLock.PendingRead(reader: { true }).value(waitingUpTo: 5) == true)
        #expect(ScreenLock.PendingRead(reader: { false }).value(waitingUpTo: 5) == false)
        #expect(ScreenLock.PendingRead(reader: { nil }).value(waitingUpTo: 5) == nil)
        // A window server that never answers: unknown, after the wait.
        let stuck = DispatchSemaphore(value: 0)
        let read = ScreenLock.PendingRead(reader: { stuck.wait(); return true })
        #expect(read.value(waitingUpTo: 0.05) == nil)
        stuck.signal()
    }

    @Test("a stuck window server costs one waiting thread, not one per heartbeat")
    func pendingLockReadIsShared() {
        let stuck = DispatchSemaphore(value: 0)
        let first = ScreenLock.PendingRead.start(reader: { stuck.wait(); return true })
        let second = ScreenLock.PendingRead.start(reader: { false })
        #expect(first === second)
        stuck.signal()
        #expect(first.value(waitingUpTo: 5) == true)
        // Once it has answered, the next heartbeat starts a fresh reading.
        let third = ScreenLock.PendingRead.start(reader: { false })
        #expect(third !== first)
        #expect(third.value(waitingUpTo: 5) == false)
    }

    @Test("the mirror round-trips")
    func mirror() {
        let before = AppPresence.current
        defer { AppPresence.update { $0 = before } }
        AppPresence.update { $0.dashboard = .occluded; $0.appVisible = true; $0.menuOpen = true }
        #expect(AppPresence.current.dashboard == .occluded)
        #expect(AppPresence.current.visible == .menubar)
        #expect(AppPresence.current.menuOpen)
    }
}
