import Foundation
import SwiftData

/// An account's history in the arena's terms, built from the store: what the
/// arena's exporter writes (`research/arena/export/readings.py`), cut down the
/// way its port fixtures are (`arena/cli_portfix.py`: `thin`, `spend_turns`).
///
/// - **Meters.** `RateLimitSample` five-hour and seven-day readings and
///   `UsageLimitSample` weekly per-model caps, unioned with
///   `AccountUsageArchive` (the live tables are a 35-day cache; older rows
///   move there), one row per (meter, instant) with the live copy winning,
///   as the exporter dedups. A null reset is an idle row. `tKnown = tEvent =
///   sampledAt`: the app knows a row when it writes it (port spec, "Mapping
///   to Pacer's data"). Each meter is thinned: a row is kept when its value,
///   state or cycle changes, at least hourly, and the first and last. The
///   rule only looks back, so a cut of a thinned series is the thinned cut:
///   no leak.
/// - **Spend.** `TokenSample`s priced at the rate in effect at `sampledAt`
///   (`PriceLedger`, the way the live meter prices), attributed by
///   `accountId`, `<synthetic>` skipped (correctness rule 2), summed into
///   one row per model family per five minutes with `turns` and `tokens`.
///   A bucket of only unpriced turns has a nil cost, never 0 (the cost
///   silent-zero class).
///
/// Bounded: `depthDays` of history (120, the deepest any port reads: the
/// analog model), limit reads through raw SQLite where the store has a file
/// (`RawLimitReader`, as the engine does) and SwiftData otherwise, and turns
/// read a day at a time through fresh contexts, never `enumerate`.
public enum ArenaHistoryBuilder {

    public static let depthDays = 120
    /// `KEEPALIVE_MIN` in `cli_portfix.py`.
    public static let keepaliveMillis: Millis = 60 * ArenaTime.minute
    /// A reset this far from the previous row's is a new cycle (`thin`).
    public static let cycleChangeMillis: Millis = 30 * ArenaTime.minute
    /// `SPEND_BUCKET_MS`.
    public static let spendBucketMillis: Millis = 5 * ArenaTime.minute
    /// Scoped rows this close to the newest are the latest poll's
    /// (`readLimits`, the grader's `ReadMark`).
    static let latestBatchTolerance: TimeInterval = 2

    /// The device's UTC offset at `date`, in minutes: what the app's
    /// histories carry (`Built.tzOffsetMin`).
    public static func deviceOffsetMin(at date: Date) -> Int { TimeZone.current.secondsFromGMT(for: date) / 60 }

    // MARK: - Naming

    /// The arena's `scope_model` for a scoped reading
    /// (`export/readings.py::_scope_model`): the display name when there is
    /// one, else the model named in a `weekly_scoped|<model>|…` identity.
    public static func scopeModel(identity: String?, display: String?) -> String? {
        if let display, !display.isEmpty { return display }
        if let identity {
            let parts = identity.split(separator: "|", omittingEmptySubsequences: false)
            if parts.count >= 2, parts[0] == "weekly_scoped", !parts[1].isEmpty { return String(parts[1]) }
        }
        return nil
    }

    /// The arena's model family (`export/util.py::model_family`): the first
    /// of fable, opus, sonnet, haiku the lowercased id contains, else other.
    public static func family(_ model: String?) -> String {
        guard let model, !model.isEmpty else { return "other" }
        let m = model.lowercased()
        for f in arenaFamilies.dropLast() where m.contains(f) { return f }
        return "other"
    }

    // MARK: - Thinning

    /// `cli_portfix.thin` over one meter's readings in event order: keep the
    /// first and last, every change of value, state or cycle (a reset 30 min
    /// or more from the previous row's), and at least one every hour.
    public static func thin(_ rows: [ArenaReading]) -> [ArenaReading] { thinned(rows).rows }

    /// Where a thinning left off: enough to carry it on over rows read later
    /// exactly as one thinning of every row would (`extended`).
    struct ThinEnd: Sendable, Equatable {
        /// When the rule last kept a row (the first row counts; a last row
        /// kept only for being last does not): the hourly keepalive runs
        /// from here.
        var lastKept: Millis
        /// Whether the last row is there only for being last. A thinning of
        /// more rows does not keep it, so an extension drops it.
        var endOnly: Bool
    }

    /// `kept`, a thinning that left off at `end`, carried on over `newer` (all
    /// after it) to what one thinning of every row gives: the old last row
    /// goes if only being last kept it, and the keepalive runs from the
    /// rule's last keep, not from that row. Restarting from each extension's
    /// last row instead kept one more row per extension that a fresh build
    /// drops, and a generation lives a day of them (#544 review).
    static func thinOn(_ kept: inout [ArenaReading], end: ThinEnd?, newer: [ArenaReading]) -> ThinEnd? {
        guard !newer.isEmpty else { return end }
        guard let prev = kept.last else {
            let fresh = thinned(newer)
            kept = fresh.rows
            return fresh.end
        }
        let e = end ?? ThinEnd(lastKept: prev.tEvent, endOnly: false)
        if e.endOnly { kept.removeLast() }
        return thinTail(newer[...], previous: prev, lastKept: e.lastKept, into: &kept)
    }

    /// `thin`, and where it left off (nil for no rows).
    static func thinned(_ rows: [ArenaReading]) -> (rows: [ArenaReading], end: ThinEnd?) {
        guard let first = rows.first else { return ([], nil) }
        var out = [first]
        out.reserveCapacity(rows.count / 4 + 2)
        let end = thinTail(rows.dropFirst(), previous: first, lastKept: first.tEvent, into: &out)
        return (out, end)
    }

    /// The thinning loop over `rows`, continuing after `previous` (the raw row
    /// before them), the rule having last kept a row at `lastKept`. Always
    /// keeps the last, and says whether that was the only reason.
    static func thinTail(_ rows: ArraySlice<ArenaReading>, previous: ArenaReading, lastKept: Millis,
                         into out: inout [ArenaReading]) -> ThinEnd {
        var prev = previous
        var kept = lastKept
        var endOnly = false
        let lastIndex = rows.indices.last
        for i in rows.indices {
            let r = rows[i]
            // Unknown values and resets compare as -1, as the Python's
            // `fill_null(-1)`: a reset appearing or vanishing is a change.
            let changed = (r.utilPct ?? -1) != (prev.utilPct ?? -1)
                || r.active != prev.active
                || abs((r.resetsAt ?? -1) - (prev.resetsAt ?? -1)) >= cycleChangeMillis
                || r.tEvent - kept >= keepaliveMillis
            if changed {
                out.append(r)
                kept = r.tEvent
            } else if i == lastIndex {
                out.append(r)
                endOnly = true
            }
            prev = r
        }
        return ThinEnd(lastKept: kept, endOnly: endOnly)
    }

