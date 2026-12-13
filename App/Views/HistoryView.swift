import SwiftUI
import SwiftData
import Charts
import PacerCore
import PacerUI

/// "All time" view — lifetime totals, monthly trend, the activity
/// heatmap, and most expensive days. Reads from `DailyAggregate` (the
/// canonical roll-up; pre-summed, so no per-row cost calc here).
///
/// Order: range summary (with its cost breakdown) → 26-week heatmap →
/// monthly bar chart → top expensive days table.
///
/// A single time-range picker in the page header scopes the
/// range-aware cards (LifetimeSummary, TopDays). HeatmapCard and
/// MonthlyChartCard ignore it — they're convention-driven windows
/// (52 weeks / 12 months) where the fixed scope IS the card's
/// purpose. The single picker replaces the two independent pickers
/// the cards each carried previously, which let the two card scopes
/// drift apart (top "Last 90 days", bottom "Lifetime") in ways that
/// felt like one picker was controlling the other.
struct HistoryView: View {
    @State private var modalRoot: PacerModalDestination?
    /// Read here so a scope change reaches the cards' read key and rebuilds
    /// the cards that count with the scope they were built for.
    @State private var scope = UsageScope.shared

    @AppStorage("pacer.history.range", store: PacerSettings.store)
    private var rangeRaw: String = TimeRange.all.rawValue

    private var range: TimeRange { TimeRange(rawValue: rangeRaw) ?? .all }
    private var rangeBinding: Binding<TimeRange> {
        Binding(get: { range }, set: { rangeRaw = $0.rawValue })
    }

    var body: some View {
        // Read in this body and captured below, not read inside
        // `PageScaffold`'s stored content closure. See `ProjectsView.body`
        // (#140). The collections, their selection and the writes the reads
        // follow are read by `HistoryCards` instead, so a write re-runs only
        // that child, not the page.
        let range = self.range, scopeAccountId = scope.accountId
        PageScaffold(
            "History",
            subtitle: "Totals, activity, and your most expensive days.",
            trailing: {
                Picker("Time range", selection: rangeBinding) {
                    ForEach(TimeRange.allCases) { r in
                        Text(r.shortLabel).tag(r)
                    }
                }
                .pickerStyle(.segmented)
                .pacerDenseControl()
                .labelsHidden()
            }
        ) {
            HistoryCards(range: range, scopeAccountId: scopeAccountId) { dayKey in
                Log.write("Navigation", "open day \(dayKey)")
                modalRoot = .day(date: dayKey)
            }
        }
        .pacerModalNavigation(modalRoot, root: $modalRoot)
    }
}

/// The page's cards and the collection lens over them (#200). Split from
/// `HistoryView` so the reads and their state belong to the view that draws
/// from them.
///
/// **No `@Query`** (#577). Every card read the daily rollups through a pair
/// of them, the heatmap its sessions through two more, three cards the
/// scan-meta probe and this view the collections: SwiftData re-ran each on the
/// main thread after every save of the store, with every display asleep too.
/// Now three reads run off the main actor on gated signals, each keyed in
/// this `body`:
///
/// - the account rollups for All (`HistoryReadKey`: scope, window, day,
///   writes), one read for all four cards;
/// - a collection's rows (`CollectionHistoryReadKey`), as before #577;
/// - the collections the chips show (`CollectionsWriteSignal`, which every
///   collection save bumps).
private struct HistoryCards: View {
    let range: TimeRange
    let scopeAccountId: String?
    let openDay: (String) -> Void

    /// The collection scope is the Projects tab's: one selection, so the two
    /// pages are always looking through the same lens. Read in `body`.
    @State private var page = ProjectsPageState.shared
    @Environment(\.modelContext) private var modelContext
    @State private var collectionsSheet: ProjectsView.CollectionsSheetRequest?
    /// What the cards draw from: All, or the collection read that landed last.
    /// It moves only when a read lands (or All is picked), so a switch keeps
    /// the cards on screen with the old numbers until the new ones arrive
    /// (`CollectionHistoryShown`).
    @State private var shown: CollectionHistoryShown
    /// Which reads reach `shown`. Never read in `body`.
    @State private var reads = CollectionHistoryReads()
    /// The collections, as the chips show them, newest first; nil until the
    /// first read lands.
    @State private var collections: [ProjectsReadData.CollectionSummary]?
    /// Which collections read is shown. Never read in `body`.
    @State private var collectionReads = DashboardReadLedger<UInt64>()
    /// The account rollups the cards draw with All picked; nil until the first
    /// read lands. Kept current while a collection is picked too, so going
    /// back to All draws at once.
    @State private var rollups: HistoryRollupData?
    /// Which rollups read is shown. Never read in `body`.
    @State private var rollupReads = DashboardReadLedger<HistoryReadKey>()
    /// The keys of the reads in flight. The modifiers below are on a `Group`,
    /// so each of its members runs their tasks (which keeps the reads going
    /// while any card is on screen in the lazy stack); these make that one
    /// read between them, not one each. Never read in `body`.
    @State private var rollupInFlight: HistoryReadKey?
    @State private var collectionsInFlight: UInt64?
    /// The first frame's main-thread reads have run. `.onAppear` is on the
    /// `Group`, so it runs again for every member that appears later (the
    /// spinner after a failed read, a card scrolled back into the lazy stack):
    /// without this, each found nothing shown and read on the main thread
    /// again. Never read in `body`.
    @State private var firstFrameRead = false

