import Foundation

/// Result of a user-initiated token test (the Settings "Test" button),
/// routed through the poller so it persists like any poll and counts
/// against that token's budget rather than racing it.
public enum TokenTestResult: Sendable, Equatable {
    case success(fiveHour: Double?, sevenDay: Double?)
    /// The token belongs to a *different* Anthropic account. No longer
    /// dropped: it's tracked as a separate `Account` you can switch to.
    /// Carries that account's org id for the UI.
    case otherAccount(org: String?)
    case failure(reason: String)
    /// Add-token only: the token is already in the pool — nothing added.
    /// Carries the matching lane's source + fingerprint so the UI can say
    /// *which* token it is (and highlight its row).
    case alreadyTracked(source: CredentialCandidate.Source, fingerprint: String)
    /// The poller isn't running (no background service) — nothing to route to.
    case unavailable
}

/// A display-safe snapshot of one poll lane. Carries no raw token — only
/// an opaque stable `id` (a hash) for identity + test routing, and the
/// facts the Tokens settings section shows.
public struct TokenLaneStatus: Sendable, Identifiable, Equatable {
    public let id: String
    public let source: CredentialCandidate.Source
    public let organizationId: String?
    public let account: OAuthPollScheduler.AccountStatus
    public let expiresAt: Date?
    public let lastPolledAt: Date?
    public let cooldownUntil: Date?
    public let consecutiveFailures: Int
    /// Selection rank (0 = highest priority). Mirrors the poller's
    /// primary-first ordering.
    public let priority: Int
    /// The `Account.id` this lane resolved to (nil until classified), so the
    /// Tokens UI can group lanes under their account.
    public let accountKey: String?
    /// Set while the lane is parked after repeated HTTP 403s (#434): why, and
    /// when it is tried again. nil otherwise.
    public let refusedReason: String?
    /// The lane's current cooldown follows an HTTP 403: ordinary cooling
    /// after one, a refused-everywhere backoff (#482) or a park (#434), on
    /// any account, the active one's included. So the wait is a refusal's,
    /// not rate-limiting's (#500). After a relaunch only a park is known to
    /// be one: the lane meta keeps no cause for an ordinary cooldown.
    public let coolingAfterRefusal: Bool

    public init(
        id: String,
        source: CredentialCandidate.Source,
        organizationId: String?,
        account: OAuthPollScheduler.AccountStatus,
        expiresAt: Date?,
        lastPolledAt: Date?,
        cooldownUntil: Date?,
        consecutiveFailures: Int,
        priority: Int,
        accountKey: String? = nil,
        refusedReason: String? = nil,
        coolingAfterRefusal: Bool = false
    ) {
        self.id = id
        self.source = source
        self.organizationId = organizationId
        self.account = account
        self.expiresAt = expiresAt
        self.lastPolledAt = lastPolledAt
        self.cooldownUntil = cooldownUntil
        self.consecutiveFailures = consecutiveFailures
        self.priority = priority
        self.accountKey = accountKey
        self.refusedReason = refusedReason
        self.coolingAfterRefusal = coolingAfterRefusal
    }
}

/// Why an account's feed is waiting to be polled again, decided from its
/// lanes alone (#500). The dashboard words each case; it never re-derives it.
public enum LaneStallCause: Sendable, Equatable {
    /// Anthropic refused the account's usage reads (HTTP 403) on every lane
    /// that is waiting: each is cooling after a 403, parked or not.
    case refused(retryAt: Date)
    /// At least one waiting lane is ordinary cooling after failed requests,
    /// typically the usage endpoint answering 429.
    case coolingDown(retryAt: Date)

    /// The soonest retry among lanes still waiting at `now`; nil when none is.
    /// Refused only when every waiting lane is cooling after a refusal: one
    /// lane cooling for another reason keeps the old wording and its (sooner
    /// or later) time.
    public static func decide(lanes: [TokenLaneStatus], now: Date) -> LaneStallCause? {
        let waiting = lanes.filter { ($0.cooldownUntil ?? .distantPast) > now }
        guard let retry = waiting.compactMap(\.cooldownUntil).min() else { return nil }
        let allRefused = waiting.allSatisfy { $0.refusedReason != nil || $0.coolingAfterRefusal }
        return allRefused ? .refused(retryAt: retry) : .coolingDown(retryAt: retry)
    }
}