    // MARK: - Meters

    /// Raw limit rows as the engine reads them, live and archived merged.
    public struct LimitRows: Sendable {
        var rate: [EngineFeatures.RateRow]
        var scoped: [EngineFeatures.ScopedRow]
        public var count: Int { rate.count + scoped.count }
    }

    /// The meters these rows describe, thinned. Only the windows the arena
    /// forecasts: five-hour, seven-day and weekly per-model caps (the
    /// account-wide `session` / `weekly_all` twins repeat the first two).
    static func meters(account: String, rows: LimitRows) -> [ArenaMeterID: [ArenaReading]] {
        rawMeters(account: account, rows: rows).mapValues { thin(dedupedInOrder($0)) }
    }

    /// Event order, one row per instant (the first, which `merged` made the
    /// live copy).
    static func dedupedInOrder(_ rows: [ArenaReading]) -> [ArenaReading] {
        var seen = Set<Millis>()
        return rows.filter { seen.insert($0.tEvent).inserted }.sorted { $0.tEvent < $1.tEvent }
    }

    /// One account's limit rows at or after `since`: the live tables and the
    /// archive, merged as the engine's record pass merges them (live wins).
    ///
    /// `archive: false` reads the live tables only, which is what the engine's
    /// refit reads too: they hold every row of the last
    /// `OAuthPoller.liveWindowDays` (35), since only rows older than that are
    /// ever moved to the archive, so a read of fewer days finds nothing there.
    /// The archive has no index on `sampledAt`, and reading it to throw every
    /// row away was 97% of what the grader read every 15 minutes (650 of
    /// 674 MB on the owner's store, 2026-12-04).
    public static func readLimits(container: ModelContainer, account: String, since: Date,
                                  archive: Bool = true) -> LimitRows {
        // Made only for the SwiftData fallbacks: the raw reads need none.
        lazy var context = ModelContext(container)
        let url = storeURL(container)
        let liveRate: [EngineFeatures.RateRow]
        let liveScoped: [EngineFeatures.ScopedRow]
        if let url, let r = RawLimitReader.rateRows(storeURL: url, account: account, since: since),
           let s = RawLimitReader.scopedRows(storeURL: url, account: account, since: since) {
            liveRate = r; liveScoped = s
        } else {
            var rd = FetchDescriptor<RateLimitSample>(predicate: LimitScope.rateLimitPredicate(account: account, since: since))
            rd.sortBy = [SortDescriptor(\.sampledAt)]
            liveRate = ((try? context.fetch(rd)) ?? []).map {
                .init(window: $0.window, at: $0.sampledAt, usedPercentage: $0.usedPercentage, resetsAt: $0.resetsAt)
            }
            var sd = FetchDescriptor<UsageLimitSample>(predicate: LimitScope.usageLimitPredicate(account: account, since: since))
            sd.sortBy = [SortDescriptor(\.sampledAt)]
            liveScoped = ((try? context.fetch(sd)) ?? []).map {
                .init(identity: $0.identity, group: $0.group, label: $0.label, modelId: $0.modelId,
                      modelDisplayName: $0.modelDisplayName, surface: $0.surface, at: $0.sampledAt,
                      usedPercentage: $0.percent, resetsAt: $0.resetsAt, inLatestBatch: false, isActive: $0.isActive)
            }
        }
        // The latest poll's scoped rows, as the engine stamps them: only
        // identities still reported get a window (`EngineFeatures.scopedWindows`).
        var stamped = liveScoped
        if let newest = liveScoped.map(\.at).max() {
            let cutoff = newest.addingTimeInterval(-latestBatchTolerance)
            stamped = liveScoped.map { r in
                .init(identity: r.identity, group: r.group, label: r.label, modelId: r.modelId,
                      modelDisplayName: r.modelDisplayName, surface: r.surface, at: r.at,
                      usedPercentage: r.usedPercentage, resetsAt: r.resetsAt, inLatestBatch: r.at >= cutoff,
                      isActive: r.isActive)
            }
        }
        guard archive else { return LimitRows(rate: liveRate, scoped: stamped) }
        let archived = readArchive(context: { context }, url: url, account: account)
        let rate = UsageIntelligenceEngine.merged(liveRate, archived.rate.filter { $0.at >= since },
                                                  key: { "\($0.window)|\($0.at.timeIntervalSince1970)" }, at: \.at)
        let scoped = UsageIntelligenceEngine.merged(stamped, archived.scoped.filter { $0.at >= since },
                                                    key: { "\($0.identity)|\($0.at.timeIntervalSince1970)" }, at: \.at)
        return LimitRows(rate: rate, scoped: scoped)
    }

    private static func readArchive(context: () -> ModelContext, url: URL?, account: String)
        -> (rate: [EngineFeatures.RateRow], scoped: [EngineFeatures.ScopedRow]) {
        if let url, let rate = RawLimitReader.archivedRateRows(storeURL: url, account: account),
           let scoped = RawLimitReader.archivedScopedRows(storeURL: url, account: account) {
            return (rate, scoped)
        }
        let rateKind = AccountUsageArchive.kindRateLimit, scopedKind = AccountUsageArchive.kindUsageLimit
        let rows = (try? context().fetch(FetchDescriptor<AccountUsageArchive>(
            predicate: #Predicate { $0.accountId == account && ($0.kind == rateKind || $0.kind == scopedKind) },
            sortBy: [SortDescriptor(\.sampledAt)]))) ?? []
        return UsageIntelligenceEngine.archivedLimits(rows)
    }

    /// The file a container's store lives in; nil for an in-memory one, which
    /// reads through SwiftData instead (`UsageIntelligenceEngine.rawStoreURL`).
    static func storeURL(_ container: ModelContainer) -> URL? {
        guard let config = container.configurations.first, !config.isStoredInMemoryOnly else { return nil }
        return config.url
    }

    // MARK: - Spend

    /// One priced turn, before bucketing.
    public struct Turn: Sendable {
        public var at: Millis
        public var family: String
        public var costUSD: Double?
        public var tokens: Int
        public init(at: Millis, family: String, costUSD: Double?, tokens: Int) {
            self.at = at; self.family = family; self.costUSD = costUSD; self.tokens = tokens
        }
    }

