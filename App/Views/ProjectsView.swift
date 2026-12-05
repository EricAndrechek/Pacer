import SwiftUI
import SwiftData
import Charts
import PacerCore
import PacerUI

/// Per-project breakdown. Reads `ProjectDailyAggregate` (precomputed by
/// the in-process scan) so the table is sub-10ms even on populated
/// installs, and never iterates raw `TokenSample`s.
///
/// **Layout**: page header is just title + subtitle. Range picker
/// lives inline next to the data card it scopes (per the user's
/// "closer to the thing we are showing" feedback). Sort is driven by
/// clicking the table column headers; arrows on the active column
/// indicate direction. Both range and sort persist via App Group
/// `UserDefaults` under per-view keys so Models doesn't share state
/// with Projects.
/// The Projects page's search text and collection filter, held outside the
/// page view.
///
/// `ContentView` rebuilds the page at midnight (`.id(dayKey)`) so its
/// date-pinned queries move to the new day, and `@State` on the page went with
/// the rebuild: the search field and the collection filter cleared themselves
/// at midnight (#140). This lives for the process, like `@State` did, so a
/// relaunch still opens on "All" with no search. An open project detail still
/// closes at midnight: its queries are pinned to the day too, and reopening it
/// reads the new one.
@MainActor
@Observable
final class ProjectsPageState {
    static let shared = ProjectsPageState()
    var searchText = ""
    /// Active collection scope, `""` = All projects. Collections live inline
    /// here (a filter bar), not in a separate tab.
    var collectionFilter = ""
}

struct ProjectsView: View {
    /// Read here so a scope change re-runs the child initialiser — a
    /// `@Query` predicate is captured once at init.
    @State private var scope = UsageScope.shared
    @AppStorage("pacer.projects.range", store: PacerSettings.store)
    private var rangeRaw: String = TimeRange.ninetyDays.rawValue

    /// The table's sort column: a `UsageColumn` raw value, or "sessions" /
    /// "lastActive". The shared table's column ids reuse the raw values the
    /// old `ProjectSort` stored, so a stored sort carries over.
    @AppStorage(PacerSettings.Key.projectsSort, store: PacerSettings.store)
    private var sortRaw: String = UsageColumn.cost.rawValue

    @AppStorage("pacer.projects.sortDescending", store: PacerSettings.store)
    private var sortDescending: Bool = true

    /// The Top projects card's sort, its own: the card ranks the five
    /// largest by it and its ring measures it, while the table below keeps
    /// whatever order its user chose. "cost" or "tokens". A "sessions" sort
    /// stored before round 5, when the card had a Sessions column, ranks by
    /// cost (`PacerShareListData.effectiveSort`).
    @AppStorage("pacer.projects.topSort", store: PacerSettings.store)
    private var topSortRaw: String = UsageColumn.cost.rawValue
    @AppStorage("pacer.projects.topSortDescending", store: PacerSettings.store)
    private var topSortDescending: Bool = true

    /// Search text and collection filter. See `ProjectsPageState`.
    @State private var page = ProjectsPageState.shared

    /// Optional starting scope (used by the screenshot harness to render a
    /// scoped collection; nil in normal use).
    var initialScope: String? = nil

    /// What the collections sheet opens into: the list ("Manage…"), a new
    /// collection, or one collection's editor ("Edit").
    ///
    /// One `Identifiable` request for `.sheet(item:)`, so the sheet gets its
    /// inputs in the value that opens it. It was three `@State` values set just
    /// before an `isPresented` flag, and the sheet's closure captured them as
    /// they stood when the body last ran: "Edit X" could open the plain list,
    /// or the collection edited last time (#140).
    struct CollectionsSheetRequest: Identifiable {
        enum Mode: Equatable { case manage, new, edit(String) }
        let id = UUID()
        let mode: Mode
    }
    @State private var collectionsSheet: CollectionsSheetRequest?
    /// Drives the project-alias manager sheet, opened from the toolbar.
    /// Lives here (alongside `.searchable`) so the sheet attaches at the
    /// same level as the toolbar item that opens it, outside the
    /// PageScaffold's ScrollView.
    @State private var showingAliasManager = false
    /// Lifted from ProjectsContent so the modal-navigation modifier
    /// can attach OUTSIDE the PageScaffold's ScrollView. Without
    /// lifting this state up, the modal overlay sat inside the
    /// ScrollView's content frame and (a) scrolled with the page,
    /// (b) added empty padding to the bottom of the scrollable area
    /// equal to the modal's frame.
    @State private var modalRoot: PacerModalDestination?

    private var range: TimeRange {
        TimeRange(rawValue: rangeRaw) ?? .ninetyDays
    }
    private var sort: PacerUsageSort {
        PacerUsageSort(column: sortRaw, descending: sortDescending)
    }
    private var topSort: PacerUsageSort {
        PacerUsageSort(column: topSortRaw, descending: topSortDescending)
    }

