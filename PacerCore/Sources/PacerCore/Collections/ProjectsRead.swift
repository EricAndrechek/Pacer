import Foundation
import SwiftData
import Synchronization

/// What the Projects tab reads again on (#573).
///
/// **Why not `@Query`.** The tab held six: the project-day rollup (both
/// tables), the scan-meta probe, the git probes, the collections and the
/// project colours. SwiftData re-fetches every one of them on the main thread
/// after each save of the store and re-runs the view, and the scan-meta one
/// then rebuilt every row on the main thread: the per-project fold, the
/// collection membership and rollups, the names. `ViewRefreshGate` cannot hold
/// SwiftData, so a dashboard left on Projects overnight did all of it after
/// every scan with every display asleep: 170 to 420 main-thread stalls an
/// hour, against 7 to 23 on the Dashboard tab, with about 18% of the main
/// thread in that rebuild.
///
/// **The shape** (the Dashboard's `DashboardRollupKey`): the tab builds this
/// key in `body`, which reads every input, and re-runs its `.task(id:)` when
/// any moves:
///
/// - `view`: the scope and the range's first day;
/// - `day`: the local day (`PacerToday`);
/// - `writes`: `SampleWriteSignal.dashboardGeneration`, which moves on every
///   scan cycle that wrote turns or rollups while a display is awake (new
///   project colours and new git probes included), and once on wake;
/// - `attributions`: `SampleWriteSignal.attributionDashboardGeneration`, a
///   merge that moved rows between projects without writing a turn;
/// - `collections`: `CollectionsWriteSignal.generation`, an edit to a
///   collection.
///
/// The task reads on a context of its own off the main actor
/// (`ProjectsRead.load`), and a `DashboardReadLedger` decides whether what it
/// read is still wanted. The collection filter and the search are not in the
/// key: the read covers every project and every collection, and narrowing it
/// to one is a set lookup the page does as it draws.
public struct ProjectsReadKey: Hashable, Sendable {

    /// The rows one read covers.
    public struct View: Hashable, Sendable {
        /// The account; nil for every account.
        public let account: String?
        /// The range's first day (`yyyy-MM-dd`); nil for all time.
        public let since: String?

        public init(account: String?, since: String?) {
            self.account = account
            self.since = since
        }
    }

    public let view: View
    public let day: String
    public let writes: UInt64
    public let attributions: UInt64
    public let collections: UInt64

    public init(view: View, day: String, writes: UInt64, attributions: UInt64, collections: UInt64) {
        self.view = view
        self.day = day
        self.writes = writes
        self.attributions = attributions
        self.collections = collections
    }

    /// Reads the day and the gated signals, so the `body` building this
    /// depends on each of them. The signals are the app's; a test passes its
    /// own.
    @MainActor
    public init(view: View, signal: SampleWriteSignal = .shared,
                collections: CollectionsWriteSignal = .shared) {
        self.init(view: view, day: PacerToday.shared.key,
                  writes: signal.dashboardGeneration,
                  attributions: signal.attributionDashboardGeneration,
                  collections: collections.generation)
    }

    /// The same scope and range. A read at an older write is older data for
    /// this view, not another view's data.
    public func sameView(as other: ProjectsReadKey) -> Bool { view == other.view }
}

public extension DashboardReadLedger where Key == ProjectsReadKey {
    /// `land` for a Projects read: the same view is the same scope and range.
    mutating func land(_ ticket: Ticket) -> Bool {
        land(ticket) { $0.sameView(as: $1) }
    }

    /// `failed` for a Projects read.
    mutating func failed(_ ticket: Ticket) -> Bool {
        failed(ticket) { $0.sameView(as: $1) }
    }
}

/// Everything the Projects tab draws, read once off the main actor: what the
/// tab used to rebuild on the main thread from its `@Query`s after every scan.
/// Plain values, so the page holds it in `@State` and compares it with what it
/// shows.
public struct ProjectsReadData: Sendable, Equatable {

    /// One project's totals over the range.
    public struct Project: Sendable, Equatable, Identifiable {
        public let path: String
        /// Collision-aware ("clientA / website"), over every project read.
        public let displayName: String
        /// From `ProjectUsageTotals`, the fold Project detail and Day detail
        /// use, so all three agree (#215).
        public let totals: ProjectUsageTotals
        /// The project-day rows' model counts, summed.
        public let modelCount: Int
        /// What the git probe found: nil when the path has no probe row yet,
        /// else whether it has a `.git` ancestor.
        public let hasGitRoot: Bool?
        /// Stable colour inputs from `ProjectMeta`.
        public let colorSeed: String?
        public let colorHex: String?
        public var id: String { path }

