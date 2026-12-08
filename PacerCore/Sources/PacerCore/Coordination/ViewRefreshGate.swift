import Foundation

// MARK: - Why this exists (#407)
//
// With every display asleep, macOS slows the whole process: on one Mac's log
// the main thread logged 1,200–1,800 stalls an hour asleep against 2–600
// awake, the same forecast refit cost 15 s of CPU against 6 s, and a chart
// body pass 2–5 ms against 0.06 ms. Under memory pressure Pacer's pages are
// compressed or swapped too, so any view work that touches them stalls. All of
// that was dashboard work nobody could see.
//
// The rule this gate keeps: **nobody may ever look at a view that is not
// current.** So it pauses exactly one thing in exactly one state:
//
// - **Only when every display is asleep.** Not a locked screen, an occluded or
//   unfocused window, a minimised one, an inactive app: a dashboard on another
//   monitor, under a translucent terminal or on a Sidecar iPad is being looked
//   at. Asleep must be confirmed by asking CoreGraphics about every online
//   display, and anything unclear counts as awake.
// - **Only what is drawn on a display.** The dashboard window's refresh
//   signals; the menu bar's label and dropdown (#428: a time profile with
//   every display asleep put more than half the main thread's time in the
//   status item laying itself out again after the label redrew, for a menu
//   bar nobody could see); and the requests that ask WidgetKit to reload a
//   widget's timeline, which only says "draw again". The data path never
//   waits: scanning, polling, persistence, the forecast engine, the local API
//   and the CLI's snapshot, notifications, and the store the widget extension
//   reads all keep running on the raw signals, which this does not touch.
//
// It coalesces at the source rather than in each view. While every display is
// asleep it remembers which signals fired (and, for a scan cycle, the union of
// what changed) without delivering them. On wake it delivers each one exactly
// once, at once, and lets every held minute tick run. Every view already
// refreshes on these signals (AGENTS.md, "Every cached value needs an explicit
// trigger"), so nothing per view decides anything, and a view that was missed
// here simply keeps its old, always-current behaviour.
//
// One more state holds, for good: quit (#475, `TerminationGate`). From
// `beginTermination()` nothing is delivered again, asleep or awake, and no
// clock loop waiting in `untilAwake()` resumes unless its task is cancelled.
// The window stays up, drawn as it was; nobody looks at a dashboard
// that is about to go, and its refreshes would only slow the quit.

/// A refresh signal of something drawn on a display, which the gate can hold
/// while every display sleeps.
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
    /// `LimitResetStatusBoard.statuses`, mirrored as `dashboardStatuses`
    /// (#594).
    case limitResets = "limit resets"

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
        case .limitResets: return "limit resets"
        }
    }
}

public extension Notification.Name {
    /// `pacerScanCycleDidComplete` for views (the dashboard window, the menu
    /// bar's label and dropdown): delivered at once while any display is
    /// awake, held while every display sleeps and then delivered once with
    /// the union of what changed. `object` is the original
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

/// The bookkeeping half of `ViewRefreshGate`, as a value: which display state
/// we are in, and what is held. No clocks, no notifications, no main actor.
public struct ViewRefreshCoalescer: Sendable, Equatable {

    /// `unknown` until someone says; it passes everything through, as `awake`
    /// does. Only `asleep` holds.
    public enum Displays: Sendable, Equatable { case unknown, awake, asleep }

    /// What leaving `asleep` delivers.
    public struct Flush: Sendable, Equatable {
        /// Each distinct signal held, once, in the order it was first held.
        public let signals: [ViewRefreshSignal]
        /// Every held scan cycle's summary merged, when `.scanCycle` is held.
        public let scanSummary: ScanCycleSummary?
        /// How long the hold lasted.
        public let heldFor: TimeInterval
    }

    public private(set) var displays: Displays = .unknown
    public private(set) var held: [ViewRefreshSignal] = []
    public private(set) var heldScan: ScanCycleSummary?
    public private(set) var asleepSince: Date?
    /// Quit has begun: nothing is delivered again (#475).
    public private(set) var isTerminating = false

    public init() {}

    public var isHolding: Bool { displays == .asleep || isTerminating }

    /// Quit has begun. Whatever was held is dropped, since nothing will be
    /// delivered again, and every later `offer` is refused.
    public mutating func beginTermination() {
        isTerminating = true
        held = []
        heldScan = nil
    }

    /// Offer one firing of `signal`. True: deliver it now (any display awake,
    /// or nobody knows). False: it is held for the wake, or, once quit has
    /// begun, dropped.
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

    /// Move to `new`. Leaving `asleep` returns what to deliver (possibly
    /// nothing) and clears it; any other move returns nil, and so does every
    /// move once quit has begun.
    public mutating func setDisplays(_ new: Displays, now: Date) -> Flush? {
        let old = displays
        displays = new
        guard !isTerminating else { return nil }
        if new == .asleep {
            if old != .asleep { asleepSince = now }
            return nil
        }
        guard old == .asleep else { return nil }
        let flush = Flush(signals: held, scanSummary: heldScan,
                          heldFor: asleepSince.map { max(0, now.timeIntervalSince($0)) } ?? 0)
        held = []
        heldScan = nil
        asleepSince = nil
        return flush
    }
}

/// Holds the refresh signals of what is drawn on a display (the dashboard
/// window, the menu bar's label and dropdown, widget reload requests) while
/// every display is asleep, and delivers each once on wake. See the comment
/// at the top of this file.
///
/// Fed by `MainThreadStallWatchdog`, which owns display-sleep detection
/// (`screensDidSleep`/`screensDidWake`, plus a seed at launch and a recheck on
/// display reconfiguration). Until it says anything the gate is `unknown` and
/// passes everything straight through, which is what every diagnostic launch
/// mode, test and headless render gets.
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
    private var observers: [NSObjectProtocol] = []

