import Foundation

// MARK: - Why this exists (#407, #616)
//
// With every display asleep, macOS slows the whole process: on one Mac's log the main thread
// logged 1,200–1,800 stalls an hour asleep against 2–600 awake, and a chart body pass took 2–5 ms
// against 0.06 ms. All of that was work nobody could see. A locked screen does the same a minute
// in: the lock screen covers every window while the displays stay lit, macOS App-Naps Pacer,
// every thread at priority 4, and the menu bar label laid itself out for a menu bar that was
// covered, in hangs of 2.3–9.4 s.
//
// The rule this gate keeps: **nobody may ever look at a view that is not current.** So it holds
// only when every display is asleep, or the screen is locked. Not for an occluded or unfocused
// window, a minimised one, an inactive app: a dashboard on another monitor, under a translucent
// terminal or on a Sidecar iPad is being looked at. Each of the two must be confirmed, and
// anything unclear counts as someone looking:
//
//   - asleep, by asking CoreGraphics about every online display;
//   - locked, by loginwindow's notice (`com.apple.screenIsLocked`, or the launch seed) *and* the
//     window server's session (`ScreenLock`) both saying so.
//
// A held lock is looked at again rather than trusted, so an unlock notice that never arrives
// cannot leave a stale view in front of anyone: a refresh offered while it holds asks the
// window server again; so does anything that says someone may be back (Pacer, or one of its
// windows, turning visible, active or key); and the menu opening delivers outright
// (`someoneIsLooking()`), since nobody can open it behind a lock. Input events are not used for
// this: they happen at the lock screen too.
//
// The refreshes ask at most once in `lockLookGap`, though. The ask is a round trip to the window
// server on the main thread, and behind a lock that thread is napped: an engine at work offers a
// refresh every few seconds all night, each asked, and the locked hangs were in that call. One
// that comes sooner after the last "locked" is held without asking, and the window server is
// asked once when the gap is over, so a refresh that was offered is never held longer than the
// gap past an unlock nobody told of. The other two ways ask at once, as before.
//
// The screen saver alone does not hold. Where it locks the screen, the lock already holds; where
// it does not, any key takes it down, and the window server keeps nothing to confirm by that it
// is still up.
//
// What is held is delivered once when the last reason ends, at once, before anything else runs on
// main, so that the first frame anyone sees is drawn from what is current.

/// What can wait until somebody can see it.
public enum ViewRefreshSignal: String, Sendable, CaseIterable {
    /// `CoreFeed`: the daemon has something new for a view.
    case changes = "changes"
    /// `PacerToday`.
    case day = "day"
    /// A view's own clock, through `ViewRefreshGate.untilAwake()`.
    case minuteTick = "minute tick"

    /// What `MainThreadTrail` calls the main-thread work this starts.
    var trailTag: StaticString {
        switch self {
        case .changes: "changes"
        case .day: "day"
        case .minuteTick: "minute tick"
        }
    }
}

/// Holds the refreshes of what is drawn on a display while every display is asleep or the screen
/// is locked, and delivers each once when someone can see again. See the comment at the top of
/// this file.
///
/// Fed by `MainThreadStallWatchdog`, which owns display-sleep and lock detection. Until it says
/// anything nothing is held, which is what every diagnostic launch mode, test and headless render
/// gets.
@MainActor
public final class ViewRefreshGate {

    public static let shared = ViewRefreshGate()

    private var asleep = false
    private var locked = false
    private var holdingSince: Date?
    /// In the order they were first held. Each delivery is "show what is current now", so the
    /// latest one stands for every earlier one.
    private var held: [(signal: ViewRefreshSignal, deliver: @MainActor () -> Void)] = []
    private var waiters: [UInt64: CheckedContinuation<Void, Never>] = [:]
    private var nextWaiter: UInt64 = 0
    /// What the system last reported (`screensDidSleep` vs `screensDidWake`).
    private var reportedAsleep = false
    private var recheck: Task<Void, Never>?
    /// What loginwindow last reported, or the launch seed.
    private var reportedLocked = false
    private var lockRecheck: Task<Void, Never>?
    /// When the window server last said "locked", while the lock holds.
    private var lockSeenAt: Date?
    /// The one look that the refreshes offered inside the gap wait for.
    private var lockLook: Task<Void, Never>?

