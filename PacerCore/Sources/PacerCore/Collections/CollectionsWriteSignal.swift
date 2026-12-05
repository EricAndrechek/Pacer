import Foundation
import Observation

/// Bumped after every save that changed the project collections: the "read
/// again" trigger for a view that draws them without a `@Query` (#573).
///
/// The Projects tab held a `@Query` on `ProjectCollection` partly to notice
/// an edit, and SwiftData re-fetches a `@Query` and re-runs its view on the
/// main thread after every save of the store, whatever changed: every scan
/// cycle, all night, with every display asleep. Collections change only when
/// someone edits them in this process (`CollectionsManager`, the Projects
/// row menu), so the writer says so here after its save, and the tab keys its
/// off-main read on `generation` (`ProjectsReadKey`).
///
/// Not gated by `ViewRefreshGate`: an edit is made by someone looking at the
/// screen. A writer that forgets to call `saved()` leaves the tab showing the
/// collections as they were until the next scan writes samples.
@MainActor
@Observable
public final class CollectionsWriteSignal {

    public static let shared = CollectionsWriteSignal()

    /// A counter, not a timestamp: two saves in the same instant must each
    /// move it (AGENTS.md, "Reload signals change on every write").
    public private(set) var generation: UInt64 = 0

    init() {}

    /// Record a save that changed the collections.
    public func saved() {
        generation &+= 1
    }
}