    private let center: NotificationCenter
    private let allDisplaysAsleep: () -> Bool
    private let now: () -> Date
    private let log: (String) -> Void

    /// Rechecks after a sleep report that not every display confirmed yet:
    /// some may report asleep a moment after the notification.
    static let recheckDelays: [Duration] = [.seconds(2), .seconds(10), .seconds(60)]

    /// `allDisplaysAsleep` is asked whenever holding would start or continue;
    /// the app's is `DisplaySleepState.allDisplaysAsleepNow` (every online
    /// display, via CoreGraphics). Tests pass their own, and their own
    /// `center`, so nothing else listening is reached.
    public init(center: NotificationCenter,
                allDisplaysAsleep: @escaping () -> Bool = { DisplaySleepState.allDisplaysAsleepNow() },
                now: @escaping () -> Date = { Date() },
                log: @escaping (String) -> Void = { Log.write("ViewWork", $0) }) {
        self.center = center
        self.allDisplaysAsleep = allDisplaysAsleep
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

    /// True while every display is asleep and dashboard refreshes are held,
    /// and from the moment quit begins.
    public var isHolding: Bool { coalescer.isHolding }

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

    /// Deliver `signal` now through `deliver`, or hold it for the wake.
    ///
    /// While awake (or unknown) `deliver` runs synchronously, before this
    /// returns: no added latency. While holding, the latest `deliver` is kept
    /// and run once on wake with the merged summary (scan cycles) or nil.
    public func offer(_ signal: ViewRefreshSignal, summary: ScanCycleSummary? = nil,
                      deliver: @escaping @MainActor (ScanCycleSummary?) -> Void) {
        MainThreadTrail.mark(signal.trailTag)
        // Quit has begun: never delivered, so nothing to keep.
        guard !coalescer.isTerminating else { return }
        // A display that woke without telling us (a new one, Sidecar, a wake
        // the main thread missed while stuck): look before holding anything.
        if coalescer.isHolding, !allDisplaysAsleep() { setDisplays(.awake) }
        if coalescer.offer(signal, summary: summary) {
            deliver(summary)
        } else {
            deliveries[signal] = deliver
        }
    }

    /// Quit has begun (`TerminationGate`, #475): from now on no dashboard
    /// refresh is delivered, asleep or awake, and the clock loops waiting in
    /// `untilAwake()` stay there. What was held for a wake is dropped, but
    /// for held widget reloads, which are sent now (`deliveredAtQuit`). The
    /// window is left as it is, drawn from what it last showed.
    public func beginTermination() {
        guard !coalescer.isTerminating else { return }
        let wasHolding = coalescer.isHolding
        let atQuit = Self.deliveredAtQuit.compactMap { deliveries[$0] }
        coalescer.beginTermination()
        deliveries.removeAll()
        recheck?.cancel()
        recheck = nil
        log("quit began — dashboard refreshes stop" + (wasHolding ? " (they were held: displays asleep)" : ""))
        for deliver in atQuit { deliver(nil) }
    }

    /// Held signals a quit still delivers. A view refresh dies with the
    /// window, but a widget outlives the app: the reloads held through a
    /// night would otherwise leave every widget on the timeline it had when
    /// the displays slept until WidgetKit next asks on its own.
    static let deliveredAtQuit: [ViewRefreshSignal] = [.widgetReload]

    /// Returns at once while any display is awake; while every display
    /// sleeps, suspends until one wakes. For a dashboard view's clock loop,
    /// after its sleep and before its work: the tick is held, and on wake the
    /// loop runs exactly once, at the real time, rather than catching up.
    /// Cancelling the caller's task resumes it. Once quit has begun it
    /// suspends until then, whatever the displays do.
    public func untilAwake() async {
        guard coalescer.isHolding else { return }
        if !coalescer.isTerminating, !allDisplaysAsleep() { setDisplays(.awake); return }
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
            setDisplays(.awake)
        }
    }

    /// Someone is using Pacer (the status menu is opening): a display is on,
    /// whatever was or was not reported. Anything held is delivered now, so
    /// a wake the main thread missed can never leave what they open stale.
    /// The next sleep report holds again.
    public func someoneIsLooking() {
        guard !coalescer.isTerminating else { return }
        recheck?.cancel()
        recheck = nil
        setDisplays(.awake)
    }

    /// Something about the displays changed (one added or removed, Sidecar
    /// connected, a reconfiguration): decide again from what CoreGraphics says.
    public func displaysMayHaveChanged() {
        if reportedAsleep, allDisplaysAsleep() {
            setDisplays(.asleep)
        } else {
            setDisplays(.awake)
        }
    }

    private func confirmAsleep(attempt: Int) {
        if allDisplaysAsleep() {
            setDisplays(.asleep)
            return
        }
        if attempt == 0 {
            log("screens reported asleep, but a display is still awake — not holding")
        }
        setDisplays(.awake)
        guard attempt < Self.recheckDelays.count else { return }
        let delay = Self.recheckDelays[attempt]
        recheck = Task { @MainActor [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled, let self, self.reportedAsleep else { return }
            self.confirmAsleep(attempt: attempt + 1)
        }
    }

    private func setDisplays(_ new: ViewRefreshCoalescer.Displays) {
        let wasHolding = coalescer.isHolding
        guard let flush = coalescer.setDisplays(new, now: now()) else {
            if new == .asleep, !wasHolding, !coalescer.isTerminating {
                log("displays asleep — holding view refreshes")
            }
            return
        }
        // Delivered before anything else runs on main, so the first frame
        // after wake is drawn from current state.
        MainThreadTrail.mark("wake delivery")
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
        log("displays awake — delivered \(count) held signal(s)"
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