    /// `cli_portfix.spend_turns`: one row per family per five-minute bucket,
    /// at the bucket's last turn, its cost the sum of its priced turns (nil
    /// when none was priced), with how many turns and tokens it summed.
    public static func spendRows(_ turns: [Turn]) -> [ArenaSpendRow] {
        struct Acc { var last: Millis; var cost: Double?; var turns: Int; var tokens: Int }
        var buckets: [Int: [String: Acc]] = [:]
        // Summed in one fixed order, whatever order the read returned them
        // in: a floating-point sum depends on its order, and the raw read and
        // the SwiftData one (which has no sort) must build the same history.
        let ordered = turns.sorted {
            ($0.at, $0.family, $0.costUSD ?? -.infinity, $0.tokens) < ($1.at, $1.family, $1.costUSD ?? -.infinity, $1.tokens)
        }
        for t in ordered {
            let b = Int(floorDiv(t.at, spendBucketMillis))
            var acc = buckets[b]?[t.family] ?? Acc(last: t.at, cost: nil, turns: 0, tokens: 0)
            acc.last = max(acc.last, t.at)
            if let c = t.costUSD { acc.cost = (acc.cost ?? 0) + c }
            acc.turns += 1
            acc.tokens += t.tokens
            buckets[b, default: [:]][t.family] = acc
        }
        var out: [ArenaSpendRow] = []
        out.reserveCapacity(buckets.count)
        for (_, fams) in buckets {
            for (fam, a) in fams {
                out.append(ArenaSpendRow(tEvent: a.last, tKnown: a.last, family: fam, costUSD: a.cost,
                                         turns: a.turns, tokens: a.tokens))
            }
        }
        // `_te`, then family, as the Python sorts the buckets.
        return out.sorted { ($0.tEvent, $0.family) < ($1.tEvent, $1.family) }
    }

    static func floorDiv(_ a: Millis, _ b: Millis) -> Millis {
        let q = a / b
        return (a % b != 0 && (a < 0) != (b < 0)) ? q - 1 : q
    }

    /// The account's turns in `(after, through]`, priced and bucketed: raw
    /// SQLite where the store is a file (`RawSpendReader`), SwiftData
    /// otherwise. `pace` runs between days (the CPU budget's checkpoint).
    static func readSpend(container: ModelContainer, account: String, after: Date, through: Date,
                          pricing: PricingTable.Snapshot, mode: CostMode,
                          pace: () -> Void = {}) -> [ArenaSpendRow] {
        spendRows(readTurns(container: container, account: account, after: after, through: through,
                            pricing: pricing, mode: mode, pace: pace))
    }

    /// The priced turns `readSpend` buckets.
    static func readTurns(container: ModelContainer, account: String, after: Date, through: Date,
                          pricing: PricingTable.Snapshot, mode: CostMode, pace: () -> Void = {}) -> [Turn] {
        if let url = storeURL(container) {
            var turns: [Turn] = []
            var families: [String: String] = [:]
            let ok = RawSpendReader.forEach(storeURL: url, account: account, after: after, through: through,
                                            between: pace) { s in
                guard s.model != "<synthetic>" else { return }
                let fam = families[s.model] ?? { let f = family(s.model); families[s.model] = f; return f }()
                turns.append(Turn(at: ArenaTime.millis(s.sampledAt), family: fam,
                                  costUSD: cost(s, pricing: pricing, mode: mode), tokens: tokens(s.breakdown)))
            }
            if ok { return turns }
        }
        return readTurnsThroughSwiftData(container: container, account: account, after: after, through: through,
                                         pricing: pricing, mode: mode, pace: pace)
    }

    /// The same through SwiftData: in-memory stores (tests, probes), and the
    /// fallback when the raw read meets a schema it does not know.
    static func readSpendThroughSwiftData(container: ModelContainer, account: String, after: Date, through: Date,
                                          pricing: PricingTable.Snapshot, mode: CostMode,
                                          pace: () -> Void = {}) -> [ArenaSpendRow] {
        spendRows(readTurnsThroughSwiftData(container: container, account: account, after: after, through: through,
                                            pricing: pricing, mode: mode, pace: pace))
    }

