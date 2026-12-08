import Foundation
import Observation
import PacerCore

/// Keeps the HTTP API's `PacerAPISnapshotCache` current, so no request ever
/// waits on the store (#191).
///
/// Builds run one at a time on their own serial queue — never the server's
/// listener queue, never a request worker, never the main actor — and each
/// build makes its own `ModelContext` there, so nothing non-`Sendable` crosses
/// a thread. What comes back is a value, swapped into the cache whole.
///
/// **What asks for a rebuild**, and why each one:
/// - `start`, so the first answer is not a 503 for longer than one build;
/// - `.pacerScanCycleDidComplete` — new turns, and also every rate-limit
///   write: `OAuthPoller` posts it (with `rateLimitsChanged`) after each save
///   that inserted rows, at the same moment it bumps `RateLimitWriteSignal`,
///   and the archive fold posts it too;
/// - `.pacerEngineDidRecompute` — fresh projections. This one also re-sends
///   the SSE snapshot, which is when the stream has always pushed;
/// - an active-login change — the unscoped payload's limits are whichever
///   login is active. `OAuthPoller` posts `PacerAccountChange.didActivate`
///   from its own executor the moment it flips the store (#254); the
///   `UsageScope.activeAccountId` watch stays as a backstop for any write
///   that does not come through the poller. Both go through one detector, so
///   a change is announced once, by whichever arrives first — the poller,
///   unless the main actor is idle. A real change (not a re-assertion of the
///   same id) pushes an SSE `account` event at once and makes the rebuild
///   *urgent*: it skips the spacing between builds (a build waiting out its
///   rest is cancelled and one starts now) and is broadcast, so a stream
///   client hears "the login moved" and then gets the new login's snapshot
///   (#192);
/// - a 15 s timer, for what changes with no event at all: a session ageing
///   out of "active", the day rolling over, an engine export going stale.
///
/// **Coalesced.** At most one build running and at most one scheduled; any
/// number of triggers during either become exactly one more build. A burst
/// of notifications arriving together (a poll lands, then the scan cycle it
/// caused) is one rebuild, not three, and a store stall produces one stuck
/// build rather than a pile of them. `PacerSnapshotBuildPlan` is the policy.
///
/// **A failed build keeps the previous snapshot.** Stale is the whole point:
/// it beats a 503, and its age is on every answer.
final class PacerAPISnapshotRefresher: @unchecked Sendable {

    /// Backstop cadence for state that changes without an event.
    static let interval: TimeInterval = 15
    // Spacing between builds is `PacerSnapshotSpacing`: at least 2 s after the
    // last build *ended*, 3x that build's duration when it was slow, and never
    // more than 60 s. Builds are timed on its awake clock, which stops while
    // the Mac sleeps, so a build the Mac slept through does not read as slow.
    /// A timer tick this soon after a build started skips: that build already
    /// did the tick's job.
    static let timerSkipWindow: TimeInterval = 5
    /// Builds slower than this are logged — the symptom #191 left no trace of.
    static let slowBuild: TimeInterval = 2

    let cache: PacerAPISnapshotCache

    /// `.workItem` so the SwiftData objects a build autoreleases are drained
    /// after every build rather than whenever the thread exits.
    private let buildQueue = DispatchQueue(label: "com.ericandrechek.pacer.http.snapshot",
                                           qos: .utility,
                                           autoreleaseFrequency: .workItem)

    private let lock = NSLock()
    // Everything below is guarded by `lock`.
    private var running = false
    /// Bumped by every start and stop, so a build that straddles one cannot
    /// land a snapshot read before it.
    private var generation: UInt64 = 0
    /// Running, scheduled, requested, urgent, and the spacing between builds.
    private var plan = PacerSnapshotBuildPlan()
    /// The timer of `plan.scheduled`, so an urgent request can cancel it.
    private var scheduledBuild: DispatchWorkItem?
    private var pendingBroadcast = false
    private var onAccountChange: (@Sendable (PacerAccountChange) -> Void)?
    private var onClientsChange: (@Sendable (PacerClientsChange) -> Void)?
    /// Shared by the poller's announcement and the `UsageScope` watch.
    private var accountDetector = PacerAccountChange.Detector(last: nil)
    private var lastStartedAt: Date?
    private var announcedFirstBuild = false
    private var onBroadcast: (@Sendable (PacerAPISnapshot) -> Void)?
    private var observers: [NSObjectProtocol] = []
    private var timer: DispatchSourceTimer?
    private var accountWatch: Task<Void, Never>?

