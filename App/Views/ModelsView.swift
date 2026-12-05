import SwiftUI
import SwiftData
import Charts
import PacerCore
import PacerUI

/// Per-model breakdown — analogous to ProjectsView but keyed on model
/// name. Useful for "is sonnet doing the bulk of work or am I always
/// reaching for opus?" / "did I switch off haiku 3 months ago?"
struct ModelsView: View {
    /// Read here so a scope change reaches the content's read key.
    @State private var scope = UsageScope.shared
    @AppStorage("pacer.models.range", store: PacerSettings.store)
    private var rangeRaw: String = TimeRange.ninetyDays.rawValue

    /// The table's sort: a column id (`UsageColumn` raw value, or "days" /
    /// "lastSeen" / "mix") and a direction. Same keys as before the shared
    /// table, whose column ids reuse the old raw values, so a stored sort
    /// carries over.
    @AppStorage("pacer.models.sortField", store: PacerSettings.store)
    private var sortRaw: String = UsageColumn.cost.rawValue

    @AppStorage("pacer.models.sortDescending", store: PacerSettings.store)
    private var sortDescending: Bool = true

    @State private var modalRoot: PacerModalDestination?

    private var range: TimeRange { TimeRange(rawValue: rangeRaw) ?? .ninetyDays }

    private var rangeBinding: Binding<TimeRange> {
        Binding(get: { range }, set: { rangeRaw = $0.rawValue })
    }

    /// The Share card's sort: what its list ranks by and its ring measures.
    /// The key is the old metric picker's, whose values ("tokens", "cost")
    /// are the column ids the list sorts by, so the metric a user picked is
    /// the column the card opens sorted by.
    @AppStorage("pacer.models.metric", store: PacerSettings.store)
    private var shareSortRaw: String = UsageColumn.tokens.rawValue
    @AppStorage("pacer.models.shareSortDescending", store: PacerSettings.store)
    private var shareSortDescending: Bool = true
    @AppStorage("pacer.models.grouping", store: PacerSettings.store)
    private var groupingRaw: String = ModelGrouping.none.rawValue

    private var shareSort: PacerUsageSort {
        PacerUsageSort(column: shareSortRaw, descending: shareSortDescending)
    }
    private var grouping: ModelGrouping { ModelGrouping(rawValue: groupingRaw) ?? .none }
    private var groupingBinding: Binding<ModelGrouping> {
        Binding(get: { grouping }, set: { groupingRaw = $0.rawValue })
    }