    static func readTurnsThroughSwiftData(container: ModelContainer, account: String, after: Date, through: Date,
                                          pricing: PricingTable.Snapshot, mode: CostMode,
                                          pace: () -> Void = {}) -> [Turn] {
        // A day at a time, each through a context of its own and dropped:
        // memory is one day's turns, never the walk's (#337). Not `ModelWalk`:
        // its offset pages assume nothing writes the table mid-walk, and this
        // runs beside the scan, which does. A window is one query, so a turn
        // written meanwhile is in it or not, never counted twice.
        var turns: [Turn] = []
        var from = after
        while from < through {
            let to = min(through, from.addingTimeInterval(86400))
            let lo = from, hi = to
            var d = FetchDescriptor<TokenSample>(
                predicate: #Predicate { $0.accountId == account && $0.sampledAt > lo && $0.sampledAt <= hi })
            d.propertiesToFetch = [\.sampledAt, \.model, \.inputTokens, \.outputTokens, \.cacheReadTokens,
                                   \.cacheCreation5mTokens, \.cacheCreation1hTokens, \.sourceCostUSD,
                                   \.speed, \.inferenceGeo]
            autoreleasepool {
                for s in (try? ModelContext(container).fetch(d)) ?? [] where s.model != "<synthetic>" {
                    turns.append(Turn(at: ArenaTime.millis(s.sampledAt), family: family(s.model),
                                      costUSD: cost(s, pricing: pricing, mode: mode), tokens: tokens(s.breakdown)))
                }
            }
            pace()
            from = to
        }
        return turns
    }

    static func tokens(_ b: TokenBreakdown) -> Int {
        Int(b.inputTokens + b.outputTokens + b.cacheReadTokens + b.cacheCreation5mTokens + b.cacheCreation1hTokens)
    }

    /// One turn's cost, or nil when nothing prices it. `.display` reads as
    /// `.auto` here: display mode zeroes a turn with no stored cost, and a
    /// model fed that zero would learn the account spent nothing.
    static func cost<S: AggregatableSample>(_ s: S, pricing: PricingTable.Snapshot, mode: CostMode) -> Double? {
        let m: CostMode = mode == .display ? .auto : mode
        let c = CostCalculator.sampleCost(s, mode: m, snapshot: pricing)
        if s.sourceCostUSD == nil || m == .calculate,
           c.flags.contains(.unpriced) || c.flags.contains(.unpricedPremium) {
            return nil
        }
        return c.total
    }

    /// The store's ledger, as the live meter resolves it: the one the scan
    /// installed in this process, else read from the store; never the
    /// provisional stand-in.
    static func pricing(container: ModelContainer) -> PricingTable.Snapshot {
        if SampleCostCache.hasLedgerFromStore { return SampleCostCache.current() }
        let ledger = (try? PriceLedgerStore.load(context: ModelContext(container))) ?? .empty
        return PricingTable.Snapshot(pricingByModel: SampleCostCache.current().pricingByModel, ledger: ledger)
    }

    // MARK: - Building

    /// Everything the arena needs about one account up to `builtThrough`.
    public struct Built: Sendable {
        public let store: ArenaHistoryStore
        public let builtThrough: Date
        /// Which full build this is; an extension keeps it. A runner's memo
        /// is good for as long as it holds (`ArenaLiveForecaster`): an
        /// extension keeps the history's start and the generation's offset,
        /// and only appends rows after every earlier cut, so a child forecast
        /// made at a past cut is still the one it would make now. The one
        /// exception is the row the last one ended on, when only being last
        /// kept it (`ThinEnd`): it repeats the reading the rule last kept,
        /// and a thinning of the longer series drops it, so a cut that saw it
        /// saw one repeat more.
        public let generation: UUID
        /// The device's UTC offset in minutes when the generation began, which
        /// its store carries for as long as it lives (`ArenaHistoryStore
        /// .tzOffsetMin`): the models read local time from it, so what they
        /// trained and backtested was made under this one. An extension keeps
        /// it; the cache starts a new generation as soon as the device's
        /// differs (`ArenaHistoryCache.built`).
        public let tzOffsetMin: Int
        /// What it has taken in of each meter's raw readings (`MeterLedger`):
        /// how a later rebuild tells whether any reading before it changed.
        var ledger = MeterLedger()
        /// Where each meter's thinning left off, so an extension thins on
        /// exactly as a build of the whole span would (`ThinEnd`).
        var thinEnds: [ArenaMeterID: ThinEnd] = [:]
        /// The store's own rows: a build used to keep its thinned rows as
        /// well as the store's sorted copy of them, two copies of every
        /// account's 120 days for as long as the history was cached.
        var meters: [ArenaMeterID: [ArenaReading]] { store.meters }
        var spend: [ArenaSpendRow] { store.spend.values.first ?? [] }
    }

    /// `account`'s history from `now - depthDays` to `now`, under the UTC
    /// offset `tzOffsetMin` (nil: the device's at `now`).
    public static func build(container: ModelContainer, account: String, now: Date,
                             depthDays: Int = depthDays, mode: CostMode? = nil,
                             pricing: PricingTable.Snapshot? = nil, tzOffsetMin: Int? = nil,
                             pace: () -> Void = {}) -> Built {
        let since = now.addingTimeInterval(-Double(depthDays) * 86400)
        return build(container: container, account: account, now: now,
                     limits: readLimits(container: container, account: account, since: since),
                     depthDays: depthDays, mode: mode, pricing: pricing, tzOffsetMin: tzOffsetMin, pace: pace)
    }

    /// The same, from limit rows the caller already read (the scorer reads
    /// them once for both the history and the cycles it scores).
    public static func build(container: ModelContainer, account: String, now: Date, limits: LimitRows,
                             depthDays: Int = depthDays, mode: CostMode? = nil,
                             pricing: PricingTable.Snapshot? = nil, tzOffsetMin: Int? = nil,
                             pace: () -> Void = {}) -> Built {
        let since = now.addingTimeInterval(-Double(depthDays) * 86400)
        let turns = readTurns(container: container, account: account, after: since, through: now,
                              pricing: pricing ?? Self.pricing(container: container),
                              mode: mode ?? PacerPreferences.costMode(), pace: pace)
        return make(account: account, now: now, since: since, limits: limits, turns: turns,
                    tzOffsetMin: tzOffsetMin)
    }

    /// A build from rows already read: limits at or after `since`, turns after it.
    static func make(account: String, now: Date, since: Date, limits: LimitRows, turns: [Turn],
                     tzOffsetMin: Int? = nil) -> Built {
        let sinceMs = ArenaTime.millis(since)
        let offset = tzOffsetMin ?? deviceOffsetMin(at: now)
        // Thinned, then cut at the start, as it always was; the ledger takes
        // every raw reading from the start.
        var meters: [ArenaMeterID: [ArenaReading]] = [:]
        var ends: [ArenaMeterID: ThinEnd] = [:]
        var ledger = MeterLedger()
        for (id, rows) in rawMeters(account: account, rows: limits) {
            let ordered = dedupedInOrder(rows)
            let (kept, end) = thinned(ordered)
            meters[id] = kept.filter { $0.tEvent >= sinceMs }
            ends[id] = end
            ledger.add(id, ordered.filter { $0.tEvent >= sinceMs })
        }
        let store = makeStore(account: account, meters: meters, spend: spendRows(turns), since: since,
                              tzOffsetMin: offset)
        return Built(store: store, builtThrough: now, generation: UUID(), tzOffsetMin: offset, ledger: ledger,
                     thinEnds: ends)
    }

    static func makeStore(account: String, meters: [ArenaMeterID: [ArenaReading]], spend: [ArenaSpendRow],
                          since: Date, tzOffsetMin: Int, generationMemo: ArenaMemo = ArenaMemo()) -> ArenaHistoryStore {
        ArenaHistoryStore(meters: meters, spend: spend.isEmpty ? [:] : [account: spend], tzOffsetMin: tzOffsetMin,
                          dataStart: ArenaTime.millis(since), generationMemo: generationMemo)
    }

    /// `built` moved on to `now`: new live rows appended, the open spend
    /// bucket and everything after it re-read, under the same start. Rows
    /// that arrive late with an old timestamp are not seen until the next
    /// full build.
    ///
    /// - Parameters:
    ///   - reuse: whether `built`'s generation is kept under history reuse
    ///     (`ArenaHistoryReuse`, decided at its full read). On, the rows are
    ///     thinned on from where the last thinning left off, and the UTC
    ///     offset stays the generation's. Off, as before it: thinned on from
    ///     the last row, and the store takes `tzOffsetMin`.
    ///   - tzOffsetMin: with `reuse` off, the offset the store takes (nil:
    ///     the device's at `now`).
    public static func extend(_ built: Built, container: ModelContainer, account: String, now: Date,
                              depthDays: Int = depthDays, mode: CostMode? = nil,
                              pricing: PricingTable.Snapshot? = nil, reuse: Bool, tzOffsetMin: Int? = nil,
                              pace: () -> Void = {}) -> Built {
        guard now > built.builtThrough else { return built }
        // Live rows from a little before the last build, so a row written in
        // the same second as the build is not missed; duplicates drop below.
        let fresh = readLiveLimits(container: container, account: account,
                                   since: built.builtThrough.addingTimeInterval(-120))
        let reread = readSpend(container: container, account: account,
                               after: ArenaTime.date(openBucket(built) - 1), through: now,
                               pricing: pricing ?? Self.pricing(container: container),
                               mode: mode ?? PacerPreferences.costMode(), pace: pace)
        return extended(built, account: account, now: now, fresh: fresh, reread: reread, reuse: reuse,
                        tzOffsetMin: tzOffsetMin)
    }

    /// The spend bucket `built`'s last read left open: it and everything
    /// after it are read again by the next extension.
    static func openBucket(_ built: Built) -> Millis {
        floorDiv(ArenaTime.millis(built.builtThrough), spendBucketMillis) * spendBucketMillis
    }

    /// `extend` from rows already read: limit rows (only those after each
    /// meter's newest are taken) and the spend from `openBucket(built)` on.
    static func extended(_ built: Built, account: String, now: Date, fresh: LimitRows,
                         reread: [ArenaSpendRow], reuse: Bool, tzOffsetMin: Int? = nil) -> Built {
        guard now > built.builtThrough else { return built }
        // The start stays where the full build put it, so memo keys (which
        // name it) and backtest lattices hold until the next full build; the
        // depth grows by at most a day (`ArenaHistoryCache.generationCeiling`).
        let sinceMs = built.store.dataStart
        let since = ArenaTime.date(sinceMs)
        let freshMeters = rawMeters(account: account, rows: fresh)
        var meters = built.meters
        var ledger = built.ledger
        var ends = built.thinEnds
        for (id, rows) in freshMeters {
            let old = meters[id] ?? []
            let lastT = old.last?.tEvent ?? .min
            let newer = dedupedInOrder(rows).filter { $0.tEvent > lastT && $0.tEvent >= sinceMs }
            guard !newer.isEmpty else { continue }
            ledger.add(id, newer)
            var out = old
            if reuse {
                ends[id] = thinOn(&out, end: ends[id], newer: newer)
            } else {
                // Without history reuse, as before it (#536): on from the
                // last row, which stays, with the keepalive counted from it.
                // The rows a generation is made from then are the rows it was
                // made from before, so its forecasts are the baseline reuse is
                // measured against (`ArenaHistoryReuse`). No `ThinEnd` holds
                // for this, and none is needed: such a history is never
                // carried on (`ArenaHistoryCache.built`).
                ends[id] = nil
                if let prev = out.last {
                    _ = thinTail(newer[...], previous: prev, lastKept: prev.tEvent, into: &out)
                } else {
                    out = thin(newer)
                }
            }
            meters[id] = out
        }
        meters = meters.mapValues { rows in rows.filter { $0.tEvent >= sinceMs } }

        let open = openBucket(built)
        let kept = built.spend.filter { $0.tEvent < open && $0.tEvent >= sinceMs }
        let spend = kept + reread.filter { $0.tEvent >= open }
        // The generation's memo goes on with it (`ArenaHistoryStore
        // .generationMemo`), and under reuse its offset too (`Built
        // .tzOffsetMin`). Without, the store takes the device's offset at
        // each extension, as it did before reuse.
        let offset = reuse ? built.tzOffsetMin : (tzOffsetMin ?? deviceOffsetMin(at: now))
        return Built(store: makeStore(account: account, meters: meters, spend: spend, since: since,
                                      tzOffsetMin: offset, generationMemo: built.store.generationMemo),
                     builtThrough: now, generation: built.generation, tzOffsetMin: offset,
                     ledger: ledger, thinEnds: ends)
    }

    /// The live tables only (new rows never land in the archive).
    static func readLiveLimits(container: ModelContainer, account: String, since: Date) -> LimitRows {
        if let url = storeURL(container),
           let r = RawLimitReader.rateRows(storeURL: url, account: account, since: since),
           let s = RawLimitReader.scopedRows(storeURL: url, account: account, since: since) {
            return LimitRows(rate: r, scoped: s)
        }
        let context = ModelContext(container)
        var rd = FetchDescriptor<RateLimitSample>(predicate: LimitScope.rateLimitPredicate(account: account, since: since))
        rd.sortBy = [SortDescriptor(\.sampledAt)]
        var sd = FetchDescriptor<UsageLimitSample>(predicate: LimitScope.usageLimitPredicate(account: account, since: since))
        sd.sortBy = [SortDescriptor(\.sampledAt)]
        return LimitRows(
            rate: ((try? context.fetch(rd)) ?? []).map {
                .init(window: $0.window, at: $0.sampledAt, usedPercentage: $0.usedPercentage, resetsAt: $0.resetsAt)
            },
            scoped: ((try? context.fetch(sd)) ?? []).map {
                .init(identity: $0.identity, group: $0.group, label: $0.label, modelId: $0.modelId,
                      modelDisplayName: $0.modelDisplayName, surface: $0.surface, at: $0.sampledAt,
                      usedPercentage: $0.percent, resetsAt: $0.resetsAt, inLatestBatch: false, isActive: $0.isActive)
            })
    }

    /// `meters` without the thinning, for appending.
    static func rawMeters(account: String, rows: LimitRows) -> [ArenaMeterID: [ArenaReading]] {
        var raw: [ArenaMeterID: [ArenaReading]] = [:]
        for r in rows.rate where r.window == "five_hour" || r.window == "seven_day" {
            let t = ArenaTime.millis(r.at)
            raw[ArenaMeterID(account: account, windowKind: r.window), default: []].append(
                ArenaReading(tEvent: t, tKnown: t, utilPct: r.usedPercentage,
                             resetsAt: r.resetsAt.map(ArenaTime.millis), active: r.resetsAt != nil))
        }
        for r in rows.scoped where r.identity.hasPrefix("weekly_scoped|") {
            guard let cap = scopeModel(identity: r.identity, display: r.modelDisplayName) else { continue }
            let t = ArenaTime.millis(r.at)
            raw[ArenaMeterID(account: account, windowKind: "weekly_scoped", scopeModel: cap), default: []].append(
                ArenaReading(tEvent: t, tKnown: t, utilPct: r.usedPercentage,
                             resetsAt: r.resetsAt.map(ArenaTime.millis), active: r.resetsAt != nil))
        }
        return raw
    }
}

// MARK: - Rebuilds

/// Each meter's raw readings a build took in: their count, an order-free sum
/// of their hashes, and the newest. A later read of the same span compares
/// its own to tell whether any reading at or before that changed since
/// (`ArenaHistoryBuilder.rebuild`).
public struct MeterLedger: Sendable, Equatable {
    struct Entry: Sendable, Equatable {
        var count = 0
        var sum: UInt64 = 0
        var through: Millis = .min
    }
    var meters: [ArenaMeterID: Entry] = [:]