    /// How long a failed rollups read waits before its one retry.
    private static let rollupRetryDelay: Duration = .seconds(2)

    init(range: TimeRange, scopeAccountId: String?, openDay: @escaping (String) -> Void) {
        self.range = range
        self.scopeAccountId = scopeAccountId
        self.openDay = openDay
        // Used only when the page is built (a tab switch back to History), and
        // only for the view it was read for (`CollectionHistoryShown.drawn`).
        _shown = State(initialValue: .fresh(kept: CollectionHistoryKeptRead.last))
    }

    /// What one read has to cover: the longest window any card shows (the
    /// monthly chart's 13 months, the heatmap's 52 weeks), or all time when
    /// the range is. A range inside it needs no new read.
    private static func windowSince(_ range: TimeRange) -> Date? {
        HistoryRead.windowSince(range.since, now: PacerClock.now)
    }

    /// Every input the scoped read is built from; any change re-runs it
    /// (`.task(id:)`), including a write (`SampleWriteSignal`), a project
    /// re-attribution that wrote no samples (a merge) and an edit to the
    /// collections (their members and rules decide the projects). With All
    /// selected nothing is read, so the key is constant: the writes are not
    /// even looked at.
    private func makeLoadKey(_ view: CollectionHistoryData.Key) -> CollectionHistoryReadKey {
        guard !view.collectionId.isEmpty else { return CollectionHistoryReadKey(view: view) }
        let signal = SampleWriteSignal.shared
        return CollectionHistoryReadKey(
            view: view,
            writes: signal.dashboardGeneration,
            attributions: signal.attributionDashboardGeneration,
            collections: CollectionsWriteSignal.shared.generation)
    }