    var body: some View {
        // Presentation state, read here so setting it redraws this view and
        // what it presents opens at once. Passed only as a binding, nothing
        // read it: the collections sheet opened only after an unrelated
        // redraw, seconds later (#140; AGENTS.md, "SwiftUI state and data flow").
        let _ = (showingAliasManager, collectionsSheet?.id)
        // Read here, in this view's own `body`, and captured by the content
        // closure below. `PageScaffold` stores that closure and runs it in its
        // own body, and a read that happens there may make PageScaffold depend
        // on the value rather than this page. That is the shape of the modal
        // bug #150 fixed, where a click only showed after something unrelated
        // redrew the page (#140; AGENTS.md, "SwiftUI state and data flow").
        let range = self.range, sort = self.sort, topSort = self.topSort
        let scopeAccountId = scope.accountId
        let searchText = page.searchText, collectionFilter = page.collectionFilter
        PageScaffold(
            "Projects",
            subtitle: "Per-project rollup of cost and tokens.",
            trailing: { headerControls }
        ) {
            ProjectsContent(
                range: range,
                scopeAccountId: scopeAccountId,
                sort: sort,
                onSort: { sortRaw = $0.column; sortDescending = $0.descending },
                topSort: topSort,
                onTopSort: { topSortRaw = $0.column; topSortDescending = $0.descending },
                searchText: searchText,
                collectionFilter: collectionFilter,
                rangeBinding: rangeBinding,
                collectionFilterBinding: $page.collectionFilter,
                onSelectProject: { path, displayName, since in
                    Log.write("Navigation", "open project \(URL(fileURLWithPath: path).lastPathComponent)")
                    modalRoot = .project(path: path, displayName: displayName, since: since)
                },
                onNewCollection: { collectionsSheet = .init(mode: .new) },
                onManageCollections: { collectionsSheet = .init(mode: .manage) },
                onEditCollection: { id in collectionsSheet = .init(mode: .edit(id)) }
            )
            // No `.id(range)`: the page holds no `@Query` whose predicate a
            // new range has to rebuild (#573). The range is in its read's
            // key, and the rows on screen stay until the new range's land.
        }
        // Native macOS search field lives in the window toolbar — frees
        // the card header from the custom magnifying-glass + xmark
        // arrangement we built by hand, and gets the standard search
        // chrome (clear button, placeholder, a11y) for free. Each
        // sidebar destination has its own toolbar context inside the
        // NavigationSplitView, so the field only appears while
        // Projects is the active destination.
        .searchable(
            text: $page.searchText,
            placement: .toolbar,
            prompt: "Filter projects"
        )
        .sheet(isPresented: $showingAliasManager) {
            ProjectAliasManager()
                .onAppear { Analytics.capture(.detailOpened(.aliasManager)) }
        }
        .sheet(item: $collectionsSheet) { request in
            switch request.mode {
            case .manage:        CollectionsManager()
            case .new:           CollectionsManager(startNew: true)
            case .edit(let id):  CollectionsManager(editCollectionID: id)
            }
        }
        .onChange(of: collectionsSheet != nil) { _, open in
            if open { Analytics.capture(.detailOpened(.collectionsManager)) }
        }
        .pacerModalNavigation(modalRoot, root: $modalRoot)
        .onAppear {
            if let initialScope, page.collectionFilter.isEmpty { page.collectionFilter = initialScope }
        }
    }

    /// Tab-level controls in the page header: the alias-manager entry
    /// point and the time-range picker. Both belong to the whole tab —
    /// the range picker scopes the collections, the donut AND the table,
    /// and the alias manager acts across every project — so they live in
    /// the page header rather than a single card's header, matching the
    /// History tab. (Previously the picker sat in the "All projects" card
    /// header, which made it read as if it only scoped the list.)
    @ViewBuilder
    private var headerControls: some View {
        HStack(spacing: 10) {
            Button {
                showingAliasManager = true
            } label: {
                Label("Aliases…", systemImage: "arrow.triangle.merge")
            }
            .pacerDenseControl()
            .help("Manage project aliases — fold renamed folders, sibling worktrees, and cross-machine paths into one project.")
            Picker("Time range", selection: rangeBinding) {
                ForEach(TimeRange.allCases) { r in
                    Text(r.shortLabel).tag(r)
                }
            }
            .pickerStyle(.segmented)
            .pacerDenseControl()
            .labelsHidden()
        }
    }

    private var rangeBinding: Binding<TimeRange> {
        Binding(get: { range }, set: { rangeRaw = $0.rawValue })
    }
}

/// The metric the heatmap colours its days by. (The Top projects donut
/// follows its list's sort instead: `PacerShareDonutData`.)
enum ProjectMetric: String, CaseIterable, Identifiable {
    case cost
    case tokens
    case sessions

    var id: String { rawValue }
    var label: String {
        switch self {
        case .cost:     return "Cost"
        case .tokens:   return "Tokens"
        case .sessions: return "Sessions"
        }
    }
}


/// The Projects page's cards, drawn from one off-main read of the project-day
/// rollup (#573).
///
/// It held six `@Query`s (both project-day tables, the scan-meta probe, the
/// git probes, the collections, the project colours) and rebuilt every row on
/// the main thread when the scan-meta one moved. SwiftData re-runs a `@Query`
/// after every save of the store, and `ViewRefreshGate` cannot hold that, so a
/// window left on this tab overnight rebuilt the page after every scan with
/// every display asleep. Now the page keys one read on the gated signals
/// (`ProjectsReadKey`), reads off the main actor in its own context
/// (`ProjectsRead.load`), and shows the newest read for the scope and range
/// on screen (`DashboardReadLedger`), keeping the previous rows up while a
/// read is in flight.
private struct ProjectsContent: View {
    @Environment(\.modelContext) private var modelContext

    /// Pending one-tap merge from the "Merge into → X" submenu.
    /// Driving a `.confirmationDialog` off this state — the user has
    /// already picked both sides via the submenu, so opening a full
    /// editor sheet (the old behavior) was needless friction. A
    /// single confirm click is enough; mistakes are recoverable from
    /// Settings → Project Aliases.
    @State private var pendingQuickMerge: QuickMerge?
    /// Drives the bulk-merge sheet (multi-source picker). Reachable
    /// from the card-header button OR from a row's "Merge with
    /// others…" context-menu item.
    @State private var bulkMergeDraft: BulkMergeDraft?
    @State private var aliasError: String?