    var body: some View {
        // Read in this body and captured below, not read inside
        // `PageScaffold`'s stored closures. See `ProjectsView.body` (#140).
        let range = self.range, scopeAccountId = scope.accountId
        let sort = PacerUsageSort(column: sortRaw, descending: sortDescending)
        let shareSort = self.shareSort, grouping = self.grouping
        PageScaffold(
            "Models",
            subtitle: "How traffic splits across Claude models.",
            trailing: {
                // Page-header controls scope every card on the tab (Share,
                // Trend, the list): group-by folds versions together, the
                // range picker windows the data. What the donut measures is
                // its list's sort, like Top projects.
                HStack(spacing: 10) {
                    Picker("Group by", selection: groupingBinding) {
                        ForEach(ModelGrouping.allCases) { Text($0.label).tag($0) }
                    }
                    .pickerStyle(.segmented)
                    .pacerDenseControl()
                    .labelsHidden()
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
        ) {
            ModelsContent(
                range: range,
                scopeAccountId: scopeAccountId,
                sort: sort,
                onSort: { sortRaw = $0.column; sortDescending = $0.descending },
                shareSort: shareSort,
                onShareSort: { shareSortRaw = $0.column; shareSortDescending = $0.descending },
                grouping: grouping,
                rangeBinding: rangeBinding,
                onSelectDay: { date in
                    modalRoot = .day(date: date)
                }
            )
            .id(range)
        }
        .pacerModalNavigation(modalRoot, root: $modalRoot)
    }
}

/// What the Models table shows beyond the standard columns: the model id
/// to copy, its active days and the day it was last active. Its Mix bar is
/// the shared table's Mix column now (`UsageColumn.mix`), under the same id
/// and sorting the same way, so a saved sort or layout carries over.
struct ModelTableExtra: PacerUsageExtra {
    static let days = "days"
    /// The Last active column. "lastSeen", the id it had as "Last seen", so
    /// a stored sort carries over.
    static let lastSeen = "lastSeen"

    /// Raw id to copy; empty when the row is a class.
    let model: String
    let activeDays: Int
    /// `YYYY-MM-DD`, so it sorts as text in date order.
    let lastSeen: String

    func sortKey(forColumn id: String) -> PacerUsageSortKey? {
        switch id {
        case Self.days:     return .number(Double(activeDays))
        case Self.lastSeen: return .text(lastSeen)
        default:            return nil
        }
    }
}

/// How the Models tab buckets rows. `.none` is one row per model, colored by
/// the blend palette. Grouping folds versions together and switches to
/// well-separated *hashed* colors — a few groups don't need (and read better
/// without) the within-family spectrum, which is what makes 4.7 vs 4.8 pop
/// once collapsed into "Opus" or "Opus 4".
enum ModelGrouping: String, CaseIterable, Identifiable {
    case none
    case family

    var id: String { rawValue }
    var label: String {
        switch self {
        case .none:   return "Model"
        case .family: return "Class"
        }
    }

    /// Bucket key + display label for a raw model id under this grouping.
    /// Unparseable ids fall back to the per-model form.
    func bucket(_ model: String) -> (key: String, label: String) {
        let id = PacerModelIdentity(model)
        switch self {
        case .none:
            return (model, pacerModelDisplayName(model))
        case .family:
            if let f = id.family { return (f.rawValue, f.label) }
        }
        return (model, pacerModelDisplayName(model))
    }
}

private struct ModelsContent: View {
    /// The range's daily rows (`DailyAggregate`, or the account's), read off
    /// the main actor on the gated write signal and the scope, not through
    /// `@Query` (#573; `DashboardRollupKey`). SwiftData re-ran the two
    /// `@Query`s and the scan-meta one after every save of the store, and the
    /// scan-meta one rebuilt the whole page on the main thread after every
    /// scan, with every display asleep too. Nil until the first read.
    @State private var dailyRows: [DailyRow]?
    /// Which read is on screen (`DashboardReadLedger`). Never read in `body`.
    @State private var reads = DashboardReadLedger<DashboardRollupKey>()
    /// Bumped when a read lands with new rows; the page derives from them in
    /// its own `body`'s `.onChange`, with the grouping and sort on screen
    /// then, not the ones the read's task began with.
    @State private var rowsGeneration = 0
    @Environment(\.modelContext) private var modelContext
    /// Models with no price yet: the rows they are in carry the mark.
    @State private var pricePending = PricePending.shared
    /// Its rows bake each model's colour in (`pacerModelColor`), so a palette
    /// refresh (a model newer than the bundled catalog, read after launch)
    /// rebuilds them (#428).
    @State private var palette = PacerModelPaletteSignal.shared

    /// The rows the page draws from; none before the first read.
    private var aggregates: [DailyRow] { dailyRows ?? [] }
    /// The account the page counts; nil for every account.
    let scopeAccountId: String?
    /// The range's first day (`yyyy-MM-dd`), "" for all time. `ModelsView`
    /// rebuilds this view for a new range (`.id(range)`), so it is fixed for
    /// this copy's life and the read's key need not carry it.
    let since: String

    /// The table's sort. The table sorts the cached rows itself, so this is
    /// not an input to the cache.
    let sort: PacerUsageSort
    let onSort: (PacerUsageSort) -> Void
    /// The Share card's sort: Tokens, Cost or the label, the titles every
    /// donut list has.
    let shareSort: PacerUsageSort
    let onShareSort: (PacerUsageSort) -> Void
    let grouping: ModelGrouping
    let rangeBinding: Binding<TimeRange>
    /// Callback to the page-level modal navigator when a chart bar
    /// is tapped — opens that day's day-detail modal.
    let onSelectDay: (String) -> Void

    /// Bundle the four derived views into a single cache. Populated
    /// when a read lands and on the grouping, price and palette triggers.
    /// Hover-driven body re-fires (donut angle, chart selection) read it
    /// and never recompute.
    @State private var cachedDerived: DerivedData?

    init(
        range: TimeRange,
        scopeAccountId: String? = nil,
        sort: PacerUsageSort,
        onSort: @escaping (PacerUsageSort) -> Void,
        shareSort: PacerUsageSort,
        onShareSort: @escaping (PacerUsageSort) -> Void,
        grouping: ModelGrouping,
        rangeBinding: Binding<TimeRange>,
        onSelectDay: @escaping (String) -> Void
    ) {
        self.sort = sort
        self.onSort = onSort
        self.shareSort = shareSort
        self.onShareSort = onShareSort
        self.grouping = grouping
        self.rangeBinding = rangeBinding
        self.onSelectDay = onSelectDay
        self.scopeAccountId = scopeAccountId
        // Every date sorts at or after "".
        self.since = range.since.map(TokenSample.formatDate) ?? ""
    }

    private struct ModelRow: Identifiable {
        let key: String          // bucket identity (raw model id when ungrouped)
        let model: String        // raw id for copy; empty when this row is a group
        let displayName: String  // "Opus 4.7" / "Opus" / "Opus 4"
        let subtitle: String?    // raw id (ungrouped) or "N versions" (grouped)
        let color: Color
        let cost: Double
        let tokens: TokenBreakdown
        /// `tokens.all` (#215) — what the Tokens column, sort and donut show.
        var totalTokens: Int64 { tokens.all }
        let activeDays: Int
        let firstSeen: String
        let lastSeen: String
        /// The row's cost by priced part (#225); drawn as its Mix bar.
        let breakdown: CostBreakdown
        /// The row's models (a group's versions) that have no price yet.
        let pricePending: [String]
        var id: String { key }
    }

    private struct DailyMix: Identifiable {
        let date: String
        let model: String
        let displayName: String
        let tokens: Int64
        var id: String { "\(date)|\(model)" }
    }

    private struct DerivedData {
        var rows: [ModelRow] = []
        /// `rows` as the shared table's plain values, built here so a body
        /// pass (a donut hover) does not rebuild them.
        var tableRows: [PacerUsageRow<ModelTableExtra>] = []
        var dailyMix: [DailyMix] = []
        /// Distinct days in `dailyMix` — the bar-width input. Cached with the
        /// mix rather than derived from it at render time: computed in the
        /// chart's `ForEach` it was O(n²) over (days × models) and beachballed
        /// the tab, and even hoisted it is an O(n) pass this cache exists to
        /// avoid paying on every hover.
        var trendDayCount: Int = 0
        var trendBuckets: [String: [(model: String, tokens: Int64)]] = [:]
        /// The Share card: its ring and list, ranked by `shareSort`. Rebuilt
        /// with the rows, and on its own when the sort changes.
        var share: PacerShareListData<ModelTableExtra>?
    }

    /// What body reads: the cache, filled on appear from the first read
    /// (`.onAppear`, before the first frame), so the page never derives in
    /// `body`.
    private var derived: DerivedData { cachedDerived ?? DerivedData() }

    private var rows: [ModelRow] { derived.rows }
    private var dailyMix: [DailyMix] { derived.dailyMix }
    private var trendDayCount: Int { derived.trendDayCount }

    private func refreshDerived() {
        let started = Date()
        cachedDerived = computeDerived()
        // The trend chart is the heaviest thing on this page and it is rebuilt
        // from here. A regression that put an O(n) pass inside the chart's
        // `ForEach` made the tab beachball and left no trace beyond a run of
        // main-thread stalls; this says which page it was.
        let ms = Int(Date().timeIntervalSince(started) * 1000)
        if ms >= 100 {
            Log.write("ModelsView",
                      "derived \(ms)ms for \(cachedDerived?.dailyMix.count ?? 0) mark(s) "
                        + "across \(cachedDerived?.trendDayCount ?? 0) day(s)")
        }
    }

    /// Pure computation over `aggregates`, `grouping` and `shareSort`. The
    /// table's sort is not an input: the table sorts these rows itself.
    private func computeDerived() -> DerivedData {
        struct Acc {
            var label: String = ""
            var members: Set<String> = []
            var cost: Double = 0
            var tokens = TokenBreakdown.zero
            var breakdown: CostBreakdown = .zero
            var dates: Set<String> = []
            var firstSeen: String = "9999-99-99"
            var lastSeen: String = "0000-00-00"
        }
        // Fold rows into buckets — one per model when ungrouped, else per
        // class / per major version.
        var byKey: [String: Acc] = [:]
        for r in aggregates {
            let b = grouping.bucket(r.model)
            var a = byKey[b.key] ?? Acc()
            a.label = b.label
            a.members.insert(r.model)
            a.cost += r.totalCostUSD
            a.tokens += r.tokens
            a.breakdown += r.costBreakdown
            a.dates.insert(r.date)
            if r.date < a.firstSeen { a.firstSeen = r.date }
            if r.date > a.lastSeen { a.lastSeen = r.date }
            byKey[b.key] = a
        }
        let ungrouped = grouping == .none
        let pending = pricePending
        let unsorted = byKey.map { (key, a) -> ModelRow in
            ModelRow(
                key: key,
                model: ungrouped ? key : "",
                displayName: a.label,
                subtitle: ungrouped
                    ? key
                    : "\(a.members.count) version\(a.members.count == 1 ? "" : "s")",
                color: colorFor(a.label),
                cost: a.cost,
                tokens: a.tokens,
                activeDays: a.dates.count,
                firstSeen: a.firstSeen,
                lastSeen: a.lastSeen,
                breakdown: a.breakdown,
                pricePending: pending.pending(in: a.members)
            )
        }
        // Cost, largest first, with the bucket key breaking ties: a stable
        // base order. The table re-sorts by whatever column the user picked.
        let rows: [ModelRow] = unsorted.sorted { lhs, rhs in
            lhs.cost != rhs.cost ? lhs.cost > rhs.cost : lhs.key < rhs.key
        }
        let tableRows: [PacerUsageRow<ModelTableExtra>] = rows.map { r in
            PacerUsageRow(
                id: r.key,
                label: r.displayName,
                subtitle: r.subtitle,
                color: r.color,
                tokens: r.tokens,
                costParts: r.breakdown.cost,
                cost: r.cost,
                pricePendingModels: r.pricePending,
                extra: ModelTableExtra(model: r.model, activeDays: r.activeDays,
                                       lastSeen: r.lastSeen))
        }

        // Daily token mix, folded by the grouping so each (day, group) is one
        // stacked segment rather than one-per-model.
        struct DayKey: Hashable { let date: String; let key: String }
        var mix: [DayKey: (label: String, tokens: Int64)] = [:]
        for r in aggregates {
            let b = grouping.bucket(r.model)
            let dk = DayKey(date: r.date, key: b.key)
            var e = mix[dk] ?? (label: b.label, tokens: Int64(0))
            e.tokens += r.tokens.all
            mix[dk] = e
        }
        // `mix` is a Dictionary, so `.map` yields hash order. The trend
        // chart plots a categorical (String) x-axis, whose band order Swift
        // Charts takes from the order rows first appear here — and
        // `pacerDateAxis` assumes that band domain is chronological. Sort by
        // date (then group key) so the axis, its labels, and the bars stay
        // in a stable calendar order instead of reshuffling every time a
        // background refresh rebuilds the dictionary.
        let dailyMix: [DailyMix] = mix
            .map { (dk, v) in
                DailyMix(date: dk.date, model: dk.key, displayName: v.label, tokens: v.tokens)
            }
            .sorted { $0.date != $1.date ? $0.date < $1.date : $0.model < $1.model }
        var buckets: [String: [(model: String, tokens: Int64)]] = [:]
        for entry in dailyMix {
            buckets[entry.date, default: []].append(
                (model: entry.displayName, tokens: entry.tokens)
            )
        }
        for key in buckets.keys {
            buckets[key]?.sort { $0.tokens > $1.tokens }
        }

        return DerivedData(
            rows: rows,
            tableRows: tableRows,
            dailyMix: dailyMix,
            trendDayCount: Set(dailyMix.map(\.date)).count,
            trendBuckets: buckets,
            share: Self.share(tableRows, sort: shareSort)
        )
    }

    /// Eight models with a wedge and a line of their own, and the rest as
    /// one: the legend used to stop at eight while the donut drew every row,
    /// so a ninth was an unlabelled sliver.
    private static func share(_ rows: [PacerUsageRow<ModelTableExtra>],
                              sort: PacerUsageSort) -> PacerShareListData<ModelTableExtra> {
        PacerShareListData(rows: rows, sort: sort, maxSlices: 8)
    }

    /// Color for a slice/label. Ungrouped uses the curated blend palette; a
    /// class-grouped view uses each family's class-center color, so a class
    /// reads the same color it does in the per-model view (and stays on the
    /// well-separated ~90°-apart class anchors).
    private func colorFor(_ label: String) -> Color {
        switch grouping {
        case .none:
            return pacerModelColor(label)
        case .family:
            if let f = PacerModelIdentity(label).family {
                return PacerModelPalette.classColor(f)
            }
            return pacerGeneratedColor(label)
        }
    }

    /// `rows` for `ticket`'s read, unless a newer one landed or the scope
    /// moved on (`DashboardReadLedger`). Only stores them: the task calling
    /// this holds the copy of this view it started with, whose grouping and
    /// sort may be old; the page derives from `.onChange(of: rowsGeneration)`.
    private func land(_ ticket: DashboardReadLedger<DashboardRollupKey>.Ticket, _ rows: [DailyRow]?) {
        guard let rows else {
            // Failed: keep this scope's rows, never show another's under its
            // name.
            if reads.failed(ticket) {
                dailyRows = []
                rowsGeneration &+= 1
            }
            return
        }
        guard reads.land(ticket) else { return }
        guard rows != dailyRows else { return }
        dailyRows = rows
        rowsGeneration &+= 1
    }

    private nonisolated static func read(since: String) -> @Sendable (ModelContext, DashboardRollupKey) -> [DailyRow]? {
        { context, key in RollupRows.daily(in: context, account: key.account, from: since) }
    }

    var body: some View {
        // Every input of the read: the scope, the day and the gated write
        // signal (the range is this copy's own, `since`). None moves while
        // every display sleeps.
        let key = DashboardRollupKey(account: scopeAccountId)
        Group {
            if rows.isEmpty {
                emptyState
            } else {
                VStack(alignment: .leading, spacing: PacerDesign.sectionSpacing) {
                    shareCard
                    trendCard
                    listCard
                }
            }
        }
        // The first frame draws the rows, as the `@Query` did: one read on
        // the main thread as the page opens (a tab switch, a range), the
        // only one this page makes there.
        .onAppear {
            guard reads.shown == nil, let ticket = reads.begin(key) else { return }
            guard let rows = key.loadNow(modelContext.container, Self.read(since: since)) else {
                // Nothing shown yet; the task below tries again.
                _ = reads.failed(ticket)
                return
            }
            guard reads.land(ticket) else { return }
            // Derived here, in this turn, so the first frame is drawn full.
            // Not through `land`: its generation bump would derive it twice.
            dailyRows = rows
            refreshDerived()
        }
        // Every later read, off the main actor. A read is dropped only when a
        // newer one landed or the scope or day moved on, never because a
        // newer write arrived.
        .task(id: key) {
            guard let ticket = reads.begin(key) else { return }
            land(ticket, await key.load(modelContext.container, Self.read(since: since)))
        }
        // Cache refresh triggers — see `refreshDerived` for what runs.
        // Hover events on charts / table rows never cause the
        // O(aggregates) rollup to re-run.
        .onChange(of: rowsGeneration) { _, _ in refreshDerived() }
        // The card's sort re-ranks its list and ring without a rows refresh.
        .onChange(of: shareSort) { _, sort in
            cachedDerived?.share = Self.share(derived.tableRows, sort: sort)
        }
        .onChange(of: grouping) { _, _ in refreshDerived() }
        // A model gaining its price drops its rows' mark; no scan need follow.
        .onChange(of: pricePending.models) { _, _ in refreshDerived() }
        // Read in `body`, so the trend chart's colour scale, built here too,
        // follows it as well as the cached rows.
        .onChange(of: palette.generation) { _, _ in refreshDerived() }
    }

    private var emptyState: some View {
        PacerCard {
            Text("No model activity in the selected range.")
                .font(.body)
                .foregroundStyle(.secondary)
        }
    }

    /// How the models divide the cost and the tokens: the shared donut card,
    /// with every donut list's columns (Mix, Tokens, Cost, Share). Clicking
    /// Cost or Tokens ranks the list by it and turns the ring to it, where a
    /// picker in the header used to.
    private var shareCard: some View {
        let derived = self.derived
        // Compared with the sort the list runs in, which for a sort it has
        // no column for is not the stored one.
        let effective = PacerShareListData<ModelTableExtra>.effectiveSort(shareSort)
        let share = derived.share.flatMap { $0.sort == effective ? $0 : nil }
            ?? Self.share(derived.tableRows, sort: shareSort)
        return PacerDonutListCard(
            "Share",
            data: share,
            labelTitle: grouping.label,
            accessibilityLabel: "\(share.donut.metric.title) across models",
            onSort: onShareSort)
    }

    /// Debounced hover (chart RuleMark + per-day breakdown reads). Updated
    /// from `rawTrendHoverDate` only once the pointer settles, so a scroll
    /// sweeping the bars doesn't re-lay-out the chart per pointer event.
    /// See docs/perf-tuning.md.
    @State private var trendHoverDate: String?
    /// Raw `chartXSelection` binding (immediate); feeds the debounce + tap.
    @State private var rawTrendHoverDate: String?
    @State private var trendHoverDebounce: Task<Void, Never>?

    /// Per-day, per-model totals for the hovered date. O(1) lookup
    /// into the pre-bucketed `trendBuckets` — the previous version
    /// did filter+sort+map on every hover tick.
    private var hoveredTrendDay: (date: String, slices: [(model: String, tokens: Int64)])? {
        guard let h = trendHoverDate,
              let slices = derived.trendBuckets[h],
              !slices.isEmpty
        else { return nil }
        return (h, slices)
    }

    /// Distinct model names in the trend, sorted for a stable
    /// color-scale domain so the pinned per-model colors (and the Charts
    /// legend) don't reshuffle between renders.
    private var trendModelDomain: [String] {
        Array(Set(dailyMix.map(\.displayName))).sorted()
    }

    private var trendCard: some View {
        let trendAxis = pacerDateAxis(dailyMix.map(\.date))
        return PacerCard("Trend", trailing: {
            // Hover swaps the trailing slot for the date + total tokens.
            // Detail per-model breakdown shows below the chart on hover
            // — same overlay-text pattern keeps the chart geometry
            // stable and gives a useful tooltip without a popup.
            if let hov = hoveredTrendDay {
                let total = hov.slices.reduce(Int64(0)) { $0 + $1.tokens }
                HStack(spacing: 8) {
                    Text(hov.date)
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(.secondary)
                    Text("\(pacerTokens(total)) tokens")
                        .font(.system(size: 12, weight: .semibold, design: .rounded))
                        .monospacedDigit()
                        .help("\(pacerTokensExact(total)) tokens")
                }
            }
        }) {
            VStack(alignment: .leading, spacing: 8) {
                // Hoisted out of the `ForEach`, which is the whole point.
                // Inside it, this rebuilt a Set of every date once *per bar* —
                // O(n²) over (days × models), so ~1,350 marks on a full history
                // meant well over a million operations per render, on every
                // hover and every state change. It beachballed the Models tab.
                let barWidth = PacerSparseBars.width(count: trendDayCount)
                Chart {
                    ForEach(dailyMix) { d in
                        BarMark(
                            x: .value("Date", d.date),
                            y: .value("Tokens", d.tokens),
                            width: barWidth
                        )
                        .foregroundStyle(by: .value("Model", d.displayName))
                        .cornerRadius(1.5)
                    }
                    if let h = trendHoverDate, dailyMix.contains(where: { $0.date == h }) {
                        RuleMark(x: .value("Selected", h))
                            .foregroundStyle(.secondary.opacity(0.5))
                            .lineStyle(StrokeStyle(lineWidth: 1, dash: [2, 2]))
                    }
                }
                .frame(height: 200)
                .chartForegroundStyleScale(
                    domain: trendModelDomain,
                    range: trendModelDomain.map { colorFor($0) }
                )
                .chartYAxis {
                    AxisMarks(position: .leading) { value in
                        AxisGridLine().foregroundStyle(.secondary.opacity(0.18))
                        AxisValueLabel {
                            if let v = value.as(Double.self) {
                                Text(pacerTokens(Int64(v))).help(pacerTokensExact(Int64(v)))
                                    .font(.system(size: 9))
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                .chartXAxis {
                    AxisMarks(values: trendAxis.values) { value in
                        AxisValueLabel {
                            // `labelIfMarked`, not `label`: macOS 26+ ignores
                            // the `values:` above on a band axis and marks
                            // every date, which drew all 90 on top of each
                            // other. See `PacerDateAxis.labelIfMarked`.
                            if let date = value.as(String.self),
                               let text = trendAxis.labelIfMarked(date) {
                                Text(text)
                                    .font(.system(size: 9))
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                .chartXSelection(value: $rawTrendHoverDate)
                .onChange(of: rawTrendHoverDate) { _, newValue in
                    trendHoverDebounce?.cancel()
                    trendHoverDebounce = Task { @MainActor in
                        try? await Task.sleep(for: .milliseconds(40))
                        guard !Task.isCancelled else { return }
                        trendHoverDate = newValue
                    }
                }
                // Tap-to-drill — uses the chartXSelection binding,
                // same minimal pattern as DailyCostChartCard. Arrow
                // cursor (default) per macOS HIG.
                .contentShape(Rectangle())
                .onTapGesture {
                    // Immediate selection, not the debounced one.
                    if let date = rawTrendHoverDate {
                        onSelectDay(date)
                    }
                }
                .accessibilityLabel("Daily token mix by model")
                .accessibilityHint("Click a bar to drill into that day")

                // Per-model breakdown of the hovered day. Hidden until
                // hover so the card doesn't always show a placeholder
                // row.
                if let hov = hoveredTrendDay {
                    HStack(spacing: 16) {
                        ForEach(hov.slices.prefix(6), id: \.model) { s in
                            HStack(spacing: 5) {
                                Text(s.model)
                                    .font(.system(size: 11, weight: .medium))
                                Text(pacerTokens(s.tokens)).help(pacerTokensExact(s.tokens))
                                    .font(.system(size: 11, design: .monospaced))
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                    .padding(.top, 2)
                }
            }
        }
    }

    private var listCard: some View {
        // Range picker moved to the page header (it scopes the whole tab,
        // not just this list) — see `ModelsView.body`.
        let tableRows = derived.tableRows
        let count = "\(tableRows.count) \(grouping == .none ? "model" : "group")\(tableRows.count == 1 ? "" : "s")"
        return PacerTableCard("All models", trailing: {
            Text(count)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
        }) {
            PacerUsageTable(
                rows: tableRows,
                tableId: "models",
                labelTitle: grouping.label,
                sort: sort,
                onSort: onSort,
                // Model, Tokens, Hit %, Out %, Cost, Last active and the Mix
                // bar: seven. Days and the token parts are in the header's
                // menu: of the two counts of its own, Last active says more
                // on a list that keeps models long retired, and Projects
                // keeps the same one.
                extraColumns: {
                    PacerUsageColumns.extra(ModelTableExtra.days, title: "Days",
                                            of: ModelTableExtra.self,
                                            minWidth: 28, idealWidth: 36,
                                            visibleByDefault: false) { row in
                        Text("\(row.extra.activeDays)")
                            .font(.system(size: 12))
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                            .lineLimit(1)
                    }
                    // Known to the day only (the daily rollup), so the day,
                    // relative to today, as Projects prints its Last active
                    // relative to now. The page is rebuilt at midnight
                    // (`ContentView`'s day key), so "today" rolls over.
                    PacerUsageColumns.extra(ModelTableExtra.lastSeen, title: "Last active",
                                            of: ModelTableExtra.self,
                                            minWidth: 36, idealWidth: 70) { row in
                        let day = pacerLastActiveDay(row.extra.lastSeen)
                        Text(day.text)
                            .help(day.help)
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                },
                rowMenu: { row in
                    if !row.extra.model.isEmpty {
                        Button("Copy model name") { pacerCopyToPasteboard(row.extra.model) }
                    }
                    Button("Copy display name") { pacerCopyToPasteboard(row.label) }
                    Divider()
                    // Copy precise dollars so a paste into a
                    // spreadsheet keeps full cents.
                    Button("Copy cost") { pacerCopyToPasteboard(pacerCostExact(row.cost)) }
                    Button("Copy token total") {
                        pacerCopyToPasteboard(pacerTokensExact(row.tokens.all))
                    }
                })
        }
    }
}