    var body: some View {
        let selected = page.collectionFilter
        let collections = self.collections
        // A collection deleted while selected falls back to All. Until the
        // first collections read lands the selection is trusted: a page
        // opening on a collection must not draw All's cards first.
        let filter = collections.map { list in list.contains { $0.id == selected } ? selected : "" } ?? selected
        let windowSince = Self.windowSince(range)
        let scopeAccountId = self.scopeAccountId
        let view = CollectionHistoryData.Key(
            collectionId: filter, accountId: scopeAccountId, since: windowSince.map(TokenSample.formatDate))
        let loadKey = makeLoadKey(view)
        // Read here, so a write, a scope or range change, midnight or a
        // collection edit re-runs this body and the task keyed on it.
        let rollupKey = HistoryReadKey(view: .init(account: scopeAccountId, since: view.since))
        let collectionsKey = CollectionsWriteSignal.shared.generation
        // While a collection's read is in flight this is what was drawn before
        // it (All, or the previous collection): the cards stay, with the old
        // numbers, and take the new ones in place when the read lands. Only a
        // page that has drawn nothing yet has nothing to keep.
        let drawn = shown.drawn(selected: view)
        let data = drawn.collection
        // The account rollups reach the cards only while they draw All, so a
        // rollups read landing under a collection redraws none of them.
        let all = data == nil ? rollups : nil
        let chips: [PacerCollectionFilterBar.Chip] = (collections ?? []).map {
            .init(id: $0.id, name: $0.name,
                  hue: pacerCollectionColor(seed: $0.colorSeed, hex: $0.colorHex), cost: nil)
        }
        let range = self.range
        let openDay = self.openDay
        let waiting: Bool = {
            if case .placeholder = drawn { return true }
            if case .all = drawn { return all == nil }
            return false
        }()
        Group {
            PacerCollectionFilterBar(
                chips: chips, selection: filter,
                onSelect: { page.collectionFilter = $0 },
                onNew: { collectionsSheet = .init(mode: .new) },
                onManage: { collectionsSheet = .init(mode: .manage) })
            if waiting {
                ProgressView().controlSize(.small).frame(maxWidth: .infinity, minHeight: 120)
            } else {
                // The same four cards for All and for every collection, so a
                // switch hands them new rows rather than building new cards:
                // none of them keys its identity on the collection.
                LifetimeSummaryCard(range: range, collection: data, all: all)
                HeatmapCard(collection: data, all: all) { openDay($0) }
                MonthlyChartCard(collection: data, all: all)
                TopDaysCard(range: range, collection: data, all: all) { openDay($0) }
            }
        }
        // The first frame draws the chips and All's cards, as the `@Query`s
        // did: both read here once, on the main thread. Every later read is
        // off it, in the tasks below, a failed one's retry included.
        .onAppear {
            guard !firstFrameRead else { return }
            firstFrameRead = true
            let container = modelContext.container
            if collectionReads.shown == nil, let ticket = collectionReads.begin(collectionsKey),
               let list = HistoryRead.collections(in: ModelContext(container)),
               collectionReads.land(ticket, sameView: { _, _ in true }) {
                self.collections = list
            }
            if rollupReads.shown == nil, let ticket = rollupReads.begin(rollupKey),
               let read = rollupKey.loadNow(container), rollupReads.land(ticket) {
                rollups = read
            }
        }
        // A collection edit (`CollectionsWriteSignal`). A read that fails
        // keeps the chips shown: it says nothing about the collections.
        .task(id: collectionsKey) {
            guard collectionsInFlight != collectionsKey,
                  let ticket = collectionReads.begin(collectionsKey) else { return }
            collectionsInFlight = collectionsKey
            let read = await HistoryRead.collections(modelContext.container)
            if collectionsInFlight == collectionsKey { collectionsInFlight = nil }
            guard let list = read, collectionReads.land(ticket, sameView: { _, _ in true }) else { return }
            if list != self.collections { self.collections = list }
        }
        // The account rollups: the scope, the window, the day and the gated
        // write signal. A read is dropped only when a newer one landed or the
        // scope or window moved on, never because a newer write arrived (a
        // burst of scans faster than a read would otherwise hold the cards).
        .task(id: rollupKey) {
            await readRollups(rollupKey, container: modelContext.container)
        }
        .task(id: loadKey) {
            if let drawnNow = shown.recordingDrawn(loadKey.view) { shown = drawnNow }
            guard let ticket = reads.begin(loadKey) else { return }
            var loaded: CollectionHistoryData?
            if !loadKey.isAll {
                if CollectionHistoryReadHold.isHeld {
                    // A render caught mid-switch (`LiveRenderMode`): no read,
                    // and a note of what the page drew instead.
                    CollectionHistoryReadHold.drawnWhileHeld = shown.drawn(selected: loadKey.view)
                    return
                }
                let container = modelContext.container
                // Its own context, off the main actor: a lifetime of
                // project-day rows each decode a split by model.
                let view = loadKey.view
                loaded = await RenderReadiness.task("history.collection", priority: .utility) {
                    CollectionHistory.load(
                        container: container, collectionId: view.collectionId,
                        accountId: view.accountId, since: windowSince)
                }.value
            }
            // No `Task.isCancelled` check: a scan landing mid-read cancels this
            // task, and the read it started is still this view's data. Whether
            // it is drawn is the ledger's call (newest wins; another view's is
            // dropped), not the cancellation's.
            guard let next = reads.land(ticket, loaded, over: shown) else { return }
            shown = next
            if case .collection(let d) = next { CollectionHistoryKeptRead.last = d }
        }
        .sheet(item: $collectionsSheet) { request in
            switch request.mode {
            case .manage:        CollectionsManager()
            case .new:           CollectionsManager(startNew: true)
            case .edit(let id):  CollectionsManager(editCollectionID: id)
            }
        }
    }

    /// One account rollups read for `key`, off the main thread.
    ///
    /// A failure keeps this view's rows, never another scope's under this
    /// one's name (`DashboardReadLedger.failed`; cleared, the spinner shows),
    /// and is tried once more after a pause: off the main thread like every
    /// read after the first frame. The next key change reads again anyway.
    private func readRollups(_ key: HistoryReadKey, container: ModelContainer, retry: Bool = false) async {
        guard rollupInFlight != key, let ticket = rollupReads.begin(key) else { return }
        rollupInFlight = key
        let loaded = await key.load(container)
        if rollupInFlight == key { rollupInFlight = nil }
        guard let read = loaded else {
            if rollupReads.failed(ticket) { rollups = nil }
            if !retry { retryRollups(key, container: container) }
            return
        }
        if rollupReads.land(ticket) { rollups = read }
    }

    /// The one retry of a failed rollups read. Not in the view's task: that
    /// belongs to whichever member of the `Group` started the read, and a
    /// failure that clears the rows takes the cards away, cancelling a pause
    /// in their task.
    private func retryRollups(_ key: HistoryReadKey, container: ModelContainer) {
        Task {
            try? await Task.sleep(for: Self.rollupRetryDelay)
            // Only while this key is still the one asked for.
            guard rollupReads.wanted == key else { return }
            await readRollups(key, container: container, retry: true)
        }
    }
}

/// The last collection read History drew, kept for the process like the
/// selection itself (`ProjectsPageState`): the History page is built again on
/// every visit to the tab, and a page opening on a collection drew the
/// placeholder until its read landed, every time. It now opens on this read
/// when it is for the same view, while a fresh one runs.
///
/// Not observable: it is read once, as a page is built, and nothing redraws
/// when it changes.
@MainActor
enum CollectionHistoryKeptRead {
    static var last: CollectionHistoryData?
}