    mutating func add(_ id: ArenaMeterID, _ rows: [ArenaReading]) {
        guard !rows.isEmpty else { return }
        var e = meters[id] ?? Entry()
        for r in rows {
            e.count += 1
            e.sum &+= Self.hash(r)
            e.through = max(e.through, r.tEvent)
        }
        meters[id] = e
    }

    /// FNV-1a over every field of a reading.
    static func hash(_ r: ArenaReading) -> UInt64 {
        var h: UInt64 = 0xcbf2_9ce4_8422_2325
        func mix(_ v: UInt64) {
            var x = v
            for _ in 0..<8 { h ^= x & 0xff; h = h &* 0x0000_0100_0000_01b3; x >>= 8 }
        }
        mix(UInt64(bitPattern: r.tEvent))
        mix(UInt64(bitPattern: r.tKnown))
        mix(r.utilPct.map { $0.bitPattern } ?? 0x7ff8_0000_dead_0001)
        mix(r.resetsAt.map { UInt64(bitPattern: $0) } ?? 0x7ff8_0000_dead_0002)
        mix(r.active ? 1 : 0)
        return h
    }
}

/// Why a history read again from the store cannot carry on the generation it
/// replaces (`ArenaHistoryCache`): what the arena models' memoized work (the
/// learned meter models' trained states, the calibration layer's backtests)
/// was made from changed. The class is what `arena.history.retrained.<reason>`
/// counts.
public enum ArenaRebuildReason: String, Sendable, CaseIterable {
    /// A reading or a turn before the last build's end was added, changed or
    /// removed (a transcript scanned late, a streamed turn finished, turns
    /// restamped onto another account, duplicates removed).
    case lateData = "late_data"
    /// The same turns cost something else: the price catalog, the curated
    /// price history or the cost mode moved.
    case catalog
    /// A meter appeared or went away before the last build's end: a new
    /// window kind or per-model cap, or one Anthropic stopped reporting.
    case windows
    /// The device's UTC offset moved (the models read local time).
    case timezone
    /// The app build or the arena's code (a model's version) differs.
    case version
    /// A model's settings (calibration and conformal ones included) or the
    /// engine's tuned parameters (`EngineParams`) differ.
    case params
    /// The account's plan tier moved.
    case plan
    /// The models that can run (their weights on this Mac) changed.
    case models
    /// The generation is a day old (`ArenaHistoryCache.generationCeiling`).
    case ceiling
    /// History reuse is off (`ArenaHistoryReuse`), for this read or for the
    /// generation it replaces: every six-hourly read is a new generation, as
    /// before reuse. What the fleet counts while it ships off.
    case disabled
}

/// Everything besides the store's rows that the arena models' memoized work
/// depends on, or that the owner asked to start a generation over on
/// (2026-12-04). Within one process most cannot move (the build, the models'
/// code and settings, `EngineParams`); they are here so a change is a new
/// generation however it comes about.
public struct ArenaRebuildInputs: Sendable, Equatable {
    /// The app build and every registered model's name and version.
    public var version: String
    /// Every model's settings and `EngineParams.current.versionTag`.
    public var params: String
    /// The price catalog, the price ledger (curated history included) and
    /// the cost mode the history's spend is priced with.
    public var catalog: String
    /// The account's plan: subscription type and rate-limit tier.
    public var plan: String
    /// The models whose weights are on this Mac.
    public var models: String

