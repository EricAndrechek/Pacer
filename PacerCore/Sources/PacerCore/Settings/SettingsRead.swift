import Foundation
import SwiftData
import Synchronization

/// What a Settings card reads again on (#577).
///
/// **Why not `@Query`.** Three cards held six: the accounts (Menu bar,
/// Rate-limit alerts, Custom alerts), the alert rules (both alerts cards) and
/// the active login's last 200 `UsageLimitSample` rows (Rate-limit alerts).
/// SwiftData re-fetches each on the main thread after every save of the store,
/// whatever changed, and re-runs its card: every scan cycle and every poll,
/// asleep or not (AGENTS.md, "The gate cannot hold SwiftData").
///
/// **The shape** (`ProjectsReadKey`): a card builds this in `body`, which
/// reads the signal of each part it draws and no other, and re-runs its
/// `.task(id:)` when one moves:
///
/// - `accounts`: `AccountList.dashboardGeneration`, which moves on every write
///   of an account row (a poll's readings included) while a display is awake,
///   and once on wake;
/// - `limits`: `RateLimitWriteSignal.dashboardGeneration`, a poll that wrote
///   rate-limit rows, gated the same way;
/// - `rules`: `AlertRulesWriteSignal.generation`, a save of the alert rules;
/// - `account`: the login whose scoped windows are listed (Rate-limit alerts).
///
/// A part a card does not draw is not read, and its generation stays 0, so it
/// never moves the card's key.
public struct SettingsReadKey: Hashable, Sendable {

    /// Which rows a card draws.
    public struct Parts: OptionSet, Hashable, Sendable {
        public let rawValue: Int
        public init(rawValue: Int) { self.rawValue = rawValue }

        /// Every account (`SettingsAccount`), in store order.
        public static let accounts = Parts(rawValue: 1 << 0)
        /// Every alert rule (`AlertRuleValue`), oldest first.
        public static let rules = Parts(rawValue: 1 << 1)
        /// The latest poll's per-model and per-surface windows for `account`.
        public static let scopedWindows = Parts(rawValue: 1 << 2)
    }

    public let parts: Parts
    /// The login whose scoped windows are read; nil reads every account's, as
    /// the `@Query` it replaces did with no login known.
    public let account: String?
    public let accounts: UInt64
    public let limits: UInt64
    public let rules: UInt64

    public init(parts: Parts, account: String?, accounts: UInt64, limits: UInt64, rules: UInt64) {
        self.parts = parts
        self.account = account
        self.accounts = parts.contains(.accounts) ? accounts : 0
        self.limits = parts.contains(.scopedWindows) ? limits : 0
        self.rules = parts.contains(.rules) ? rules : 0
    }

    /// Reads the signal of each part in `parts`, and only those, so the
    /// `body` building this depends on exactly what its card draws. The
    /// signals are the app's; a test passes its own.
    @MainActor
    public init(parts: Parts, account: String? = nil,
                accountList: AccountList = .shared,
                rateLimits: RateLimitWriteSignal = .shared,
                rules: AlertRulesWriteSignal = .shared) {
        self.init(parts: parts, account: account,
                  accounts: parts.contains(.accounts) ? accountList.dashboardGeneration : 0,
                  limits: parts.contains(.scopedWindows) ? rateLimits.dashboardGeneration : 0,
                  rules: parts.contains(.rules) ? rules.generation : 0)
    }

    /// Whether a read for `self` may replace what a card shows for `other`.
    ///
    /// The same parts and login, and **the same rules generation**: a card
    /// shows its own edit of a rule the moment it is made (`AlertRuleWrites`
    /// returns it), and a read that began before that save would put the old
    /// value back until the next read landed. A read behind on the accounts
    /// or the limits is older data for the same card, and lands.
    public func sameView(as other: SettingsReadKey) -> Bool {
        parts == other.parts && account == other.account && rules == other.rules
    }

    /// The read, off the main actor on a context of its own. Tracked by
    /// `RenderReadiness`, so a headless render waits for it.
    public func load(_ container: ModelContainer) async -> SettingsReadData? {
        let key = self
        return await RenderReadiness.task("settings.rows", priority: .userInitiated) {
            SettingsRead.load(context: ModelContext(container), key: key)
        }.value
    }