    private let allDisplaysAsleep: () -> Bool
    private let screenLocked: () -> Bool?
    private let now: () -> Date
    private let log: (String) -> Void
    private let lockLookGap: TimeInterval

    /// Rechecks after a sleep or lock report that the system did not confirm yet: a display may
    /// report asleep, and the session locked, a moment after the notification.
    static let recheckDelays: [Duration] = [.seconds(2), .seconds(10), .seconds(60)]

    /// How often at most the refreshes offered behind a lock ask the window server whether it
    /// still holds.
    public static let lockLookGap: TimeInterval = 5

    /// `screenLocked` answers nil when the session could not be read, which counts as unlocked.
    /// Neither is asked until the system has reported that state.
    public init(allDisplaysAsleep: @escaping () -> Bool = { DisplaySleepState.allDisplaysAsleepNow() },
                screenLocked: @escaping () -> Bool? = { ScreenLock.isLocked() },
                now: @escaping () -> Date = { Date() },
                log: @escaping (String) -> Void = { Log.write("ViewWork", $0) },
                lockLookGap: TimeInterval = ViewRefreshGate.lockLookGap) {
        self.allDisplaysAsleep = allDisplaysAsleep
        self.screenLocked = screenLocked
        self.now = now
        self.log = log
        self.lockLookGap = lockLookGap
    }

    /// Every display is asleep, or the screen is locked.
    public var isHolding: Bool { asleep || locked }

    /// For the stall line.
    public var isHoldingForLock: Bool { locked }

    // MARK: - Offering

    /// Runs `deliver` before this returns, or keeps it until someone can see.
    public func offer(_ signal: ViewRefreshSignal, deliver: @escaping @MainActor () -> Void) {
        MainThreadTrail.mark(signal.trailTag)
        lookAgainBeforeHolding()
        guard isHolding else { return deliver() }
        if let place = held.firstIndex(where: { $0.signal == signal }) {
            held[place].deliver = deliver
        } else {
            held.append((signal, deliver))
        }
    }

