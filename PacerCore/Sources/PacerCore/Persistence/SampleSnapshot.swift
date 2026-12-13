import Foundation
import SwiftData

/// Every `TokenSample`, projected to plain values and fetched **once** per
/// scan cycle.
///
/// The rollup workers — daily, hourly, and project — each took the same
/// `fetch(FetchDescriptor<TokenSample>())` when they fell to their bulk path,
/// in three separate `ModelContext`s. On a cold start every bucket is new, so
/// all three fire and the same table is materialized three times: measured at
/// ~3 s each, 9 s of a 25.8 s first launch spent re-reading rows the previous
/// worker had just read.
///
/// They can't share the SwiftData objects — those are context-bound and the
/// workers are separate actors — so they share this instead. A `Sendable`
/// value type crosses actor boundaries freely, and the aggregation each worker
/// does was always pure arithmetic over exactly these fields.
public struct SampleSnapshot: Sendable {

    /// One sample, carrying only what the rollups actually read. Deliberately
    /// not every column: this is copied per row, so anything unused here is
    /// pure cost.
    public struct Row: Sendable {
        public let date: String
        public let model: String
        public let projectPath: String?
        public let sessionId: String?
        public let sampledAt: Date
        /// Local hour as STORED on the sample — never re-derived here. See
        /// `TokenSample.localHour`.
        public let localHour: Int
        public let ccVersion: String?
        public let breakdown: TokenBreakdown
        public let sourceCostUSD: Double?
        /// `TokenSample.accountId`. nil for turns recorded before the
        /// activation trail existed — see `AccountActivation`.
        public let accountId: String?
        /// `TokenSample.speed` / `.inferenceGeo` — what selects a premium price.
        public let speed: String?
        public let inferenceGeo: String?

        public init(
            date: String, model: String, projectPath: String?, sessionId: String?,
            sampledAt: Date, localHour: Int, ccVersion: String?, breakdown: TokenBreakdown,
            sourceCostUSD: Double?, accountId: String? = nil,
            speed: String? = nil, inferenceGeo: String? = nil
        ) {
            self.speed = speed
            self.inferenceGeo = inferenceGeo
            self.date = date
            self.model = model
            self.projectPath = projectPath
            self.sessionId = sessionId
            self.sampledAt = sampledAt
            self.localHour = localHour
            self.ccVersion = ccVersion
            self.breakdown = breakdown
            self.sourceCostUSD = sourceCostUSD
            self.accountId = accountId
        }
    }

    public let rows: [Row]

    public init(rows: [Row]) { self.rows = rows }

    /// Project every stored sample. The caller decides *when* — see
    /// `SampleSnapshotCache`, which makes sure that's at most once a cycle.
    ///
    /// Paged (#337), not `enumerate`d: the "floor any full walk reaches" that
    /// #327 measured at ~1.6 GB was `enumerate` itself, which peaked at 3.3 GB
    /// on a 746k-row store; a whole rebuild through `ModelWalk` peaked at
    /// 317 MB.
    public static func fetch(from container: ModelContainer) throws -> SampleSnapshot {
        // Straight from SQLite when the store is a file (#335): a few seconds
        // instead of tens, and no fetch on the coordinator the main thread's
        // reads share. An in-memory store, or any surprise in the file, walks
        // it through SwiftData as before.
        if let url = RawSampleReader.storeURL(of: container),
           let rows = RawSampleReader.rows(storeURL: url) {
            return SampleSnapshot(rows: rows)
        }
        return try fetchThroughSwiftData(from: container)
    }

