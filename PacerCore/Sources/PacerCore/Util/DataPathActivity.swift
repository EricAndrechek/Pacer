import Darwin
import Foundation
import Synchronization

/// Keeps macOS from App-Napping Pacer for exactly as long as it is recording or
/// answering: a scan cycle, a usage poll, a local API request, a snapshot
/// build, a forecast refit. One system activity however many of those overlap,
/// ended when the last one ends (#598).
///
/// **Why.** About a minute after the screen locks or the screen saver starts,
/// macOS naps Pacer: every thread at priority 4. On a loaded Mac the process
/// then gets almost no CPU. That is when agents are working unattended and
/// asking Pacer whether they may go on, and it had stopped scanning and polling
/// for minutes (no scan or poll for 9 minutes on 2026-12-08; a snapshot build
/// that took 193 s on 2026-12-05). The views can wait for someone to look;
/// the data cannot.
///
/// **The option.** `.userInitiatedAllowingIdleSystemSleep`. Apple's energy
/// guide ("Prioritize Work at the App Level") says a user-initiated activity
/// "prevents the system from deferring the operations or putting your app in
/// App Nap", and of the other category, `.background`, that "the system
/// efficiently puts your app in App Nap". So it is the weakest documented
/// option that lifts the nap. The `AllowingIdleSystemSleep` form takes no sleep
/// assertion: the Mac and its displays still sleep on their own schedule.
///
/// **Never always on.** `ProcessInfo`'s documentation warns that activities
/// held "for an extended period of time can have significant negative impacts
/// to the performance of your user's computer". A hold lasts one piece of
/// work, there is a hard cap on any single hold (`cap`: a stuck piece of work
/// is dropped, with a log line, and cannot keep the activity), and what it
/// adds up to is logged every hour in the `[Memory]` line and sent as a band
/// (`energy.data_path_held.<band>`). Expected: seconds per hour.
///
/// **Never for anything drawn.** Views, widget reloads and the menu bar stay
/// gated by `ViewRefreshGate` as they were. A test reads the sources and fails
/// if a file outside the data path names this type.
///
/// **Off unless the app turns it on.** `shared` does nothing in a test, the
/// widget or the CLI until `enableForApp` runs, and
/// `defaults write com.ericandrechek.pacer dataPathActivity.disabled -bool YES`
/// keeps it off from the next launch.
public final class DataPathActivity: Sendable {

    /// What is being done. The raw value is what the log says.
    public enum Work: String, Sendable, CaseIterable {
        case scan
        case poll
        case apiRequest = "api request"
        case snapshot = "api snapshot"
        case engine = "forecast refit"
    }

    /// One piece of work's claim, from `begin` to `end`.
    public struct Hold: Sendable, Equatable {
        fileprivate let id: UInt64
        public let work: Work
    }

    /// The system activity's token: `ProcessInfo`'s is an `NSObjectProtocol`,
    /// which is not `Sendable`; it is only ever handed back to `endActivity`.
    public final class Token: @unchecked Sendable {
        let object: (any NSObjectProtocol)?
        public init(_ object: (any NSObjectProtocol)? = nil) { self.object = object }
    }

    /// What the holder asks of the machine, so a test can stand in for it.
    public struct System: Sendable {
        public var begin: @Sendable (_ reason: String) -> Token
        public var end: @Sendable (Token) -> Void
        /// Seconds on a clock that does not run while the Mac sleeps.
        public var uptime: @Sendable () -> TimeInterval
        public var isMainThread: @Sendable () -> Bool
        /// Run `work` once, `delay` seconds from now.
        public var schedule: @Sendable (_ delay: TimeInterval, _ work: @escaping @Sendable () -> Void) -> Void
        /// Whether the process is napped right now, if that can be read.
        public var isNapped: @Sendable () -> Bool?
        public var log: @Sendable (String) -> Void
        public var count: @Sendable (String) -> Void

