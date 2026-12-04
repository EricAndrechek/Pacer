import Foundation
import Synchronization

/// "At most N of these per Mac per UTC day", for everything that can reach
/// Sentry. One layer, applied in the Sentry hooks (`beforeSend`,
/// `tracesSampler`, `beforeSendMetric`) and on the two paths that bypass them
/// (the CLI's feedback POST, the app's crash-report forwarder).
///
/// **Why it exists**: the Sentry DSN is public (it ships in the binary) and the
/// free plan has no server-side per-key rate limit (that is Business-only), so
/// any one install, or anyone who copies the DSN out of the app, could burn
/// the month's quota. The caps bound what one honest Mac can send; they do not
/// stop someone replaying the DSN by hand. The numbers and their reasons are
/// in `Limits`.
///
/// **Cost**: a lock and a dictionary lookup per check. State is persisted (so
/// a relaunch loop cannot reset it) in two places (#505). The feedback count,
/// which the CLI shares with the app's sheet, stays in the App Group store
/// (`sharedStore`); every other count, which only the app spends and the
/// busy ones every few seconds, goes in the process's own defaults (`store`),
/// because each write to the App Group store re-ran every `@AppStorage` view
/// and every change observer. Written at once for the
/// rare kinds (errors, hangs, crashes...), at most every `persistInterval`
/// for the high-volume ones (metrics, transactions), and on `flush()`.
///
/// **What is dropped is counted**: `telemetry.capped.<kind>` in
/// `TelemetryCounters`, which the daily check-in drains, so the dashboard sees
/// capping. The check-in itself (its transaction and `checkin.*` metrics) is
/// never capped (`isExemptTransaction`, `isExemptMetric`).
public final class TelemetryBudget: @unchecked Sendable {  // UserDefaults is thread-safe

    public enum Kind: String, Sendable, CaseIterable {
        /// Error events other than crashes and hangs.
        case error
        case hang
        /// Fatal events, including forwarded widget and CLI crash reports.
        case crash
        /// MetricKit diagnostics (hang, CPU, disk-write).
        case diagnostic
        case feedback
        /// Root transactions.
        case transaction
        /// Any one metric name.
        case metric
        /// `main_thread.stall_ms`, which has its own, tighter cap.
        case stall = "stall_ms"
        /// Slow-scan traces (a transaction with an extra, tighter cap).
        case slowScan = "slow_scan"
        /// PostHog events, all names together.
        case analytics
        /// PostHog events of one name (`take(.analyticsEvent, name:)`).
        case analyticsEvent = "analytics_event"
    }

    /// Per Mac, per UTC day. Each number is a worst case that is still a small
    /// share of the free plan (5k errors, 5M spans, metrics in the millions a
    /// month) if every active Mac hit it; a healthy Mac sends a fraction.
    public struct Limits: Sendable, Equatable {
        /// Errors are the scarce quota (~5k a month): 25 a day is generous for
        /// a Mac that is genuinely broken, and 200 Macs at it would be a month.
        public var error: Int
        /// A hang can repeat for as long as the Mac is struggling.
        public var hang: Int
        /// A crash loop sends one per launch; 10 shows the loop without
        /// feeding it.
        public var crash: Int
        public var diagnostic: Int
        /// A person typing, so five is already unusual.
        public var feedback: Int
        /// The check-in (exempt) plus rebuilds, slow scans, engine passes.
        public var transaction: Int
        /// Per metric name, so one noisy name cannot starve the rest.
        public var metric: Int
        /// The noisiest name by far: ~14,000 in a week from one Debug Mac.
        public var stall: Int
        public var slowScan: Int
        /// PostHog events per day, all names. PostHog's free tier is 1M
        /// events a month; 500 a day is ~15k a month per Mac at the very
        /// worst, and a typical day is a few dozen.
        public var analytics: Int
        /// PostHog events of any one name, so one busy surface cannot use
        /// the whole day.
        public var analyticsEvent: Int
        /// The names people repeat most (`hotAnalyticsEvents`).
        public var analyticsHotEvent: Int