/// Diagnostic only, for `LiveRenderMode`'s `historySwitch` page: while held,
/// History starts no collection read, so a render catches the page
/// mid-switch, and notes what it drew instead. Never set in the user's app.
@MainActor
enum CollectionHistoryReadHold {
    static var isHeld = false
    /// What History drew for the selection whose read was held.
    static var drawnWhileHeld: CollectionHistoryShown.Drawn?
}

// MARK: - Range-scoped summary

/// The range's summary — the shared `PacerSummaryCard`, as the detail
/// modals open on — re-scoped by the page-level range. Range comes from
/// `HistoryView`'s single `@AppStorage` so changing it affects this
/// card and `TopDaysCard` together.
///
/// Card vs Content split: the inner Content takes the range and the scope
/// as init arguments and counts the range's projects and sessions with them,
/// so `.id` builds a new copy when either changes rather than leave one
/// counting the old range or account. Its rows come from the page's one read
/// (`HistoryReadKey`), sliced to the range here.
private struct LifetimeSummaryCard: View {
    @State private var scope = UsageScope.shared
    let range: TimeRange
    let collection: CollectionHistoryData?
    /// The account rollups, when the page draws All.
    let all: HistoryRollupData?

    var body: some View {
        // The `.id()` value is prefixed per-card so it can't collide
        // with another `.id(range)` sibling in the same LazyVStack.
        // Without the prefix, SwiftUI's identity system treated this
        // card and TopDaysContent (which also re-init on range change)
        // as the same view and dropped one — the bottom of the page
        // was just empty space where TopDays should have rendered.
        //
        // Not the collection: a switch hands this card new rows (the
        // fingerprint and serial triggers below), it does not build a new
        // card. Keyed on it, every switch tore the card down and drew a new
        // one, its counts back to "—" until they were read again.
        LifetimeSummaryContent(range: range, scopeAccountId: scope.accountId, collection: collection, all: all)
            .id("lifetime-summary-\(range.rawValue)-\(scope.accountId ?? "all")")
    }
}

private struct LifetimeSummaryContent: View {
    let range: TimeRange
    /// The range's start and the account, as this copy was built with them:
    /// the Projects and Sessions counts fetch with these. Both are in the
    /// parent's `.id`, so a change builds a new copy rather than leaving
    /// this one counting the old range or account.
    private let since: Date?
    private let scopeAccountId: String?
    /// A collection's rows, when History is scoped to one (#200).
    private let collection: CollectionHistoryData?
    /// The account rollups over the page's window, when it draws All: read
    /// off the main actor on the gated write signal (`HistoryReadKey`, #577).
    /// A new read is the counts' refresh trigger too, where the scan-meta
    /// `@Query` was.
    private let all: HistoryRollupData?

    @Environment(\.modelContext) private var modelContext

    /// Projects and sessions in the range, from the project-day and session
    /// rollups (`RangeActivityCounts`). A `@Query` over either table would
    /// re-read every row in range on every store save; sessions are a SQL
    /// COUNT instead, and projects — which need the rows themselves — are
    /// read off the main actor, and only when the range's project-day count
    /// moved or attribution changed.
    private struct ActivityCounts: Equatable {
        var sessions: Int?
        var projects: Int?
        /// The project-day count the projects read last ran at.
        var projectDays: Int?
    }
    @State private var counts = ActivityCounts()
    /// One counts read at a time; a trigger during one asks for another
    /// after it, rather than starting a second detached read beside it. So
    /// reads land in the order they were asked, and an older one never lands
    /// over a newer one. Never read in `body`.
    @State private var countsLoading = false
    @State private var countsRerun = false
    /// The next read counts the projects whatever the project-day count says
    /// (a new copy of the card, a merge, back from a collection). Never read
    /// in `body`.
    @State private var projectsForced = false
    /// Whether `counts` was last filled from a collection's read. This card
    /// lives through a switch between All and a collection, and an All
    /// projects read started before the switch must not land over the
    /// collection's count. Never read in `body`.
    @State private var countsFromCollection = false

    /// The range's rows: the collection's, or the account rollups'. Either
    /// read covers the page's longest window, so this range is a slice.
    private var aggregates: [DailyRow] {
        guard let rows = collection?.rows ?? all?.rows else { return [] }
        guard let since else { return rows }
        let cutoff = TokenSample.formatDate(since)
        return rows.filter { $0.date >= cutoff }
    }

    init(range: TimeRange, scopeAccountId: String? = nil, collection: CollectionHistoryData? = nil,
         all: HistoryRollupData? = nil) {
        self.range = range
        self.since = range.since
        self.scopeAccountId = scopeAccountId
        self.collection = collection
        self.all = all
    }