        public init(begin: @escaping @Sendable (String) -> Token,
                    end: @escaping @Sendable (Token) -> Void,
                    uptime: @escaping @Sendable () -> TimeInterval,
                    isMainThread: @escaping @Sendable () -> Bool,
                    schedule: @escaping @Sendable (TimeInterval, @escaping @Sendable () -> Void) -> Void,
                    isNapped: @escaping @Sendable () -> Bool?,
                    log: @escaping @Sendable (String) -> Void,
                    count: @escaping @Sendable (String) -> Void) {
            self.begin = begin; self.end = end; self.uptime = uptime; self.isMainThread = isMainThread
            self.schedule = schedule; self.isNapped = isNapped; self.log = log; self.count = count
        }

        /// The real one.
        public static let processInfo = System(
            begin: { reason in
                Token(ProcessInfo.processInfo.beginActivity(options: .userInitiatedAllowingIdleSystemSleep,
                                                            reason: reason))
            },
            end: { token in
                if let object = token.object { ProcessInfo.processInfo.endActivity(object) }
            },
            uptime: { ProcessInfo.processInfo.systemUptime },
            isMainThread: { pthread_main_np() != 0 },
            schedule: { delay, work in
                DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + delay, execute: work)
            },
            isNapped: { SchedulingSnapshot.readNapped() },
            log: { Log.write("DataPath", $0) },
            count: { TelemetryCounters.add($0) })
    }

    /// `defaults write com.ericandrechek.pacer dataPathActivity.disabled -bool YES`
    /// turns it off from the next launch; `delete` turns it back on.
    public static let disabledKey = "dataPathActivity.disabled"

    /// How long one piece of work may hold the activity. Past it the hold is
    /// dropped and logged: the work goes on, napped if nothing else holds.
    /// Long enough for a slow refit or a first-launch rebuild on a loaded Mac,
    /// short enough that a piece of work that never ends costs five minutes.
    public static let defaultCap: TimeInterval = 300

    /// A hold this long that ends with the process still napped means the
    /// activity did not lift the nap: worth a line.
    static let nappedCheckAfter: TimeInterval = 2
    /// At most one such line a minute.
    static let nappedLogInterval: TimeInterval = 60

    /// The process's holder. Inert until `enableForApp`.
    public static let shared = DataPathActivity()

    private struct State {
        var enabled: Bool
        /// Whether `enableForApp` or a test ever turned it on or off by name:
        /// an untouched holder has nothing to say in the hourly line.
        var configured: Bool
        var nextID: UInt64 = 1
        var holds: [UInt64: (work: Work, since: TimeInterval)] = [:]
        var capArmed = false
        var begins: [Work: Int] = [:]
        // Since the last hourly drain.
        var heldSince: TimeInterval?
        var heldSeconds: TimeInterval = 0
        var activities = 0
        var holdsTaken = 0
        var expired = 0
        var lastNappedLogAt: TimeInterval?
    }

    private let system: System
    private let cap: TimeInterval
    private let state: Mutex<State>
    /// The system activity, and the lock every `beginActivity`/`endActivity`
    /// is made under, so the two can never cross. Never taken on the main
    /// thread: see `reconcile`.
    private let token = Mutex<Token?>(nil)
    private let queue = DispatchQueue(label: "com.ericandrechek.pacer.data-path-activity", qos: .userInitiated)

    public init(system: System = .processInfo, cap: TimeInterval = DataPathActivity.defaultCap,
                enabled: Bool = false) {
        self.system = system
        self.cap = cap
        self.state = Mutex(State(enabled: enabled, configured: enabled))
    }

    /// Turn the process's holder on, unless the defaults switch says not to.
    /// The app calls this once at a normal launch, before the scan starts.
    public static func enableForApp(defaults: UserDefaults = .standard) {
        let off = defaults.bool(forKey: disabledKey)
        shared.setEnabled(!off)
        if off { Log.write("DataPath", "activity off (\(disabledKey))") }
    }

    /// Off: holds are still counted, and nothing is asked of the system.
    public func setEnabled(_ enabled: Bool) {
        state.withLock { $0.enabled = enabled; $0.configured = true }
        reconcile()
    }

    // MARK: - Holds

    /// Claim the activity for one piece of work. Cheap: a lock and a
    /// dictionary write, and a system call only when this is the first claim.
    /// Callable from any thread or actor; pair it with `end` in a `defer`.
    public func begin(_ work: Work) -> Hold {
        let now = system.uptime()
        let (hold, arm) = state.withLock { s -> (Hold, Bool) in
            let id = s.nextID
            s.nextID &+= 1
            s.holds[id] = (work, now)
            s.begins[work, default: 0] += 1
            s.holdsTaken += 1
            let arm = s.enabled && !s.capArmed
            if arm { s.capArmed = true }
            return (Hold(id: id, work: work), arm)
        }
        if arm { system.schedule(cap) { [weak self] in self?.sweep() } }
        reconcile()
        return hold
    }

    /// The work is over. A hold the cap already dropped ends as a no-op.
    public func end(_ hold: Hold) {
        let removed = state.withLock { $0.holds.removeValue(forKey: hold.id) != nil }
        if removed { reconcile() }
    }

    /// `body`, under a hold.
    public func hold<T>(_ work: Work, _ body: () throws -> T) rethrows -> T {
        let hold = begin(work)
        defer { end(hold) }
        return try body()
    }

    // MARK: - The system activity

    /// Bring the system activity in line with the claims: begun while there is
    /// one, ended when there is none. Reads the claims afresh each time, so
    /// however begins and ends interleave across threads, the last one to run
    /// leaves it right.
    ///
    /// On the main thread it is handed to a queue instead: `beginActivity`
    /// talks to the system's process manager, and the main thread waiting on
    /// a busy daemon is how several of Pacer's hangs were made.
    private func reconcile() {
        if system.isMainThread() {
            queue.async { [self] in reconcileNow() }
        } else {
            reconcileNow()
        }
    }

    private func reconcileNow() {
        token.withLock { held in
            let now = system.uptime()
            let want = state.withLock { $0.enabled && !$0.holds.isEmpty }
            if want, held == nil {
                held = system.begin("Recording Claude usage")
                state.withLock { $0.heldSince = now; $0.activities += 1 }
            } else if !want, let current = held {
                let since = state.withLock { $0.heldSince }
                // Still holding here: if it was held long enough to have taken
                // effect and the process is napped all the same, the activity
                // is not doing its job, and nothing else would say so.
                if let since, now - since >= Self.nappedCheckAfter, system.isNapped() == true {
                    reportStillNapped(heldFor: now - since, now: now)
                }
                system.end(current)
                held = nil
                state.withLock {
                    if let since = $0.heldSince { $0.heldSeconds += max(0, now - since) }
                    $0.heldSince = nil
                }
            }
        }
    }

    private func reportStillNapped(heldFor seconds: TimeInterval, now: TimeInterval) {
        system.count("data_path.held_but_napped")
        let log = state.withLock { s -> Bool in
            if let last = s.lastNappedLogAt, now - last < Self.nappedLogInterval { return false }
            s.lastNappedLogAt = now
            return true
        }
        if log {
            system.log(String(format: "held %.1f s and still napped: the activity did not lift App Nap", seconds))
        }
    }

    // MARK: - The cap

    /// Drop every hold older than the cap. Runs `cap` after the first claim
    /// and then when the oldest remaining one comes due; idle, it is not
    /// scheduled at all.
    func sweep() {
        let now = system.uptime()
        let cap = self.cap
        let (dropped, next) = state.withLock { s -> ([(Work, TimeInterval)], TimeInterval?) in
            var dropped: [(Work, TimeInterval)] = []
            for (id, hold) in s.holds where now - hold.since >= cap {
                dropped.append((hold.work, now - hold.since))
                s.holds[id] = nil
            }
            s.expired += dropped.count
            guard let oldest = s.holds.values.map(\.since).min() else {
                s.capArmed = false
                return (dropped, nil)
            }
            return (dropped, max(1, oldest + cap - now))
        }
        for (work, age) in dropped.sorted(by: { $0.1 > $1.1 }) {
            system.count("data_path.hold_expired.\(work.rawValue.replacingOccurrences(of: " ", with: "_"))")
            system.log("\(work.rawValue) still running after \(Int(age)) s: no longer holding the activity for it")
        }
        if let next { system.schedule(next) { [weak self] in self?.sweep() } }
        if !dropped.isEmpty { reconcile() }
    }

    // MARK: - What it cost

    /// One hour's use, for the `[Memory]` line and the band that is sent.
    public struct HourTally: Sendable, Equatable {
        public let enabled: Bool
        /// Seconds the system activity was held.
        public let seconds: TimeInterval
        /// Times it was begun: each one a nap lifted, if the process was napped.
        public let activities: Int
        /// Pieces of work that claimed it.
        public let holds: Int
        /// Holds the cap dropped.
        public let expired: Int

        public init(enabled: Bool, seconds: TimeInterval, activities: Int, holds: Int, expired: Int) {
            self.enabled = enabled; self.seconds = seconds; self.activities = activities
            self.holds = holds; self.expired = expired
        }

        /// `lt10s`, `10_60s`, `1_5m`, `5_15m`, `gt15m`: seconds held in the hour.
        public var band: String {
            switch seconds {
            case ..<10: return "lt10s"
            case ..<60: return "10_60s"
            case ..<300: return "1_5m"
            case ..<900: return "5_15m"
            default: return "gt15m"
            }
        }

        /// ` · data path held 14 s in 212 activities (431 holds)`, or
        /// ` · data path activity off`.
        public var logFragment: String {
            guard enabled else { return " · data path activity off" }
            var text = String(format: " · data path held %.0f s in %d activit%@ (%d hold%@)", seconds,
                              activities, activities == 1 ? "y" : "ies", holds, holds == 1 ? "" : "s")
            if expired > 0 { text += ", \(expired) dropped at the cap" }
            return text
        }
    }

    /// What was held since the last call, counted up to now for an activity
    /// still held. Nil for a holder nothing ever turned on or off (a test, the
    /// widget, the CLI): it has nothing to report.
    public func drainHour() -> HourTally? {
        let now = system.uptime()
        return state.withLock { s -> HourTally? in
            guard s.configured else { return nil }
            var seconds = s.heldSeconds
            if let since = s.heldSince {
                seconds += max(0, now - since)
                s.heldSince = now
            }
            let tally = HourTally(enabled: s.enabled, seconds: seconds, activities: s.activities,
                                  holds: s.holdsTaken, expired: s.expired)
            s.heldSeconds = 0; s.activities = 0; s.holdsTaken = 0; s.expired = 0
            return tally
        }
    }

    /// Drain the hour into the log fragment and the banded counter. Called by
    /// the hourly `[Memory]` report.
    static func hourlyFragment() -> String {
        guard let tally = shared.drainHour() else { return "" }
        if tally.enabled { TelemetryCounters.add("energy.data_path_held.\(tally.band)") }
        return tally.logFragment
    }

    // MARK: - For the hang lines and tests

    /// Whether any work holds it now, or nil when the holder is off.
    public var isHeld: Bool? {
        state.withLock { $0.enabled ? !$0.holds.isEmpty : nil }
    }

    /// `held`, `idle` or `off`, for a stall line.
    public var word: String {
        switch isHeld {
        case true?: return "held"
        case false?: return "idle"
        case nil: return "off"
        }
    }

    /// Claims outstanding.
    public var outstanding: Int { state.withLock { $0.holds.count } }

    /// Claims ever made for `work`.
    public func begins(of work: Work) -> Int { state.withLock { $0.begins[work, default: 0] } }

    /// Wait for a reconcile handed to the queue from the main thread.
    func flushForTesting() { queue.sync {} }
}
