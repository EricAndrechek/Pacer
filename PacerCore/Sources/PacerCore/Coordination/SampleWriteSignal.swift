import Foundation
import Observation

/// Bumped once for every scan cycle that wrote turns or their rollups: the
/// "read again" trigger for an always-mounted view that shows today's spend,
/// today's tokens or the newest turn's model (the menu-bar label, through
/// `dashboardGeneration`).
///
/// The source is the scan notification (`pacerScanCycleDidComplete` with
/// `samplesChanged`), which every writer of `TokenSample` and the daily
/// rollups posts after its save. This turns it into a value a view reads in
/// its `body`, the way `RateLimitWriteSignal` does for rate-limit rows, so the
/// view depends on it and keys its reload on it (AGENTS.md, "Reload signals
/// change on every write").
///
/// A `@Query` follows the same data, but it re-fetches on every save of the
/// store, whatever changed, on the main thread. The menu-bar label's did, all
/// day, and on a Mac under memory pressure one of those one-row fetches held
/// the main thread for over two seconds (PACER-19).
///
/// Only a cycle that changed samples counts: a rate-limit poll, a cursor-only
/// save or a project re-attribution leaves the daily totals and the newest
/// turn where they were. A notification without a summary counts, so a
/// writer that forgets to say what it wrote can only cause a read, never hide
/// one.
@MainActor
@Observable
public final class SampleWriteSignal {

    /// Touches `ViewRefreshGate.shared` first, so the gate's relay of the scan
    /// notification exists before the first cycle posts and
    /// `dashboardGeneration` never misses one.
    public static let shared: SampleWriteSignal = {
        _ = ViewRefreshGate.shared
        return SampleWriteSignal(center: .default)
    }()

    /// Bumped on every cycle that wrote samples. A counter, not a timestamp,
    /// for the reason `RateLimitWriteSignal.generation` gives: two cycles in
    /// the same second, or one that rebuilt older rows, must each move it.
    public private(set) var generation: UInt64 = 0

    /// `generation` as the dashboard window sees it (#428): it follows the
    /// gate's relay of the scan notification (`pacerViewScanCycleDidComplete`),
    /// so it moves with `generation` while any display is awake, holds while
    /// every display sleeps, and moves once on wake if any held cycle wrote
    /// samples (`ViewRefreshGate`, #407).
    ///
    /// What a dashboard card keys its off-main read of the rollups on, in
    /// place of a `@Query`. SwiftData re-fetches a `@Query` and re-runs its
    /// view on every save that touches the table, on the main thread, and no
    /// gate can hold that: on a day with every display asleep, the dashboard's
    /// rollup cards still rebuilt after each scan cycle's save, and those
    /// saves were followed by about two fifths of the main thread's asleep
    /// CPU. Since #428 the menu bar's label and dropdown key on this too:
    /// nobody can see them either while every display sleeps. Alerts keep
    /// `generation`, which never waits.
    public private(set) var dashboardGeneration: UInt64 = 0

    /// Bumped on every cycle that re-attributed turns to other projects (an
    /// alias edit or merge, `ScanCycleSummary.projectAttributionChanged`), as
    /// the dashboard window sees it: gated like `dashboardGeneration`, and
    /// moved once on wake if any held cycle re-attributed. A merge writes no
    /// samples, so `dashboardGeneration` does not move, yet it changes which
    /// projects a collection holds and what a collection-scoped read returns
    /// (History keys its read on this as well). A post without a summary
    /// counts.
    public private(set) var attributionDashboardGeneration: UInt64 = 0

    /// Registered once and never removed: the blocks hold the signal weakly,
    /// so they outlive a released instance as no-ops.
    @ObservationIgnored private var observers: [any NSObjectProtocol] = []

    /// `center` is the default one in the app; a test passes its own so it
    /// can post without reaching anything else listening, and a gate of its
    /// own on that center to relay the dashboard's copy.
    init(center: NotificationCenter) {
        observers = [
            center.addObserver(forName: .pacerScanCycleDidComplete, object: nil, queue: .main) {
                [weak self] note in
                guard Self.wroteSamples(note) else { return }
                MainActor.assumeIsolated { self?.note() }
            },
            center.addObserver(forName: .pacerViewScanCycleDidComplete, object: nil, queue: .main) {
                [weak self] note in
                let wrote = Self.wroteSamples(note), moved = Self.reattributed(note)
                guard wrote || moved else { return }
                MainActor.assumeIsolated {
                    if wrote { self?.dashboardGeneration &+= 1 }
                    if moved { self?.attributionDashboardGeneration &+= 1 }
                }
            },
        ]
    }

    /// The relay delivers a held cycle's summaries merged, so one wake after
    /// a night of scans is one bump; a post with no summary counts.
    private nonisolated static func wroteSamples(_ note: Notification) -> Bool {
        (note.object as? ScanCycleSummary)?.samplesChanged ?? true
    }

    private nonisolated static func reattributed(_ note: Notification) -> Bool {
        (note.object as? ScanCycleSummary)?.projectAttributionChanged ?? true
    }

    /// Record a write of samples.
    public func note() {
        generation &+= 1
    }
}