    /// What the card draws, derived from the range's rows (`refreshSummary`),
    /// not in `body`: the strip walks every day of the range.
    private struct Summary {
        var breakdown = CostBreakdown.zero
        var distinctDays = 0
        var distinctModels = 0
        var activity = PeriodActivity.empty
        var span: String?
        var axis: [PacerActivityStrip.AxisLabel] = []
        var cellHelp: [String] = []
    }
    @State private var cachedSummary: Summary?

    /// Changes whenever a row the summary is built from changes: a new day
    /// or model (count), a new turn (tokens, cost), a re-price (cost). A
    /// scope or range change builds a new copy of this view (the parent's
    /// `.id`), which draws the previous scope's rows until that scope's read
    /// lands (`view`); the page is rebuilt at midnight, so "today" cannot move
    /// under it.
    private struct RowsFingerprint: Equatable {
        var count = 0
        var tokens: Int64 = 0
        var cost = 0.0
        /// Which read of a collection this was built from.
        var serial: UUID?
        /// Which scope and window the account rollups were read for.
        var view: HistoryReadKey.View?
    }

    private var rowsFingerprint: RowsFingerprint {
        var f = RowsFingerprint()
        f.serial = collection?.serial
        f.view = all?.view
        for row in aggregates {
            f.count += 1
            f.tokens += row.tokens.all
            f.cost += row.totalCostUSD
        }
        return f
    }

    /// The range's cost by part (#225), its days and models, and its strip:
    /// every day from the range's first (`TimeRange.since`, exactly the
    /// range's N days; over all time, the first active day) to today, each
    /// one's height what that day cost. The rows are the daily rollup the
    /// rest of the card is summed from, so the strip and the big figure are
    /// the same dollars.
    private static func derive(_ rows: [DailyRow], since: Date?) -> Summary {
        var s = Summary()
        var costByDay: [String: Double] = [:]
        var models = Set<String>()
        for row in rows {
            s.breakdown += row.costBreakdown
            costByDay[row.date, default: 0] += row.totalCostUSD
            models.insert(row.model)
        }
        let dates = Set<String>(costByDay.keys)
        s.distinctDays = dates.count
        s.distinctModels = models.count
        let today: String = PacerToday.shared.key
        guard let start = since.map(TokenSample.formatDate) ?? dates.min() else { return s }
        let end: String = max(today, dates.max() ?? today)
        let activity = PeriodActivity.days(active: dates, cost: costByDay, from: start, through: end)
        let year: Int = Calendar.current.component(.year, from: PacerClock.now)
        s.activity = activity
        s.span = pacerActivitySpan(activity) { pacerFactDay($0, currentYear: year) }
        s.axis = pacerDayAxis(activity, today: today, currentYear: year)
        s.cellHelp = pacerActivityCellHelp(activity, currentYear: year)
        return s
    }

    private func refreshSummary() {
        cachedSummary = Self.derive(aggregates, since: since)
    }

    /// "1,284"; "—" until the first read lands.
    private static func count(_ n: Int?) -> String {
        n.map { $0.formatted() } ?? "—"
    }

    private var cardTitle: String {
        switch range {
        case .sevenDays:  return "Last 7 days"
        case .thirtyDays: return "Last 30 days"
        case .ninetyDays: return "Last 90 days"
        case .oneYear:    return "Last 12 months"
        case .all:        return "Lifetime"
        }
    }