    /// The SwiftData walk: the fallback, and the reference the raw reader is
    /// held to (`RawSampleReaderParityTests`).
    static func fetchThroughSwiftData(from container: ModelContainer) throws -> SampleSnapshot {
        var rows: [Row] = []
        // A SQL COUNT, and it saves ~20 regrowth copies of a 750k-row array.
        rows.reserveCapacity(try ModelContext(container).fetchCount(FetchDescriptor<TokenSample>()))
        var descriptor = FetchDescriptor<TokenSample>()
        // Every column `Row` reads, and nothing else — `dedupKey` and
        // `originalProjectPath` are the widest strings on the row and no
        // rollup reads them. SwiftData may ignore this (AGENTS.md); it can't
        // hurt, because nothing below touches a column left out.
        descriptor.propertiesToFetch = [
            \.date, \.model, \.projectPath, \.sessionId, \.sampledAt, \.localHour, \.ccVersion,
            \.inputTokens, \.outputTokens, \.cacheReadTokens, \.cacheCreation5mTokens,
            \.cacheCreation1hTokens, \.sourceCostUSD, \.accountId, \.speed, \.inferenceGeo,
        ]
        // A few hundred distinct models, projects, accounts and sessions
        // repeat across the whole table, and each row read back carried its
        // own copy of every one: ~3M small heap strings for 746k rows,
        // scattered through the heap and freed together at the end (#337).
        var strings = StringInterner()
        try ModelWalk.forEach(descriptor, in: container) { sample in
            rows.append(Row(
                date: strings(sample.date),
                model: strings(sample.model),
                projectPath: strings(sample.projectPath),
                sessionId: strings(sample.sessionId),
                sampledAt: sample.sampledAt,
                localHour: sample.localHour >= 0
                    ? sample.localHour
                    : Calendar.current.component(.hour, from: sample.sampledAt),
                ccVersion: strings(sample.ccVersion),
                breakdown: TokenBreakdown(
                    inputTokens: sample.inputTokens,
                    outputTokens: sample.outputTokens,
                    cacheReadTokens: sample.cacheReadTokens,
                    cacheCreation5mTokens: sample.cacheCreation5mTokens,
                    cacheCreation1hTokens: sample.cacheCreation1hTokens),
                sourceCostUSD: sample.sourceCostUSD,
                accountId: strings(sample.accountId),
                speed: strings(sample.speed),
                inferenceGeo: strings(sample.inferenceGeo)))
        }
        return SampleSnapshot(rows: rows)
    }

    /// Where the rows of each key in `wanted` are, in table order.
    ///
    /// Positions, not rows (#337). Each bulk worker used to group the whole
    /// table into per-bucket `[Row]`s — a second copy of every sample, ~200
    /// bytes apiece, held to the end of its pass, and built for every bucket
    /// when it rebuilds only the dirty ones. A position is four bytes, and
    /// only the wanted buckets get any. Table order is what the rollups sum
    /// costs in, so a bucket's total is unchanged to the bit.
    func positions<Key: Hashable>(of wanted: Set<Key>, by key: (Row) -> Key?) -> [Key: [Int32]] {
        var out: [Key: [Int32]] = [:]
        out.reserveCapacity(wanted.count)
        for (index, row) in rows.enumerated() {
            guard let k = key(row), wanted.contains(k) else { continue }
            out[k, default: []].append(Int32(index))
        }
        return out
    }

    /// One bucket's rows, from `positions(of:by:)`, in table order.
    func rows(at positions: [Int32]?) -> [Row] {
        guard let positions else { return [] }
        return positions.map { rows[Int($0)] }
    }
}

/// One shared copy of each distinct string, for a table that repeats a few
/// hundred values across hundreds of thousands of rows.
struct StringInterner {
    private var known: Set<String> = []

    mutating func callAsFunction(_ s: String) -> String {
        // Up to 15 UTF-8 bytes a String stores inline: nothing to share.
        guard s.utf8.count > 15 else { return s }
        return known.insert(s).memberAfterInsert
    }

    mutating func callAsFunction(_ s: String?) -> String? {
        s.map { self($0) }
    }
}

