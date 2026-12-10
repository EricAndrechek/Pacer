import Foundation

// Which scan cycles run at which priority (#608, and #326 before it).
//
// Two priorities, on purpose. The cycles that rebuild history — a launch's
// first, a version bump's re-read or re-price, a backfill — are minutes of CPU
// on a large store and run at `loopPriority` (utility), so they never compete
// with the user (#326). An incremental cycle reads the few lines appended
// since the last one: tens of milliseconds. At utility it starved behind every
// default-QoS job on a loaded Mac (18 s to 514 s a cycle at a load of 40–500),
// the store fell 13 minutes behind the transcripts, and the live meter, which
// only counts turns in the store, stopped moving. Those cycles run at
// `incrementalPriority`. One priority for both breaks one of the two.

extension ScanCoordinator {

    /// The priority ordinary incremental cycles run at (#608): default
    /// (`.medium`, thread priority 31), the class of the builds, simulators
    /// and benchmarks that starved them at utility.
    ///
    /// **Why default and not user-initiated.** A cycle needs a fair share,
    /// not precedence: at the same priority as the jobs loading the Mac it is
    /// scheduled alongside them, and tens of milliseconds of work finishes in
    /// seconds even at a load of hundreds. That is well inside the minutes
    /// between usage readings the live meter fills. User-initiated (37) would
    /// put a background collector ahead of every default job on the machine,
    /// the user's own builds included, for no gain the meter can show; it is
    /// for work someone is waiting on, and nobody waits on a scan. Default
    /// QoS also leaves its disk reads out of utility's I/O throttling.
    public nonisolated static let incrementalPriority: TaskPriority = .medium

    /// What a scan cycle is about to do, decided before it starts so it can
    /// be given its priority (#608).
    public enum CycleKind: String, Sendable, CaseIterable {
        /// The launch's first cycle, or the one after it if that failed: it
        /// walks every file, checks the raw archive against the store and
        /// warms what later cycles take for granted.
        case coldStart
        /// `currentScanVersion` differs from the store's (or the store has
        /// none): every transcript is re-read from byte zero.
        case fullRescan
        /// `costRecomputeVersion` or `pathCanonicalizationVersion` changed,
        /// or the cost mode did: every rollup is rebuilt from its samples, or
        /// every sample re-attributed.
        case versionBump
        /// History rebuilt with no new line asking for it: the dedup map
        /// loaded or rebuilt from the store, buckets the integrity check or a
        /// walk found missing or stale, marks a dead pass left, or the
        /// duplicate repair's two full walks (#487).
        case backfill
        /// The lines appended since the last cycle.
        case incremental
    }

    /// What `cycleKind(_:)` decides from. Plain values, so the rule is a pure
    /// function and testable without a store; the coordinator fills it in
    /// (`nextCycleOutlook`). The defaults describe an ordinary cycle.
    public struct CycleOutlook: Sendable, Equatable {
        /// A cycle has committed since launch: the launch's own work is done.
        public var launchWorkSettled = true
        /// The store's scan version differs from this build's.
        public var rereadsHistory = false
        /// The store's cost or path-canonicalization version, or its rollups'
        /// cost mode, differs from this build's.
        public var repricesHistory = false
        /// The dedup map is in memory. Until it is, the first cycle to insert
        /// a turn loads it, or walks the store to rebuild it.
        public var dedupMapLoaded = true
        /// Rollup buckets are waiting to be rebuilt from their samples, or
        /// the daily integrity read is waiting to be compared.
        public var rebuildPending = false
        /// The duplicate repair has been asked for and is past its warm-up.
        public var duplicateRepairDue = false

        public init(launchWorkSettled: Bool = true, rereadsHistory: Bool = false,
                    repricesHistory: Bool = false, dedupMapLoaded: Bool = true,
                    rebuildPending: Bool = false, duplicateRepairDue: Bool = false) {
            self.launchWorkSettled = launchWorkSettled
            self.rereadsHistory = rereadsHistory
            self.repricesHistory = repricesHistory
            self.dedupMapLoaded = dedupMapLoaded
            self.rebuildPending = rebuildPending
            self.duplicateRepairDue = duplicateRepairDue
        }
    }

    /// The kind of the next cycle. The heaviest thing it may do decides.
    ///
    /// Decided before the cycle starts, so a cycle taken as incremental can
    /// still find heavier work once under way: 64 sessions written at once
    /// take a rollup's bulk path, new prices re-price the buckets they touch,
    /// and an integrity read that lands, or a duplicate repair asked for,
    /// while the cycle is suspended before its check is handled by that
    /// cycle. That work runs at the cycle's priority. A running task cannot be
    /// lowered, and handing the work to a utility task would not help:
    /// awaiting it raises it to the cycle's.
    public nonisolated static func cycleKind(_ outlook: CycleOutlook) -> CycleKind {
        if outlook.rereadsHistory { return .fullRescan }
        if outlook.repricesHistory { return .versionBump }
        if !outlook.launchWorkSettled { return .coldStart }
        if !outlook.dedupMapLoaded || outlook.rebuildPending || outlook.duplicateRepairDue {
            return .backfill
        }
        return .incremental
    }

    /// The priority a cycle of `kind` runs at. Only an incremental cycle
    /// leaves utility; see the top of this file for why it must, and why the
    /// rest must not.
    public nonisolated static func priority(for kind: CycleKind) -> TaskPriority {
        switch kind {
        case .incremental:
            return incrementalPriority
        case .coldStart, .fullRescan, .versionBump, .backfill:
            return loopPriority
        }
    }
}
