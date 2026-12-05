import Foundation
import Synchronization

/// What the raw archive records about a turn beyond the store's own fields
/// (#543): the line's `LineObservations`, plus the two facts the scan already
/// reads off a turn to attribute it, as observed.
///
/// - `rootPath`: the Claude Code data root the transcript was read under
///   (`ParsedUsageEntry.rootPath`). It is what decides a pinned profile's
///   account, and what makes a Claude Desktop agent-mode turn count under
///   `DesktopSessionDirectory.agentProjectPath`: those roots are each
///   session's sandboxed `.claude`. Archived as the root, never as the
///   project it resolves to, so a restore applies today's rule to it
///   (`DesktopSessionDirectory.isAgentSessionRoot`) the way the scan does.
/// - `entrypoint`: which client wrote the line (`cli`, `claude-desktop`,
///   `local-agent`, …), which decides whether Desktop's records or the CLI's
///   trail answer for the account.
public struct ArchiveObservations: Sendable, Hashable {
    public var rootPath: String?
    public var entrypoint: String?
    public var line: LineObservations

    public init(rootPath: String? = nil, entrypoint: String? = nil, line: LineObservations = .none) {
        self.rootPath = rootPath
        self.entrypoint = entrypoint
        self.line = line
    }

    public init(_ entry: ParsedUsageEntry) {
        self.init(rootPath: entry.rootPath, entrypoint: entry.entrypoint, line: entry.observed)
    }
}

/// Hands each stored turn's `ArchiveObservations` from the scan to the raw
/// archive's writer (#543), in memory, without a column in the store.
///
/// The archive is written from the store (`ArchiveSync` pulls the rows a cycle
/// saved), and the store keeps none of these. So the persister records them
/// here as it inserts a turn or rewrites one (an upgrade to the finished copy,
/// a re-read's pricing patch), and the writer looks each row up as it appends
/// it, then lets that entry go.
///
/// **One entry per copy of a turn, not per turn.** The writer runs beside the
/// scan, on its own actor, and the persister records a copy at `insert`,
/// before the cycle saves it. So the ledger can hold a streamed turn's
/// finished copy while the store still holds its partial one (rule 7), and a
/// sync can read that partial row in between. Keyed by turn alone, the partial
/// row took the finished copy's values, or its append let go of the finished
/// copy's entry and the upgrade's re-append found nothing. So a `Key` is the
/// turn, as the archive keys it, and the copy: its output tokens. Those tell
/// apart every copy the store holds of a turn in turn: it replaces a row only
/// with a copy of more output (rule 7, `SamplePersister.insert`), or with the
/// same finished copy at equal output carrying pricing detail the row lacks.
/// A row finds only its own copy's entry, and an append lets go of only the
/// entry it wrote (`consume`).
///
/// **What it can't carry across.** It lives in memory: a turn stored but not
/// archived when the app ends (a crash, a quit before the next sync) is
/// archived with these read as NULL, "not recorded", like every row archived
/// before #543. Holding them durably until archived would take a column in
/// the store; that is a schema change and the owner's call.
///
/// **Bounded, with nothing sorted under the lock.** An entry the writer never
/// takes (a turn a rebuild re-reads that the archive already holds, a partial
/// copy upgraded before a sync reached it) is dropped once it has waited
/// `retention`. Past `capacity` entries the earliest recorded go first, a
/// fifth at a time: records go into the newest of a short run of generations,
/// and the oldest generation is dropped whole. In steady state the earliest
/// recorded are the oldest turns, the ones least likely to be taken (the
/// writer appends the newest rows, and the reconcile only reaches 30 days
/// back). A re-read that records more than `capacity` before a sync takes them
/// loses its first-read entries instead, and those turns are archived NULL;
/// the line scanner reads the oldest-modified transcripts first, so they are
/// mostly old turns there too. About 60 bytes an entry (the observations
/// themselves are shared, see `LineObservations`).
public final class ArchiveObservationLedger: Sendable {

    /// The app's one ledger: the scan's persister writes it and `ArchiveSync`
    /// reads it. Tests make their own.
    public static let shared = ArchiveObservationLedger()

    /// One copy of one turn.
    public struct Key: Hashable, Sendable {
        /// The turn: its dedup key, else what the archive keeps of a keyless
        /// one, hashed (`DedupIndex.Key`) so an entry holds no key string.
        public let turn: DedupIndex.Key
        /// Which copy of it: its output tokens (see the type's doc).
        public let output: Int64
    }

    /// How long an entry waits for its row to be archived: past a day, which
    /// is how long the reconcile can take to re-append a turn rewritten at
    /// equal tokens (its daily walk), with room to spare.
    public static let retention: TimeInterval = 36 * 3600

    public let capacity: Int
    /// Records a generation takes before the next one starts: a fifth of the
    /// capacity, so going over it drops about a fifth.
    private let generationSize: Int

    private struct Held {
        let observations: ArchiveObservations
        let recordedAt: Date
    }

    private struct Generation {
        var held: [Key: Held] = [:]
        /// Records made into it, whether still held or not.
        var records = 0
        /// Bounds on every `recordedAt` recorded into it, so a generation
        /// wholly older or newer than an age cutoff isn't walked.
        var earliest = Date.distantFuture
        var latest = Date.distantPast
    }

    /// Oldest generation first; records go into the last. A copy is held in
    /// one generation only: recorded again, it moves to the newest.
    private struct State {
        var generations: [Generation] = [Generation()]
        var count = 0

        var newest: Int { generations.count - 1 }

