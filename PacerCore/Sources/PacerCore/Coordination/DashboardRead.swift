import Foundation
import SwiftData

/// What a dashboard card drawn from the daily or hourly rollups reads again
/// on, and how it reads (#428).
///
/// **Why not `@Query`.** SwiftData re-fetches a `@Query` on the main thread
/// after every save that touches its table, and re-runs the view; a model
/// object read in `body` re-runs it again for each property. Nothing holds
/// that while every display sleeps: `ViewRefreshGate` (#407) holds signals,
/// and SwiftData is not one. On a day with the displays off for 22 hours the
/// main thread still logged 7,260 stalls asleep, 634 s of CPU, against 367
/// and 28 s in the hour and a half they were on, and 95% of it came right
/// after a store save: a scan cycle's (the rollup cards and their scan-meta
/// probes), a poll's (the pace card's accounts) or the engine's.
///
/// **The shape** (AGENTS.md, "Every cached value needs an explicit trigger"):
/// the card builds this in `body`, which reads every input, so a change to any
/// of them re-runs its `.task(id:)`:
///
/// - `account`: the scope, passed in by `DashboardView`;
/// - `day`: the local day (`PacerToday`), so midnight moves "today" on an idle
///   machine;
/// - `writes`: `SampleWriteSignal.dashboardGeneration`, which moves on every
///   scan cycle that wrote samples or rollups while any display is awake, and
///   once on wake for everything held. Only a scan cycle writes the daily and
///   hourly rollups (cost-mode and price rebuilds included), so nothing that
///   changes them is missed.
///
/// The task reads on a context of its own off the main actor (`load`), and a
/// `DashboardReadLedger` decides whether what it read is still wanted. The
/// first frame reads at once (`loadNow`), as the `@Query` did, so a card never
/// draws an empty state over data it has.
public struct DashboardRollupKey: Equatable, Sendable {
    /// The account the card counts; nil for every account.
    public let account: String?
    public let day: String
    public let writes: UInt64

    public init(account: String?, day: String, writes: UInt64) {
        self.account = account
        self.day = day
        self.writes = writes
    }

    /// Reads the day and the gated write signal, so the `body` building this
    /// depends on both. `signal` is the app's; a test passes its own.
    @MainActor
    public init(account: String?, signal: SampleWriteSignal = .shared) {
        self.init(account: account, day: PacerToday.shared.key, writes: signal.dashboardGeneration)
    }

    /// Whether `other` asks for the same rows: the same scope and day. A read
    /// for the same view at an older `writes` is older data, not wrong data.
    public func sameView(as other: DashboardRollupKey) -> Bool {
        account == other.account && day == other.day
    }

    /// `read` off the main actor, on a context of its own. Tracked by
    /// `RenderReadiness`, so a headless render waits for it.
    public func load<Value: Sendable>(
        _ container: ModelContainer,
        _ read: @escaping @Sendable (ModelContext, DashboardRollupKey) -> Value
    ) async -> Value {
        let key = self
        return await RenderReadiness.task("dashboard-rollups", priority: .userInitiated) {
            read(ModelContext(container), key)
        }.value
    }

    /// `read` on the calling thread: only for a card's first frame, which the
    /// `@Query` it replaces also fetched on the main thread.
    public func loadNow<Value>(_ container: ModelContainer, _ read: (ModelContext, DashboardRollupKey) -> Value) -> Value {
        read(ModelContext(container), self)
    }

    /// `days` back from `now` as a rollup date key ("2026-11-24").
    public static func date(daysBack days: Int, from now: Date) -> String {
        TokenSample.formatDate(Calendar.current.date(byAdding: .day, value: -days, to: now) ?? now)
    }
}

/// Which off-main reads a view shows: the newest that landed, for the view it
/// is showing (#428).
///
/// `.task(id:)` cancels a read when its key moves, and dropping a cancelled
/// read's result looked like the safe default. It is not: during a burst of
/// scan cycles that land faster than a read, every read is cancelled by the
/// next write and the card never updates until the burst ends. So a read is
/// dropped only when it can be wrong, not when it is merely older than asked:
///
/// - a newer read already landed (newest wins; an older one landing after it
///   would put older rows back);
/// - the view has moved to another scope or day since it started (`sameView`),
///   which would draw one account's numbers under another's name.
///
/// A read that fails keeps what is shown only when it is the same view's
/// (`failed`); otherwise the card clears rather than show the last scope's
/// rows under the new one's name.
///
/// A plain value, kept in the view's `@State` and never read in `body`, so
/// updating it redraws nothing.
public struct DashboardReadLedger<Key: Equatable & Sendable>: Sendable {

    public struct Ticket: Sendable {
        public let sequence: UInt64
        public let key: Key
    }

    private var issued: UInt64 = 0
    private var landedSequence: UInt64 = 0
    /// The key most recently asked for.
    public private(set) var wanted: Key?
    /// The key of the read on screen; nil before the first.
    public private(set) var shown: Key?

    public init() {}

    /// Ask for `key`. Nil when it is already on screen: nothing to read.
    public mutating func begin(_ key: Key) -> Ticket? {
        wanted = key
        guard key != shown else { return nil }
        issued &+= 1
        return Ticket(sequence: issued, key: key)
    }

    /// A read landed. True: show it (it is now `shown`). False: drop it.
    public mutating func land(_ ticket: Ticket, sameView: (Key, Key) -> Bool) -> Bool {
        guard ticket.sequence > landedSequence else { return false }
        if let wanted, !sameView(ticket.key, wanted) { return false }
        landedSequence = ticket.sequence
        shown = ticket.key
        return true
    }

    /// A read failed (nothing came back). True: clear the view, which now
    /// shows nothing (`shown` is nil, so the next key reads again). False:
    /// keep what is shown.
    ///
    /// Keeping what is shown is right only while it is this view's: after a
    /// scope or day switch the card still holds the previous account's (or
    /// day's) rows, and a failed read for the new one left them up under the
    /// new scope's name until the next write. So the view clears when this is
    /// the newest read asked for and what is shown is another view, or
    /// nothing. A read that is no longer the newest asked for says nothing
    /// about what to show.
    public mutating func failed(_ ticket: Ticket, sameView: (Key, Key) -> Bool) -> Bool {
        guard ticket.sequence == issued, let wanted, sameView(ticket.key, wanted) else { return false }
        if let shown, sameView(shown, ticket.key) { return false }
        shown = nil
        return true
    }
}

public extension DashboardReadLedger where Key == DashboardRollupKey {
    /// `land` for a rollup read: the same view is the same scope and day.
    mutating func land(_ ticket: Ticket) -> Bool {
        land(ticket) { $0.sameView(as: $1) }
    }

    /// `failed` for a rollup read: the same view is the same scope and day.
    mutating func failed(_ ticket: Ticket) -> Bool {
        failed(ticket) { $0.sameView(as: $1) }
    }
}