        public init(error: Int, hang: Int, crash: Int, diagnostic: Int, feedback: Int,
                    transaction: Int, metric: Int, stall: Int, slowScan: Int,
                    analytics: Int, analyticsEvent: Int, analyticsHotEvent: Int) {
            self.error = error; self.hang = hang; self.crash = crash
            self.diagnostic = diagnostic; self.feedback = feedback
            self.transaction = transaction; self.metric = metric; self.stall = stall
            self.slowScan = slowScan; self.analytics = analytics
            self.analyticsEvent = analyticsEvent; self.analyticsHotEvent = analyticsHotEvent
        }

        public static let release = Limits(
            error: 25, hang: 10, crash: 10, diagnostic: 10, feedback: 5,
            transaction: 150, metric: 300, stall: 100, slowScan: 20,
            analytics: 500, analyticsEvent: 100, analyticsHotEvent: 200)
        /// Debug builds are a developer's own Mac running every experiment:
        /// tighter, so they stay out of the quota.
        public static let debug = Limits(
            error: 10, hang: 3, crash: 5, diagnostic: 10, feedback: 5,
            transaction: 40, metric: 60, stall: 20, slowScan: 20,
            analytics: 100, analyticsEvent: 30, analyticsHotEvent: 50)

        func limit(for kind: Kind) -> Int {
            switch kind {
            case .error: error
            case .hang: hang
            case .crash: crash
            case .diagnostic: diagnostic
            case .feedback: feedback
            case .transaction: transaction
            case .metric: metric
            case .stall: stall
            case .slowScan: slowScan
            case .analytics: analytics
            case .analyticsEvent: analyticsEvent
            }
        }
    }

    /// The daily check-in's transaction op and metric prefix: never capped.
    public static let checkInTransactionOp = "pacer.checkin"
    public static let checkInMetricPrefix = "checkin."
    /// The metric with its own cap.
    public static let stallMetric = "main_thread.stall_ms"

    public static func isExemptTransaction(op: String) -> Bool { op == checkInTransactionOp }

    /// Which daily budget a Sentry event spends in `beforeSend`, from the
    /// event's type, its first exception's mechanism, its level and whether
    /// that exception was handled. nil when `beforeSend` must not spend one.
    ///
    /// Transactions are nil: sentry-cocoa 9 runs `beforeSend` on transactions
    /// too (`SentryClient.m`, the non-V10 branch), and they used to fall
    /// through to `.error`. Every root transaction then spent an error, so a
    /// Mac sent its first 25 transactions of a UTC day (10 on a Debug build)
    /// and dropped the rest, the "never capped" check-in and every handled
    /// error after them included: development accepted exactly 10
    /// transactions a day on 2026-11-04 and 11-05, and ~360 spans a day were
    /// discarded as `before_send`. Transactions are budgeted where they are
    /// sampled (`tracesSampler`, `takeTransaction`). Feedback is budgeted
    /// where it is sent (the Send Feedback window, the CLI).
    public static func kind(eventType: String?, mechanism: String?, fatal: Bool, handled: Bool?) -> Kind? {
        if eventType == "transaction" || eventType == "feedback" { return nil }
        if mechanism == "AppHang" { return .hang }
        if mechanism?.hasPrefix("mx_") == true { return .diagnostic }
        if fatal || handled == false { return .crash }
        return .error
    }

    /// PostHog events that are never capped: one a day each by construction.
    public static let exemptAnalyticsEvents: Set<String> = ["daily_checkin", "widget_inventory"]
    /// PostHog events with the higher per-name cap.
    public static let hotAnalyticsEvents: Set<String> = ["tab_viewed", "menubar_opened"]
    public static func isExemptMetric(_ name: String) -> Bool { name.hasPrefix(checkInMetricPrefix) }

    static let defaultsKey = "pacer.telemetry.budget"

    /// The kinds every process on the Mac shares a count for: the CLI's
    /// `pacer feedback` and the app's sheet spend the same five a day. They
    /// live in `sharedStore`; everything else in `store`.
    static let sharedKinds: Set<Kind> = [.feedback]

    static func isShared(_ key: String) -> Bool {
        sharedKinds.contains { key == $0.rawValue || key.hasPrefix($0.rawValue + ":") }
    }