        public init(path: String, displayName: String, totals: ProjectUsageTotals, modelCount: Int,
                    hasGitRoot: Bool?, colorSeed: String?, colorHex: String?) {
            self.path = path
            self.displayName = displayName
            self.totals = totals
            self.modelCount = modelCount
            self.hasGitRoot = hasGitRoot
            self.colorSeed = colorSeed
            self.colorHex = colorHex
        }
    }

    /// A collection as the filter chips, the row dots and the row menu show it.
    public struct CollectionSummary: Sendable, Equatable, Identifiable {
        public let id: String
        public let name: String
        public let colorSeed: String
        public let colorHex: String?
    }

    /// A nested collection's total split by sub-collection, plus the projects
    /// in it directly (the "Made up of" card).
    public struct Composition: Sendable, Equatable {
        public struct Part: Sendable, Equatable, Identifiable {
            /// The sub-collection's id, or `directId` for the direct projects.
            public let id: String
            public let name: String
            /// Nil for the direct projects, drawn in the secondary colour.
            public let colorSeed: String?
            public let colorHex: String?
            public let cost: Double
            /// Of the parent's cost.
            public let share: Double
            public let isDirect: Bool
        }
        public static let directId = "__direct__"
        /// Largest cost first.
        public let parts: [Part]
        /// The parts add up to more than the whole: a project is in more than
        /// one sub-collection.
        public let overlaps: Bool
    }

    public let view: ProjectsReadKey.View
    /// Largest cost first, path breaking ties: a stable base order (the merge
    /// submenu's); the table re-sorts by its own column.
    public let projects: [Project]
    /// In the page's order (`sortOrder`, newest first).
    public let collections: [CollectionSummary]
    /// Every collection resolved and rolled up over the range, largest cost
    /// first, id breaking ties so the chips never swap between reads.
    public let rollups: [CollectionRollupResult]
    /// Project path → the ids of the collections it is in, in `collections`
    /// order. Absent paths are in none.
    public let membership: [String: [String]]
    /// By collection id, for every collection with sub-collections and some
    /// cost in the range.
    public let compositions: [String: Composition]
}

public enum ProjectsRead {

    /// The page's order for collections: newest first.
    public static var collectionOrder: [SortDescriptor<ProjectCollection>] {
        [SortDescriptor(\ProjectCollection.sortOrder, order: .reverse)]
    }