    var body: some View {
        // The cached summary, or on the first frame (before `.onAppear` has
        // run) the same summary built once here, so the card opens full
        // rather than flashing empty on every range switch.
        let summary = cachedSummary ?? Self.derive(aggregates, since: since)
        // Read here and handed down, not read inside `PacerCard`'s stored
        // closures, so a count landing redraws this view (#140).
        let counts = self.counts
        let fingerprint = rowsFingerprint
        Group {
            if summary.distinctDays == 0 {
                PacerCard(cardTitle) {
                    Text(range == .all
                         ? "No history yet — start using Claude Code and Pacer will catch up."
                         : "No activity in this range. Try widening the time window.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            } else {
                // The shared summary card, as Day and Project detail open on.
                // The breakdown, a card of its own here until round 6, is in
                // it, as it is in theirs.
                PacerSummaryCard(cardTitle, model: PacerSummaryModel(
                    breakdown: summary.breakdown,
                    stats: [
                        PacerSummaryFact("sessions", Self.count(counts.sessions)),
                        PacerSummaryFact("projects", Self.count(counts.projects)),
                        PacerSummaryFact("models", "\(summary.distinctModels)"),
                    ],
                    activity: summary.activity,
                    span: summary.span,
                    axis: summary.axis,
                    cellHelp: summary.cellHelp))
            }
        }
        .onAppear {
            refreshSummary()
            refreshCounts(force: true)
        }
        .onChange(of: fingerprint) { _, _ in refreshSummary() }
        // A new rollups read: a scan wrote turns (or the day moved), so the
        // range's sessions and project-days may have too.
        .onChange(of: all?.serial) { _, _ in refreshCounts(force: false) }
        .onChange(of: collection?.serial) { _, _ in refreshCounts(force: true) }
        // A merge can fold one project into another without changing how
        // many project-day rows there are, so it re-reads regardless.
        .onReceive(ViewRefreshGate.shared.scanCycles) { note in
            guard let summary = note.object as? ScanCycleSummary,
                  summary.projectAttributionChanged else { return }
            refreshCounts(force: true)
        }
    }

    /// Sessions every time (one COUNT); projects when the range's
    /// project-day rows moved, or when `force`. A project new to the range
    /// always brings a project-day row with it.
    ///
    /// All's counts are read off the main thread (`loadCounts`), as every
    /// History read after the first frame is (#577). The one exception is a
    /// copy of the card with no sessions count yet: that COUNT runs here, so
    /// the card does not open on "—" for it and shift when it lands.
    private func refreshCounts(force: Bool) {
        if let collection {
            // From the collection's own read: its sessions and the projects with
            // a day in the range. No rollup walk, so nothing to load off-main.
            if !countsFromCollection { countsFromCollection = true }
            let start = RangeActivityCounts.dayStart(since)
            let cutoff = since.map(TokenSample.formatDate)
            counts.sessions = collection.sessions.filter { start == nil || $0.lastSeenAt >= start! }.count
            counts.projects = Set(collection.projectDays
                .filter { cutoff == nil || $0.date >= cutoff! }.map(\.path)).count
            return
        }
        // Back from a collection, its projects count stays on screen until All's
        // read lands (`force` is set on the switch), rather than "—".
        if countsFromCollection { countsFromCollection = false }
        if counts.sessions == nil {
            counts.sessions = RangeActivityCounts.sessions(
                modelContext, since: since, accountId: scopeAccountId)
        }
        if force { projectsForced = true }
        loadCounts()
    }

    /// What one off-main counts read found. `projects` is nil when the
    /// project-day count had not moved, so the projects were not read.
    private struct AllCounts: Sendable {
        var sessions: Int
        var projectDays: Int
        var projects: Int?
    }

    private func loadCounts() {
        guard !countsLoading else {
            countsRerun = true
            return
        }
        countsLoading = true
        let container = modelContext.container
        let since = self.since, account = scopeAccountId
        // Forced, no count matches, so the projects are read.
        let shownDays: Int? = projectsForced ? nil : counts.projectDays
        projectsForced = false
        Task {
            // Its own context, off the main actor. The projects only when the
            // range's project-day rows moved: reading a lifetime of them
            // faults every one.
            let read = await RenderReadiness.task("history.counts", priority: .utility) {
                let context = ModelContext(container)
                let sessions = RangeActivityCounts.sessions(context, since: since, accountId: account)
                let days = RangeActivityCounts.projectDays(context, since: since, accountId: account)
                let projects: Int? = days == shownDays
                    ? nil : RangeActivityCounts.projects(context, since: since, accountId: account)
                return AllCounts(sessions: sessions, projectDays: days, projects: projects)
            }.value
            // All's counts: a collection drawn since it began has its own.
            if !countsFromCollection {
                counts.sessions = read.sessions
                counts.projectDays = read.projectDays
                if let projects = read.projects { counts.projects = projects }
            }
            countsLoading = false
            if countsRerun {
                countsRerun = false
                // Going back to All asks again (`force`), so none is lost.
                if !countsFromCollection { loadCounts() }
            }
        }
    }
}

// MARK: - Monthly bar chart

private struct MonthlyChartCard: View {
    /// A collection's rows, when History is scoped to one (#200).
    private let collection: CollectionHistoryData?
    /// The account rollups, when the page draws All: read off the main actor
    /// on the gated write signal (`HistoryReadKey`, #577).
    private let all: HistoryRollupData?
    /// The chart's 12-month display window, with 13 months of leeway for any
    /// partial first month inside its leftmost bar. Both reads cover it.
    private let cutoffString: String

    private var aggregates: [DailyRow] {
        (collection?.rows ?? all?.rows ?? []).filter { $0.date >= cutoffString }
    }

    init(collection: CollectionHistoryData? = nil, all: HistoryRollupData? = nil) {
        self.collection = collection
        self.all = all
        self.cutoffString = TokenSample.formatDate(
            Calendar.current.date(byAdding: .month, value: -13, to: Date()) ?? .distantPast
        )
    }

    /// Each month's bar, with its breakdown and top models precomputed for
    /// the hover card, and the header's total.
    @State private var cachedMonthly: [PacerChartBucket] = []
    @State private var cachedTotal: Double = 0

    private var monthly: [PacerChartBucket] { cachedMonthly }

    /// Roll the days up into months, once per read (a write, a scope switch,
    /// a collection) rather than on every body render.
    private func refreshMonthly() {
        var builder = PacerChartBucketBuilder()
        for row in aggregates {
            guard let month = PacerChartBucket.monthKey(row.date) else { continue }
            builder.add(month, row.costBreakdown, model: row.model)
        }
        cachedMonthly = builder.buckets(last: 12)
        cachedTotal = cachedMonthly.reduce(0) { $0 + $1.total }
    }

    var body: some View {
        let total = cachedTotal
        let monthly = self.monthly
        PacerCard("Last 12 months", trailing: {
            // The hovered month's numbers are in the card floating over the
            // chart; this slot never swaps.
            if !monthly.isEmpty {
                Text("total \(pacerCost(total))")
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(.secondary)
                    .help(pacerCostExact(total))
            }
        }) {
            if monthly.isEmpty {
                Text("No monthly history yet.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .frame(height: 200)
            } else {
                // Every month keeps its total on top, as before: a dozen
                // labels fit, and the month-to-month read is the point.
                PacerStackedPartChart(monthly, kind: .month, annotating: monthly.count)
                    .accessibilityLabel("Cost by month for the last 12 months")
            }
        }
        .onAppear { refreshMonthly() }
        // Every input arrives as a read: a write, a scope switch or midnight
        // is a new rollups read (`HistoryReadKey`), a collection's lands after
        // the card is built. Each carries a serial of its own.
        .onChange(of: all?.serial) { _, _ in refreshMonthly() }
        .onChange(of: collection?.serial) { _, _ in refreshMonthly() }
    }
}

// MARK: - Top days

// `TopDaysSort` and the ranking itself live in PacerCore (`DayRanking`), so
// the order "Tokens" produces is tested rather than re-derived here (#215).
// The days it picks are shown in the shared usage table, which sorts by the
// same column; `TopDaysSort` raw values are what the sort is stored as.

private struct TopDaysCard: View {
    @State private var scope = UsageScope.shared
    let range: TimeRange
    let collection: CollectionHistoryData?
    /// The account rollups, when the page draws All.
    let all: HistoryRollupData?
    let onDayTap: (String) -> Void

    @AppStorage("pacer.history.topDaysSort", store: PacerSettings.store)
    private var sortRaw: String = TopDaysSort.cost.rawValue
    @AppStorage("pacer.history.topDaysSortDescending", store: PacerSettings.store)
    private var descending: Bool = true

    /// A sort stored under a retired column id ("writeShare") ranks by its
    /// successor.
    private var sort: TopDaysSort { TopDaysSort(stored: sortRaw) }

    var body: some View {
        // The `.id()` value is prefixed per-card so it can't collide
        // with LifetimeSummary's own `.id(range)` sibling. See the
        // matching comment on LifetimeSummaryCard for why, and for why the
        // collection is not in it.
        TopDaysContent(
            range: range,
            collection: collection,
            all: all,
            sort: sort,
            descending: descending,
            onDayTap: onDayTap,
            onSort: { new in
                sortRaw = TopDaysSort(column: UsageColumn(rawValue: new.column) ?? .cost).rawValue
                descending = new.descending
            }
        )
        .id("top-days-\(range.rawValue)-\(scope.accountId ?? "all")")
    }
}

private struct TopDaysContent: View {
    let range: TimeRange
    let sort: TopDaysSort
    let descending: Bool
    let onDayTap: (String) -> Void
    let onSort: (PacerUsageSort) -> Void
    /// A collection's rows, when History is scoped to one (#200).
    private let collection: CollectionHistoryData?
    /// The account rollups, when the page draws All: read off the main actor
    /// on the gated write signal (`HistoryReadKey`, #577).
    private let all: HistoryRollupData?
    private let sinceKey: String?

    /// The range's rows: the collection's, or the account rollups'. Either
    /// read covers the page's longest window, so this range is a slice.
    private var aggregates: [DailyRow] {
        guard let rows = collection?.rows ?? all?.rows else { return [] }
        guard let sinceKey else { return rows }
        return rows.filter { $0.date >= sinceKey }
    }

    init(
        range: TimeRange,
        collection: CollectionHistoryData? = nil,
        all: HistoryRollupData? = nil,
        sort: TopDaysSort,
        descending: Bool,
        onDayTap: @escaping (String) -> Void,
        onSort: @escaping (PacerUsageSort) -> Void
    ) {
        self.range = range
        self.sort = sort
        self.descending = descending
        self.onDayTap = onDayTap
        self.onSort = onSort
        self.collection = collection
        self.all = all
        self.sinceKey = range.since.map(TokenSample.formatDate)
    }

    /// Toggle to reveal the next 90 (showing top 100). The user flagged
    /// "showing top 10 silently" — now there's a chip in the header
    /// indicating "showing N of M" plus a Show more / Show less link.
    @State private var showAll: Bool = false

    private typealias DayRow = DayTotal

    /// Days inside the active range, sorted by the user's chosen
    /// field. Computed per body fire from the range's rows —
    /// the previous `@State`-cached design populated on `.onAppear`,
    /// which fires AFTER first body and made every `.id(range)` re-init
    /// flash an empty list. The walk is O(aggregates) over a scoped
    /// slice (≤ ~5k rows even on .all); HoverRow lives inside each row
    /// so the parent body doesn't re-fire on row hover.
    private var sortedRows: [DayRow] {
        DayRanking.ranked(aggregates, by: sort, descending: descending)
    }

    private var title: String {
        switch sort {
        case .cost:         return "Most expensive days"
        case .tokens:       return "Heaviest token days"
        case .date:         return descending ? "Most recent days" : "Earliest days"
        case .input:        return "Heaviest input days"
        case .output:       return "Heaviest output days"
        case .cacheRead:    return "Heaviest cache-read days"
        case .cacheWrite:   return "Heaviest cache-write days"
        case .cacheWrite5m: return "Heaviest 5m-write days"
        case .cacheWrite1h: return "Heaviest 1h-write days"
        case .hitRate:      return descending ? "Best-cached days" : "Least-cached days"
        case .outShare:     return descending ? "Most output-heavy days" : "Least output-heavy days"
        case .mix:          return descending ? "Most uncached days" : "Most cached days"
        }
    }

    var body: some View {
        let all = sortedRows
        let visible: [DayRow] = showAll
            ? Array(all.prefix(min(all.count, 100)))
            : Array(all.prefix(10))
        // Ranked here, over every day, and only then cut to 10 (or 100): the
        // table sorts what it is given by the same column, ties included
        // (`DayRanking`), so it shows these days in this order.
        let tableRows: [PacerUsageRow<PacerUsageNoExtra>] = visible.map { day in
            PacerUsageRow(id: day.date, label: prettyDate(day.date), sortLabel: day.date,
                          tokens: day.tokens, costParts: day.costParts, cost: day.cost)
        }
        let tableSort = PacerUsageSort(sort.column, descending: descending)
        let trailing = Text(all.isEmpty ? "" : "showing \(visible.count) of \(all.count)")
            .font(.system(size: 11))
            .foregroundStyle(.secondary)
        return Group {
            if all.isEmpty {
                PacerCard(title, trailing: { trailing }) {
                    Text("No data yet.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            } else {
                // The table is the card: its title over the native header.
                // The rank number and the bar that used to lead each row
                // are gone: the table's order is the rank, and the bar drew
                // the number printed beside it a second time.
                PacerTableCard(title, trailing: { trailing }) {
                    PacerUsageTable(
                        rows: tableRows,
                        tableId: "topDays",
                        labelTitle: "Date",
                        sort: tableSort,
                        onSort: onSort,
                        onOpen: { row in onDayTap(row.id) },
                        rowMenu: { row in
                            Button("Open day") { onDayTap(row.id) }
                            Divider()
                            Button("Copy date") { pacerCopyToPasteboard(row.id) }
                            // Copy the exact dollars-and-cents — the row shows
                            // "$10.8k" but a copy-to-paste should be the precise value.
                            Button("Copy cost") { pacerCopyToPasteboard(pacerCostExact(row.cost)) }
                        })
                } footer: {
                    if all.count > 10 {
                        HStack {
                            Spacer()
                            Button {
                                withAnimation(.easeInOut(duration: 0.18)) {
                                    showAll.toggle()
                                }
                            } label: {
                                HStack(spacing: 4) {
                                    Text(showAll ? "Show top 10" : "Show top 100")
                                    Image(systemName: showAll ? "chevron.up" : "chevron.down")
                                        .font(.system(size: 9, weight: .semibold))
                                }
                                .font(.system(size: 11, weight: .medium))
                                .foregroundStyle(.tint)
                            }
                            .buttonStyle(.plain)
                            Spacer()
                        }
                        .padding(.top, 4)
                    }
                }
            }
        }
    }

    /// `2026-04-30` → `Thu Apr 30`. Compact + day-of-week so the user
    /// can spot patterns ("oh I always burn on Wednesdays"). The two
    /// `DateFormatter` instances are now static — previously this
    /// function allocated both per call, and the body calls it for
    /// every visible row on every render. With up to 100 visible rows under
    /// "Show top 100" plus context-menu re-evaluations, that was
    /// thousands of allocations per scroll.
    private static let prettyDateInFmt: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.calendar = Calendar(identifier: .gregorian)
        f.dateFormat = "yyyy-MM-dd"
        f.timeZone = .current
        return f
    }()
    private static let prettyDateOutFmt: DateFormatter = {
        let f = DateFormatter()
        f.dateFormat = "EEE MMM d"
        f.timeZone = .current
        return f
    }()

    private func prettyDate(_ ymd: String) -> String {
        guard let d = Self.prettyDateInFmt.date(from: ymd) else { return ymd }
        return Self.prettyDateOutFmt.string(from: d)
    }
}