    private struct State {
        var limits: Limits
        var day = -1
        var counts: [String: Int] = [:]
        var loaded = false
        /// Unsaved changes to the counts kept in `store`, and in `sharedStore`.
        var dirty = false
        var dirtyShared = false
        /// `sharedStore` still holds counts from before #505, when every kind
        /// lived there: the next save writes them to `store` first and then
        /// rewrites `sharedStore` with the shared kinds only.
        var migrating = false
        /// What `sharedStore` held for the shared kinds when this process last
        /// read or wrote it. The difference between that and what it holds now
        /// is what another process (the CLI) spent since (#514).
        var sharedBase: [String: Int] = [:]
        var lastPersist = Date.distantPast
    }

    private let store: UserDefaults
    /// The App Group store, for the shared kinds; nil keeps everything in
    /// `store` (a test's one suite).
    private let sharedStore: UserDefaults?
    /// This process spends the app-only kinds (the app, not the CLI), so on
    /// the first launch after #505 it takes their counts over from the App
    /// Group store. Any other process leaves them there for the app, or
    /// whichever started first would take the app's counts and its caps
    /// would start again from zero that day.
    private let carriesOverAppCounts: Bool
    private let now: @Sendable () -> Date
    private let persistInterval: TimeInterval
    private let state: Mutex<State>
    private let persistQueue = DispatchQueue(label: "pacer.telemetry-budget.persist", qos: .utility)

    /// The app's one budget. Release limits until `useLimits` says otherwise.
    public static let shared = TelemetryBudget(
        store: PacerPreferences.privateStore, sharedStore: PacerPreferences.store,
        carriesOverAppCounts: Bundle.main.bundleIdentifier == appBundleIdentifier, limits: .release)

    /// The app's bundle identifier: only the app carries its counts over.
    static let appBundleIdentifier = "com.ericandrechek.pacer"

    public init(store: UserDefaults, sharedStore: UserDefaults? = nil, carriesOverAppCounts: Bool = true,
                limits: Limits, persistInterval: TimeInterval = 10,
                now: @escaping @Sendable () -> Date = { Date() }) {
        self.store = store
        self.sharedStore = sharedStore
        self.carriesOverAppCounts = carriesOverAppCounts
        self.now = now
        self.persistInterval = persistInterval
        self.state = Mutex(State(limits: limits))
    }

    /// Debug builds call this once at start (`#if DEBUG` lives in the app).
    public func useLimits(_ limits: Limits) { state.withLock { $0.limits = limits } }

    /// True and counted when the kind (or, for `.metric`, the metric name) is
    /// under today's limit. False records `telemetry.capped.<kind>`.
    public func take(_ kind: Kind, name: String? = nil) -> Bool {
        let key = name.map { "\(kind.rawValue):\($0)" } ?? kind.rawValue
        drainSharedWrites(if: Self.isShared(key))
        let (allowed, persist) = state.withLock { s -> (Bool, Bool) in
            roll(&s)
            if Self.isShared(key) { absorbSharedSpend(&s) }
            guard s.counts[key, default: 0] < s.limits.limit(for: kind) else { return (false, false) }
            s.counts[key, default: 0] += 1
            markDirty(&s, key)
            let rare = kind != .metric && kind != .transaction && kind != .stall
            let due = now().timeIntervalSince(s.lastPersist) >= persistInterval
            return (true, rare || due)
        }
        if persist { save(waiting: false) }
        if !allowed {
            TelemetryCounters.add("telemetry.capped.\(kind.rawValue)")
            if let name { TelemetryCounters.add("telemetry.capped.\(kind.rawValue).\(name)") }
        }
        return allowed
    }

    /// Gives back one `take` that sent nothing in the end: a feedback POST the
    /// server did not keep (no answer, or a 400, 413 or 415), so a person who
    /// fixes the report or comes back online is not out one of the day's
    /// five. Never below zero.
    public func refund(_ kind: Kind, name: String? = nil) {
        let key = name.map { "\(kind.rawValue):\($0)" } ?? kind.rawValue
        drainSharedWrites(if: Self.isShared(key))
        let changed = state.withLock { s -> Bool in
            roll(&s)
            if Self.isShared(key) { absorbSharedSpend(&s) }
            guard let count = s.counts[key], count > 0 else { return false }
            s.counts[key] = count - 1
            markDirty(&s, key)
            return true
        }
        if changed { save(waiting: false) }
    }