/// A display-safe summary of one tracked account for the Tokens switcher.
/// Non-active accounts don't write history rows, so their current usage is
/// carried here (cached on the `Account` row by the poller).
public struct AccountStatusSummary: Sendable, Identifiable, Equatable {
    public let id: String
    public let organizationId: String?
    public let displayName: String
    public let isActive: Bool
    public let subscriptionType: String?
    /// The rate-limit tier, which is what distinguishes a Max 5× budget from a
    /// Max 20× one; `subscriptionType` calls both `max`. Optional and defaulted
    /// so nothing that builds a summary has to know about it.
    public let rateLimitTier: String?

    /// What Settings and the dashboard show — see `PlanLabel`.
    public var planLabel: String? {
        PlanLabel.describe(subscriptionType: subscriptionType, rateLimitTier: rateLimitTier)
    }
    public let fiveHourPct: Double?
    public let sevenDayPct: Double?
    /// This account has no 5-hour limit (verified Ultra). The poller clears
    /// `fiveHourPct` when a poll carries a 7-day window and no 5-hour one, so
    /// the cached pair answers the shared rule.
    public var hasNoFiveHourWindow: Bool {
        LimitSamplePoint.hasNoFiveHourWindow(hasFiveHour: fiveHourPct != nil, hasSevenDay: sevenDayPct != nil)
    }
    public let extraUsageCents: Int?
    public let lastPolledAt: Date?
    /// How many pollable lanes (tokens) currently resolve to this account.
    public let laneCount: Int
    /// The external switcher's slot, for ordering. See `Account.switcherSlot`.
    public let switcherSlot: Int?

    public init(
        id: String,
        organizationId: String?,
        displayName: String,
        isActive: Bool,
        subscriptionType: String?,
        rateLimitTier: String? = nil,
        fiveHourPct: Double?,
        sevenDayPct: Double?,
        extraUsageCents: Int?,
        lastPolledAt: Date?,
        laneCount: Int,
        switcherSlot: Int? = nil
    ) {
        self.id = id
        self.organizationId = organizationId
        self.displayName = displayName
        self.isActive = isActive
        self.subscriptionType = subscriptionType
        self.rateLimitTier = rateLimitTier
        self.fiveHourPct = fiveHourPct
        self.sevenDayPct = sevenDayPct
        self.extraUsageCents = extraUsageCents
        self.lastPolledAt = lastPolledAt
        self.laneCount = laneCount
        self.switcherSlot = switcherSlot
    }
}

/// Implemented by the poller so the UI can request a poll of a specific
/// token without reaching into the actor's state. Both routes persist the
/// result and stamp the lane so a manual test spends the token's budget
/// through the same accounting as an automatic poll.
public protocol TokenPoolTesting: AnyObject, Sendable {
    /// Test an existing lane by its opaque `id` (from `TokenLaneStatus`).
    func testLane(id: String) async -> TokenTestResult
    /// Test a raw token the UI holds. If it matches a known lane, that lane
    /// is stamped too.
    func testAdHoc(token: String) async -> TokenTestResult
    /// Add a manually-supplied token (e.g. from another Mac) to the pool as
    /// a `.override` lane, polling it once to classify its account. Returns
    /// `.alreadyTracked` if it's already a lane, `.success` if it's your
    /// active account, `.otherAccount` if it's a *different* account (kept
    /// and tracked as a separate account you can switch to), or `.failure`
    /// (and doesn't keep it) if the token is invalid.
    func addManualToken(_ token: String) async -> TokenTestResult
    /// Remove a manually-added (`.override`) lane by its opaque `id`.
    func removeManualToken(id: String) async
    /// Make the account with this `Account.id` the active one — the account
    /// whose usage drives the menu bar, dashboard, and alerts. Swaps which
    /// account's timeline the shared sample tables hold; no-op if it's
    /// already active or unknown.
    func setActiveAccount(id: String) async
    /// Give the account a name of the user's choosing. An empty or
    /// whitespace-only name clears the rename and restores the derived one.
    func renameAccount(id: String, to name: String) async
    /// Read every token source again now rather than at the next scheduled
    /// discovery, so a changed credential setting takes effect at once.
    func rediscoverTokens() async
}

public extension TokenPoolTesting {
    func rediscoverTokens() async {}
}

/// Process-wide, MainActor-isolated snapshot of the OAuth token pool —
/// same shape as `PacerToday.shared`. The poller publishes lane status
/// and the effective cadence here; the Settings "Tokens" section reads
/// it. A weak `tester` lets the section route "Test" clicks back to the
/// running poller.
///
/// **Two instances (#505).** `shared` is the pool as the poller publishes it,
/// for anything that must never wait. `dashboard` is the same values as views
/// draw them: every publish is copied over through `ViewRefreshGate`, at once
/// while any display is awake, and once on wake while every display sleeps.
/// The poller republishes on every poll, so a dashboard reading `shared`
/// (the pace card's "auth paused" line, the source chip's stall reason, the
/// Tokens settings) redrew all night for nobody.
@MainActor
@Observable
public final class TokenPoolStatus {