    /// One read of everything the Projects tab draws for `view`, in a context
    /// of its own, so it can run off the main actor. Nil when a fetch failed:
    /// that says nothing about usage, so the page keeps what it shows.
    ///
    /// `displayNames` is PacerUI's `pacerDisambiguatedNames` (PacerCore cannot
    /// see PacerUI); it is handed every project path at once.
    public static func load(
        container: ModelContainer, view: ProjectsReadKey.View,
        displayNames: ([String]) -> [String: String]
    ) -> ProjectsReadData? {
        let context = ModelContext(container)
        do {
            let rows: [any ProjectDailyReadable]
            switch (view.account, view.since) {
            case let (account?, since?):
                rows = try context.fetch(FetchDescriptor<AccountProjectDailyAggregate>(
                    predicate: #Predicate { $0.date >= since && $0.accountId == account }))
            case let (account?, nil):
                rows = try context.fetch(FetchDescriptor<AccountProjectDailyAggregate>(
                    predicate: #Predicate { $0.accountId == account }))
            case let (nil, since?):
                rows = try context.fetch(FetchDescriptor<ProjectDailyAggregate>(
                    predicate: #Predicate { $0.date >= since }))
            case (nil, nil):
                rows = try context.fetch(FetchDescriptor<ProjectDailyAggregate>())
            }
            let probes = try context.fetch(FetchDescriptor<ProjectPathProbe>())
            let metas = try context.fetch(FetchDescriptor<ProjectMeta>())
            let collections = try context.fetch(FetchDescriptor<ProjectCollection>(sortBy: collectionOrder))
            return build(view: view, rows: rows, probes: probes, metas: metas,
                         collections: collections, displayNames: displayNames)
        } catch {
            noteFailure(error)
            return nil
        }
    }

    /// The fold, apart from the fetches. The same arithmetic the tab ran on
    /// the main thread before #573 (`ProjectsReadTests` holds it to that).
    public static func build(
        view: ProjectsReadKey.View,
        rows: [any ProjectDailyReadable],
        probes: [ProjectPathProbe],
        metas: [ProjectMeta],
        collections: [ProjectCollection],
        displayNames: ([String]) -> [String: String]
    ) -> ProjectsReadData {
        // One pass: the totals every surface shares, and the model counts.
        var perPath: [String: ProjectUsageTotals] = [:]
        var modelCounts: [String: Int] = [:]
        perPath.reserveCapacity(rows.count)
        for r in rows {
            perPath[r.projectPath, default: .zero].add(r)
            modelCounts[r.projectPath, default: 0] += r.modelCount
        }
        let probeByPath = Dictionary(probes.map { ($0.path, $0.gitRoot != nil) },
                                     uniquingKeysWith: { a, _ in a })
        let metaByPath = Dictionary(metas.map { ($0.projectPath, $0) }, uniquingKeysWith: { a, _ in a })
        let paths = Array(perPath.keys)
        let names = displayNames(paths)
        let projects = perPath.map { path, totals in
            ProjectsReadData.Project(
                path: path,
                displayName: names[path] ?? path,
                totals: totals,
                modelCount: modelCounts[path] ?? 0,
                hasGitRoot: probeByPath[path],
                colorSeed: metaByPath[path]?.colorSeed,
                colorHex: metaByPath[path]?.colorHex)
        }
        .sorted { lhs, rhs in
            lhs.totals.cost != rhs.totals.cost ? lhs.totals.cost > rhs.totals.cost : lhs.path < rhs.path
        }

        let orderedPaths = projects.map(\.path)
        let membership = CollectionResolver.membership(
            of: orderedPaths, collections: collections, knownPaths: orderedPaths)
        let rollups = CollectionUsageRollup.resolveAll(collections: collections, perPath: perPath)
            // Stable tiebreaker on the collection id so two equal-cost
            // collections don't swap order (and reshuffle the filter chips)
            // between reads: Swift's sort isn't guaranteed stable.
            .sorted {
                $0.totals.cost != $1.totals.cost
                    ? $0.totals.cost > $1.totals.cost
                    : $0.id < $1.id
            }

        var compositions: [String: ProjectsReadData.Composition] = [:]
        let byID = Dictionary(collections.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        for parent in collections where compositions[parent.id] == nil {
            if let composition = composition(of: parent, byID: byID, perPath: perPath, known: paths) {
                compositions[parent.id] = composition
            }
        }

        return ProjectsReadData(
            view: view,
            projects: projects,
            collections: collections.map {
                .init(id: $0.id, name: $0.name, colorSeed: $0.colorSeed, colorHex: $0.colorHex)
            },
            rollups: rollups,
            membership: membership,
            compositions: compositions)
    }

    /// A nested collection's cost by sub-collection, plus a "directly in"
    /// part for the projects no child holds, so nesting carries proportional
    /// meaning, not just bulk-add convenience. Nil with no sub-collections or
    /// no cost in the range.
    static func composition(
        of parent: ProjectCollection, byID: [String: ProjectCollection],
        perPath: [String: ProjectUsageTotals], known: [String]
    ) -> ProjectsReadData.Composition? {
        let childIDs = parent.childCollectionIDs
        guard !childIDs.isEmpty else { return nil }
        let parentMembers = CollectionResolver.resolve(parent.id, collections: byID, knownPaths: known)
        let parentCost = CollectionUsageRollup.totals(for: parentMembers, perPath: perPath).cost
        guard parentCost > 0 else { return nil }

        var parts: [ProjectsReadData.Composition.Part] = []
        var childUnion: Set<String> = []
        var shareSum = 0.0
        for cid in childIDs {
            guard let child = byID[cid] else { continue }
            let members = CollectionResolver.resolve(cid, collections: byID, knownPaths: known)
            childUnion.formUnion(members)
            let cost = CollectionUsageRollup.totals(for: members, perPath: perPath).cost
            let share = cost / parentCost
            shareSum += share
            parts.append(.init(id: cid, name: child.name, colorSeed: child.colorSeed,
                               colorHex: child.colorHex, cost: cost, share: share, isDirect: false))
        }
        // Projects that belong to the parent directly (not via any child).
        let directCost = CollectionUsageRollup.totals(
            for: parentMembers.subtracting(childUnion), perPath: perPath).cost
        if directCost > 0 {
            parts.append(.init(id: ProjectsReadData.Composition.directId, name: "Directly in \(parent.name)",
                               colorSeed: nil, colorHex: nil, cost: directCost,
                               share: directCost / parentCost, isDirect: true))
        }
        // Children overlap if their shares plus the direct share exceed 1
        // (a project counted in more than one sub-collection).
        let overlaps = (shareSum + directCost / parentCost) > 1.001
        return .init(parts: parts.sorted { $0.cost > $1.cost }, overlaps: overlaps)
    }

    private static let loggedFailure = Mutex(false)

    /// Domain and code only: a description can carry a store path. The first
    /// failure only, so a store that keeps failing cannot fill the log.
    private static func noteFailure(_ error: any Error) {
        let first = loggedFailure.withLock { logged in
            defer { logged = true }
            return !logged
        }
        guard first else { return }
        let ns = error as NSError
        Log.write("Projects", "read failed (\(ns.domain) \(ns.code)); the tab keeps what it shows. "
                  + "Later failures are not logged.")
    }
}