    /// The read on the calling thread: only for a card's first frame, which
    /// the `@Query`s it replaces also fetched on the main thread.
    public func loadNow(_ container: ModelContainer) -> SettingsReadData? {
        SettingsRead.load(context: ModelContext(container), key: self)
    }
}

public extension DashboardReadLedger where Key == SettingsReadKey {
    /// `land` for a Settings read (`SettingsReadKey.sameView`).
    mutating func land(_ ticket: Ticket) -> Bool {
        land(ticket) { $0.sameView(as: $1) }
    }
}

/// One account as the Settings cards name it: who it is, its place in the
/// account order, and whether it has a 5-hour window at all.
public struct SettingsAccount: Sendable, Equatable, Identifiable, AccountListOrdering {
    public let id: String
    /// `Account.shortLabel`.
    public let shortLabel: String
    public let isActive: Bool
    public let switcherSlot: Int?
    /// `Account.hasNoFiveHourWindow`: its last poll carried a 7-day window
    /// and no 5-hour one.
    public let hasNoFiveHourWindow: Bool

    public init(id: String, shortLabel: String, isActive: Bool, switcherSlot: Int?,
                hasNoFiveHourWindow: Bool) {
        self.id = id
        self.shortLabel = shortLabel
        self.isActive = isActive
        self.switcherSlot = switcherSlot
        self.hasNoFiveHourWindow = hasNoFiveHourWindow
    }

    public init(_ account: Account) {
        self.init(id: account.id, shortLabel: account.shortLabel, isActive: account.isActive,
                  switcherSlot: account.switcherSlot, hasNoFiveHourWindow: account.hasNoFiveHourWindow)
    }
}

/// What a Settings card draws from the store, as plain values. A part the
/// card's key did not ask for is empty.
public struct SettingsReadData: Sendable, Equatable {
    public var accounts: [SettingsAccount]
    /// Oldest first, id breaking ties.
    public var rules: [AlertRuleValue]
    /// The latest poll's per-model and per-surface windows, one per identity:
    /// the window in effect first, then the hottest (`latestBatch`'s order).
    public var scopedWindows: [ScopedWindowRow]

    public init(accounts: [SettingsAccount] = [], rules: [AlertRuleValue] = [],
                scopedWindows: [ScopedWindowRow] = []) {
        self.accounts = accounts
        self.rules = rules
        self.scopedWindows = scopedWindows
    }

    public static let empty = SettingsReadData()
}

public enum SettingsRead {

    /// The rows behind the Rate-limit alerts card's window list: the newest
    /// 200 for the login, enough for one poll's windows several times over.
    /// What the card's `@Query` fetched.
    public static let scopedSampleLimit = 200

    /// One read of the parts `key` asks for, in `context`. Nil when a fetch
    /// failed: that says nothing about the rows, so the card keeps what it
    /// shows.
    public static func load(context: ModelContext, key: SettingsReadKey) -> SettingsReadData? {
        var data = SettingsReadData()
        do {
            if key.parts.contains(.accounts) {
                // A render's fixture schema may have no accounts at all.
                let names = Set(context.container.schema.entities.map(\.name))
                if names.contains(Schema.entityName(for: Account.self)) {
                    data.accounts = try context.fetch(FetchDescriptor<Account>()).map(SettingsAccount.init)
                }
            }
            if key.parts.contains(.rules) {
                data.rules = try context.fetch(FetchDescriptor<AlertRule>())
                    .map(AlertRuleValue.init)
                    .sorted { $0.createdAt != $1.createdAt ? $0.createdAt < $1.createdAt : $0.id < $1.id }
            }
            if key.parts.contains(.scopedWindows) {
                let samples = try context.fetch(
                    LimitScope.usageLimits(account: key.account, limit: scopedSampleLimit))
                data.scopedWindows = scopedWindows(samples)
            }
        } catch {
            noteFailure(error)
            return nil
        }
        return data
    }

    /// The per-model and per-surface windows of the latest poll, in the order
    /// the Rate-limit alerts card lists them; the account-wide rows the fixed
    /// 5h/7d subsections own are left out.
    public static func scopedWindows(_ samples: [UsageLimitSample]) -> [ScopedWindowRow] {
        samples.latestBatch()
            .filter { ScopedRateLimitAlerts.isModelOrSurfaceScoped($0) }
            .map(\.scopedWindowRow)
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
        Log.write("Settings", "read failed (\(ns.domain) \(ns.code)); the cards keep what they show. "
                  + "Later failures are not logged.")
    }
}