    init(cache: PacerAPISnapshotCache) {
        self.cache = cache
    }

    // MARK: - Lifecycle

    /// Start refreshing; `onBroadcast` receives each snapshot the SSE stream
    /// should push, on the build queue, and `onAccountChange` each change of
    /// active login, on whichever thread announced it (usually the poller's),
    /// before the rebuild it causes.
    /// Restarting replaces the previous run.
    ///
    /// `onClientsChange` receives each change of the active (account, client)
    /// set (#245), on the main queue where `AccountClientsMonitor` posts it.
    func start(onBroadcast: @escaping @Sendable (PacerAPISnapshot) -> Void,
               onAccountChange: @escaping @Sendable (PacerAccountChange) -> Void,
               onClientsChange: @escaping @Sendable (PacerClientsChange) -> Void = { _ in }) {
        stop()

        let center = NotificationCenter.default
        // `queue: nil`: the handler only flips flags under a lock, so it runs
        // on the poster's thread rather than hopping anywhere.
        let newObservers = [
            center.addObserver(forName: .pacerScanCycleDidComplete, object: nil, queue: nil) {
                [weak self] _ in
                // Under memory pressure a scan cycle does not rebuild: the
                // 15 s timer is the only thing that does.
                guard PacerSnapshotSpacing.scanRequestMayBuild(pressure: MemoryPressure.shared.level)
                else { return }
                self?.trigger()
            },
            center.addObserver(forName: .pacerEngineDidRecompute, object: nil, queue: nil) {
                [weak self] _ in self?.trigger(broadcast: true)
            },
            center.addObserver(forName: PacerAccountChange.didActivate, object: nil, queue: nil) {
                [weak self] note in
                guard let change = PacerAccountChange(note) else { return }
                self?.observeActiveLogin(change.activeAccountId, since: change.since)
            },
            // `/v1/accounts` carries each account's clients, so a change is
            // a rebuild as well as an event.
            center.addObserver(forName: AccountClientsStore.didChange, object: nil, queue: nil) {
                [weak self] _ in
                guard let self else { return }
                let change = PacerClientsChange(AccountClientsStore.current, now: Date())
                let callback = self.lock.withLock { self.running ? self.onClientsChange : nil }
                callback?(change)
                self.trigger()
            },
        ]

        // Strict (#598): this tick, and the waits between builds below, have
        // to come on time while macOS has App-Napped Pacer behind a locked
        // screen, which throttles ordinary timers; agents read this snapshot
        // then. They were an ordinary dispatch timer and `asyncAfter`. The
        // leeway is unchanged.
        let newTimer = DispatchSource.makeTimerSource(flags: .strict, queue: buildQueue)
        newTimer.schedule(deadline: .now() + Self.interval, repeating: Self.interval,
                          leeway: .seconds(1))
        newTimer.setEventHandler { [weak self] in self?.timerFired() }

        let watch = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                await UsageScope.nextActiveAccountChange()
                guard !Task.isCancelled, let self else { return }
                let scope = UsageScope.shared
                self.observeActiveLogin(scope.activeAccountId,
                                        since: scope.activeAccountSince ?? Date())
            }
        }

        lock.withLock {
            running = true
            generation &+= 1
            announcedFirstBuild = false
            // The first build is pushed to the stream as well: a client that
            // connected before any snapshot existed got headers and nothing
            // else, and would otherwise wait for the next engine refit.
            pendingBroadcast = true
            self.onBroadcast = onBroadcast
            self.onAccountChange = onAccountChange
            self.onClientsChange = onClientsChange
            // The mirror, not `UsageScope.shared`: this is not the main actor,
            // and the two agree at rest.
            accountDetector = PacerAccountChange.Detector(last: UsageScope.storedActiveAccountId)
            observers = newObservers
            timer = newTimer
            accountWatch = watch
        }
        newTimer.resume()
        trigger()
    }

    /// Stop refreshing and drop the snapshot: the API is off, and one kept
    /// until it is switched back on could be hours old.
    func stop() {
        let (oldObservers, oldTimer, oldWatch) = lock.withLock {
            running = false
            generation &+= 1
            // Drops the requests and the scheduled build, and starts the
            // spacing over; a running build still finishes.
            if plan.reset() != nil { scheduledBuild?.cancel() }
            scheduledBuild = nil
            pendingBroadcast = false
            onBroadcast = nil
            onAccountChange = nil
            onClientsChange = nil
            // Under the lock, so a build finishing now sees the new generation
            // and cannot put its snapshot back after this.
            cache.clear()
            let old = (observers, timer, accountWatch)
            observers = []
            timer = nil
            accountWatch = nil
            return old
        }
        for observer in oldObservers { NotificationCenter.default.removeObserver(observer) }
        oldTimer?.cancel()
        // A build already running finishes against it and leaves answers
        // behind; the next start's first build simply reads afresh.
        PacerAPISnapshot.releaseKeptState()
        // The watch is parked on an observation that only resumes on the next
        // change; it exits then, without triggering, because it was cancelled.
        oldWatch?.cancel()
    }

    // MARK: - Triggers

    /// Ask for a rebuild. Cheap and callable from any thread: it never builds
    /// on the caller's thread and never waits on one in progress.
    ///
    /// `urgent` skips the spacing between builds — for an account change,
    /// where the snapshot every subscriber holds just became the wrong
    /// login's. A build waiting out its rest is cancelled and one starts now.
    /// It still never runs two builds at once: one running is followed
    /// immediately by the urgent one rather than after the gap.
    func trigger(broadcast: Bool = false, urgent: Bool = false) {
        let next: (item: DispatchWorkItem, delay: TimeInterval)? = lock.withLock {
            guard running else { return nil }
            if broadcast { pendingBroadcast = true }
            return perform(plan.request(urgent: urgent, now: PacerSnapshotSpacing.awakeNow()))
        }
        if let next { StrictTimer.after(next.delay, on: buildQueue, execute: next.item) }
    }

    /// An active-login value, from the poller or the `UsageScope` watch.
    /// A change tells stream subscribers now, then builds and pushes the new
    /// login's snapshot as soon as the build queue allows. The event is
    /// handed over here, not after the build, so a slow store delays the
    /// snapshot but never the news that it changed. Anything else (the same
    /// id re-asserted, or the second of the two sources to report a change)
    /// is an ordinary rebuild request.
    private func observeActiveLogin(_ id: String?, since: Date) {
        typealias Decision = (change: PacerAccountChange?,
                              handler: (@Sendable (PacerAccountChange) -> Void)?)
        let decision: Decision? = lock.withLock {
            guard running else { return nil }
            return (accountDetector.observe(id, since: since), onAccountChange)
        }
        guard let decision else { return }
        guard let change = decision.change else {
            trigger()
            return
        }
        decision.handler?(change)
        trigger(broadcast: true, urgent: true)
    }

    private func timerFired() {
        let recent = lock.withLock {
            lastStartedAt.map { Date().timeIntervalSince($0) < Self.timerSkipWindow } ?? false
        }
        if !recent { trigger() }
    }

    /// Carry out a plan step: cancel the build it replaces and make the timer
    /// item for the one it schedules, which the caller hands to the build
    /// queue once it has let go of `lock`. Must hold `lock`.
    private func perform(_ step: PacerSnapshotBuildPlan.Step) -> (item: DispatchWorkItem, delay: TimeInterval)? {
        guard case let .schedule(token, delay, replacing) = step else { return nil }
        // A cancel that comes too late (the item already started) is harmless:
        // `plan.begin` turns away a token it no longer holds.
        if replacing != nil { scheduledBuild?.cancel() }
        let item = DispatchWorkItem { [weak self] in self?.runBuild(token: token) }
        scheduledBuild = item
        return (item, delay)
    }

    // MARK: - Build (on `buildQueue`)

    private func runBuild(token: UInt64) {
        let job: (generation: UInt64, broadcast: Bool, urgent: Bool)? = lock.withLock {
            // Only the plan's scheduled build runs. A stop dropped it, or an
            // urgent request replaced it, if the token is not the plan's.
            let urgent = running ? plan.begin(token: token) : nil
            if plan.scheduled == nil { scheduledBuild = nil }
            guard let urgent else { return nil }
            let broadcast = pendingBroadcast
            pendingBroadcast = false
            lastStartedAt = Date()
            return (generation, broadcast, urgent)
        }
        guard let job else { return }
        // For the build and the push of what it built, and no longer (#598):
        // napped, a build on a loaded Mac took 193 s, while agents waited on
        // its answer.
        let hold = DataPathActivity.shared.begin(.snapshot)
        defer { DataPathActivity.shared.end(hold) }

        // Timed on the awake clock: a build the Mac slept through took
        // seconds of work, not the night, and must not earn a night's rest.
        let startedAt = PacerSnapshotSpacing.awakeNow()
        let result = Result { try PacerAPISnapshot.build(now: Date()) }
        let endedAt = PacerSnapshotSpacing.awakeNow()
        let elapsed = endedAt - startedAt
        // Every build reads the window's turns and every account's rollups
        // into a throwaway context; rate-limited, so a quiet machine isn't
        // walking its heap every 15 s (#337).
        MemoryHygiene.relieve(minimumInterval: MemoryHygiene.recurringReliefInterval)

        typealias Outcome = (wanted: Bool, first: Bool,
                             broadcast: PacerAPISnapshot?,
                             handler: (@Sendable (PacerAPISnapshot) -> Void)?,
                             next: (item: DispatchWorkItem, delay: TimeInterval)?)
        let outcome: Outcome = lock.withLock {
            // A stop or restart while this was building: its rows may predate
            // whatever the user changed, so it is dropped rather than served.
            let wanted = running && generation == job.generation
            var first = false
            if wanted, case .success(let snapshot) = result {
                // Swapped in under the lock that `stop` clears under, so the
                // two cannot interleave. Readers only ever take the cache's
                // own lock, never this one.
                cache.store(snapshot)
                first = !announcedFirstBuild
                announcedFirstBuild = true
            }
            // On a failure the previous snapshot is still the best answer, and
            // a recompute is still worth telling subscribers about. With no
            // snapshot at all the push waits for the next build that lands.
            var broadcast: PacerAPISnapshot?
            if wanted && job.broadcast {
                broadcast = cache.current
                if broadcast == nil { pendingBroadcast = true }
            }
            // Anything requested while this ran is one build after it: at once
            // if it was urgent, otherwise after this build's rest.
            let next = perform(plan.finish(startedAt: startedAt, endedAt: endedAt,
                                           now: PacerSnapshotSpacing.awakeNow(), proceed: running))
            return (wanted, first, broadcast, onBroadcast, next)
        }

        if outcome.wanted {
            let ms = Int(elapsed * 1000)
            switch result {
            case .success:
                // Every build lands in a bucket (a counter add, no I/O); only
                // a slow one is also sent on its own, as a distribution
                // point. Builds run on every scan that changes the numbers,
                // so one metric per build would be most of the quota.
                TelemetryCounters.add("api.snapshot_ms.\(TelemetryBands.durationBucket(ms: ms))")
                if elapsed >= Self.slowBuild {
                    Telemetry.distribution("api.snapshot_ms", Double(ms), unit: .millisecond)
                }
                if outcome.first {
                    Log.write("HTTPServer", "snapshot ready in \(ms) ms")
                } else if job.urgent {
                    Log.write("HTTPServer", "snapshot for the new login built in \(ms) ms"
                              + (outcome.broadcast != nil ? ", pushed" : ""))
                } else if elapsed >= Self.slowBuild {
                    Log.write("HTTPServer", "snapshot build took \(ms) ms")
                }
            case .failure(let error):
                Log.write("HTTPServer", "snapshot build failed after \(ms) ms, keeping the previous one: \(error)")
            }
        }
        if let snapshot = outcome.broadcast, let handler = outcome.handler {
            handler(snapshot)
        }
        if let next = outcome.next {
            StrictTimer.after(next.delay, on: buildQueue, execute: next.item)
        }
    }
}