    /// What the page draws: the read that landed last and the rows built from
    /// it. Nil only on a page that has drawn nothing yet (the placeholder):
    /// while a read for a new scope or range is in flight, the previous rows
    /// stay up and take the new ones in place when it lands.
    @State private var shown: Shown?
    /// Which read is on screen (`DashboardReadLedger`). Never read in `body`.
    @State private var reads = DashboardReadLedger<ProjectsReadKey>()
    /// Bumped on every read that lands: the existence check's tick. A folder
    /// can vanish or appear without any row changing, so the paths alone
    /// would leave a stale answer.
    @State private var landedReads = 0
    /// Whether each project's folder is still on disk, from the last
    /// off-main check (`existence`). A project not in here yet is treated
    /// as present, so the first frame never flashes "missing".
    @State private var existsByPath: [String: Bool]
    /// The project paths the rows were built from (sorted): the other half of
    /// the existence check's key, so a new project gets checked.
    @State private var existencePaths: [String]
    @State private var debouncedSearch: String
    @State private var searchDebounceTask: Task<Void, Never>?
    /// The Top projects card's sort, kept as state so a read landing in a
    /// task that holds an older copy of this view still ranks by the sort on
    /// screen.
    @State private var builtTopSort: PacerUsageSort

    /// The scope and range one read covers.
    let view: ProjectsReadKey.View
    let rangeSince: Date?
    let searchText: String
    /// The table's sort. The table sorts the rows itself.
    let sort: PacerUsageSort
    let onSort: (PacerUsageSort) -> Void
    /// The Top projects card's sort.
    let topSort: PacerUsageSort
    let onTopSort: (PacerUsageSort) -> Void
    /// Active collection scope — `""` = All projects.
    let collectionFilter: String

    let rangeBinding: Binding<TimeRange>
    let collectionFilterBinding: Binding<String>
    /// Callback into the page-level modal navigator. Receives the
    /// project's path + display name + the range's start-date so the
    /// detail view can scope its @Query.
    let onSelectProject: (_ path: String, _ displayName: String, _ since: Date?) -> Void
    let onNewCollection: () -> Void
    let onManageCollections: () -> Void
    let onEditCollection: (_ id: String) -> Void

    init(
        range: TimeRange,
        scopeAccountId: String? = nil,
        sort: PacerUsageSort,
        onSort: @escaping (PacerUsageSort) -> Void,
        topSort: PacerUsageSort,
        onTopSort: @escaping (PacerUsageSort) -> Void,
        searchText: String,
        collectionFilter: String,
        rangeBinding: Binding<TimeRange>,
        collectionFilterBinding: Binding<String>,
        onSelectProject: @escaping (_ path: String, _ displayName: String, _ since: Date?) -> Void,
        onNewCollection: @escaping () -> Void,
        onManageCollections: @escaping () -> Void,
        onEditCollection: @escaping (_ id: String) -> Void
    ) {
        let since = range.since
        self.rangeSince = since
        // A day key, not the instant: the same all day, so a redraw of the
        // page (a keystroke, a click) leaves the read's key where it was.
        let view = ProjectsReadKey.View(account: scopeAccountId, since: since.map(TokenSample.formatDate))
        self.view = view
        self.searchText = searchText
        // Starts from the search the page holds. It outlives this view
        // (`ProjectsPageState`), and `.onChange(of: searchText)` fires only on
        // a change, so a rebuild (tab switch, midnight) left the field showing
        // "pacer" over an unfiltered list.
        _debouncedSearch = State(initialValue: searchText)
        self.sort = sort
        self.onSort = onSort
        self.topSort = topSort
        _builtTopSort = State(initialValue: topSort)
        self.onTopSort = onTopSort
        self.collectionFilter = collectionFilter
        self.rangeBinding = rangeBinding
        self.collectionFilterBinding = collectionFilterBinding
        self.onSelectProject = onSelectProject
        self.onNewCollection = onNewCollection
        self.onManageCollections = onManageCollections
        self.onEditCollection = onEditCollection
        // A page built again (a tab switch back, midnight) opens on the last
        // read it drew for this scope and range while a fresh one runs, rather
        // than on the placeholder. Copies only: this runs on every redraw of
        // the parent, and only the first one's value is kept.
        let kept = ProjectsKeptRead.last.flatMap { $0.data.view == view ? $0 : nil }
        _shown = State(initialValue: kept)
        _existencePaths = State(initialValue: kept?.paths ?? [])
        _existsByPath = State(initialValue: ProjectsKeptRead.exists)
    }

    /// One project. It is also the table row's `extra`, so the row menu and
    /// the Sessions / Last active columns read it directly.
    fileprivate struct ProjectRow: Identifiable, PacerUsageExtra {
        static let sessionsColumn = "sessions"
        static let lastActiveColumn = "lastActive"

        let path: String
        let displayName: String
        let cost: Double
        /// From `ProjectUsageTotals` — the fold Project detail and Day detail
        /// use, so all three agree (#215).
        let tokens: TokenBreakdown
        var totalTokens: Int64 { tokens.all }
        /// `cost` by priced part, for the table's ratio and Mix columns.
        let costParts: CostComponents
        let sessionCount: Int
        let lastActive: Date
        let modelCount: Int
        /// Folded into the row as it is built so badge rendering doesn't do
        /// per-row filesystem syscalls during a scroll pass.
        let status: ProjectStatusBadge.State
        /// Stable-color inputs from `ProjectMeta` (frozen seed / optional
        /// override), folded in at build time.
        let colorSeed: String?
        let colorHex: String?
        var id: String { path }

        init(_ project: ProjectsReadData.Project, existsOnDisk: Bool) {
            path = project.path
            displayName = project.displayName
            cost = project.totals.cost
            tokens = project.totals.tokens
            costParts = project.totals.costParts
            sessionCount = project.totals.sessionCount
            lastActive = project.totals.lastActive
            modelCount = project.modelCount
            status = projectStatusBadgeState(hasGitRoot: project.hasGitRoot, existsOnDisk: existsOnDisk)
            colorSeed = project.colorSeed
            colorHex = project.colorHex
        }

        func sortKey(forColumn id: String) -> PacerUsageSortKey? {
            switch id {
            case Self.sessionsColumn:   return .number(Double(sessionCount))
            case Self.lastActiveColumn: return .date(lastActive)
            default:                    return nil
            }
        }
    }

