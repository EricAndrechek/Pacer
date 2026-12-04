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
/// it, then lets the entry go. Keyed by turn, the way the archive is: the
/// dedup key, or, for a turn without one, its instant to the microsecond,
/// model and tokens (`key`), hashed (`DedupIndex.Key`) so an entry holds no
/// key string.
///
/// **What it can't carry across.** It lives in memory: a turn stored but not
/// archived when the app ends (a crash, a quit before the next sync) is
/// archived with these read as NULL, "not recorded", like every row archived
/// before #543. Holding them durably until archived would take a column in
/// the store; that is a schema change and the owner's call.
///
/// **Bounded.** An entry the writer never takes (a turn a rebuild re-reads that
/// the archive already holds) is dropped once it has waited `retention`, and
/// past `capacity` entries the oldest turns go first: the writer appends the
/// newest rows, and the reconcile only reaches 30 days back. About 60 bytes an
/// entry (the observations themselves are shared, see `LineObservations`).
public final class ArchiveObservationLedger: Sendable {

    /// The app's one ledger: the scan's persister writes it and `ArchiveSync`
    /// reads it. Tests make their own.
    public static let shared = ArchiveObservationLedger()

    public typealias Key = DedupIndex.Key

    /// How long an entry waits for its row to be archived: past a day, which
    /// is how long the reconcile can take to re-append a turn rewritten at
    /// equal tokens (its daily walk), with room to spare.
    public static let retention: TimeInterval = 36 * 3600

    public let capacity: Int

    private struct Held {
        let observations: ArchiveObservations
        let turnAt: Date
        let recordedAt: Date
    }

    private let held = Mutex<[Key: Held]>([:])

    public init(capacity: Int = 500_000) {
        self.capacity = capacity
    }

    /// The archive's identity for a turn: its dedup key, else what the archive
    /// keeps of a keyless one (microsecond, model, tokens), as the restore
    /// matches keyless turns.
    public static func key(dedupKey: String?, sampledAt: Date, model: String,
                           breakdown: TokenBreakdown) -> Key {
        if let dedupKey { return Key(dedupKey) }
        let micros = Int64(sampledAt.timeIntervalSince1970 * 1_000_000)
        let b = breakdown
        // A NUL can't occur in a dedup key, so no keyed turn hashes the same.
        return Key("\u{0}keyless|\(micros)|\(model)|\(b.inputTokens)|\(b.outputTokens)|"
                   + "\(b.cacheReadTokens)|\(b.cacheCreation5mTokens)|\(b.cacheCreation1hTokens)")
    }

    public static func key(of entry: ParsedUsageEntry) -> Key {
        key(dedupKey: entry.dedupKey, sampledAt: entry.timestamp, model: entry.model,
            breakdown: entry.breakdown)
    }

    /// Record what `entry`, the copy the store now holds for its turn, says.
    /// A later copy of the same turn replaces it.
    public func record(_ entry: ParsedUsageEntry, now: Date = Date()) {
        let key = Self.key(of: entry)
        let value = Held(observations: ArchiveObservations(entry), turnAt: entry.timestamp,
                         recordedAt: now)
        held.withLock { held in
            held[key] = value
            guard held.count > capacity else { return }
            // Oldest turns first, down to 80% so this runs once per fifth of
            // the capacity rather than on every record past it.
            let keep = capacity * 4 / 5
            let dropped = held.sorted { $0.value.turnAt < $1.value.turnAt }.prefix(held.count - keep)
            for (k, _) in dropped { held[k] = nil }
        }
    }

    /// The observations recorded for a turn, if any are held. Left in place:
    /// the writer `consume`s them once its append succeeds.
    public func observations(for key: Key) -> ArchiveObservations? {
        held.withLock { $0[key]?.observations }
    }

    /// Let go of turns now archived.
    public func consume<S: Sequence>(_ keys: S) where S.Element == Key {
        held.withLock { held in
            for key in keys { held[key] = nil }
        }
    }

    /// Drop entries recorded before `cutoff`; returns how many.
    @discardableResult
    public func evict(recordedBefore cutoff: Date) -> Int {
        held.withLock { held in
            let before = held.count
            held = held.filter { $0.value.recordedAt >= cutoff }
            return before - held.count
        }
    }

    public var count: Int { held.withLock { $0.count } }

    /// Every held entry, for tests.
    public func snapshot() -> [Key: ArchiveObservations] {
        held.withLock { $0.mapValues(\.observations) }
    }
}