    /// A PostHog event: under its per-name cap AND the all-names cap, both
    /// counted together or not at all. Exempt names always pass and spend
    /// nothing. A refusal records `telemetry.capped.analytics` and
    /// `telemetry.capped.analytics.<name>`.
    public func takeAnalytics(event name: String) -> Bool {
        if Self.exemptAnalyticsEvents.contains(name) { return true }
        let nameKey = "\(Kind.analyticsEvent.rawValue):\(name)"
        let totalKey = Kind.analytics.rawValue
        let (allowed, persist) = state.withLock { s -> (Bool, Bool) in
            roll(&s)
            let perName = Self.hotAnalyticsEvents.contains(name)
                ? s.limits.analyticsHotEvent : s.limits.analyticsEvent
            guard s.counts[nameKey, default: 0] < perName,
                  s.counts[totalKey, default: 0] < s.limits.analytics else { return (false, false) }
            s.counts[nameKey, default: 0] += 1
            s.counts[totalKey, default: 0] += 1
            s.dirty = true
            return (true, now().timeIntervalSince(s.lastPersist) >= persistInterval)
        }
        if persist { save(waiting: false) }
        if !allowed {
            TelemetryCounters.add("telemetry.capped.analytics")
            TelemetryCounters.add("telemetry.capped.analytics.\(name)")
        }
        return allowed
    }

    /// Metrics: `main_thread.stall_ms` has its own cap, every other name gets
    /// the per-name one; the check-in's are exempt.
    public func takeMetric(_ name: String) -> Bool {
        if Self.isExemptMetric(name) { return true }
        if name == Self.stallMetric { return take(.stall) }
        return take(.metric, name: name)
    }

    /// Root transactions; the check-in is exempt.
    public func takeTransaction(op: String) -> Bool {
        Self.isExemptTransaction(op: op) || take(.transaction)
    }

    /// Today's count for a kind (or metric name), for tests and diagnostics.
    public func used(_ kind: Kind, name: String? = nil) -> Int {
        let key = name.map { "\(kind.rawValue):\($0)" } ?? kind.rawValue
        return state.withLock { s in roll(&s); return s.counts[key, default: 0] }
    }

    /// Writes the counts now. Called on quit and by the throttle.
    /// Writes what is unsaved, and returns once it is on disk: quit, and the
    /// CLI, which exits right after.
    public func flush() { save(waiting: true) }

    /// Returns once every write queued so far is on disk (tests).
    func waitForPendingWrites() { persistQueue.sync {} }

    /// Loads the saved day's counts now, off the main thread, instead of on
    /// whichever thread asks first (the first send can be the main thread's).
    public func preload() { state.withLock { roll(&$0) } }

    /// The counts go to the defaults on a queue of their own. A
    /// `UserDefaults` write is a synchronous XPC round trip to `cfprefsd`,
    /// and a send is often made on the main thread: the stall watchdog's own
    /// metric reached here from main, so recording one stall caused another
    /// (Sentry PACER-1R). The queue keeps writes in order, so a waiting
    /// flush lands after every earlier one.
    private func save(waiting: Bool) {
        let split = sharedStore != nil
        drainSharedWrites(if: split && state.withLock { $0.dirtyShared || $0.migrating })
        let snapshot = state.withLock {
            s -> (day: Int, own: [String: Int]?, shared: [String: Int]?, dropOthers: Bool)? in
            let own = s.dirty || s.migrating || (!split && s.dirtyShared)
            let shared = split && (s.dirtyShared || s.migrating)
            guard own || shared else { return nil }
            let dropOthers = s.migrating
            s.dirty = false
            s.dirtyShared = false
            s.migrating = false
            s.lastPersist = now()
            if split {
                roll(&s)
                absorbSharedSpend(&s)
                s.sharedBase = s.counts.filter { Self.isShared($0.key) }
            }
            let mine = split ? s.counts.filter { !Self.isShared($0.key) } : s.counts
            return (s.day, own ? mine : nil, shared ? s.counts.filter { Self.isShared($0.key) } : nil, dropOthers)
        }
        // UserDefaults is documented thread-safe; the SDK just doesn't mark it Sendable.
        nonisolated(unsafe) let store = self.store
        nonisolated(unsafe) let sharedStore = self.sharedStore
        // One block, own store first: a carry-over from the App Group store
        // writes the counts here before the old copy there is replaced, so a
        // crash between the two leaves both holding today's counts, never
        // neither (which would double the caps on the day of the upgrade).
        let write: @Sendable () -> Void = {
            guard let snapshot else { return }
            if let own = snapshot.own {
                store.set(["day": snapshot.day, "counts": own], forKey: Self.defaultsKey)
            }
            if let shared = snapshot.shared, let sharedStore {
                // Keys this process does not own stay as they are (the app's
                // counts there before #505, until the app carries them over).
                var counts = shared
                if !snapshot.dropOthers,
                   let current = Self.counts(sharedStore.dictionary(forKey: Self.defaultsKey), today: snapshot.day) {
                    for (key, n) in current where !Self.isShared(key) { counts[key] = n }
                }
                sharedStore.set(["day": snapshot.day, "counts": counts], forKey: Self.defaultsKey)
            }
        }
        if waiting { persistQueue.sync(execute: write) } else if snapshot != nil { persistQueue.async(execute: write) }
    }