    /// One read and the rows drawn from it, built in one turn so a body pass
    /// never sees the one without the other. Hover-driven body passes (chart
    /// selection, table row hover) read these; nothing is derived per pass.
    struct Shown {
        let data: ProjectsReadData
        /// The inputs the rows below were built with.
        let filter: String
        let search: String
        let exists: [String: Bool]
        private(set) var topSort: PacerUsageSort
        /// Every project, with its badge.
        let allRows: [ProjectRow]
        /// `allRows` without "(unknown)": the "Merge into…" submenu's
        /// candidates. Each row's menu used to filter `allRows` itself — O(rows)
        /// per row, O(rows²) per table render, the dominant scroll-lag cost.
        let mergeCandidates: [ProjectRow]
        /// The paths of `allRows`, sorted: the existence check's key.
        let paths: [String]
        /// `allRows` narrowed to the collection and the search.
        let rows: [ProjectRow]
        /// `rows` as the shared table's rows, built here so a body pass does
        /// not rebuild them or their colours.
        let tableRows: [PacerUsageRow<ProjectRow>]
        /// The Top projects card: its ring and list follow the table's rows
        /// (the search and the collection) and the card's own sort.
        private(set) var top: PacerShareListData<ProjectRow>
        let collectionsByID: [String: ProjectsReadData.CollectionSummary]

        /// Everything, from a read.
        init(data: ProjectsReadData, filter: String, search: String,
             exists: [String: Bool], topSort: PacerUsageSort) {
            let all = data.projects.map { ProjectRow($0, existsOnDisk: exists[$0.path] ?? true) }
            self.init(data: data, filter: filter, search: search, exists: exists, topSort: topSort,
                      allRows: all,
                      mergeCandidates: all.filter { $0.path != ProjectDailyAggregate.unknownProjectPath },
                      paths: all.map(\.path).sorted(),
                      collectionsByID: Dictionary(data.collections.map { ($0.id, $0) },
                                                  uniquingKeysWith: { a, _ in a }))
        }

        private init(data: ProjectsReadData, filter: String, search: String, exists: [String: Bool],
                     topSort: PacerUsageSort, allRows: [ProjectRow], mergeCandidates: [ProjectRow],
                     paths: [String], collectionsByID: [String: ProjectsReadData.CollectionSummary]) {
            self.data = data
            self.filter = filter
            self.search = search
            self.exists = exists
            self.topSort = topSort
            self.allRows = allRows
            self.mergeCandidates = mergeCandidates
            self.paths = paths
            self.collectionsByID = collectionsByID
            let rows = Self.narrow(allRows, data: data, filter: filter, search: search)
            self.rows = rows
            let tableRows = Self.tableRows(rows)
            self.tableRows = tableRows
            self.top = Self.top(tableRows, sort: topSort)
        }

        /// The same read and badges for another collection, search or top
        /// sort: the rows are narrowed again, not rebuilt.
        func narrowed(filter: String, search: String, topSort: PacerUsageSort) -> Shown {
            Shown(data: data, filter: filter, search: search, exists: exists, topSort: topSort,
                  allRows: allRows, mergeCandidates: mergeCandidates, paths: paths,
                  collectionsByID: collectionsByID)
        }

        /// The same rows, the Top projects card ranked by another sort.
        func reranked(_ topSort: PacerUsageSort) -> Shown {
            var copy = self
            copy.topSort = topSort
            copy.top = Self.top(tableRows, sort: topSort)
            return copy
        }

        /// Whether this was built with these inputs.
        func isBuilt(filter: String, search: String, exists: [String: Bool], topSort: PacerUsageSort) -> Bool {
            self.filter == filter && self.search == search && self.topSort == topSort && self.exists == exists
        }

        /// The collection's projects (none for a collection that no longer
        /// exists), then the search needle over the path and the name.
        private static func narrow(_ rows: [ProjectRow], data: ProjectsReadData,
                                   filter: String, search: String) -> [ProjectRow] {
            var out = rows
            if !filter.isEmpty {
                let members = data.rollups.first { $0.id == filter }?.memberPaths ?? []
                out = out.filter { members.contains($0.path) }
            }
            let trimmed = search.trimmingCharacters(in: .whitespaces)
            guard !trimmed.isEmpty else { return out }
            let lower = trimmed.lowercased()
            return out.filter {
                $0.path.lowercased().contains(lower) ||
                $0.displayName.lowercased().contains(lower)
            }
        }

        /// The five largest projects by the card's sort, and the rest as one
        /// Other line and wedge: the share is of everything the table lists.
        static func top(_ rows: [PacerUsageRow<ProjectRow>], sort: PacerUsageSort) -> PacerShareListData<ProjectRow> {
            PacerShareListData(rows: rows, sort: sort, maxSlices: 5)
        }

        /// The table's plain-value rows: the project's name over its path, in
        /// its identity colour (the one its donut wedge is drawn in).
        private static func tableRows(_ rows: [ProjectRow]) -> [PacerUsageRow<ProjectRow>] {
            rows.map { row in
                PacerUsageRow(
                    id: row.path,
                    label: row.displayName,
                    subtitle: row.path,
                    color: pacerProjectColor(path: row.path, seed: row.colorSeed, hex: row.colorHex),
                    tokens: row.tokens,
                    costParts: row.costParts,
                    cost: row.cost,
                    extra: row)
            }
        }
    }

    /// A pending source→canonical pair waiting on the user's confirm
    /// click in `.confirmationDialog`. Lighter than the old
    /// `AliasDraft` sheet because no editing is exposed — the user
    /// already specified both sides via the context-menu submenu.
    struct QuickMerge: Equatable {
        let source: String
        let canonical: String
    }

    /// `data`'s rows for the page as it stands now. Reads state and the shared
    /// page state only, never this copy's `let`s: a read lands in a task that
    /// holds the copy of this view it started with, and a collection picked
    /// while it ran must not come back as the old one's rows (the existence
    /// check's lesson, below).
    private func current(_ data: ProjectsReadData) -> Shown {
        Shown(data: data, filter: ProjectsPageState.shared.collectionFilter, search: debouncedSearch,
              exists: existsByPath, topSort: builtTopSort)
    }