    /// The pool as views draw it: `shared`'s values, held while every display
    /// sleeps. Read-only: publish to `shared`, and its actions (`testLane`,
    /// `renameAccount`, …) go to `shared`'s poller.
    public static let dashboard = TokenPoolStatus(dashboardCopy: nil, gate: nil)

    public static let shared = TokenPoolStatus(dashboardCopy: dashboard, gate: nil)

    public private(set) var lanes: [TokenLaneStatus] = []
    /// Every account the poller is tracking, for the Tokens switcher. Empty
    /// for a brand-new single-account user until the first poll classifies
    /// their account (the lanes still render meanwhile).
    public private(set) var accounts: [AccountStatusSummary] = []
    /// False until the poller publishes for the first time this launch. Lets
    /// the Settings section show a brief "loading" state instead of a
    /// misleading "no tokens yet" before the persisted pool is restored.
    public private(set) var hasLoaded: Bool = false
    /// Whether the poller currently considers Claude usage "active"
    /// (recent) — drives the faster cadence.
    public private(set) var isActive: Bool = false
    /// The realized endpoint poll interval given the current lane count
    /// and active/idle state, for the "updating every ~N" header.
    public private(set) var effectiveIntervalSeconds: TimeInterval?
    public private(set) var lastUpdated: Date?

    /// The running poller, set on `start()`. Weak so a stopped poller
    /// doesn't leak; nil ⇒ tests return `.unavailable`.
    public weak var tester: (any TokenPoolTesting)?

    /// Where each publish is copied for views, and the gate it goes through
    /// (the app's when nil). Nil on a copy itself.
    @ObservationIgnored private let dashboardCopy: TokenPoolStatus?
    @ObservationIgnored private let gate: ViewRefreshGate?

    /// `dashboardCopy` receives every publish through `gate`: a test passes
    /// its own pair.
    init(dashboardCopy: TokenPoolStatus?, gate: ViewRefreshGate?) {
        self.dashboardCopy = dashboardCopy
        self.gate = gate
        dashboardCopy?.source = self
    }

    /// The pool a copy mirrors, whose poller its actions go to.
    @ObservationIgnored private weak var source: TokenPoolStatus?

    /// The active account's id, if one has been established.
    public var activeAccountId: String? { accounts.first { $0.isActive }?.id }

    public func publish(
        lanes: [TokenLaneStatus],
        accounts: [AccountStatusSummary],
        isActive: Bool,
        effectiveIntervalSeconds: TimeInterval?
    ) {
        MainThreadTrail.mark("token pool")
        self.lanes = lanes
        self.accounts = accounts
        self.isActive = isActive
        self.effectiveIntervalSeconds = effectiveIntervalSeconds
        self.lastUpdated = Date()
        self.hasLoaded = true
        guard let copy = dashboardCopy else { return }
        // The delivery copies whatever is current then, so a night of polls
        // lands as the newest one.
        (gate ?? ViewRefreshGate.shared).offer(.tokenPool) { [weak self] _ in
            guard let self else { return }
            copy.mirror(self)
        }
    }

    /// Take `source`'s published values, as they are now.
    private func mirror(_ source: TokenPoolStatus) {
        lanes = source.lanes
        accounts = source.accounts
        isActive = source.isActive
        effectiveIntervalSeconds = source.effectiveIntervalSeconds
        lastUpdated = source.lastUpdated
        hasLoaded = source.hasLoaded
    }

    /// The poller behind this pool: a dashboard copy asks its source's (the
    /// app's copy names `shared` even before `shared` has been touched).
    private var poller: (any TokenPoolTesting)? {
        tester ?? (source ?? (self === Self.dashboard ? Self.shared : nil))?.tester
    }

    public func testLane(id: String) async -> TokenTestResult {
        await poller?.testLane(id: id) ?? .unavailable
    }

    public func testAdHoc(token: String) async -> TokenTestResult {
        await poller?.testAdHoc(token: token) ?? .unavailable
    }

    public func addManualToken(_ token: String) async -> TokenTestResult {
        await poller?.addManualToken(token) ?? .unavailable
    }

    public func removeManualToken(id: String) async {
        await poller?.removeManualToken(id: id)
    }

    public func setActiveAccount(id: String) async {
        await poller?.setActiveAccount(id: id)
    }

    public func renameAccount(id: String, to name: String) async {
        await poller?.renameAccount(id: id, to: name)
    }

    public func rediscoverTokens() async {
        await poller?.rediscoverTokens()
    }
}