    /// Waits for this process's own queued writes to the App Group store, so
    /// the read in `absorbSharedSpend` sees them and not an older copy.
    private func drainSharedWrites(if needed: Bool) {
        if needed, sharedStore != nil { persistQueue.sync {} }
    }

    /// The shared kinds' counts are spent by the CLI too, and this process
    /// read them once, at launch. Re-read them from the App Group store and
    /// add what changed there since this process last looked, so a take or a
    /// save counts the CLI's sends rather than overwriting them (#514).
    /// Call after `roll`, under the lock.
    private func absorbSharedSpend(_ s: inout State) {
        guard let sharedStore else { return }
        let stored = (Self.counts(sharedStore.dictionary(forKey: Self.defaultsKey), today: s.day) ?? [:])
            .filter { Self.isShared($0.key) }
        for key in Set(stored.keys).union(s.sharedBase.keys) {
            let diff = stored[key, default: 0] - s.sharedBase[key, default: 0]
            if diff != 0 { s.counts[key] = max(0, s.counts[key, default: 0] + diff) }
        }
        s.sharedBase = stored
    }

    private func markDirty(_ s: inout State, _ key: String) {
        if sharedStore != nil, Self.isShared(key) { s.dirtyShared = true } else { s.dirty = true }
    }

    /// The counts in a saved dictionary, if it is today's.
    private static func counts(_ saved: [String: Any]?, today: Int) -> [String: Int]? {
        guard let saved, let day = saved["day"] as? Int, day == today,
              let counts = saved["counts"] as? [String: Int] else { return nil }
        return counts
    }

    /// UTC day number; loads the persisted counts the first time and starts a
    /// fresh set when the UTC day has changed.
    private func roll(_ s: inout State) {
        let today = Int(now().timeIntervalSince1970 / 86_400)
        if !s.loaded {
            s.loaded = true
            if let sharedStore {
                let own = Self.counts(store.dictionary(forKey: Self.defaultsKey), today: today)
                let shared = Self.counts(sharedStore.dictionary(forKey: Self.defaultsKey), today: today)
                // The app's own counts from its own store; before #505 they
                // were all in the App Group store, so on the first launch
                // after the upgrade they come from there, once.
                let carried = carriesOverAppCounts ? (own ?? shared) : own
                var counts = (carried ?? [:]).filter { !Self.isShared($0.key) }
                for (key, n) in shared ?? [:] where Self.isShared(key) { counts[key] = n }
                s.sharedBase = (shared ?? [:]).filter { Self.isShared($0.key) }
                if carriesOverAppCounts, let shared, shared.keys.contains(where: { !Self.isShared($0) }) {
                    s.migrating = true
                }
                if own != nil || shared != nil {
                    s.day = today
                    s.counts = counts
                }
            } else if let counts = Self.counts(store.dictionary(forKey: Self.defaultsKey), today: today) {
                s.day = today
                s.counts = counts
            }
        }
        if s.day != today {
            let hadShared = s.counts.keys.contains(where: Self.isShared)
            s.day = today
            s.counts = [:]
            s.sharedBase = [:]
            s.dirty = true
            if hadShared { s.dirtyShared = true }
        }
    }
}
