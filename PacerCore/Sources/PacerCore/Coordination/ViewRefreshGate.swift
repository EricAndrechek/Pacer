import Foundation

// MARK: - Why this exists (#407, #616)
//
// With every display asleep, macOS slows the whole process: on one Mac's log
// the main thread logged 1,200–1,800 stalls an hour asleep against 2–600
// awake, the same forecast refit cost 15 s of CPU against 6 s, and a chart
// body pass 2–5 ms against 0.06 ms. Under memory pressure Pacer's pages are
// compressed or swapped too, so any view work that touches them stalls. All of
// that was dashboard work nobody could see.
//
// A locked screen does the same a minute in (#598, #616). The lock screen
// covers every window while the displays stay lit for as long as the
// display-sleep timer takes, and within a minute macOS App-Naps Pacer, every
// thread at priority 4. The data path holds an activity that lifts the nap
// while it works (`DataPathActivity`); what was left on 2026-12-11 was drawing
// for nobody: four hangs of 2.3–9.4 s, each `screen locked`, `visible none`
// and napped under memory pressure, between stall lines ending
// `ran: status item layout`, the menu bar label laying itself out for a menu
// bar the lock screen covered.
//
// The rule this gate keeps: **nobody may ever look at a view that is not
// current.** So it pauses exactly one thing in exactly two states:
//
// - **Only when every display is asleep, or the screen is locked.** Not an
//   occluded or unfocused window, a minimised one, an inactive app: a
//   dashboard on another monitor, under a translucent terminal or on a
//   Sidecar iPad is being looked at. Each state must be confirmed, and
//   anything unclear counts as someone looking:
//   - asleep, by asking CoreGraphics about every online display;
//   - locked, by loginwindow's notice (`com.apple.screenIsLocked`, or the
//     launch seed) *and* the window server's session (`ScreenLock`) both
//     saying so. A read that fails, a launch with no seed, or a session that
//     does not say locked is unlocked.
//
//   A held lock is looked at again rather than trusted, so an unlock notice
//   that never arrives cannot leave a stale view in front of anyone: every
//   refresh offered while it holds asks the window server again; so does
//   anything that says someone may be back (Pacer, or one of its windows,
//   turning visible, active or key); and the menu opening delivers outright
//   (`someoneIsLooking()`), since nobody can open it behind a lock. Input
//   events are not used for this: they happen at the lock screen too (typing
//   the password, waking a display), so they cannot tell a stale lock from a
//   real one without that same window-server read.
//
//   **The screen saver alone does not hold.** It covers every window too and
//   posts notices of its own (`com.apple.screensaver.didstart`/`didstop`).
//   But where it locks the screen, the usual setting (on the owner's Mac the
//   screen saver and the lock began in the same second, 2026-12-08), the lock
//   already holds; and where it does not, any key or mouse movement takes it
//   down with no password, putting the dashboard back in front of someone at
//   once, while the window server keeps nothing like the lock's session flag
//   to confirm the screen saver is still up. A lost `didstop` would then be a
//   stale view in front of someone until a fallback noticed. App Nap comes
//   40–60 s after the windows are covered, so an unlocked screen-saver stretch
//   saves little, and the data path's activity already keeps recording
//   through it.
// - **Only what is drawn on a display.** The dashboard window's refresh
//   signals; the menu bar's label and dropdown (#428: a time profile with
//   every display asleep put more than half the main thread's time in the
//   status item laying itself out again after the label redrew, for a menu
//   bar nobody could see); and the requests that ask WidgetKit to reload a
//   widget's timeline, which only says "draw again". The data path never
//   waits: scanning, polling, persistence, the forecast engine, the local API
//   and the CLI's snapshot, notifications, and the store the widget extension
//   reads all keep running on the raw signals, which this does not touch,
//   locked or asleep.
//
// It coalesces at the source rather than in each view. While it holds it
// remembers which signals fired (and, for a scan cycle, the union of what
// changed) without delivering them. When the last reason to hold ends (a
// display wakes with the screen unlocked, or the screen unlocks with a display
// awake) it delivers each one exactly once, at once, before anything else runs
// on main, and lets every held minute tick run. A display waking behind the
// lock screen delivers nothing yet: nobody can see Pacer until the unlock.
// Every view already refreshes on these signals (AGENTS.md, "Every cached
// value needs an explicit trigger"), so nothing per view decides anything, and
// a view that was missed here simply keeps its old, always-current behaviour.
//
// One more state holds, for good: quit (#475, `TerminationGate`). From
// `beginTermination()` nothing is delivered again, asleep or awake, and no
// clock loop waiting in `untilAwake()` resumes unless its task is cancelled.
// The window stays up, drawn as it was; nobody looks at a dashboard
// that is about to go, and its refreshes would only slow the quit.

