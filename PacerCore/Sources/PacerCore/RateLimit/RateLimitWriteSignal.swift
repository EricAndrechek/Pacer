import Foundation
import Observation
import SwiftData

/// The newest `sampledAt` written to `RateLimitSample` or `UsageLimitSample`,
/// by any account — the "reload now" trigger for every view that draws
/// rate-limit history (pace chart, menu-bar label and popover, notifications).
///
/// Those views each used to hold two one-row `@Query`s for this. Cheap in
/// principle, but a `@Query` re-fetches on every store *save*, not when its
/// own table changes, and Pacer saves on every scan cycle: eight fetches on the
/// main thread per save, each waiting its turn on the store behind the scan.
/// A `sample` of the live app with the dashboard open put more main-thread time
/// in those getters than in anything else. This changes only when rows land.
///
/// Written by `OAuthPoller` after each save that inserted rows (the only writer
/// of either table), seeded once from the store at launch, off the main thread
/// (`seedInBackground(from:)`).
@MainActor
@Observable
public final class RateLimitWriteSignal {

    public static let shared = RateLimitWriteSignal()

    /// Bumped on **every** write — the value views key their reloads on.
    ///
    /// A generation, not a timestamp, because a timestamp misses writes: rows
    /// folded back from the archive or adopted as the active account are older
    /// than the newest live row, a poll for account B can be saved after A's
    /// later capture, and two accounts written in the same second collapse to
    /// one key once rounded. A counter changes every time, and a spurious
    /// reload is cheap where a missed one is a stale screen.
    public private(set) var generation: UInt64 = 0

    /// `generation` as views see it: bumped with it while any display is
    /// awake, and held while every display sleeps, then bumped once on wake
    /// (`ViewRefreshGate`, #407). The key for the reloads of the dashboard
    /// window's views and, since #428, the menu bar's label and dropdown,
    /// which nobody can see either while every display sleeps. Alerts, the
    /// live meter and the API keep `generation`, which never waits. Read the
    /// ledger and `historyGeneration` inside the reload as before: they are
    /// always current, so the one reload on wake catches up on everything
    /// held.
    public private(set) var dashboardGeneration: UInt64 = 0

    /// Bumped when rows land that are *older* than rows already written:
    /// folded back from the archive, or adopted onto an account. A view that
    /// tops up incrementally from its newest loaded row can never fetch those,
    /// so this tells it to read its whole window again (#142).
    public private(set) var historyGeneration: UInt64 = 0

    /// The newest `sampledAt` seen. Informational; never a reload key.
    public private(set) var newest: Date?

    /// The `generation` of each account's latest write, and of the latest
    /// write that named no account (the launch seed), which counts for all.
    ///
    /// `generation` says *when* to look; this says *whose* history moved. The
    /// pace chart re-read every account's series on every write, and one
    /// account with nine polled tokens writes every few seconds: about 130
    /// passes an hour, each a probe and a top-up per account, to fetch a few
    /// rows for one of them (#239). Not observed: a view keys its reload on
    /// `generation` and reads this inside the reload.
    @ObservationIgnored private var ledger = RateLimitWriteLedger()

    /// The gate `dashboardGeneration` goes through: the app's when nil, a
    /// test's own otherwise.
    @ObservationIgnored private let gate: ViewRefreshGate?

    private init() { gate = nil }

    /// A signal of its own, through `gate`: for tests, which drive the
    /// displays without touching the app's gate.
    init(gate: ViewRefreshGate) { self.gate = gate }

    /// Record a write of rate-limit rows. `sampledAt` is the newest row in the
    /// write, when there is one; `account` is whose rows they are.
    public func note(_ sampledAt: Date? = nil, account: String? = nil) {
        generation &+= 1
        ledger.record(generation, account: account)
        if let sampledAt, newest.map({ sampledAt > $0 }) ?? true { newest = sampledAt }
        (gate ?? ViewRefreshGate.shared).offer(.rateLimitWrite) { [weak self] _ in
            self?.dashboardGeneration &+= 1
        }
    }

    /// The `generation` at which `account`'s rows last changed. Unchanged
    /// since a series was read means that series is still current.
    public func generation(of account: String) -> UInt64 { ledger.generation(of: account) }

    /// Record rows that land behind ones already written (a fold or an
    /// adoption). Bumps `generation` too, so everything keyed on it reloads.
    public func noteHistoryRewritten(_ sampledAt: Date? = nil) {
        historyGeneration &+= 1
        note(sampledAt)
    }

