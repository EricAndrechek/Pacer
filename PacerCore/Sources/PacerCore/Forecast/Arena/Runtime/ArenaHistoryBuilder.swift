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
    public static func thin(_ rows: [ArenaReading]) -> [ArenaReading] {
        guard rows.count > 2 else { return rows }
        var out = [rows[0]]
        out.reserveCapacity(rows.count / 4 + 2)
        thinTail(rows.dropFirst(), previous: rows[0], into: &out)
        return out
    }

    /// The thinning loop over `rows`, continuing after `previous` (the raw row
    /// before them, which is also the last one kept). Always keeps the last.
    static func thinTail(_ rows: ArraySlice<ArenaReading>, previous: ArenaReading, into out: inout [ArenaReading]) {
        var prev = previous
        var lastKept = previous.tEvent
        let lastIndex = rows.indices.last
        for i in rows.indices {
            let r = rows[i]
            // Unknown values and resets compare as -1, as the Python's
            // `fill_null(-1)`: a reset appearing or vanishing is a change.
            let changed = (r.utilPct ?? -1) != (prev.utilPct ?? -1)
                || r.active != prev.active
                || abs((r.resetsAt ?? -1) - (prev.resetsAt ?? -1)) >= cycleChangeMillis
                || r.tEvent - lastKept >= keepaliveMillis
            if changed || i == lastIndex {
                out.append(r)
                lastKept = r.tEvent
            }
            prev = r
        }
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
            let cutoff = newest.addingTimeInterval(-2)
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
            if ok { return spendRows(turns) }
        }
        return readSpendThroughSwiftData(container: container, account: account, after: after, through: through,
                                         pricing: pricing, mode: mode, pace: pace)
    }

    /// The same through SwiftData: in-memory stores (tests, probes), and the
    /// fallback when the raw read meets a schema it does not know.
    static func readSpendThroughSwiftData(container: ModelContainer, account: String, after: Date, through: Date,
                                          pricing: PricingTable.Snapshot, mode: CostMode,
                                          pace: () -> Void = {}) -> [ArenaSpendRow] {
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
        return spendRows(turns)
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
        /// extension only appends rows after every earlier cut, and keeps
        /// the history's start, so a child forecast made at a past cut is
        /// still the one it would make now.
        public let generation: UUID
        /// The store's own rows: a build used to keep its thinned rows as
        /// well as the store's sorted copy of them, two copies of every
        /// account's 120 days for as long as the history was cached.
        var meters: [ArenaMeterID: [ArenaReading]] { store.meters }
        var spend: [ArenaSpendRow] { store.spend.values.first ?? [] }
    }

    /// `account`'s history from `now - depthDays` to `now`.
    public static func build(container: ModelContainer, account: String, now: Date,
                             depthDays: Int = depthDays, mode: CostMode? = nil,
                             pricing: PricingTable.Snapshot? = nil, pace: () -> Void = {}) -> Built {
        let since = now.addingTimeInterval(-Double(depthDays) * 86400)
        return build(container: container, account: account, now: now,
                     limits: readLimits(container: container, account: account, since: since),
                     depthDays: depthDays, mode: mode, pricing: pricing, pace: pace)
    }

    /// The same, from limit rows the caller already read (the scorer reads
    /// them once for both the history and the cycles it scores).
    public static func build(container: ModelContainer, account: String, now: Date, limits: LimitRows,
                             depthDays: Int = depthDays, mode: CostMode? = nil,
                             pricing: PricingTable.Snapshot? = nil, pace: () -> Void = {}) -> Built {
        let since = now.addingTimeInterval(-Double(depthDays) * 86400)
        let sinceMs = ArenaTime.millis(since)
        let meters = meters(account: account, rows: limits).mapValues { $0.filter { $0.tEvent >= sinceMs } }
        let spend = readSpend(container: container, account: account, after: since, through: now,
                              pricing: pricing ?? Self.pricing(container: container),
                              mode: mode ?? PacerPreferences.costMode(), pace: pace)
        let store = makeStore(account: account, meters: meters, spend: spend, now: now, since: since)
        return Built(store: store, builtThrough: now, generation: UUID())
    }

    static func makeStore(account: String, meters: [ArenaMeterID: [ArenaReading]], spend: [ArenaSpendRow],
                          now: Date, since: Date, generationMemo: ArenaMemo = ArenaMemo()) -> ArenaHistoryStore {
        ArenaHistoryStore(meters: meters, spend: spend.isEmpty ? [:] : [account: spend],
                          tzOffsetMin: TimeZone.current.secondsFromGMT(for: now) / 60,
                          dataStart: ArenaTime.millis(since), generationMemo: generationMemo)
    }

    /// `built` moved on to `now`: new live rows appended (thinned on from the
    /// last kept row), the open spend bucket and everything after it re-read,
    /// and rows older than the depth dropped. Rows that arrive late with an
    /// old timestamp are not seen until the next full build.
    public static func extend(_ built: Built, container: ModelContainer, account: String, now: Date,
                              depthDays: Int = depthDays, mode: CostMode? = nil,
                              pricing: PricingTable.Snapshot? = nil, pace: () -> Void = {}) -> Built {
        guard now > built.builtThrough else { return built }
        // The start stays where the full build put it, so memo keys (which
        // name it) and backtest lattices hold until the next full build; the
        // depth grows by at most the six hours between full builds.
        let sinceMs = built.store.dataStart
        let since = ArenaTime.date(sinceMs)
        // Live rows from a little before the last build, so a row written in
        // the same second as the build is not missed; duplicates drop below.
        let fresh = readLiveLimits(container: container, account: account,
                                   since: built.builtThrough.addingTimeInterval(-120))
        let freshMeters = rawMeters(account: account, rows: fresh)
        var meters = built.meters
        for (id, rows) in freshMeters {
            let old = meters[id] ?? []
            let lastT = old.last?.tEvent ?? .min
            let newer = dedupedInOrder(rows).filter { $0.tEvent > lastT }
            guard !newer.isEmpty else { continue }
            var out = old
            if let prev = old.last {
                thinTail(newer[...], previous: prev, into: &out)
            } else {
                out = thin(newer)
            }
            meters[id] = out
        }
        meters = meters.mapValues { rows in rows.filter { $0.tEvent >= sinceMs } }

        let openBucket = floorDiv(ArenaTime.millis(built.builtThrough), spendBucketMillis) * spendBucketMillis
        let kept = built.spend.filter { $0.tEvent < openBucket && $0.tEvent >= sinceMs }
        let reread = readSpend(container: container, account: account,
                               after: ArenaTime.date(openBucket - 1), through: now,
                               pricing: pricing ?? Self.pricing(container: container),
                               mode: mode ?? PacerPreferences.costMode(), pace: pace)
        let spend = kept + reread
        // The generation's memo goes on with it (`ArenaHistoryStore.generationMemo`).
        return Built(store: makeStore(account: account, meters: meters, spend: spend, now: now, since: since,
                                      generationMemo: built.store.generationMemo),
                     builtThrough: now, generation: built.generation)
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

/// Each account's arena history, kept between uses and moved on rather than
/// rebuilt: a full build reads 120 days of limits and turns, an extension only
/// what arrived since. Rebuilt in full every `fullRebuildInterval` to pick up
/// rows that arrive late with old timestamps (a transcript scanned after the
/// fact).
public actor ArenaHistoryCache {
    public static let fullRebuildInterval: TimeInterval = 6 * 3600
    /// An extension younger than this is reused as is.
    public static let reuseInterval: TimeInterval = 30

    private let container: ModelContainer
    private let pricing: PricingTable.Snapshot?
    private let pace: @Sendable () -> Void
    private var entries: [String: (built: ArenaHistoryBuilder.Built, fullAt: Date)] = [:]
    /// Its own background queue, not the shared cooperative pool: a full
    /// build reads and prices months of turns, synchronously, and pauses for
    /// the CPU budget (`pace`) while it does. A live request that waits on it
    /// lifts the queue to its own priority for as long as it waits.
    private let queue = DispatchSerialQueue(label: "com.ericandrechek.pacer.arena.history", qos: BackgroundQoS.queue)
    public nonisolated var unownedExecutor: UnownedSerialExecutor { queue.asUnownedSerialExecutor() }

    /// - Parameter pace: called between the days a build reads (the arena's
    ///   CPU budget).
    public init(container: ModelContainer, pricing: PricingTable.Snapshot? = nil,
                pace: @escaping @Sendable () -> Void = {}) {
        self.container = container; self.pricing = pricing; self.pace = pace
    }

    /// `account`'s history known at `now`.
    public func built(account: String, now: Date = Date()) -> ArenaHistoryBuilder.Built {
        if let e = entries[account], now.timeIntervalSince(e.fullAt) < Self.fullRebuildInterval {
            if now.timeIntervalSince(e.built.builtThrough) < Self.reuseInterval { return e.built }
            let next = ArenaHistoryBuilder.extend(e.built, container: container, account: account, now: now,
                                                  pricing: pricing, pace: pace)
            entries[account] = (next, e.fullAt)
            return next
        }
        let fresh = ArenaHistoryBuilder.build(container: container, account: account, now: now, pricing: pricing,
                                              pace: pace)
        entries[account] = (fresh, now)
        MemoryHygiene.relieve(minimumInterval: MemoryHygiene.recurringReliefInterval)
        return fresh
    }

    public func store(account: String, now: Date = Date()) -> ArenaHistoryStore {
        built(account: account, now: now).store
    }

    /// Hand the cache a history built elsewhere (the scorer's full read).
    public func install(_ built: ArenaHistoryBuilder.Built, account: String) {
        entries[account] = (built, built.builtThrough)
    }

    public func forget(account: String) { entries[account] = nil }

    /// Whether it holds a history for `account`.
    public func holds(account: String) -> Bool { entries[account] != nil }
}