/// A refresh signal of something drawn on a display, which the gate can hold
/// while every display sleeps or the screen is locked.
public enum ViewRefreshSignal: String, Sendable, CaseIterable {
    /// `pacerScanCycleDidComplete`, relayed as `pacerViewScanCycleDidComplete`.
    case scanCycle = "scan cycle"
    /// `pacerEngineDidRecompute`, relayed as `pacerViewEngineDidRecompute`.
    case engineRecompute = "engine recompute"
    /// `RateLimitWriteSignal.generation`, mirrored as `dashboardGeneration`.
    case rateLimitWrite = "rate-limit write"
    /// `LiveMeterBoard.values`, mirrored as `dashboardValues`.
    case liveMeter = "live meter"
    /// `AccountWriteSignal`, as `AccountList` (the window shell's title and
    /// its toolbar's account menu) reads it.
    case accountList = "account list"
    /// A dashboard view's own minute (or faster) clock loop, through
    /// `ViewRefreshGate.untilAwake()`.
    case minuteTick = "minute tick"
    /// A widget timeline reload request (`WidgetReloadDeferral`). The one
    /// signal a quit delivers rather than drops (`deliveredAtQuit`).
    case widgetReload = "widget reload"
    /// `TokenPoolStatus.publish`, mirrored into `TokenPoolStatus.dashboard`
    /// (#505): the poller republishes the pool on every poll.
    case tokenPool = "token pool"
    /// `AccountTotalsStatus.publish`, mirrored as `dashboardTotals` (#505).
    case accountTotals = "account totals"

    /// What `MainThreadTrail` calls the main-thread work this signal starts.
    var trailTag: StaticString {
        switch self {
        case .scanCycle: return "scan cycle"
        case .engineRecompute: return "engine recompute"
        case .rateLimitWrite: return "rate-limit write"
        case .liveMeter: return "live meter"
        case .accountList: return "account list"
        case .minuteTick: return "minute tick"
        case .widgetReload: return "widget reload"
        case .tokenPool: return "token pool"
        case .accountTotals: return "account totals"
        }
    }
}

public extension Notification.Name {
    /// `pacerScanCycleDidComplete` for views (the dashboard window, the menu
    /// bar's label and dropdown): delivered at once while any display is
    /// awake and the screen unlocked, held while every display sleeps or the
    /// screen is locked and then delivered once with the union of what
    /// changed. `object` is the original
    /// `ScanCycleSummary` (or nil) when passed straight through, and the
    /// merged summary after a hold. Data-path consumers (the widget reload
    /// queue's own trigger, the API, alerts, the live meter) keep observing
    /// the raw name.
    static let pacerViewScanCycleDidComplete = Notification.Name(
        "com.ericandrechek.pacer.view.scanCycleDidComplete")

    /// `pacerEngineDidRecompute` for views, gated the same way.
    static let pacerViewEngineDidRecompute = Notification.Name(
        "com.ericandrechek.pacer.view.engineDidRecompute")
}

public extension ScanCycleSummary {
    /// Everything changed, and nobody knows whose rate limits: what a held
    /// notification that carried no summary stands for. Consumers already
    /// treat a missing summary as "anything may have changed".
    static let everything = ScanCycleSummary(
        samplesChanged: true, rateLimitsChanged: true, projectAttributionChanged: true)