/// Builds a `SampleSnapshot` on first request and hands the same one to every
/// later caller in the cycle.
///
/// Lazy on purpose. The overwhelmingly common cycle is incremental — a handful
/// of dirty buckets, every worker on its fast path, nobody asking for a
/// snapshot — and eagerly materializing the whole table there would turn a
/// 33 ms cycle into a multi-second one. Nothing is read until a worker
/// genuinely needs the full table, and then only once.
///
/// One instance per cycle: it caches for the life of the object, so reusing
/// one across cycles would serve stale rows.
public final class SampleSnapshotCache: @unchecked Sendable {
    private let container: ModelContainer
    private let lock = NSLock()
    private var cached: SampleSnapshot?

    public init(container: ModelContainer) {
        self.container = container
    }

    /// The cycle's snapshot, fetched on first call. Through contexts of its
    /// own: the callers are separate actors, and a `ModelContext` is not
    /// `Sendable`.
    public func snapshot() throws -> SampleSnapshot {
        lock.lock()
        defer { lock.unlock() }
        if let cached { return cached }
        let fresh = try SampleSnapshot.fetch(from: container)
        cached = fresh
        return fresh
    }

    /// Drop the snapshot once the last rollup has read it, rather than when
    /// the cycle's locals go: on a full rebuild it is every sample, and
    /// nothing after the session rollup reads it (#337).
    public func release() {
        lock.lock()
        cached = nil
        lock.unlock()
    }
}

/// The two things every rollup needs from a sample: its token breakdown and
/// the cost Claude Code recorded, if any.
///
/// Both a stored `TokenSample` and a snapshot `Row` satisfy it, which is what
/// lets the per-bucket fast path (real model objects, straight from the
/// context) and the bulk path (shared value snapshot) run the *same*
/// aggregation code instead of two copies that can drift on cost handling.
public protocol AggregatableSample {
    var breakdown: TokenBreakdown { get }
    var sourceCostUSD: Double? { get }
    /// Needed for the per-model cost split the project rollup keeps.
    var model: String { get }
    /// Needed for "last active" on the project and session rollups.
    var sampledAt: Date { get }
    /// Needed for the distinct-session count the project rollup keeps.
    var sessionId: String? { get }
    /// Needed by the project and session rollups.
    var projectPath: String? { get }
    /// Needed for the Claude Code version the session rollup records.
    var ccVersion: String? { get }
    /// Which account paid for this turn, or nil if it predates the trail.
    /// Lives on the shared protocol for the same reason cost does: the
    /// per-bucket and bulk paths must split by account identically or the
    /// two rollups disagree depending on which path last touched a bucket.
    var accountId: String? { get }
    /// What picks a premium price variant: fast mode, US residency (#218).
    var speed: String? { get }
    var inferenceGeo: String? { get }
}

extension SampleSnapshot.Row: AggregatableSample {}

extension SampleSnapshot.Row {
    /// A sample's rollup columns as a value, the way `RawSampleReader` reads
    /// a stored one: an unstamped hour falls back to the clock's.
    init(_ sample: TokenSample) {
        self.init(
            date: sample.date, model: sample.model, projectPath: sample.projectPath,
            sessionId: sample.sessionId, sampledAt: sample.sampledAt,
            localHour: sample.localHour >= 0
                ? sample.localHour
                : Calendar.current.component(.hour, from: sample.sampledAt),
            ccVersion: sample.ccVersion, breakdown: sample.breakdown,
            sourceCostUSD: sample.sourceCostUSD, accountId: sample.accountId,
            speed: sample.speed, inferenceGeo: sample.inferenceGeo)
    }
}

public extension TokenSample {
    /// The five billable categories as a value, so a stored row aggregates
    /// through exactly the same path a snapshot row does.
    var breakdown: TokenBreakdown {
        TokenBreakdown(
            inputTokens: inputTokens,
            outputTokens: outputTokens,
            cacheReadTokens: cacheReadTokens,
            cacheCreation5mTokens: cacheCreation5mTokens,
            cacheCreation1hTokens: cacheCreation1hTokens)
    }
}

extension TokenSample: AggregatableSample {}