    public init(version: String = "", params: String = "", catalog: String = "", plan: String = "",
                models: String = "") {
        self.version = version; self.params = params; self.catalog = catalog; self.plan = plan
        self.models = models
    }

    /// The first input that differs from `old`, in the order the reasons are
    /// listed.
    func change(from old: ArenaRebuildInputs) -> ArenaRebuildReason? {
        if version != old.version { return .version }
        if params != old.params { return .params }
        if models != old.models { return .models }
        if plan != old.plan { return .plan }
        if catalog != old.catalog { return .catalog }
        return nil
    }

    /// FNV-1a of a string, for the fingerprints above.
    static func digest(_ text: String) -> String {
        var h: UInt64 = 0xcbf2_9ce4_8422_2325
        for b in text.utf8 { h ^= UInt64(b); h = h &* 0x0000_0100_0000_01b3 }
        return String(h, radix: 16)
    }

    /// The pricing fingerprint: every catalog entry, every ledger record and
    /// the cost mode.
    static func catalog(_ pricing: PricingTable.Snapshot, mode: CostMode) -> String {
        let models = pricing.pricingByModel.keys.sorted().map { "\($0)=\(String(describing: pricing.pricingByModel[$0]!))" }
        return digest(models.joined(separator: ";") + "|" + String(describing: pricing.ledger.records) + "|"
                      + "\(mode)")
    }
}

extension ArenaHistoryBuilder {
    /// `old`'s account read again over `old`'s whole span (its start to
    /// `now`), and why that read cannot carry on `old`'s generation, if it
    /// cannot. Nil: every reading and every closed spend bucket up to `old`'s
    /// end is exactly what `old` holds, and its UTC offset is `tzOffsetMin`
    /// (nil: the device's at `now`), so whatever was made from `old` is what
    /// a fresh build would make (`ArenaHistoryCache`). Then the build is
    /// `old` moved on to `now` from this read; otherwise a new build over the
    /// usual depth, from the same rows. Only under history reuse
    /// (`ArenaHistoryReuse`): `old` must have been extended under it.
    static func rebuild(_ old: Built, container: ModelContainer, account: String, now: Date,
                        depthDays: Int = depthDays, mode: CostMode? = nil, pricing: PricingTable.Snapshot? = nil,
                        tzOffsetMin: Int? = nil, pace: () -> Void = {}) -> (reason: ArenaRebuildReason?, built: Built) {
        let offset = tzOffsetMin ?? deviceOffsetMin(at: now)
        let start = ArenaTime.date(old.store.dataStart)
        let limits = readLimits(container: container, account: account, since: start)
        let turns = readTurns(container: container, account: account, after: start, through: now,
                              pricing: pricing ?? Self.pricing(container: container),
                              mode: mode ?? PacerPreferences.costMode(), pace: pace)
        if let reason = difference(old, limits: limits, turns: turns, account: account, tzOffsetMin: offset) {
            let since = now.addingTimeInterval(-Double(depthDays) * 86400)
            let sinceMs = ArenaTime.millis(since)
            // The rows read, cut to the usual depth: one read for both.
            let recent = LimitRows(rate: limits.rate.filter { $0.at >= since },
                                   scoped: limits.scoped.filter { $0.at >= since })
            return (reason, make(account: account, now: now, since: since, limits: recent,
                                 turns: turns.filter { $0.at > sinceMs }, tzOffsetMin: offset))
        }
        let open = openBucket(old)
        return (nil, extended(old, account: account, now: now, fresh: limits,
                              reread: spendRows(turns.filter { $0.at >= open }), reuse: true))
    }