    /// Both summaries' changes. Whose rate limits moved survives only when
    /// every summary that wrote rate limits named the same account; two
    /// accounts, or one unknown, merge to nil ("any account"), which can only
    /// cause a read, never hide one.
    func merged(with other: ScanCycleSummary) -> ScanCycleSummary {
        let account: String?
        switch (rateLimitsChanged, other.rateLimitsChanged) {
        case (true, true):
            account = rateLimitAccountId == other.rateLimitAccountId ? rateLimitAccountId : nil
        case (true, false): account = rateLimitAccountId
        case (false, true): account = other.rateLimitAccountId
        case (false, false): account = nil
        }
        return ScanCycleSummary(
            samplesChanged: samplesChanged || other.samplesChanged,
            rateLimitsChanged: rateLimitsChanged || other.rateLimitsChanged,
            projectAttributionChanged: projectAttributionChanged || other.projectAttributionChanged,
            rateLimitAccountId: account)
    }
}

/// The bookkeeping half of `ViewRefreshGate`, as a value: which display and
/// lock state we are in, and what is held. No clocks, no notifications, no
/// main actor.
public struct ViewRefreshCoalescer: Sendable, Equatable {

    /// `unknown` until someone says; it passes everything through, as `awake`
    /// does. Only `asleep` holds.
    public enum Displays: Sendable, Equatable { case unknown, awake, asleep }

    /// The screen lock as the gate last confirmed it (#616). `unknown` until
    /// someone says; it passes everything through, as `unlocked` does. Only
    /// `locked` holds.
    public enum Lock: Sendable, Equatable { case unknown, unlocked, locked }

    /// What ending the last reason to hold delivers.
    public struct Flush: Sendable, Equatable {
        /// Each distinct signal held, once, in the order it was first held.
        public let signals: [ViewRefreshSignal]
        /// Every held scan cycle's summary merged, when `.scanCycle` is held.
        public let scanSummary: ScanCycleSummary?
        /// How long the hold lasted.
        public let heldFor: TimeInterval
    }

    public private(set) var displays: Displays = .unknown
    public private(set) var lock: Lock = .unknown
    public private(set) var held: [ViewRefreshSignal] = []
    public private(set) var heldScan: ScanCycleSummary?
    /// When the current hold began: the displays sleeping or the screen
    /// locking, whichever came first.
    public private(set) var holdingSince: Date?
    /// Quit has begun: nothing is delivered again (#475).
    public private(set) var isTerminating = false

    public init() {}

    public var isHolding: Bool { isTerminating || nobodyCanSee }

    /// Every display asleep, or the screen locked.
    public var nobodyCanSee: Bool { displays == .asleep || lock == .locked }

    /// Quit has begun. Whatever was held is dropped, since nothing will be
    /// delivered again, and every later `offer` is refused.
    public mutating func beginTermination() {
        isTerminating = true
        held = []
        heldScan = nil
    }

    /// Offer one firing of `signal`. True: deliver it now (a display awake
    /// with the screen unlocked, or nobody knows). False: it is held until
    /// someone can see, or, once quit has begun, dropped.
    ///
    /// `summary` is a scan cycle's; nil there means "unknown", which holds as
    /// `ScanCycleSummary.everything`.
    public mutating func offer(_ signal: ViewRefreshSignal, summary: ScanCycleSummary? = nil) -> Bool {
        guard !isTerminating else { return false }
        guard isHolding else { return true }
        if !held.contains(signal) { held.append(signal) }
        if signal == .scanCycle {
            let incoming = summary ?? .everything
            heldScan = heldScan.map { $0.merged(with: incoming) } ?? incoming
        }
        return false
    }

    /// Move the displays to `new`. See `move(displays:lock:now:)`.
    public mutating func setDisplays(_ new: Displays, now: Date) -> Flush? {
        move(displays: new, lock: lock, now: now)
    }

    /// Move the lock to `new`. See `move(displays:lock:now:)`.
    public mutating func setLock(_ new: Lock, now: Date) -> Flush? {
        move(displays: displays, lock: new, now: now)
    }

