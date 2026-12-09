import Foundation
import Synchronization

/// How long the oldest transcript change Pacer has heard about has waited to
/// be ingested (#608): `pacer_ingest_lag_seconds` on the local API's
/// `/metrics`, and `dataSource.ingestLagSeconds` on `/v1/snapshot`.
///
/// **Why it exists.** The live meter adds the spend of turns stamped after the
/// latest usage reading, and only turns already in the store. When scans fall
/// behind the transcripts (#608: 13 minutes, on a Mac starved of CPU) the
/// meter counts nothing and sits under every new reading, while looking as
/// live as ever. A consumer that acts on the live estimate — the account
/// rotation trusts it only while this is under about a minute — needs to see
/// that from outside.
///
/// **What counts.** A change is heard when FSEvents reports a transcript
/// written (`JSONLWatcher`, stamped in its callback), and waits until the
/// scan cycle that took it from the watcher has committed. With nothing
/// waiting the lag is 0, not the age of the last change: an idle account is
/// caught up. A cycle that takes nothing (the backstop's walk) adds nothing.
/// A cycle that fails after taking its changes leaves them counted until a
/// later cycle commits.
///
/// One value for the process: one scan reads every account's transcripts.
/// The app's watcher reports into `shared`; a test gives its watcher its own.
/// Nil while no watcher is running in the process — the `pacer` command line,
/// the widget, a scan loop not started — where there is nothing to measure.
public final class IngestBacklog: Sendable {
    /// The app's scan loop reports here (`AppBackgroundService`), and the
    /// local API reads it when it answers.
    public static let shared = IngestBacklog()

    private struct State {
        /// The oldest change heard and not yet taken by a cycle.
        var heardSince: Date?
        /// The oldest change a cycle has taken and not yet committed.
        var takenSince: Date?
        /// Watchers running in the process.
        var watchers = 0
    }

    private let state = Mutex(State())

    public init() {}

    /// A transcript change heard at `date`. Called with the watcher's path
    /// buffer locked, so a cycle's `taken()` cannot fall between the path
    /// going in and its time.
    func heard(at date: Date) {
        state.withLock { s in s.heardSince = min(s.heardSince ?? date, date) }
    }

    /// A cycle took every change heard so far (`JSONLWatcher.consumeChangedPaths`).
    func taken() {
        state.withLock { s in
            guard let heard = s.heardSince else { return }
            s.takenSince = min(s.takenSince ?? heard, heard)
            s.heardSince = nil
        }
    }

    /// The cycle that took them has committed.
    func committed() {
        state.withLock { $0.takenSince = nil }
    }

    func watcherStarted() {
        state.withLock { $0.watchers += 1 }
    }

    /// The last watcher to stop forgets what was waiting: no cycle is coming
    /// to commit it, and a scan loop started again walks every file anyway.
    func watcherStopped() {
        state.withLock { s in
            s.watchers = max(0, s.watchers - 1)
            if s.watchers == 0 {
                s.heardSince = nil
                s.takenSince = nil
            }
        }
    }

    /// Whole seconds the oldest change still waiting has waited at `now`; 0
    /// when nothing is waiting; nil when no watcher is running.
    public func lagSeconds(at now: Date) -> Int? {
        state.withLock { s in
            guard s.watchers > 0 else { return nil }
            let oldest = [s.heardSince, s.takenSince].compactMap { $0 }.min()
            guard let oldest else { return 0 }
            return max(0, Int(now.timeIntervalSince(oldest)))
        }
    }
}