    /// What differs between `old` and the rows read again over its span,
    /// under the UTC offset `tzOffsetMin`.
    static func difference(_ old: Built, limits: LimitRows, turns: [Turn], account: String,
                           tzOffsetMin: Int) -> ArenaRebuildReason? {
        if old.tzOffsetMin != tzOffsetMin { return .timezone }
        // Readings: each meter's, up to the newest `old` took of it or the
        // last read's end (less the two minutes an extension reads again),
        // whichever is later. A reading that arrived after the read that
        // would have covered it is in that span, and `old` does not have it.
        let startMs = old.store.dataStart
        let end = ArenaTime.millis(old.builtThrough) - 120_000
        let raw = rawMeters(account: account, rows: limits)
        var seen = MeterLedger()
        for (id, rows) in raw {
            let horizon = max(old.ledger.meters[id]?.through ?? .min, end)
            seen.add(id, dedupedInOrder(rows).filter { $0.tEvent >= startMs && $0.tEvent <= horizon })
        }
        let before = Set(old.ledger.meters.filter { $0.value.count > 0 }.keys)
        let after = Set(seen.meters.filter { $0.value.count > 0 }.keys)
        if before != after { return .windows }
        for id in before {
            let a = old.ledger.meters[id]!, b = seen.meters[id]!
            if a.count != b.count || a.sum != b.sum { return .lateData }
        }
        // Spend: every bucket `old` closed. The open one and everything after
        // it are read again by any extension.
        let open = openBucket(old)
        let had = old.spend.filter { $0.tEvent < open }
        let has = spendRows(turns.filter { $0.at < open })
        if had != has {
            let sameTurns = had.count == has.count && zip(had, has).allSatisfy {
                $0.tEvent == $1.tEvent && $0.family == $1.family && $0.turns == $1.turns && $0.tokens == $1.tokens
            }
            return sameTurns ? .catalog : .lateData
        }
        return nil
    }
}

/// Each account's arena history, kept between uses and moved on rather than
/// rebuilt: a full build reads 120 days of limits and turns, an extension only
/// what arrived since. Read again in full every `fullRebuildInterval` to pick
/// up rows that arrive late with old timestamps (a transcript scanned after
/// the fact), which an extension never sees.
///
/// **Generations.** What the arena models make once and reuse (the learned
/// meter models' trained states, the calibration layer's backtests) lives as
/// long as the build's generation (`ArenaHistoryStore.generationMemo`, the
/// live lane's runner). A new generation retrains all of it: one live round
/// of 45–80 minutes at the everyday share, five a day on the owner's Mac. So
/// the six-hourly read keeps the generation when it would change nothing:
/// every reading and every closed spend bucket up to the last build's end is
/// exactly what the generation holds, and none of its other inputs moved
/// (`ArenaRebuildInputs`). Anything else starts a new one
/// (`ArenaRebuildReason`), and so does a day (`generationCeiling`), however
/// unchanged it looks: an input this misses can only cost that. The device's
/// UTC offset is checked on every use, not only at that read: a generation
/// keeps the offset it began with, and one that differs from the device's
/// (travel, a daylight-saving change) is replaced at once.
///
/// All of that is history reuse, behind `ArenaHistoryReuse` (off in
/// releases until its effect is measured). Off, the cache does what it did
/// before reuse: every six-hourly read is a new generation, extensions thin
/// on from their last row and take the device's offset at the time, and a
/// moved offset waits for that read. The switch is read at each full read,
/// and a generation's extensions follow what it was read under.
public actor ArenaHistoryCache {
    public static let fullRebuildInterval: TimeInterval = 6 * 3600
    /// The longest a generation lives, whatever the reads say: the backstop
    /// for an input nothing here watches. A day: the learned models train a
    /// day's bucket at a time anyway (`train_align_h`), so this costs at most
    /// a second training a day, against four before.
    public static let generationCeiling: TimeInterval = 24 * 3600
    /// An extension younger than this is reused as is.
    public static let reuseInterval: TimeInterval = 30

    private let container: ModelContainer
    private let pricing: PricingTable.Snapshot?
    private let pace: @Sendable () -> Void
    private let inputs: @Sendable (String) -> ArenaRebuildInputs
    private let tzOffsetMin: @Sendable (Date) -> Int
    private let historyReuse: @Sendable () -> Bool
    private struct Entry {
        var built: ArenaHistoryBuilder.Built
        /// When it was last read in full.
        var fullAt: Date
        /// When its generation began.
        var generationAt: Date
        /// Empty without reuse: nothing compares them then.
        var inputs: ArenaRebuildInputs
        /// Whether history reuse was on at the read that began or last kept
        /// this generation: how its extensions carry it on, and whether the
        /// next six-hourly read may keep it.
        var reuse: Bool
    }
    private var entries: [String: Entry] = [:]
    /// What each six-hourly read, and each move of the UTC offset, decided
    /// (tests; the app counts them in telemetry).
    nonisolated let decisions = ArenaRebuildTally()
    /// Its own background queue, not the shared cooperative pool: a full
    /// build reads and prices months of turns, synchronously, and pauses for
    /// the CPU budget (`pace`) while it does. A live request that waits on it
    /// lifts the queue to its own priority for as long as it waits.
    private let queue = DispatchSerialQueue(label: "com.ericandrechek.pacer.arena.history", qos: BackgroundQoS.queue)
    public nonisolated var unownedExecutor: UnownedSerialExecutor { queue.asUnownedSerialExecutor() }

    /// - Parameters:
    ///   - pace: called between the days a build reads (the arena's CPU budget).
    ///   - inputs: an account's inputs besides its rows (`ArenaRebuildInputs`).
    ///   - tzOffsetMin: the device's UTC offset at an instant, in minutes
    ///     (tests move it).
    ///   - historyReuse: whether history reuse is on (`ArenaHistoryReuse`),
    ///     asked at each full read.
    public init(container: ModelContainer, pricing: PricingTable.Snapshot? = nil,
                pace: @escaping @Sendable () -> Void = {},
                inputs: @escaping @Sendable (String) -> ArenaRebuildInputs = { _ in ArenaRebuildInputs() },
                tzOffsetMin: @escaping @Sendable (Date) -> Int = { ArenaHistoryBuilder.deviceOffsetMin(at: $0) },
                historyReuse: @escaping @Sendable () -> Bool = { ArenaHistoryReuse.isEnabled() }) {
        self.container = container; self.pricing = pricing; self.pace = pace; self.inputs = inputs
        self.tzOffsetMin = tzOffsetMin; self.historyReuse = historyReuse
    }

    /// `account`'s history known at `now`.
    public func built(account: String, now: Date = Date()) -> ArenaHistoryBuilder.Built {
        let offset = tzOffsetMin(now)
        guard var e = entries[account] else {
            let reuse = historyReuse()
            let fresh = fullBuild(account: account, now: now, tzOffsetMin: offset)
            entries[account] = Entry(built: fresh, fullAt: now, generationAt: now,
                                     inputs: reuse ? inputs(account) : ArenaRebuildInputs(), reuse: reuse)
            MemoryHygiene.relieve(minimumInterval: MemoryHygiene.recurringReliefInterval)
            return fresh
        }
        // Before anything else, extensions and reuse included: the models
        // read local time from the offset, so a generation's trained states
        // and backtests were made under its own. Checked only at the
        // six-hourly read, a move was never seen there, since every
        // extension in between had already stamped the new offset on the
        // store, and the old work stayed in use for up to a day (#544 review).
        // Without reuse a generation lives six hours, and extensions stamp
        // the device's offset as they always did.
        if e.reuse, e.built.tzOffsetMin != offset {
            let next = fullBuild(account: account, now: now, tzOffsetMin: offset)
            settle(account: account, now: now, reason: .timezone, next: next, generationAt: e.generationAt,
                   inputs: inputs(account), reuse: true)
            return next
        }
        if now.timeIntervalSince(e.fullAt) < Self.fullRebuildInterval {
            if now.timeIntervalSince(e.built.builtThrough) < Self.reuseInterval { return e.built }
            e.built = ArenaHistoryBuilder.extend(e.built, container: container, account: account, now: now,
                                                 pricing: pricing, reuse: e.reuse, tzOffsetMin: offset, pace: pace)
            entries[account] = e
            return e.built
        }
        // The switch, once per six-hourly read. Off for this read, or for the
        // generation it replaces (whose extensions did not thin as a build
        // does, so it cannot be carried on): a new generation, as every read
        // made before reuse.
        let reuse = historyReuse()
        guard reuse, e.reuse else {
            let next = fullBuild(account: account, now: now, tzOffsetMin: offset)
            settle(account: account, now: now, reason: .disabled, next: next, generationAt: e.generationAt,
                   inputs: reuse ? inputs(account) : ArenaRebuildInputs(), reuse: reuse)
            return next
        }
        let current = inputs(account)
        let next: ArenaHistoryBuilder.Built
        let reason: ArenaRebuildReason?
        if now.timeIntervalSince(e.generationAt) >= Self.generationCeiling {
            reason = .ceiling
            next = fullBuild(account: account, now: now, tzOffsetMin: offset)
        } else if let changed = current.change(from: e.inputs) {
            reason = changed
            next = fullBuild(account: account, now: now, tzOffsetMin: offset)
        } else {
            (reason, next) = ArenaHistoryBuilder.rebuild(e.built, container: container, account: account, now: now,
                                                         pricing: pricing, tzOffsetMin: offset, pace: pace)
        }
        settle(account: account, now: now, reason: reason, next: next, generationAt: e.generationAt, inputs: current,
               reuse: true)
        return next
    }

    private func fullBuild(account: String, now: Date, tzOffsetMin: Int) -> ArenaHistoryBuilder.Built {
        ArenaHistoryBuilder.build(container: container, account: account, now: now, pricing: pricing,
                                  tzOffsetMin: tzOffsetMin, pace: pace)
    }

    /// Keeps `next`, read in full at `now`: a new generation when there is a
    /// reason, else the one that began at `generationAt` carried on.
    private func settle(account: String, now: Date, reason: ArenaRebuildReason?, next: ArenaHistoryBuilder.Built,
                        generationAt: Date, inputs current: ArenaRebuildInputs, reuse: Bool) {
        decisions.record(reason)
        if let reason {
            TelemetryCounters.add("arena.history.retrained.\(reason.rawValue)")
            entries[account] = Entry(built: next, fullAt: now, generationAt: now, inputs: current, reuse: reuse)
            Log.write("Arena", "history …\(account.suffix(4)): new generation (\(reason.rawValue))")
        } else {
            TelemetryCounters.add("arena.history.reused")
            entries[account] = Entry(built: next, fullAt: now, generationAt: generationAt, inputs: current,
                                     reuse: reuse)
        }
        MemoryHygiene.relieve(minimumInterval: MemoryHygiene.recurringReliefInterval)
    }

    public func store(account: String, now: Date = Date()) -> ArenaHistoryStore {
        built(account: account, now: now).store
    }

    /// Hand the cache a history built elsewhere (the scorer's full read): a
    /// new generation, under the switch as it is now (a full read).
    public func install(_ built: ArenaHistoryBuilder.Built, account: String) {
        let reuse = historyReuse()
        entries[account] = Entry(built: built, fullAt: built.builtThrough, generationAt: built.builtThrough,
                                 inputs: reuse ? inputs(account) : ArenaRebuildInputs(), reuse: reuse)
    }

    public func forget(account: String) { entries[account] = nil }

    /// Whether it holds a history for `account`.
    public func holds(account: String) -> Bool { entries[account] != nil }
}

/// What the six-hourly reads decided: kept the generation, or started a new
/// one and why.
final class ArenaRebuildTally: @unchecked Sendable {
    private let lock = NSLock()
    private var counts: [String: Int] = [:]
    func record(_ reason: ArenaRebuildReason?) {
        lock.lock(); counts[reason?.rawValue ?? "reused", default: 0] += 1; lock.unlock()
    }
    var reused: Int { count("reused") }
    func count(_ reason: ArenaRebuildReason) -> Int { count(reason.rawValue) }
    private func count(_ key: String) -> Int { lock.lock(); defer { lock.unlock() }; return counts[key] ?? 0 }
}