    /// Move both at once, so ending both reasons to hold delivers once. A move
    /// that ends the last reason to hold returns what to deliver (possibly
    /// nothing) and clears it; any other move returns nil, and so does every
    /// move once quit has begun. A move that leaves one reason standing (a
    /// display waking behind the lock screen) delivers nothing yet and keeps
    /// the hold's start.
    public mutating func move(displays newDisplays: Displays, lock newLock: Lock, now: Date) -> Flush? {
        let wasHolding = nobodyCanSee
        displays = newDisplays
        lock = newLock
        guard !isTerminating else { return nil }
        if nobodyCanSee {
            if !wasHolding { holdingSince = now }
            return nil
        }
        guard wasHolding else { return nil }
        let flush = Flush(signals: held, scanSummary: heldScan,
                          heldFor: holdingSince.map { max(0, now.timeIntervalSince($0)) } ?? 0)
        held = []
        heldScan = nil
        holdingSince = nil
        return flush
    }
}

/// Holds the refresh signals of what is drawn on a display (the dashboard
/// window, the menu bar's label and dropdown, widget reload requests) while
/// every display is asleep or the screen is locked, and delivers each once
/// when someone can see again. See the comment at the top of this file.
///
/// Fed by `MainThreadStallWatchdog`, which owns display-sleep detection
/// (`screensDidSleep`/`screensDidWake`, plus a seed at launch and a recheck on
/// display reconfiguration) and lock detection (loginwindow's lock and unlock
/// notices, plus a seed at launch, and the app's visible, active and key
/// changes as a check on a lost unlock notice). Until it says anything the
/// gate is `unknown` on both and passes everything straight through, which is
/// what every diagnostic launch mode, test and headless render gets.
@MainActor
public final class ViewRefreshGate {

    public static let shared = ViewRefreshGate(center: .default)

    private var coalescer = ViewRefreshCoalescer()
    /// The latest delivery for each held signal. Every delivery is "show what
    /// is current now", so the latest one stands for every earlier one.
    private var deliveries: [ViewRefreshSignal: @MainActor (ScanCycleSummary?) -> Void] = [:]
    private var waiters: [UInt64: CheckedContinuation<Void, Never>] = [:]
    private var nextWaiter: UInt64 = 0
    /// What the system last reported (`screensDidSleep` vs `screensDidWake`).
    /// Holding needs this *and* every online display confirming it.
    private var reportedAsleep = false
    private var recheck: Task<Void, Never>?
    /// What loginwindow last reported (`com.apple.screenIsLocked` vs
    /// `…Unlocked`, or the launch seed). Holding needs this *and* the window
    /// server's session confirming it.
    private var reportedLocked = false
    private var lockRecheck: Task<Void, Never>?
    private var observers: [NSObjectProtocol] = []

    private let center: NotificationCenter
    private let allDisplaysAsleep: () -> Bool
    private let screenLocked: () -> Bool?
    private let now: () -> Date
    private let log: (String) -> Void

    /// Rechecks after a sleep or lock report that the system did not confirm
    /// yet: a display may report asleep, and the session locked, a moment
    /// after the notification.
    static let recheckDelays: [Duration] = [.seconds(2), .seconds(10), .seconds(60)]