    /// Returns at once while someone can see; else suspends until then. For a view's clock loop,
    /// after its sleep and before its work: when the hold ends the loop runs once, at the real
    /// time, rather than catching up. Cancelling the caller's task resumes it.
    public func untilAwake() async {
        guard isHolding else { return }
        lookAgainBeforeHolding()
        guard isHolding else { return }
        nextWaiter &+= 1
        let id = nextWaiter
        await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                if Task.isCancelled || !isHolding {
                    continuation.resume()
                } else {
                    waiters[id] = continuation
                }
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.waiters.removeValue(forKey: id)?.resume() }
        }
    }

    /// A display that woke without telling us (a new one, Sidecar, a wake the main thread missed
    /// while stuck), or a screen unlocked with no notice. One CoreGraphics read, and one of the
    /// window server at most each `lockLookGap`, only while that reason holds.
    private func lookAgainBeforeHolding() {
        if asleep, !allDisplaysAsleep() { move(asleep: false, released: "displays awake") }
        guard locked else { return }
        // A clock that was set back asks.
        let since = lockSeenAt.map { now().timeIntervalSince($0) } ?? lockLookGap
        guard since >= 0, since < lockLookGap else { return screenMayBeUnlocked("at a refresh") }
        guard lockLook == nil else { return }
        let wait = lockLookGap - since
        lockLook = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(wait))
            guard !Task.isCancelled, let self else { return }
            self.lockLook = nil
            self.screenMayBeUnlocked("after a refresh")
        }
    }

    // MARK: - Displays

    /// `screensDidSleep` (true), `screensDidWake` (false), or the launch seed. Holds only once
    /// every online display confirms it; until then it looks again a few times.
    public func displaysReported(asleep: Bool) {
        reportedAsleep = asleep
        recheck?.cancel()
        recheck = nil
        if asleep {
            confirmAsleep(attempt: 0)
        } else {
            move(asleep: false, released: "displays awake")
        }
    }

    /// One was added or removed, Sidecar connected: decide again from what CoreGraphics says.
    public func displaysMayHaveChanged() {
        move(asleep: reportedAsleep && allDisplaysAsleep(), released: "displays awake")
    }

    /// The status menu is opening: a display is on and the screen is unlocked, whatever was or
    /// was not reported. The next sleep or lock report holds again.
    public func someoneIsLooking() {
        recheck?.cancel()
        recheck = nil
        lockRecheck?.cancel()
        lockRecheck = nil
        reportedLocked = false
        move(asleep: false, locked: false, released: "someone is looking")
    }

    private func confirmAsleep(attempt: Int) {
        if allDisplaysAsleep() { return move(asleep: true) }
        if attempt == 0 {
            log("screens reported asleep, but a display is still awake — not holding")
        }
        move(asleep: false, released: "displays awake")
        guard attempt < Self.recheckDelays.count else { return }
        let delay = Self.recheckDelays[attempt]
        recheck = Task { @MainActor [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled, let self, self.reportedAsleep else { return }
            self.confirmAsleep(attempt: attempt + 1)
        }
    }

    // MARK: - Screen lock

    /// `com.apple.screenIsLocked` (true), `com.apple.screenIsUnlocked` (false), or the launch
    /// seed, nil when the window server gave no session. Holds only once the session confirms it.
    public func screenLockReported(locked: Bool?) {
        reportedLocked = locked == true
        lockRecheck?.cancel()
        lockRecheck = nil
        if reportedLocked {
            confirmLocked(attempt: 0)
        } else {
            move(locked: false, released: "screen unlocked")
        }
    }

    /// Someone may be back at the screen, or a refresh is about to be held: ask the window server
    /// again, and deliver unless it still says locked. This is what keeps a lost unlock notice
    /// from freezing what someone is looking at. Does nothing while no lock holds.
    public func screenMayBeUnlocked(_ why: String) {
        guard locked else { return }
        if screenLocked() == true {
            // Whatever waited for a look had it now.
            lockLook?.cancel()
            lockLook = nil
            lockSeenAt = now()
            return
        }
        reportedLocked = false
        lockRecheck?.cancel()
        lockRecheck = nil
        move(locked: false, released: "screen unlocked (window server, \(why))")
    }

    private func confirmLocked(attempt: Int) {
        if screenLocked() == true {
            lockSeenAt = now()
            return move(locked: true)
        }
        if attempt == 0 {
            log("screen reported locked, but the window server does not say so — not holding for it")
        }
        move(locked: false, released: "screen unlocked")
        guard attempt < Self.recheckDelays.count else { return }
        let delay = Self.recheckDelays[attempt]
        lockRecheck = Task { @MainActor [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled, let self, self.reportedLocked else { return }
            self.confirmLocked(attempt: attempt + 1)
        }
    }

    // MARK: - Moving

    private var reason: String {
        [asleep ? "displays asleep" : nil, locked ? "screen locked" : nil]
            .compactMap { $0 }.joined(separator: ", ")
    }

    /// Both at once, so that ending both reasons delivers once. One that ends while the other
    /// stands, as a display waking behind the lock screen, delivers nothing yet.
    private func move(asleep: Bool? = nil, locked: Bool? = nil, released: String = "") {
        let before = reason
        self.asleep = asleep ?? self.asleep
        self.locked = locked ?? self.locked
        if !self.locked {
            lockLook?.cancel()
            lockLook = nil
            lockSeenAt = nil
        }
        guard reason != before else { return }
        if isHolding {
            if holdingSince == nil { holdingSince = now() }
            log(reason + (before.isEmpty ? " — holding" : " — still holding") + " view refreshes")
        } else {
            deliverAll(released: released)
        }
    }

    private func deliverAll(released: String) {
        MainThreadTrail.mark("wake delivery")
        let due = held
        let resumed = waiters.values.map { $0 }
        let lasted = holdingSince.map { max(0, now().timeIntervalSince($0)) } ?? 0
        held = []
        waiters = [:]
        holdingSince = nil
        for one in due { one.deliver() }
        for continuation in resumed { continuation.resume() }
        var names = due.map(\.signal.rawValue)
        if !resumed.isEmpty { names.append("\(ViewRefreshSignal.minuteTick.rawValue) ×\(resumed.count)") }
        log("\(released) — delivered \(names.isEmpty ? "nothing" : names.joined(separator: ", "))"
            + " · held \(Self.duration(lasted))")
    }

    /// "42s", "12m 5s", "6h 3m".
    nonisolated static func duration(_ seconds: TimeInterval) -> String {
        let s = Int(seconds.rounded())
        if s < 60 { return "\(s)s" }
        if s < 3600 { return "\(s / 60)m \(s % 60)s" }
        return "\(s / 3600)h \(s % 3600 / 60)m"
    }
}