    private func show(_ next: Shown) {
        shown = next
        ProjectsKeptRead.last = next
        if next.paths != existencePaths { existencePaths = next.paths }
    }

    /// A read came back: show it if it is the newest for the view on screen
    /// (`DashboardReadLedger`). Nil when it failed.
    private func land(_ ticket: DashboardReadLedger<ProjectsReadKey>.Ticket, _ loaded: ProjectsReadData?) {
        guard let loaded else {
            // Keep this scope's and range's rows; never show another's under
            // its name. A kept read the ledger has not seen is this view's too.
            if reads.failed(ticket), shown?.data.view != ticket.key.view { shown = nil }
            return
        }
        guard reads.land(ticket) else { return }
        landedReads &+= 1
        if loaded == shown?.data { return }
        show(current(loaded))
    }

    var body: some View {
        // Presentation state, read here so setting it redraws this view and
        // what it presents opens at once. Passed only as a binding, nothing
        // read it: the collections sheet opened only after an unrelated
        // redraw, seconds later (#140; AGENTS.md, "SwiftUI state and data flow").
        let _ = (bulkMergeDraft?.id, aliasError)
        // Every input of the read: the scope and range, the day, and the gated
        // writes, merges and collection edits. Read here, so a change to any
        // of them re-runs this body and the read below; none moves while
        // every display sleeps.
        let key = ProjectsReadKey(view: view)
        let shown = self.shown
        let rows = shown?.rows ?? []
        // No more `.dismissibleModal` here — it lives on the outer
        // ProjectsView so the overlay sits ABOVE the PageScaffold's
        // ScrollView rather than inside its content. This view just
        // sets the binding when the user picks a project; the parent
        // owns the modal layer.
        VStack(alignment: .leading, spacing: PacerDesign.sectionSpacing) {
            collectionFilterBar(shown)
            if !collectionFilter.isEmpty { scopeHeader(shown) }
            if let comp = shown?.data.compositions[collectionFilter] { compositionCard(comp) }
            if let shown {
                if rows.isEmpty && !searchText.isEmpty {
                    noSearchMatchesState
                } else if rows.isEmpty {
                    emptyState
                } else {
                    topProjectsCard(shown)
                    projectListCard(shown)
                }
            } else {
                ProgressView().controlSize(.small).frame(maxWidth: .infinity, minHeight: 120)
            }
        }
        .sheet(item: $bulkMergeDraft) { draft in
            BulkMergeSheet(
                knownPaths: (self.shown?.mergeCandidates ?? []).map(\.path),
                initialCanonical: draft.canonical,
                initialSources: draft.sources
            )
            .onAppear { Analytics.capture(.detailOpened(.bulkMerge)) }
        }
        // Quick-merge confirmation. The user already picked both
        // sides from the context-menu submenu — a full editor sheet
        // there was three extra clicks (open / focus Save / close)
        // for no actual editing. `.confirmationDialog` gives the
        // single Yes/No moment the action needs.
        .confirmationDialog(
            quickMergePrompt,
            isPresented: Binding(get: { pendingQuickMerge != nil }, set: { if !$0 { pendingQuickMerge = nil } }),
            titleVisibility: .visible,
            presenting: pendingQuickMerge
        ) { merge in
            Button("Merge") {
                quickMerge(merge)
            }
            Button("Cancel", role: .cancel) { pendingQuickMerge = nil }
        } message: { merge in
            Text("Existing samples for \(pacerShortPath(merge.source)) will be re-attributed to \(pacerShortPath(merge.canonical)) on the next scan cycle. You can undo from Settings → Project Aliases.")
        }
        .alert(
            "Could not merge",
            isPresented: Binding(get: { aliasError != nil }, set: { if !$0 { aliasError = nil } })
        ) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(aliasError ?? "")
        }
        // The read. A read is dropped only when a newer one landed or the
        // scope or range moved on, never because a newer write arrived: a
        // burst of scans faster than a read would otherwise keep the page
        // where it was (`DashboardReadLedger`).
        .task(id: key) {
            guard let ticket = reads.begin(key) else { return }
            let container = modelContext.container
            let view = key.view
            // Its own context, off the main actor: the fold, the collection
            // resolution and the names all ran on the main thread before.
            let loaded = await RenderReadiness.task("projects", priority: .userInitiated) {
                ProjectsRead.load(container: container, view: view, displayNames: pacerDisambiguatedNames)
            }.value
            // No `Task.isCancelled` check: a write landing mid-read cancels
            // this task, and the read it started is still this view's data.
            // Whether it is drawn is the ledger's call, not the cancellation's.
            land(ticket, loaded)
        }
        // Folder existence, off the main thread. Keyed on every input that
        // changes the answer: the paths shown and each read that lands.
        //
        // The task only stores the answer. It holds the view value it
        // started with, so refreshing the rows from here read that value's
        // inputs: a collection picked during the check came back as the
        // old one's rows until the next scan. The rows follow
        // `existsByPath` from the body instead (`.onChange` below).
        .task(id: ExistenceKey(paths: existencePaths, tick: landedReads)) {
            let paths = existencePaths
            guard !paths.isEmpty else { return }
            let found = await RenderReadiness.task("projects.existence", priority: .utility) {
                Self.existence(of: paths)
            }.value
            guard !Task.isCancelled, found != existsByPath else { return }
            existsByPath = found
        }
        // Read here, in the body, so a new answer from the existence check
        // redraws this view, and the rows are built with the inputs on screen
        // now (the collection, the search), not the ones the check began with.
        .onChange(of: existsByPath) { _, exists in
            ProjectsKeptRead.exists = exists
            if let shown = self.shown { show(current(shown.data)) }
        }
        .modifier(RefreshTriggers(owner: self))
    }

    /// The triggers that narrow what is already read, lifted out of the
    /// body's modifier chain to keep the type checker fast.
    struct RefreshTriggers: ViewModifier {
        let owner: ProjectsContent
        func body(content: Content) -> some View { owner.refreshTriggerModifiers(content) }
    }

    struct ExistenceKey: Equatable {
        let paths: [String]
        let tick: Int
    }

    /// One `fileExists` per path. Never call on the main thread.
    nonisolated static func existence(of paths: [String]) -> [String: Bool] {
        let fm = FileManager.default
        var out: [String: Bool] = [:]
        for p in paths { out[p] = fm.fileExists(atPath: p) }
        return out
    }

    @ViewBuilder
    fileprivate func refreshTriggerModifiers(_ base: some View) -> some View {
        base
            // A page that opened on a kept read built for another collection,
            // search, top sort or set of folders draws it as it stands now.
            .onAppear {
                guard let shown,
                      !shown.isBuilt(filter: collectionFilter, search: debouncedSearch,
                                     exists: existsByPath, topSort: builtTopSort) else { return }
                show(current(shown.data))
            }
            // No scope or range trigger: both are in the read's key, and the
            // read that lands for them rebuilds the rows. The rows on screen
            // stay until it does.
            .onChange(of: collectionFilter) { _, filter in
                guard let shown else { return }
                show(shown.narrowed(filter: filter, search: debouncedSearch, topSort: builtTopSort))
            }
            .onChange(of: debouncedSearch) { _, search in
                guard let shown else { return }
                show(shown.narrowed(filter: collectionFilter, search: search, topSort: builtTopSort))
            }
            // Top projects ranks by its own sort: a title click re-ranks the
            // list and the ring without narrowing the rows again.
            .onChange(of: topSort) { _, sort in
                builtTopSort = sort
                guard let shown else { return }
                show(shown.reranked(sort))
            }
            .onChange(of: searchText) { _, newValue in
                searchDebounceTask?.cancel()
                searchDebounceTask = Task { @MainActor in
                    try? await Task.sleep(nanoseconds: 200_000_000)
                    guard !Task.isCancelled else { return }
                    // Only the value: the rows follow it from the body
                    // (`.onChange(of: debouncedSearch)`), with the inputs on
                    // screen then.
                    debouncedSearch = newValue
                }
            }
    }

    /// Submenu listing every other project as a possible canonical.
    /// Selecting one fires a confirmation dialog (NOT the alias
    /// editor) — both paths are already known by the time the user
    /// drilled this far into the menu, so a tight Yes/No prompt is
    /// all the action needs. The shared `ProjectPathAliasManager.upsert`
    /// still runs cycle/self-alias validation; errors surface in the
    /// "Could not merge" alert.
    ///
    /// "Merge with others…" beneath the submenu opens the bulk-merge
    /// sheet with this row preselected as the canonical, for the
    /// "I've got 5+ derivative paths to fold into Pacer" case.
    ///
    /// Iterates the candidates built with the rows (`Shown.mergeCandidates`)
    /// rather than re-filtering every row per row — the previous shape was
    /// O(rows²) per table render, which was the dominant cause of scroll
    /// lag on a project list of any size.
    @ViewBuilder
    private func mergeIntoMenu(for row: ProjectRow, candidates: [ProjectRow]) -> some View {
        if row.path != ProjectDailyAggregate.unknownProjectPath
            && candidates.count > 1 {
            Menu("Merge into…") {
                ForEach(candidates) { other in
                    if other.path != row.path {
                        Button(other.displayName) {
                            pendingQuickMerge = QuickMerge(
                                source: row.path,
                                canonical: other.path
                            )
                        }
                    }
                }
            }
            Button("Merge others into this…") {
                bulkMergeDraft = BulkMergeDraft(
                    canonical: row.path,
                    sources: []
                )
            }
            .help("Open the bulk-merge dialog with this project preselected as the canonical.")
        }
    }

    /// The confirmation-dialog title. SwiftUI re-reads this whenever
    /// `pendingQuickMerge` changes, so keep it a pure derivation.
    private var quickMergePrompt: String {
        guard let m = pendingQuickMerge else { return "" }
        return "Merge \(pacerShortPath(m.source)) into \(pacerShortPath(m.canonical))?"
    }

    private func quickMerge(_ merge: QuickMerge) {
        let manager = ProjectPathAliasManager(context: modelContext)
        do {
            try manager.upsert(sourcePath: merge.source, canonicalPath: merge.canonical)
            pendingQuickMerge = nil
            aliasError = nil
            // Same as the bulk path: kick a scan cycle now so the
            // user doesn't sit waiting for the watcher backstop to
            // notice the alias-fingerprint drift.
            NotificationCenter.default.post(name: .pacerRequestImmediateScan, object: nil)
        } catch let error as ProjectPathAliasManager.AliasError {
            pendingQuickMerge = nil
            switch error {
            case .selfAlias:
                aliasError = "Source and canonical paths must be different."
            case .emptyPath:
                aliasError = "Both paths are required."
            case .wouldCreateCycle:
                aliasError = "That mapping would create a loop with an existing alias."
            }
        } catch {
            pendingQuickMerge = nil
            aliasError = error.localizedDescription
        }
    }

    private var noSearchMatchesState: some View {
        PacerCard {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass")
                        .foregroundStyle(.secondary)
                    Text("No projects match \u{201C}\(searchText)\u{201D}")
                        .font(.body)
                        .foregroundStyle(.secondary)
                }
                Text("Try clearing the filter or widening the time range.")
                    .font(.caption)
                    .foregroundStyle(.tertiary)
            }
        }
    }

    private var emptyState: some View {
        PacerCard {
            VStack(alignment: .leading, spacing: 6) {
                Text("No project activity in the selected range.")
                    .font(.body)
                    .foregroundStyle(.secondary)
                Text("Pacer reads `cwd` from each Claude Code JSONL line, so projects show up automatically as soon as you run Claude Code in a directory.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }

    /// The five projects with the largest share of the card's sort (cost by
    /// default), and the rest as one line: the shared donut card, with the
    /// columns every donut card has (Mix, Tokens, Cost, Share). Round 6 gave
    /// this one shares under Tokens and Cost, and the owner found it "lacking"
    /// beside the others. Clicking a title ranks the list by it and turns
    /// the ring to it. A line opens its project, as the table's rows do.
    private func topProjectsCard(_ shown: Shown) -> some View {
        let top = shown.top
        let rangeSince = self.rangeSince
        let onSelectProject = self.onSelectProject
        return PacerDonutListCard(
            "Top projects",
            data: top,
            labelTitle: "Project",
            accessibilityLabel: "Projects by \(top.donut.metric.title.lowercased())",
            onSort: onTopSort,
            onOpen: { row in onSelectProject(row.extra.path, row.extra.displayName, rangeSince) })
    }

    /// Every project, in the shared usage table as its own card: Tokens,
    /// Hit %, Out %, Cost, Last active and the Mix bar, seven columns with
    /// the label (`UsageColumn.defaults`); Sessions and the token parts
    /// are in the header's menu. Of its two columns of its own, Last active
    /// stays, as it does on Models: which projects are current reads at a
    /// glance, and the session count is one right-click away. Click a row for Project detail; right-click for
    /// collections, merges and copying. The range picker and the alias
    /// manager live in the page header, and the search field in the window
    /// toolbar (`.searchable` on the parent view).
    ///
    /// Round 3 put this table beside the Top projects donut in one card, and
    /// the owner found it very hard to read; the donut is its own card above
    /// again, and the table has the page's width.
    private func projectListCard(_ shown: Shown) -> some View {
        let tableRows = shown.tableRows
        return PacerTableCard("All projects", trailing: {
            Text("\(tableRows.count) project\(tableRows.count == 1 ? "" : "s")")
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
        }) {
            // A native table only realizes the rows in view, which is
            // what the `LazyVStack` here used to buy: a long project
            // list does not build every row's context menu up front.
            PacerUsageTable(
                rows: tableRows,
                // The full-width list's own layout, as it was before round 3
                // put it beside the donut (under "projects.list"). A width
                // saved in another window size is refitted to this one.
                tableId: "projects",
                labelTitle: "Project",
                sort: sort,
                onSort: onSort,
                onOpen: { row in
                    onSelectProject(row.extra.path, row.extra.displayName, rangeSince)
                },
                extraColumns: {
                    PacerUsageColumns.extra(ProjectRow.sessionsColumn, title: "Sessions",
                                            of: ProjectRow.self,
                                            minWidth: 28, idealWidth: 58,
                                            visibleByDefault: false) { row in
                        Text("\(row.extra.sessionCount)")
                            .font(.system(size: 12))
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                            .lineLimit(1)
                    }
                    PacerUsageColumns.extra(ProjectRow.lastActiveColumn, title: "Last active",
                                            of: ProjectRow.self,
                                            minWidth: 36, idealWidth: 70) { row in
                        // Judged against the clock, so it needs one: on an
                        // idle machine nothing else redraws the list, and
                        // "2 min ago" stayed put. The shared minute clock,
                        // held while every display sleeps (#428).
                        PacerMinuteTimeline { now in
                            Text(pacerRelative(row.extra.lastActive, now: now))
                                .help(pacerRelativeExact(row.extra.lastActive))
                                .font(.system(size: 11))
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    }
                },
                labelAccessory: { row in
                    ProjectStatusBadge(state: row.extra.status)
                    membershipDots(for: row.extra.path, in: shown)
                },
                rowMenu: { row in
                    projectMenu(for: row.extra, in: shown)
                })
        }
    }

    @ViewBuilder
    private func projectMenu(for row: ProjectRow, in shown: Shown) -> some View {
        Button("Open project") {
            onSelectProject(row.path, row.displayName, rangeSince)
        }
        if row.path != ProjectDailyAggregate.unknownProjectPath {
            Button("Reveal in Finder") {
                NSWorkspace.shared.activateFileViewerSelecting(
                    [URL(fileURLWithPath: row.path)]
                )
            }
        }
        Divider()
        if !shown.data.collections.isEmpty {
            addToCollectionMenu(for: row, in: shown)
        }
        mergeIntoMenu(for: row, candidates: shown.mergeCandidates)
        Divider()
        Button("Copy path") {
            pacerCopyToPasteboard(row.path)
        }
        Button("Copy display name") {
            pacerCopyToPasteboard(row.displayName)
        }
    }

    // MARK: - Collections (inline in the Projects tab)

    /// Horizontal filter bar: "All" + one chip per collection (with its
    /// rolled-up total). Selecting a chip scopes the donut + table to that
    /// collection. The control is shared with History (`PacerCollectionFilterBar`).
    private func collectionFilterBar(_ shown: Shown?) -> some View {
        PacerCollectionFilterBar(
            chips: (shown?.data.rollups ?? []).map {
                .init(id: $0.id, name: $0.name,
                      hue: pacerCollectionColor(seed: $0.colorSeed, hex: $0.colorHex),
                      cost: $0.totals.cost)
            },
            selection: collectionFilter,
            onSelect: { collectionFilterBinding.wrappedValue = $0 },
            onNew: onNewCollection,
            onManage: onManageCollections)
    }

    /// When a collection is scoped, a slim summary: hue + name + totals +
    /// Edit + clear. The donut and table below are already filtered to it.
    @ViewBuilder
    private func scopeHeader(_ shown: Shown?) -> some View {
        if let r = shown?.data.rollups.first(where: { $0.id == collectionFilter }) {
            let hue = pacerCollectionColor(seed: r.colorSeed, hex: r.colorHex)
            HStack(spacing: 10) {
                Circle().fill(hue).frame(width: 10, height: 10)
                Text(r.name).font(.system(size: 15, weight: .semibold))
                Text("\(r.memberCount) project\(r.memberCount == 1 ? "" : "s") · \(pacerCost(r.totals.cost)) · \(pacerTokens(r.totals.tokens.all))")
                    .font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("Edit collection") { onEditCollection(r.id) }
                    .pacerDenseControl()
                Button {
                    collectionFilterBinding.wrappedValue = ""
                } label: { Label("All projects", systemImage: "xmark.circle.fill") }
                    .pacerDenseControl().buttonStyle(.borderless)
            }
            .padding(.horizontal, 12).padding(.vertical, 8)
            .background(
                RoundedRectangle(cornerRadius: 8, style: .continuous).fill(hue.opacity(0.08))
            )
        }
    }

    /// When the scoped collection nests others, its total broken down by
    /// sub-collection (+ a "directly added" bucket), so nesting carries
    /// proportional meaning, not just bulk-add convenience. Read with the
    /// rows (`ProjectsReadData.compositions`), not derived per body pass.
    private func compositionCard(_ comp: ProjectsReadData.Composition) -> some View {
        let maxShare = comp.parts.map(\.share).max() ?? 1
        return PacerCard("Made up of") {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(comp.parts) { r in
                    let hue = r.isDirect
                        ? Color.secondary
                        : pacerCollectionColor(seed: r.colorSeed ?? r.name, hex: r.colorHex)
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 8) {
                            Circle().fill(hue).frame(width: 8, height: 8)
                            Text(r.name)
                                .font(.callout)
                                .foregroundStyle(r.isDirect ? .secondary : .primary)
                            Spacer(minLength: 8)
                            Text("\(SafeInt.value((r.share * 100), rounding: .toNearestOrAwayFromZero))%")
                                .font(.system(size: 12, weight: .semibold)).monospacedDigit()
                            Text(pacerCost(r.cost))
                                .font(.caption).foregroundStyle(.secondary).monospacedDigit()
                                .frame(width: 64, alignment: .trailing)
                        }
                        GeometryReader { geo in
                            RoundedRectangle(cornerRadius: 2, style: .continuous)
                                .fill(hue.opacity(0.55))
                                .frame(width: maxShare > 0 ? geo.size.width * (r.share / maxShare) : 0, height: 5)
                        }
                        .frame(height: 5)
                    }
                }
            }
        } footer: {
            if comp.overlaps {
                Text("Sub-collections share some projects, so their percentages add up to more than 100%.")
            }
        }
    }

    /// Membership provenance for a project row — a small cluster of
    /// collection-colored dots (names on hover), excluding the one
    /// currently scoped. Dots instead of name-pills keep the leaderboard
    /// from getting busy. Scoping is done from the filter bar.
    @ViewBuilder
    private func membershipDots(for path: String, in shown: Shown) -> some View {
        let ids = (shown.data.membership[path] ?? []).filter { $0 != collectionFilter }
        if !ids.isEmpty {
            let byID = shown.collectionsByID
            let names = ids.compactMap { byID[$0]?.name }
            HStack(spacing: 3) {
                ForEach(ids.prefix(5), id: \.self) { id in
                    if let c = byID[id] {
                        Circle()
                            .fill(pacerCollectionColor(seed: c.colorSeed, hex: c.colorHex))
                            .frame(width: 6, height: 6)
                    }
                }
            }
            .help(names.count == 1 ? "In \(names[0])" : "In \(names.joined(separator: ", "))")
        }
    }

    /// Context-menu submenu to tag a project into a collection (distinct
    /// from the destructive "Merge into…"). A checkmark marks collections
    /// the project already belongs to.
    @ViewBuilder
    private func addToCollectionMenu(for row: ProjectRow, in shown: Shown) -> some View {
        if row.path != ProjectDailyAggregate.unknownProjectPath {
            Menu("Add to collection") {
                ForEach(shown.data.collections) { c in
                    let isMember = (shown.data.membership[row.path] ?? []).contains(c.id)
                    Button {
                        toggleMembership(row.path, c.id, isMember: isMember)
                    } label: {
                        if isMember {
                            Label(c.name, systemImage: "checkmark")
                        } else {
                            Text(c.name)
                        }
                    }
                }
                Divider()
                Button("New collection…") { onNewCollection() }
            }
        }
    }

    /// The collections are fetched here, on the click: the page holds no
    /// `@Query` on them (#573), and the edit needs the stored objects.
    private func toggleMembership(_ path: String, _ collectionID: String, isMember: Bool) {
        let all = (try? modelContext.fetch(FetchDescriptor<ProjectCollection>(sortBy: ProjectsRead.collectionOrder))) ?? []
        guard let c = all.first(where: { $0.id == collectionID }) else { return }
        if isMember {
            let byID = Dictionary(all.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
            let known = (shown?.allRows ?? []).map(\.path)
            let viaRuleOrChild = CollectionResolver.resolve(collectionID, collections: byID, knownPaths: known)
                .contains(path) && !c.includePaths.contains(path)
            // If it's in via a rule/child, removing the manual include
            // isn't enough — but for the common manual case just drop it.
            CollectionsMutator.removeProject(path, from: c, stillMatchesViaRuleOrChild: viaRuleOrChild)
        } else {
            CollectionsMutator.addProject(path, to: c)
        }
        try? modelContext.save()
        // The page reads again on this (the read's key), with the dots and the
        // checkmarks as saved.
        CollectionsWriteSignal.shared.saved()
        NotificationCenter.default.post(name: .pacerRequestImmediateScan, object: nil)
    }

}

/// The last read the Projects page drew, and its folders' existence, kept for
/// the process like the page's search and collection (`ProjectsPageState`):
/// the page is built again on every visit to the tab and at midnight, and it
/// opens on this read when it is for the same scope and range, while a fresh
/// one runs, rather than on the placeholder.
///
/// Not observable: it is read once, as a page is built, and nothing redraws
/// when it changes.
@MainActor
private enum ProjectsKeptRead {
    static var last: ProjectsContent.Shown?
    static var exists: [String: Bool] = [:]
}