    /// `allDisplaysAsleep` is asked whenever holding for sleep would start or
    /// continue; the app's is `DisplaySleepState.allDisplaysAsleepNow` (every
    /// online display, via CoreGraphics). `screenLocked` is asked whenever
    /// holding for a lock would start or continue; the app's is
    /// `ScreenLock.isLocked` (the window server's session), where nil, a
    /// session that could not be read, counts as unlocked. Neither is asked
    /// until the system has reported that state. Tests pass their own, and
    /// their own `center`, so nothing else listening is reached.
    public init(center: NotificationCenter,
                allDisplaysAsleep: @escaping () -> Bool = { DisplaySleepState.allDisplaysAsleepNow() },
                screenLocked: @escaping () -> Bool? = { ScreenLock.isLocked() },
                now: @escaping () -> Date = { Date() },
                log: @escaping (String) -> Void = { Log.write("ViewWork", $0) }) {
        self.center = center
        self.allDisplaysAsleep = allDisplaysAsleep
        self.screenLocked = screenLocked
        self.now = now
        self.log = log
        observers = [
            center.addObserver(forName: .pacerScanCycleDidComplete, object: nil, queue: .main) { [weak self] note in
                let summary = note.object as? ScanCycleSummary
                MainActor.assumeIsolated {
                    guard let self else { return }
                    let center = self.center
                    self.offer(.scanCycle, summary: summary) { merged in
                        center.post(name: .pacerViewScanCycleDidComplete, object: merged)
                    }
                }
            },
            center.addObserver(forName: .pacerEngineDidRecompute, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    let center = self.center
                    self.offer(.engineRecompute) { _ in
                        center.post(name: .pacerViewEngineDidRecompute, object: nil)
                    }
                }
            },
        ]
    }

    // MARK: - Reading

    /// True while every display is asleep or the screen is locked and
    /// dashboard refreshes are held, and from the moment quit begins.
    public var isHolding: Bool { coalescer.isHolding }

    /// True while the gate holds for a confirmed screen lock, whatever the
    /// displays do. For the stall line.
    public var isHoldingForLock: Bool { coalescer.lock == .locked && !coalescer.isTerminating }

    /// True once quit has begun (`beginTermination`).
    public var isTerminating: Bool { coalescer.isTerminating }

    /// The views' copy of the scan notification. Use in place of
    /// `NotificationCenter.default.publisher(for: .pacerScanCycleDidComplete)`
    /// in a view (the dashboard window, the menu bar); going through `shared` also makes
    /// sure the relay exists before the first post.
    public var scanCycles: NotificationCenter.Publisher {
        center.publisher(for: .pacerViewScanCycleDidComplete)
    }

    /// The views' copy of `pacerEngineDidRecompute`.
    public var engineRecomputes: NotificationCenter.Publisher {
        center.publisher(for: .pacerViewEngineDidRecompute)
    }

    // MARK: - Offering

    /// Deliver `signal` now through `deliver`, or hold it until someone can
    /// see.
    ///
    /// Unless every display is asleep or the screen is locked, `deliver` runs
    /// synchronously, before this returns: no added latency. While holding, the latest `deliver` is kept and run once when
    /// the hold ends, with the merged summary (scan cycles) or nil.
    public func offer(_ signal: ViewRefreshSignal, summary: ScanCycleSummary? = nil,
                      deliver: @escaping @MainActor (ScanCycleSummary?) -> Void) {
        MainThreadTrail.mark(signal.trailTag)
        // Quit has begun: never delivered, so nothing to keep.
        guard !coalescer.isTerminating else { return }
        lookAgainBeforeHolding()
        if coalescer.offer(signal, summary: summary) {
            deliver(summary)
        } else {
            deliveries[signal] = deliver
        }
    }

    /// Quit has begun (`TerminationGate`, #475): from now on no dashboard
    /// refresh is delivered, asleep or awake, and the clock loops waiting in
    /// `untilAwake()` stay there. What was held is dropped, but for held
    /// widget reloads, which are sent now (`deliveredAtQuit`). The window is
    /// left as it is, drawn from what it last showed.
    public func beginTermination() {
        guard !coalescer.isTerminating else { return }
        let reason = holdReason
        let atQuit = Self.deliveredAtQuit.compactMap { deliveries[$0] }
        coalescer.beginTermination()
        deliveries.removeAll()
        recheck?.cancel()
        recheck = nil
        lockRecheck?.cancel()
        lockRecheck = nil
        log("quit began — dashboard refreshes stop" + (reason.isEmpty ? "" : " (they were held: \(reason))"))
        for deliver in atQuit { deliver(nil) }
    }

    /// Held signals a quit still delivers. A view refresh dies with the
    /// window, but a widget outlives the app: the reloads held through a
    /// night would otherwise leave every widget on the timeline it had when
    /// the displays slept until WidgetKit next asks on its own.
    static let deliveredAtQuit: [ViewRefreshSignal] = [.widgetReload]

    /// Returns at once unless every display is asleep or the screen is
    /// locked (confirmed, and confirmed again here); then suspends until the
    /// hold ends. For a dashboard view's clock loop, after its sleep and
    /// before its work: the tick is held, and when the hold ends the loop
    /// runs exactly once, at the real time, rather than catching up.
    /// Cancelling the caller's task resumes it. Once quit has begun it
    /// suspends until then, whatever the displays and the lock do.
    public func untilAwake() async {
        guard coalescer.isHolding else { return }
        if !coalescer.isTerminating {
            lookAgainBeforeHolding()
            guard coalescer.isHolding else { return }
        }
        _ = coalescer.offer(.minuteTick)
        nextWaiter &+= 1
        let id = nextWaiter
        await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                if Task.isCancelled || !coalescer.isHolding {
                    continuation.resume()
                } else {
                    waiters[id] = continuation
                }
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.waiters.removeValue(forKey: id)?.resume() }
        }
    }

    /// Before holding anything, check that the reasons to hold still stand.
    /// A display that woke without telling us (a new one, Sidecar, a wake the
    /// main thread missed while stuck), or a screen unlocked with no unlock
    /// notice: either way someone may be looking, so look. One CoreGraphics
    /// or window-server read each, only while that reason holds.
    private func lookAgainBeforeHolding() {
        if coalescer.displays == .asleep, !allDisplaysAsleep() {
            move(displays: .awake, released: "displays awake", trail: "wake delivery")
        }
        screenMayBeUnlocked("at a refresh")
    }

    // MARK: - Display state

    /// What the system reports: `screensDidSleep` (true), `screensDidWake`
    /// (false), or the launch seed. Asleep holds only once every online
    /// display confirms it; until then it stays awake and looks again a few
    /// times (`recheckDelays`).
    public func displaysReported(asleep: Bool) {
        reportedAsleep = asleep
        recheck?.cancel()
        recheck = nil
        if asleep {
            confirmAsleep(attempt: 0)
        } else {
            move(displays: .awake, released: "displays awake", trail: "wake delivery")
        }
    }

    /// Someone is using Pacer (the status menu is opening): a display is on
    /// and the screen is unlocked, whatever was or was not reported, since
    /// nobody can open the menu behind the lock screen. Anything held is
    /// delivered now, so a wake or an unlock the main thread missed can never
    /// leave what they open stale. The next sleep or lock report holds again.
    public func someoneIsLooking() {
        guard !coalescer.isTerminating else { return }
        recheck?.cancel()
        recheck = nil
        lockRecheck?.cancel()
        lockRecheck = nil
        reportedLocked = false
        move(displays: .awake, lock: .unlocked, released: "someone is looking", trail: "wake delivery")
    }

    /// Something about the displays changed (one added or removed, Sidecar
    /// connected, a reconfiguration): decide again from what CoreGraphics says.
    public func displaysMayHaveChanged() {
        if reportedAsleep, allDisplaysAsleep() {
            move(displays: .asleep, released: "displays awake", trail: "wake delivery")
        } else {
            move(displays: .awake, released: "displays awake", trail: "wake delivery")
        }
    }

    private func confirmAsleep(attempt: Int) {
        if allDisplaysAsleep() {
            move(displays: .asleep, released: "displays awake", trail: "wake delivery")
            return
        }
        if attempt == 0 {
            log("screens reported asleep, but a display is still awake — not holding")
        }
        move(displays: .awake, released: "displays awake", trail: "wake delivery")
        guard attempt < Self.recheckDelays.count else { return }
        let delay = Self.recheckDelays[attempt]
        recheck = Task { @MainActor [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled, let self, self.reportedAsleep else { return }
            self.confirmAsleep(attempt: attempt + 1)
        }
    }

    // MARK: - Screen lock (#616)

    /// What loginwindow reports: `com.apple.screenIsLocked` (true),
    /// `com.apple.screenIsUnlocked` (false), or the launch seed
    /// (`ScreenLock.isLocked()`, nil when the window server gave no session).
    /// Locked holds only once the window server's session confirms it; until
    /// then it stays unlocked and looks again a few times (`recheckDelays`).
    /// An unlock delivers exactly as a wake does: once, at once, in this call.
    /// Nil, like any unclear answer, is unlocked.
    public func screenLockReported(locked: Bool?) {
        reportedLocked = locked == true
        lockRecheck?.cancel()
        lockRecheck = nil
        if locked == true {
            confirmLocked(attempt: 0)
        } else {
            move(lock: locked == nil ? .unknown : .unlocked, released: "screen unlocked", trail: "unlock delivery")
        }
    }

    /// Someone may be back at the screen (Pacer or one of its windows turned
    /// visible, active or key), or a refresh is about to be held: while the
    /// gate holds for a lock, ask the window server again, and deliver unless
    /// it still says locked. This is what keeps a lost unlock notice from
    /// freezing what someone is looking at. Does nothing while no lock holds.
    public func screenMayBeUnlocked(_ why: String) {
        guard coalescer.lock == .locked, !coalescer.isTerminating else { return }
        guard screenLocked() != true else { return }
        reportedLocked = false
        lockRecheck?.cancel()
        lockRecheck = nil
        move(lock: .unlocked, released: "screen unlocked (window server, \(why))", trail: "unlock delivery")
    }

    private func confirmLocked(attempt: Int) {
        if screenLocked() == true {
            move(lock: .locked, released: "screen unlocked", trail: "unlock delivery")
            return
        }
        if attempt == 0 {
            log("screen reported locked, but the window server does not say so — not holding for it")
        }
        move(lock: .unlocked, released: "screen unlocked", trail: "unlock delivery")
        guard attempt < Self.recheckDelays.count else { return }
        let delay = Self.recheckDelays[attempt]
        lockRecheck = Task { @MainActor [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled, let self, self.reportedLocked else { return }
            self.confirmLocked(attempt: attempt + 1)
        }
    }

    // MARK: - Moving

    /// Why the gate holds, for the log: `displays asleep`, `screen locked`,
    /// both, or empty.
    private var holdReason: String {
        switch (coalescer.displays == .asleep, coalescer.lock == .locked) {
        case (true, true): return "displays asleep, screen locked"
        case (true, false): return "displays asleep"
        case (false, true): return "screen locked"
        case (false, false): return ""
        }
    }

    /// Move the displays and/or the lock. `released` names what ended the
    /// hold, for the delivery's log line; `trail` the delivery's
    /// `MainThreadTrail` mark.
    private func move(displays: ViewRefreshCoalescer.Displays? = nil, lock: ViewRefreshCoalescer.Lock? = nil,
                      released: String, trail: StaticString) {
        let wasHolding = coalescer.nobodyCanSee
        let before = holdReason
        guard let flush = coalescer.move(displays: displays ?? coalescer.displays,
                                         lock: lock ?? coalescer.lock, now: now()) else {
            guard !coalescer.isTerminating, coalescer.nobodyCanSee else { return }
            let after = holdReason
            if !wasHolding {
                log("\(after) — holding view refreshes")
            } else if after != before {
                // One reason ended and the other stands: a display woke
                // behind the lock screen, or the screen locked while they
                // slept. Nothing is delivered until both have ended.
                log("\(after) — still holding view refreshes")
            }
            return
        }
        // Delivered before anything else runs on main, so the first frame
        // anyone sees after the wake or the unlock is drawn from current state.
        MainThreadTrail.mark(trail)
        let ticks = waiters.count
        var names: [String] = []
        for signal in flush.signals {
            if signal == .minuteTick {
                names.append(ticks > 1 ? "\(signal.rawValue) ×\(ticks)" : signal.rawValue)
                continue
            }
            names.append(signal.rawValue)
            let summary = signal == .scanCycle ? flush.scanSummary : nil
            deliveries.removeValue(forKey: signal)?(summary)
        }
        deliveries.removeAll()
        let resumed = waiters
        waiters.removeAll()
        for continuation in resumed.values { continuation.resume() }
        let count = flush.signals.count
        log("\(released) — delivered \(count) held signal(s)"
            + (names.isEmpty ? "" : ": " + names.joined(separator: ", "))
            + " · held \(Self.duration(flush.heldFor))")
    }

    /// "42s", "12m 5s", "6h 3m".
    nonisolated static func duration(_ seconds: TimeInterval) -> String {
        let s = Int(seconds.rounded())
        if s < 60 { return "\(s)s" }
        if s < 3600 { return "\(s / 60)m \(s % 60)s" }
        return "\(s / 3600)h \(s % 3600 / 60)m"
    }
}
