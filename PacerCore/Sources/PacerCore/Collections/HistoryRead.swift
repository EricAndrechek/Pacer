import Foundation
import SwiftData
import Synchronization

/// What History's unscoped cards (All) read again on (#577).
///
/// **Why not `@Query`.** The page held fifteen: the daily rollups (both
/// tables) in each of four cards, the heatmap's sessions (both tables), the
/// scan-meta probe in three cards and the collections. SwiftData re-fetches
/// every one of them on the main thread after each save of the store and
/// re-runs its view, and `ViewRefreshGate` cannot hold SwiftData: a window
/// left on History did all of it after every scan cycle and every poll, with
/// every display asleep too (AGENTS.md, "The gate cannot hold SwiftData").
///
/// **The shape** (the Projects tab's `ProjectsReadKey`): the page builds this
/// key in `body`, which reads every input, and re-runs its `.task(id:)` when
/// any moves:
///
/// - `view`: the scope and the window's first day (the longest any card
///   draws, `HistoryRead.windowDays`, or all time);
/// - `day`: the local day (`PacerToday`), so midnight moves "today" on an
///   idle machine;
/// - `writes`: `SampleWriteSignal.dashboardGeneration`, which moves on every
///   scan cycle that wrote turns or rollups while a display is awake, and
///   once on wake. Only a scan cycle writes the daily rollups and the session
///   rollups, so nothing that changes what the cards draw is missed.
///
/// One read off the main actor (`HistoryRead.load`) serves all four cards,
/// where each held its own pair of `@Query`s; a `DashboardReadLedger` decides
/// whether what it read is still wanted.
public struct HistoryReadKey: Hashable, Sendable {

    /// The rows one read covers.
    public struct View: Hashable, Sendable {
        /// The account; nil for every account.
        public let account: String?
        /// The window's first day (`yyyy-MM-dd`); nil for all time.
        public let since: String?

        public init(account: String?, since: String?) {
            self.account = account
            self.since = since
        }
    }

    public let view: View
    public let day: String
    public let writes: UInt64

    public init(view: View, day: String, writes: UInt64) {
        self.view = view
        self.day = day
        self.writes = writes
    }

    /// Reads the day and the gated write signal, so the `body` building this
    /// depends on both. The signal is the app's; a test passes its own.
    @MainActor
    public init(view: View, signal: SampleWriteSignal = .shared) {
        self.init(view: view, day: PacerToday.shared.key, writes: signal.dashboardGeneration)
    }

    /// The same scope and window. A read at an older write, or from before
    /// midnight, is older data for this view, not another view's data.
    public func sameView(as other: HistoryReadKey) -> Bool { view == other.view }

    /// The read, off the main actor on a context of its own. Tracked by
    /// `RenderReadiness`, so a headless render waits for it.
    public func load(_ container: ModelContainer) async -> HistoryRollupData? {
        let view = self.view
        return await RenderReadiness.task("history.rollups", priority: .userInitiated) {
            HistoryRead.load(context: ModelContext(container), view: view, now: PacerClock.now)
        }.value
    }

    /// The read on the calling thread: only for the page's first frame, which
    /// the `@Query`s it replaces also fetched on the main thread.
    public func loadNow(_ container: ModelContainer) -> HistoryRollupData? {
        HistoryRead.load(context: ModelContext(container), view: view, now: PacerClock.now)
    }
}

public extension DashboardReadLedger where Key == HistoryReadKey {
    /// `land` for a History read: the same view is the same scope and window.
    mutating func land(_ ticket: Ticket) -> Bool {
        land(ticket) { $0.sameView(as: $1) }
    }

    /// `failed` for a History read.
    mutating func failed(_ ticket: Ticket) -> Bool {
        failed(ticket) { $0.sameView(as: $1) }
    }
}

/// What History's cards draw with no collection picked: the account rollups
/// over the window, as plain values.
public struct HistoryRollupData: Sendable {
    /// The scope and window this was read for.
    public let view: HistoryReadKey.View
    /// A new value per read, so a card keys its refresh on it, as it does on
    /// a collection read's (`CollectionHistoryData.serial`).
    public let serial = UUID()
    /// The window's daily rows, by model, newest day first (the order the
    /// cards' `@Query`s returned).
    public let rows: [DailyRow]
    /// Sessions with a turn in the last `HistoryRead.windowDays` days: the
    /// heatmap's, which only it draws unscoped (the summary card counts its
    /// sessions with a SQL COUNT, `RangeActivityCounts`).
    public let sessions: [CollectionHistoryData.SessionSpan]