        /// The generation holding `key`, newest first: the writer mostly asks
        /// for what was just recorded.
        func find(_ key: Key) -> Int? {
            for i in generations.indices.reversed() where generations[i].held[key] != nil { return i }
            return nil
        }

        /// Drop `key` from generation `i`, and the generation with it once
        /// empty, unless it is the one recorded into.
        mutating func remove(_ key: Key, from i: Int) {
            guard generations[i].held.removeValue(forKey: key) != nil else { return }
            count -= 1
            if i != newest, generations[i].held.isEmpty { generations.remove(at: i) }
        }
    }

    private let state = Mutex(State())

    public init(capacity: Int = 500_000) {
        self.capacity = capacity
        self.generationSize = max(1, capacity / 5)
    }

    /// The archive's identity for one copy of a turn: its dedup key, else what
    /// the archive keeps of a keyless one (microsecond, model, tokens), as the
    /// restore matches keyless turns; and the copy's output tokens.
    public static func key(dedupKey: String?, sampledAt: Date, model: String,
                           breakdown: TokenBreakdown) -> Key {
        let b = breakdown
        if let dedupKey { return Key(turn: DedupIndex.Key(dedupKey), output: b.outputTokens) }
        let micros = Int64(sampledAt.timeIntervalSince1970 * 1_000_000)
        // A NUL can't occur in a dedup key, so no keyed turn hashes the same.
        let turn = DedupIndex.Key("\u{0}keyless|\(micros)|\(model)|\(b.inputTokens)|\(b.outputTokens)|"
                                  + "\(b.cacheReadTokens)|\(b.cacheCreation5mTokens)|\(b.cacheCreation1hTokens)")
        return Key(turn: turn, output: b.outputTokens)
    }

    public static func key(of entry: ParsedUsageEntry) -> Key {
        key(dedupKey: entry.dedupKey, sampledAt: entry.timestamp, model: entry.model,
            breakdown: entry.breakdown)
    }

    /// Record what `entry`, the copy the store now holds for its turn, says.
    /// The same copy recorded again replaces it; another copy of the turn is
    /// an entry of its own.
    public func record(_ entry: ParsedUsageEntry, now: Date = Date()) {
        let key = Self.key(of: entry)
        let value = Held(observations: ArchiveObservations(entry), recordedAt: now)
        let capacity = self.capacity, generationSize = self.generationSize
        // Returned, so the dropped entries are released after the lock is.
        let dropped: [Generation] = state.withLock { s in
            if let i = s.find(key), i != s.newest { s.remove(key, from: i) }
            let n = s.newest
            if s.generations[n].held.updateValue(value, forKey: key) == nil { s.count += 1 }
            s.generations[n].records += 1
            s.generations[n].earliest = min(s.generations[n].earliest, now)
            s.generations[n].latest = max(s.generations[n].latest, now)
            if s.generations[n].records >= generationSize { s.generations.append(Generation()) }
            var dropped: [Generation] = []
            while s.count > capacity, s.generations.count > 1 {
                let oldest = s.generations.removeFirst()
                s.count -= oldest.held.count
                dropped.append(oldest)
            }
            return dropped
        }
        _ = dropped
    }

    /// The observations recorded for this copy of a turn, if any are held.
    /// Never another copy's. Left in place: the writer `consume`s them once
    /// its append succeeds.
    public func observations(for key: Key) -> ArchiveObservations? {
        state.withLock { s in s.find(key).flatMap { s.generations[$0].held[key]?.observations } }
    }

    /// Let go of the entries an append wrote: for each copy, the observations
    /// its row was archived with. An entry goes only if it still holds those:
    /// the same copy recorded again since with other values (a re-read's
    /// patch) stays for the re-append that archives it.
    public func consume<S: Sequence>(_ archived: S) where S.Element == (Key, ArchiveObservations) {
        state.withLock { s in
            for (key, written) in archived {
                guard let i = s.find(key), s.generations[i].held[key]?.observations == written
                else { continue }
                s.remove(key, from: i)
            }
        }
    }

    /// Drop entries recorded before `cutoff`; returns how many. A generation
    /// recorded wholly before it goes whole; only one that straddles it is
    /// walked.
    @discardableResult
    public func evict(recordedBefore cutoff: Date) -> Int {
        let (dropped, removed): ([Generation], Int) = state.withLock { s in
            var dropped: [Generation] = []
            let before = s.count
            var i = 0
            while i < s.generations.count {
                let isNewest = i == s.newest
                if s.generations[i].latest < cutoff {
                    s.count -= s.generations[i].held.count
                    if isNewest {
                        dropped.append(s.generations[i])
                        s.generations[i] = Generation()
                    } else {
                        dropped.append(s.generations.remove(at: i))
                        continue
                    }
                } else if s.generations[i].earliest < cutoff {
                    let kept = s.generations[i].held.filter { $0.value.recordedAt >= cutoff }
                    s.count -= s.generations[i].held.count - kept.count
                    s.generations[i].held = kept
                    s.generations[i].earliest = cutoff
                    if !isNewest, kept.isEmpty {
                        s.generations.remove(at: i)
                        continue
                    }
                }
                i += 1
            }
            return (dropped, before - s.count)
        }
        _ = dropped
        return removed
    }

    public var count: Int { state.withLock { $0.count } }

    /// Every held entry, for tests.
    public func snapshot() -> [Key: ArchiveObservations] {
        state.withLock { s in
            var out: [Key: ArchiveObservations] = [:]
            for g in s.generations {
                for (key, held) in g.held { out[key] = held.observations }
            }
            return out
        }
    }
}