    /// The newest row already in the store, so the first reload after launch
    /// is keyed to real data rather than `nil`. What the app calls.
    ///
    /// The two fetches run on a detached task in a context of their own, and
    /// only the result hops back to the main actor. They used to run on the
    /// main context during launch, which is when the scan's first saves hold
    /// the store's coordinator: a one-row fetch on main waited behind them
    /// (the PACER-19 class, #413). A write the poller notes before the seed
    /// lands is not lost: `note` only ever moves `generation` forward and
    /// `newest` up, and the seed names no account, so it can only cause a
    /// reload, never hide one.
    @discardableResult
    public func seedInBackground(from container: ModelContainer) -> Task<Void, Never> {
        Task.detached(priority: .utility) { [self] in
            let newest = Self.newestSampledAt(in: ModelContext(container))
            await MainActor.run { note(newest) }
        }
    }

    /// `seedInBackground` on the caller's context, synchronously: for headless
    /// renders (`ScreenshotMode`), which seed from a context holding fixture
    /// rows they have not saved and then draw at once. Not for the app.
    public func seed(from context: ModelContext) {
        note(Self.newestSampledAt(in: context))
    }

    /// The newest `sampledAt` across both rate-limit tables. One row from
    /// each, by `sampledAt`, which both index.
    nonisolated static func newestSampledAt(in context: ModelContext) -> Date? {
        var fixed = FetchDescriptor<RateLimitSample>(
            sortBy: [SortDescriptor(\.sampledAt, order: .reverse)])
        fixed.fetchLimit = 1
        var scoped = FetchDescriptor<UsageLimitSample>(
            sortBy: [SortDescriptor(\.sampledAt, order: .reverse)])
        scoped.fetchLimit = 1
        let dates = [(try? context.fetch(fixed))?.first?.sampledAt,
                     (try? context.fetch(scoped))?.first?.sampledAt].compactMap { $0 }
        return dates.max()
    }
}

/// Whose rows each write moved, by `RateLimitWriteSignal.generation`. A write
/// that names no account (the launch seed) counts for every account, so it
/// can only cause a fetch, never hide one.
public struct RateLimitWriteLedger: Sendable, Equatable {
    private var byAccount: [String: UInt64] = [:]
    private var unattributed: UInt64 = 0

    public init() {}

    public mutating func record(_ generation: UInt64, account: String?) {
        if let account { byAccount[account] = generation } else { unattributed = generation }
    }

    public func generation(of account: String) -> UInt64 {
        max(byAccount[account] ?? 0, unattributed)
    }
}

/// The limit tables' writes as background readers count them: per account,
/// and every rewrite of older rows, readable from any thread without a hop to
/// the main actor (`RateLimitWriteSignal` is main-actor state for views).
///
/// The arena's grader reads it to skip a pass's store reads when an account
/// has had no limit rows written since its last read (`ArenaRecordScorer`).
/// The poller bumps it once its save has landed, so a reader that takes the
/// generation before it reads can never record a write it did not see.
public final class RateLimitWriteCounter: @unchecked Sendable {
    public static let shared = RateLimitWriteCounter()

    private let lock = NSLock()
    private var ledger = RateLimitWriteLedger()
    private var generation: UInt64 = 0
    private var rewrites: UInt64 = 0

    public init() {}

    /// Rows were written for `account` (nil: for no account in particular,
    /// which counts for every account).
    public func note(account: String?) {
        lock.lock(); defer { lock.unlock() }
        generation &+= 1
        ledger.record(generation, account: account)
    }

    /// Rows older than ones already written landed (folded back from the
    /// archive, adopted onto an account): every account's older history may
    /// have moved, which an append-only reader cannot see.
    public func noteHistoryRewritten() {
        lock.lock(); defer { lock.unlock() }
        rewrites &+= 1
        generation &+= 1
        ledger.record(generation, account: nil)
    }

    /// Moves on every write that may have touched `account`'s rows.
    public func generation(of account: String) -> UInt64 {
        lock.lock(); defer { lock.unlock() }
        return ledger.generation(of: account)
    }

    /// Moves on every rewrite of older rows, any account's.
    public var historyRewrites: UInt64 {
        lock.lock(); defer { lock.unlock() }
        return rewrites
    }
}