    public init(view: HistoryReadKey.View, rows: [DailyRow], sessions: [CollectionHistoryData.SessionSpan]) {
        self.view = view
        self.rows = rows
        self.sessions = sessions
    }
}

public enum HistoryRead {

    /// The longest window any History card draws: the monthly chart's 13
    /// months, the heatmap's 52 weeks and a week of leeway. A range inside it
    /// needs no read of its own: every range but all time reads this window.
    public static let windowDays = 400

    /// The first day a read for `since` (a range's start, nil for all time)
    /// covers: the range's, or the window's when that reaches further back.
    public static func windowSince(_ since: Date?, now: Date) -> Date? {
        guard let since else { return nil }
        let floor = Calendar.current.date(byAdding: .day, value: -windowDays, to: now)
        return floor.map { min($0, since) } ?? since
    }

    /// One read of everything History's unscoped cards draw, in `context`.
    /// Nil when a fetch failed: that says nothing about usage, so the page
    /// keeps what it shows.
    public static func load(context: ModelContext, view: HistoryReadKey.View, now: Date) -> HistoryRollupData? {
        // `RollupRows` sorts by date then model, ascending; the cards were
        // handed their rows newest day first.
        guard let ascending = RollupRows.daily(in: context, account: view.account, from: view.since ?? "")
        else { return nil }
        let rows = ascending.sorted { $0.date != $1.date ? $0.date > $1.date : $0.model < $1.model }

        // Bounded by the window whatever the range: the heatmap draws a year,
        // and the all-time summary counts sessions in SQL.
        let cutoff = Calendar.current.date(byAdding: .day, value: -windowDays, to: now) ?? .distantPast
        var spans: [CollectionHistoryData.SessionSpan] = []
        do {
            if let account = view.account {
                let d = FetchDescriptor<AccountSessionInfo>(predicate: #Predicate {
                    $0.accountId == account && $0.lastSeenAt >= cutoff
                })
                for s in try context.fetch(d) {
                    spans.append(.init(sessionId: s.sessionId, firstSeenAt: s.firstSeenAt, lastSeenAt: s.lastSeenAt))
                }
            } else {
                let d = FetchDescriptor<SessionInfo>(predicate: #Predicate { $0.lastSeenAt >= cutoff })
                for s in try context.fetch(d) {
                    spans.append(.init(sessionId: s.sessionId, firstSeenAt: s.firstSeenAt, lastSeenAt: s.lastSeenAt))
                }
            }
        } catch {
            noteFailure(error)
            return nil
        }
        return HistoryRollupData(view: view, rows: rows, sessions: spans)
    }

    /// The collections as History's filter chips show them, newest first (the
    /// Projects tab's order, `ProjectsRead.collectionOrder`). Nil when the
    /// fetch failed.
    public static func collections(in context: ModelContext) -> [ProjectsReadData.CollectionSummary]? {
        do {
            let rows = try context.fetch(FetchDescriptor<ProjectCollection>(sortBy: ProjectsRead.collectionOrder))
            return rows.map {
                .init(id: $0.id, name: $0.name, colorSeed: $0.colorSeed, colorHex: $0.colorHex)
            }
        } catch {
            noteFailure(error)
            return nil
        }
    }

    /// `collections(in:)` off the main actor, on a context of its own.
    public static func collections(_ container: ModelContainer) async -> [ProjectsReadData.CollectionSummary]? {
        await RenderReadiness.task("history.collections", priority: .userInitiated) {
            collections(in: ModelContext(container))
        }.value
    }

    private static let loggedFailure = Mutex(false)

    /// Domain and code only: a description can carry a store path. The first
    /// failure only, so a store that keeps failing cannot fill the log.
    private static func noteFailure(_ error: any Error) {
        let first = loggedFailure.withLock { logged in
            defer { logged = true }
            return !logged
        }
        guard first else { return }
        let ns = error as NSError
        Log.write("History", "read failed (\(ns.domain) \(ns.code)); the page keeps what it shows. "
                  + "Later failures are not logged.")
    }
}
