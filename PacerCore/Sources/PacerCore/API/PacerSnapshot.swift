import Foundation
import SwiftData

/// The canonical, versioned read model Pacer exposes to the outside world.
///
/// One builder feeds every external surface — the Shortcuts/App Intents JSON
/// intent and the local HTTP server (`/v1/snapshot`, `/metrics`, SSE) — so
/// they all report numbers that agree with each other and with the dashboard.
/// Reads the shared App-Group store directly, so it answers correctly whether
/// or not the app's UI is running, exactly like the widgets.
///
/// Dates encode as ISO-8601 strings; durations are integer seconds-from-now.
/// Bump `schemaVersion` on a breaking change; additive fields don't require a
/// bump.
///
/// **Deliberately does not follow the app's account scope.**
///
/// The scope is a *display* preference for one window. A scripted consumer —
/// a pacing script, a status bar, a CI gate — wants to say what it means, and
/// would otherwise get different numbers depending on what a human last
/// clicked in an app it cannot see. So the unscoped payload reports every
/// account, always, and per-account figures live behind an explicit
/// `?account=` — which the builder now takes.
///
/// **What `?account=` scopes: everything.** Limits, cost, tokens, pace,
/// session and overage all become that account's, and `account` echoes the id
/// back so a saved response says which question it answered. A payload where
/// half the fields obeyed the parameter and half did not would be the kind of
/// thing a consumer reads wrong once and never notices.
public struct PacerSnapshotPayload: Codable, Sendable {
    public let schemaVersion: Int
    public let generatedAt: Date
    /// The `?account=` this was built for, echoed back; absent when the
    /// payload covers every account (with limits, as ever, the active
    /// login's — see `Limits`).
    public let account: String?
    public let limits: Limits
    public let cost: Cost
    public let tokens: Tokens
    public let pace: Pace
    public let session: Session?
    public let overageUSD: Double
    public let dataSource: DataSource

    public init(schemaVersion: Int, generatedAt: Date, account: String? = nil,
                limits: Limits, cost: Cost, tokens: Tokens, pace: Pace,
                session: Session?, overageUSD: Double, dataSource: DataSource) {
        self.schemaVersion = schemaVersion
        self.generatedAt = generatedAt
        self.account = account
        self.limits = limits
        self.cost = cost
        self.tokens = tokens
        self.pace = pace
        self.session = session
        self.overageUSD = overageUSD
        self.dataSource = dataSource
    }

    /// One login's rate-limit windows.
    ///
    /// **Every window the server reports, not two.** `fiveHour` and `sevenDay`
    /// are the account-wide blocks the dashboard's hero cards own; `scoped`
    /// carries the per-model / per-surface caps from the same poll — a "Fable ·
    /// weekly" window and anything else Anthropic starts reporting. The engine
    /// has driven N dynamic windows since v0.4.0 and the dashboard renders them
    /// as first-class pace columns; for a while this payload was the one
    /// surface that still knew exactly two.
    ///
    /// Nothing here is enumerated: a scoped window that appears in a poll shows
    /// up with zero code change, and one that vanishes drops out of the next.
    public struct Limits: Codable, Sendable {
        /// The account-wide 5-hour block, `nil` before the first sample lands.
        public let fiveHour: Window?
        /// The account-wide 7-day block, `nil` before the first sample lands.
        public let sevenDay: Window?
        /// The latest poll's per-model / per-surface windows, ordered by
        /// `identity` so a consumer diffing two responses sees a stable list.
        /// Empty when the account reports none.
        ///
        /// Account-wide `session` / `weekly_all` rows are *not* here: they
        /// duplicate `fiveHour` / `sevenDay`, and reporting a window twice is
        /// how a consumer ends up double-counting it.
        public let scoped: [Window]

        public init(fiveHour: Window?, sevenDay: Window?, scoped: [Window] = []) {
            self.fiveHour = fiveHour
            self.sevenDay = sevenDay
            self.scoped = scoped
        }

        public struct Window: Codable, Sendable {
            /// Stable key for this window: `"five_hour"` / `"seven_day"` for
            /// the fixed blocks, or the `limits[]` composite identity
            /// (`kind|model|surface`) for a scoped one. Threads a window's
            /// history across polls, and is the `window` label on the
            /// Prometheus series.
            public let identity: String
            /// Human label — "5-hour", "7-day", "Fable".
            public let label: String
            /// The server's bucketing word: `session` / `weekly` for the fixed
            /// blocks, raw and unvalidated for a scoped window (an OPEN set —
            /// a new word arrives verbatim rather than being dropped).
            public let group: String
            public let usedPercent: Double
            public let resetsAt: Date?
            public let resetsInSeconds: Int?
            public let projectedEndPercent: Double?
            public let projectedEndLowPercent: Double?
            public let projectedEndHighPercent: Double?
            public let willHitLimit: Bool
            public let limitEtaAt: Date?
            public let limitEtaInSeconds: Int?
            /// Whether this was the binding limit in its group at sample time.
            /// Scoped windows only — the fixed blocks are read from a source
            /// that carries no such flag, so `nil` there means "not reported",
            /// not "false".
            public let isActive: Bool?
            /// Recent burn in percentage points per hour, from the engine's
            /// descriptive slope over a per-window lookback (90 min for a
            /// session-scale window, 24 h for a weekly one). `nil` when no
            /// fresh projection backs this window.
            ///
            /// This is what turns headroom into time. `usedPercent` says where
            /// you are and `limitEtaInSeconds` says when the model thinks you
            /// arrive; this says how fast you are going right now, which is the
            /// one a consumer can sanity-check against its own behaviour.
            public let burnPercentPerHour: Double?
            /// The same measurement over the last half hour, straight from the
            /// samples — no fit, no weighting.
            ///
            /// `burnPercentPerHour` reads a 90-minute lookback on a session
            /// window and 24 hours on a weekly one, which is right for a
            /// forecast and wrong for a decision you are making now: it
            /// smooths away the burst you are in. Compare the two and you can
            /// tell a steady climb from an acceleration. `nil` when fewer than
            /// two readings landed in the window, which is the honest answer
            /// on an account with one token polled every five minutes.
            public let recentBurnPercentPerHour: Double?
            /// The same measurement over the last ten minutes of readings
            /// (#614): first to last across the readings in the 10 minutes up
            /// to the newest, in one cycle, when they span at least 5 minutes
            /// and climbed at least 2 points (`RecentBurn.shortTermPercentPerHour`).
            /// `nil` otherwise: a window climbing under 12%/h over those
            /// minutes, or read for less than 5 of them. Higher than
            /// `recentBurnPercentPerHour` when usage is surging, because the
            /// half hour lags a surge; `pacer gate` pads its stop point, and a
            /// GO's expiry, by the faster of the two.
            public let shortBurnPercentPerHour: Double?
            /// How long this window has been read without a gap (#427): the
            /// span of `ReadingCoverage.continuousRun` behind the current
            /// reading, capped by how far back the burn reads. Under
            /// `ReadingCoverage.minRateSpan` there is no measured rate yet,
            /// which is what tells an account just back from a gap from one
            /// that is quiet. `nil` with no reading in reach.
            public let readingCoverageSeconds: Int?
            /// The server's raw severity word for a scoped window (also an
            /// OPEN set; `nil` for the fixed blocks). Kept verbatim so a
            /// consumer can act on an urgency hint before the percentage is
            /// high, and so a severity Pacer has never seen is still passed on.
            public let severity: String?
            /// When the reading behind `usedPercent` was taken, and how old it
            /// was when this snapshot was built. A consumer that stops "just
            /// before the limit" needs both the burn and how stale the number
            /// is: the usage has kept climbing since (pace's safe limit).
            public let sampledAt: Date?
            public let sampleAgeSeconds: Int?
            /// The live meter (#318): what the meter reads now, as every
            /// Pacer surface shows it. With `liveIsEstimate` true it is the
            /// estimate, to one decimal (42.6): `usedPercent` plus where the
            /// meter sat inside that point plus the API spend since, at each
            /// model's fitted rate, cut (not rounded) to a tenth, capped at
            /// 100, restarted at a reset. With `liveIsEstimate` false nothing
            /// counted has been spent since the reading and it is `usedPercent`
            /// itself, whole. `nil` with no usable rate (no fit of its own yet
            /// and no plan-tier rate to borrow, see `liveBasis`), a weak fit, or
            /// no reading in the last hour: read `usedPercent` then. Never
            /// stored as a reading.
            ///
            /// `usedPercent` keeps meaning the last reading, so a client that
            /// never reads these sees exactly what it did before. Anthropic's
            /// readings are whole numbers, so a decimal here is always Pacer's.
            public let livePercentage: Double?
            /// Whether `livePercentage` is an estimate rather than the
            /// reading. Present whenever `livePercentage` is.
            public let liveIsEstimate: Bool?
            /// The whole points the estimate has certainly reached:
            /// `livePercentage` cut to a whole number. What the `pacer` gate
            /// and Pacer's threshold alerts judge.
            public let liveWholePercentage: Double?
            /// The moment `livePercentage` describes: when this payload was
            /// built. It is not rebased; spend since then is not in it.
            public let liveAsOf: Date?
            /// `liveWholePercentage` minus the reading (minus 0 after a
            /// reset): whole points.
            public let liveAddedPoints: Double?
            /// What the live value's rates rest on (#613, `LiveMeterBasis`):
            /// `own` (the account's fit on 24+ active hours), `young` (its fit
            /// on fewer), `early` (its fit made mid-day while new) or `tier`
            /// (its plan tier's other logins' rate). Present whenever
            /// `livePercentage` is. The `pacer` gate pads one point more for
            /// anything but `own`; a client that ignores it reads as before.
            public let liveBasis: String?

            public init(identity: String, label: String, group: String,
                        usedPercent: Double, resetsAt: Date?, resetsInSeconds: Int?,
                        projectedEndPercent: Double? = nil,
                        projectedEndLowPercent: Double? = nil,
                        projectedEndHighPercent: Double? = nil,
                        willHitLimit: Bool = false,
                        limitEtaAt: Date? = nil, limitEtaInSeconds: Int? = nil,
                        burnPercentPerHour: Double? = nil,
                        recentBurnPercentPerHour: Double? = nil,
                        shortBurnPercentPerHour: Double? = nil,
                        readingCoverageSeconds: Int? = nil,
                        isActive: Bool? = nil, severity: String? = nil,
                        sampledAt: Date? = nil, sampleAgeSeconds: Int? = nil,
                        livePercentage: Double? = nil, liveAsOf: Date? = nil,
                        liveAddedPoints: Double? = nil, liveIsEstimate: Bool? = nil,
                        liveWholePercentage: Double? = nil, liveBasis: String? = nil) {
                self.identity = identity
                self.label = label
                self.group = group
                self.usedPercent = usedPercent
                self.resetsAt = resetsAt
                self.resetsInSeconds = resetsInSeconds
                self.projectedEndPercent = projectedEndPercent
                self.projectedEndLowPercent = projectedEndLowPercent
                self.projectedEndHighPercent = projectedEndHighPercent
                self.willHitLimit = willHitLimit
                self.limitEtaAt = limitEtaAt
                self.limitEtaInSeconds = limitEtaInSeconds
                self.burnPercentPerHour = burnPercentPerHour
                self.recentBurnPercentPerHour = recentBurnPercentPerHour
                self.shortBurnPercentPerHour = shortBurnPercentPerHour
                self.readingCoverageSeconds = readingCoverageSeconds
                self.isActive = isActive
                self.severity = severity
                self.sampledAt = sampledAt
                self.sampleAgeSeconds = sampleAgeSeconds
                self.livePercentage = livePercentage
                self.liveAsOf = liveAsOf
                self.liveAddedPoints = liveAddedPoints
                self.liveIsEstimate = liveIsEstimate
                self.liveWholePercentage = liveWholePercentage
                self.liveBasis = liveBasis
            }
        }

        /// Every window in one list — the fixed blocks that exist, then the
        /// scoped ones. What a consumer that wants "all my limits" iterates,
        /// and what the metric renderer walks.
        public var all: [Window] {
            [fiveHour, sevenDay].compactMap { $0 } + scoped
        }
    }

    public struct Cost: Codable, Sendable {
        public let todayUSD: Double
        public let weekUSD: Double
        public let monthUSD: Double
        public let allTimeUSD: Double
        public let projectedTodayUSD: Double?
        public let projectedTodayLowUSD: Double?
        public let projectedTodayHighUSD: Double?
        public let projectedMonthUSD: Double?
        public let projectedMonthLowUSD: Double?
        public let projectedMonthHighUSD: Double?

        public init(todayUSD: Double, weekUSD: Double, monthUSD: Double, allTimeUSD: Double,
                    projectedTodayUSD: Double?, projectedTodayLowUSD: Double?,
                    projectedTodayHighUSD: Double?, projectedMonthUSD: Double?,
                    projectedMonthLowUSD: Double?, projectedMonthHighUSD: Double?) {
            self.todayUSD = todayUSD
            self.weekUSD = weekUSD
            self.monthUSD = monthUSD
            self.allTimeUSD = allTimeUSD
            self.projectedTodayUSD = projectedTodayUSD
            self.projectedTodayLowUSD = projectedTodayLowUSD
            self.projectedTodayHighUSD = projectedTodayHighUSD
            self.projectedMonthUSD = projectedMonthUSD
            self.projectedMonthLowUSD = projectedMonthLowUSD
            self.projectedMonthHighUSD = projectedMonthHighUSD
        }
    }

    public struct Tokens: Codable, Sendable {
        public let todayInput: Int
        public let todayOutput: Int
        public let todayCacheRead: Int
        /// Input + output (`TokenBreakdown.uncached`), cache excluded. Kept as it
        /// was for API stability when the app's own "tokens" became all five parts
        /// (#215); the menu bar's today tokens now count cache too.
        public let todayTotal: Int

        public init(todayInput: Int, todayOutput: Int, todayCacheRead: Int, todayTotal: Int) {
            self.todayInput = todayInput
            self.todayOutput = todayOutput
            self.todayCacheRead = todayCacheRead
            self.todayTotal = todayTotal
        }
    }

    public struct Pace: Codable, Sendable {
        /// 0…1 — today's projected spend as a percentile of your daily norm.
        public let percentile: Double?
        /// "running hot" / "about normal" / "quieter than usual".
        public let status: String?

        public init(percentile: Double?, status: String?) {
            self.percentile = percentile
            self.status = status
        }
    }

    public struct Session: Codable, Sendable {
        public let project: String
        public let projectPath: String
        public let costUSD: Double
        public let tokens: Int
        public let lastActiveAt: Date

        public init(project: String, projectPath: String, costUSD: Double,
                    tokens: Int, lastActiveAt: Date) {
            self.project = project
            self.projectPath = projectPath
            self.costUSD = costUSD
            self.tokens = tokens
            self.lastActiveAt = lastActiveAt
        }
    }

    public struct DataSource: Codable, Sendable {
        public let source: String?
        public let lastSampleAt: Date?
        public let ageSeconds: Int?
        /// True when a fresh (≤30 min) engine projection backs the forecast fields.
        public let forecastFresh: Bool
        /// Seconds the oldest transcript change Pacer has heard about has
        /// waited to be ingested; 0 when caught up (#608). The live meter
        /// counts only turns already ingested, so while this climbs the live
        /// fields run behind the real usage. One value for every account:
        /// one scan reads them all. Absent where nothing is watching the
        /// transcripts — the `pacer` command line's own reads, or before the
        /// app's scan has started. Additive: older readers ignore it.
        public let ingestLagSeconds: Int?

        public init(source: String?, lastSampleAt: Date?, ageSeconds: Int?, forecastFresh: Bool,
                    ingestLagSeconds: Int? = nil) {
            self.source = source
            self.lastSampleAt = lastSampleAt
            self.ageSeconds = ageSeconds
            self.forecastFresh = forecastFresh
            self.ingestLagSeconds = ingestLagSeconds
        }
    }

    public func encodedJSON() throws -> String {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        let data = try encoder.encode(self)
        return String(decoding: data, as: UTF8.self)
    }
}

// MARK: - Serving a payload built earlier

// The HTTP API answers from a payload built in the background (#191), so by
// the time one is served its seconds-from-now fields describe a moment that
// has passed. A `resetsInSeconds` that stops counting down is worse than a
// stale percentage: a pacing script waits it out and the window has already
// reset. Each relative field is recomputed from the absolute date stored next
// to it, by the same rule the builder applies, so a rebased payload says what
// a fresh build at `now` would have said about the same rows. A relative field
// with no absolute date behind it is left as it was; there is nothing to
// recompute it from.

public extension PacerSnapshotPayload.Limits.Window {
    func rebased(to now: Date) -> Self {
        // The builder only reports a crossing that is still ahead of it, so one
        // that has passed since goes the same way a rebuild would take it.
        var etaAt = limitEtaAt
        var etaSeconds = limitEtaInSeconds
        var willHit = willHitLimit
        if let at = limitEtaAt {
            if at > now {
                etaSeconds = PacerSnapshotPayload.seconds(from: now, until: at)
            } else {
                etaAt = nil
                etaSeconds = nil
                willHit = false
            }
        }
        return Self(
            identity: identity, label: label, group: group,
            usedPercent: usedPercent,
            resetsAt: resetsAt,
            resetsInSeconds: resetsAt.map { PacerSnapshotPayload.seconds(from: now, until: $0) }
                ?? resetsInSeconds,
            projectedEndPercent: projectedEndPercent,
            projectedEndLowPercent: projectedEndLowPercent,
            projectedEndHighPercent: projectedEndHighPercent,
            willHitLimit: willHit,
            limitEtaAt: etaAt, limitEtaInSeconds: etaSeconds,
            burnPercentPerHour: burnPercentPerHour,
            recentBurnPercentPerHour: recentBurnPercentPerHour,
            shortBurnPercentPerHour: shortBurnPercentPerHour,
            readingCoverageSeconds: readingCoverageSeconds,
            isActive: isActive, severity: severity,
            sampledAt: sampledAt,
            sampleAgeSeconds: sampledAt.map { PacerSnapshotPayload.seconds(from: $0, until: now) }
                ?? sampleAgeSeconds,
            // As built: the live value describes `liveAsOf`, and a rebase
            // knows no spend after it. Its age is `now − liveAsOf`.
            livePercentage: livePercentage, liveAsOf: liveAsOf,
            liveAddedPoints: liveAddedPoints, liveIsEstimate: liveIsEstimate,
            liveWholePercentage: liveWholePercentage, liveBasis: liveBasis)
    }
}

public extension PacerSnapshotPayload.Limits {
    func rebased(to now: Date) -> Self {
        Self(fiveHour: fiveHour?.rebased(to: now),
             sevenDay: sevenDay?.rebased(to: now),
             scoped: scoped.map { $0.rebased(to: now) })
    }
}

public extension PacerSnapshotPayload.DataSource {
    /// `ingestLagSeconds` is kept as built: it has no date to recompute it
    /// from. What serves a payload later reads the live value instead
    /// (`PacerSnapshotPayload.withIngestLag`).
    func rebased(to now: Date) -> Self {
        Self(source: source, lastSampleAt: lastSampleAt,
             ageSeconds: lastSampleAt.map { PacerSnapshotPayload.seconds(from: $0, until: now) }
                ?? ageSeconds,
             forecastFresh: forecastFresh,
             ingestLagSeconds: ingestLagSeconds)
    }
}

public extension PacerSnapshotPayload {
    /// `generatedAt` moves to `now` as well: it is the instant every
    /// seconds-from-now field is measured from, and leaving it at build time
    /// would make `generatedAt + resetsInSeconds` miss `resetsAt` by the
    /// payload's age. How old the underlying build is travels separately (the
    /// `Age` header and `pacer_api_data_age_seconds`).
    func rebased(to now: Date) -> Self {
        Self(schemaVersion: schemaVersion, generatedAt: now, account: account,
             limits: limits.rebased(to: now), cost: cost, tokens: tokens, pace: pace,
             session: session, overageUSD: overageUSD,
             dataSource: dataSource.rebased(to: now))
    }

    /// This payload with `dataSource.ingestLagSeconds` as `seconds`, or as
    /// built when `seconds` is nil (#608). The lag is the scan's live state,
    /// not the store's, so an answer served from a payload built earlier
    /// reads it when served (`PacerAPISnapshot`), never from the build.
    func withIngestLag(_ seconds: Int?) -> Self {
        guard let seconds else { return self }
        let d = dataSource
        return Self(schemaVersion: schemaVersion, generatedAt: generatedAt, account: account,
                    limits: limits, cost: cost, tokens: tokens, pace: pace,
                    session: session, overageUSD: overageUSD,
                    dataSource: .init(source: d.source, lastSampleAt: d.lastSampleAt,
                                      ageSeconds: d.ageSeconds, forecastFresh: d.forecastFresh,
                                      ingestLagSeconds: seconds))
    }

    /// Whole seconds from `start` to `end`, floored at zero — the builder's
    /// rule for every relative field, kept in one place so a rebase cannot
    /// round differently from a build.
    internal static func seconds(from start: Date, until end: Date) -> Int {
        max(0, Int(end.timeIntervalSince(start)))
    }
}

// MARK: - Builder (single source of truth for every external surface)

public enum PacerSnapshotBuilder {

    private static let fiveHourKey = RateLimitWindowName.fiveHour
    private static let sevenDayKey = RateLimitWindowName.sevenDay

    /// The server's `group` word for the two fixed blocks. They arrive through
    /// the top-level `five_hour` / `seven_day` fields rather than `limits[]`,
    /// so nothing carries the group down with them — but they *are* the
    /// account-wide `session` and `weekly` buckets, and saying so is what lets
    /// a consumer treat `limits.all` as one homogeneous list.
    private static let fiveHourGroup = "session"
    private static let sevenDayGroup = "weekly"

    /// Newest-first bound for the scoped `limits[]` read. One poll writes a
    /// handful of scoped rows; 64 covers far more scoped windows than an
    /// account realistically has, and keeps this off the append-only table's
    /// full history. Same bound the menu bar uses.
    private static let scopedFetchLimit = 64

    /// Read the shared store + the exported engine outlook and assemble the
    /// full snapshot. `nonisolated` and self-contained (creates its own
    /// short-lived `ModelContext`), so it can run on the App Intents main
    /// actor *or* the HTTP server's background queue without a hop.
    ///
    /// `account` is a **resolved rollup key** — pass `PacerAccountsBuilder`'s
    /// output, not a raw query parameter. Nil is the default and means what it
    /// always did: cost and tokens across every account, limits for the active
    /// login.
    public nonisolated static func build(account: String? = nil,
                                         now: Date = Date()) throws -> PacerSnapshotPayload {
        try build(container: PacerStore.sharedModelContainer(), account: account,
                  activeAccountId: UsageScope.storedActiveAccountId, now: now)
    }

    /// Test seam: the same build against a caller-supplied container, with the
    /// active login named rather than read out of App Group defaults — which
    /// are process-wide, and so cannot be set by one test without reaching into
    /// every other one running beside it.
    nonisolated static func build(container: ModelContainer, account: String?,
                                  activeAccountId: String?,
                                  now: Date) throws -> PacerSnapshotPayload {
        build(context: ModelContext(container), account: account,
              activeAccountId: activeAccountId, now: now)
    }

    /// The same build on a context the caller owns, so `PacerAPISnapshot` can
    /// assemble every account's payload in one pass on one context.
    nonisolated static func build(context: ModelContext, account: String?,
                                  activeAccountId: String?,
                                  now: Date) -> PacerSnapshotPayload {
        let calendar = Calendar.pacerGregorian

        // --- Rate-limit windows (fixed + scoped, one account's) ---
        //
        // Unscoped, this is the **active** login's, never the app's picked
        // scope: a scripted consumer must not get different numbers because a
        // human clicked something in an app it cannot see. `/v1/accounts`
        // reports `activeAccountId` so the caller knows whose limits these are.
        let limitAccount = account ?? activeAccountId
        let limits = limits(
            context: context, limitAccount: limitAccount,
            engineScope: engineScope(limitAccount: limitAccount, activeAccountId: activeAccountId),
            now: now)
        let freshestSample = (try? context.fetch(
            LimitScope.rateLimits(account: limitAccount, limit: 1)))?.first

        // --- Engine outlook export (cost / pace), fresh only ---
        //
        // A *different* scope from the limits above, and deliberately so. The
        // all-accounts engine has no rate-limit meaning — two 5-hour windows do
        // not sum — so it fits the active login's windows, which is exactly
        // what an unscoped `limits` block wants. Cost is the opposite: the
        // all-accounts projection blends both logins' spend, so a per-account
        // request must not borrow it. When that account's engine scope has gone
        // cold (nothing has asked for it in 15 minutes) the projections are
        // simply absent and `forecastFresh` is false — an honest gap beats a
        // number describing someone else's habits.
        let costScope: EngineScope = account.map(EngineScope.account) ?? .allAccounts
        let costSnapshot = engineSnapshot(context: context, scope: costScope)

        // --- Daily aggregates (cost + tokens, all spans from one fetch) ---
        let daily = PacerUsageBuilder.dailyRows(context, account: account)
        let todayKey = TokenSample.formatDate(now)
        let weekKey = TokenSample.formatDate(calendar.date(byAdding: .day, value: -6, to: now) ?? now)
        let monthKey: String = {
            let comps = calendar.dateComponents([.year, .month], from: now)
            return calendar.date(from: comps).map { TokenSample.formatDate($0) } ?? todayKey
        }()
        let todayRows = daily.filter { $0.date == todayKey }

        let cost = PacerSnapshotPayload.Cost(
            todayUSD: todayRows.reduce(0) { $0 + $1.totalCostUSD },
            weekUSD: daily.filter { $0.date >= weekKey }.reduce(0) { $0 + $1.totalCostUSD },
            monthUSD: daily.filter { $0.date >= monthKey }.reduce(0) { $0 + $1.totalCostUSD },
            allTimeUSD: daily.reduce(0) { $0 + $1.totalCostUSD },
            projectedTodayUSD: costSnapshot?.cost?.projectedTodayUSD,
            projectedTodayLowUSD: costSnapshot?.cost?.projectedTodayLoUSD,
            projectedTodayHighUSD: costSnapshot?.cost?.projectedTodayHiUSD,
            projectedMonthUSD: costSnapshot?.cost?.projectedMonthUSD,
            projectedMonthLowUSD: costSnapshot?.cost?.projectedMonthLoUSD,
            projectedMonthHighUSD: costSnapshot?.cost?.projectedMonthHiUSD)

        let today = todayRows.reduce(TokenBreakdown.zero) { $0 + $1.tokens }
        let tokens = PacerSnapshotPayload.Tokens(
            todayInput: Int(today.inputTokens),
            todayOutput: Int(today.outputTokens),
            todayCacheRead: Int(today.cacheReadTokens),
            todayTotal: Int(today.uncached))

        let pace = PacerSnapshotPayload.Pace(
            percentile: costSnapshot?.cost?.pacePercentile,
            status: costSnapshot?.cost?.paceNote)

        // --- Running session (most recent by last activity) ---
        let session = latestSession(context: context, account: account).map {
            PacerSnapshotPayload.Session(
                project: URL(fileURLWithPath: $0.projectPath).lastPathComponent,
                projectPath: $0.projectPath,
                costUSD: $0.cumulativeCostUSD,
                // Uncached, like `tokens.todayTotal`: the app's "tokens" are
                // all five parts (#215), but swapping that in here would
                // quietly change a number API consumers already read.
                tokens: Int($0.tokens.uncached),
                lastActiveAt: $0.lastSeenAt)
        }

        // --- Extra (overage) usage ---
        let overageUSD = (try? context.fetch(
            LimitScope.extraUsage(account: limitAccount, limit: 1)))?.first?.amountUSD ?? 0

        let dataSource = PacerSnapshotPayload.DataSource(
            source: freshestSample?.source,
            lastSampleAt: freshestSample?.sampledAt,
            ageSeconds: freshestSample.map { PacerSnapshotPayload.seconds(from: $0.sampledAt, until: now) },
            forecastFresh: costSnapshot != nil,
            // The app's scan, when it runs in this process (#608).
            ingestLagSeconds: IngestBacklog.shared.lagSeconds(at: now))

        return PacerSnapshotPayload(
            schemaVersion: 1,
            generatedAt: now,
            account: account.map(PacerUsageBuilder.publicKey),
            limits: limits,
            cost: cost,
            tokens: tokens,
            pace: pace,
            session: session,
            overageUSD: overageUSD,
            dataSource: dataSource)
    }

    /// One account's full window set — the fixed 5h/7d blocks plus every
    /// scoped per-model window in the latest poll.
    ///
    /// Split out of `build` because `/metrics` needs exactly this for each
    /// account and nothing else: the full snapshot's daily-aggregate scan per
    /// account per scrape would be real work for numbers the metric renderer
    /// already has.
    public nonisolated static func limits(account: String?,
                                          now: Date = Date()) throws -> PacerSnapshotPayload.Limits {
        let context = ModelContext(try PacerStore.sharedModelContainer())
        return limits(context: context, limitAccount: account,
                      engineScope: engineScope(limitAccount: account,
                                               activeAccountId: UsageScope.storedActiveAccountId),
                      now: now)
    }

    /// Which engine scope's outlook describes `limitAccount`'s windows: that
    /// account's own. Rate limits belong to one account, and the all-accounts
    /// engine fits none while an account is active (#303): its record folded
    /// every rotated-through account into one, and its answers disagreed with
    /// the dashboard's. Every known account is kept fitted and its snapshot
    /// exported each refit, so the account's scope is warm. Only with no
    /// account at all does the all-accounts export carry the limits.
    nonisolated static func engineScope(limitAccount: String?,
                                        activeAccountId: String?) -> EngineScope {
        guard let account = limitAccount ?? activeAccountId else { return .allAccounts }
        return .account(account)
    }

    nonisolated static func limits(context: ModelContext, limitAccount: String?,
                                   engineScope scope: EngineScope,
                                   now: Date) -> PacerSnapshotPayload.Limits {
        // The newest poll's rows: `first(where:)` picks the newest of each
        // window, `latestBatch` the windows that poll still reported. The
        // burns read their own, deeper history (`recentBurn`,
        // `scopedBurnHistory`).
        let rlRows = (try? context.fetch(
            LimitScope.rateLimits(account: limitAccount, limit: 64))) ?? []
        let outlook = engineSnapshot(context: context, scope: scope)

        let scopedSamples = (try? context.fetch(LimitScope.modelScopedLimits(
            account: limitAccount, limit: scopedFetchLimit))) ?? []
        let scopedHistory = scopedSamples.map(\.scopedWindowRow)
        let scopedRows = scopedHistory
            .latestBatch()
            .sorted { $0.identity < $1.identity }
        let scopedBurns = scopedBurnHistory(
            context: context, account: limitAccount,
            reach: scopedRows.map { RecentBurn.lookbackLimit(duration: WindowSpec.scopedDuration(group: $0.group)) }
                .max(),
            now: now)
        let scopedOutlooks = Dictionary(
            (outlook?.scoped ?? []).map { ($0.identity, $0.outlook) },
            uniquingKeysWith: { first, _ in first })

        // Only the windows the latest poll still reported. A verified Ultra
        // account stopped receiving `five_hour` on 2026-10-30; its last row
        // stays the newest five_hour row for hours, and served here it read
        // as a live session percentage with a growing sample age.
        let current = Set(rlRows.map(\.limitPoint).latestBatch().map(\.window))
        let fiveHourSample = current.contains(fiveHourKey) ? rlRows.first { $0.window == fiveHourKey } : nil
        let sevenDaySample = current.contains(sevenDayKey) ? rlRows.first { $0.window == sevenDayKey } : nil
        let live = liveValues(context: context, account: limitAccount,
                              fiveHour: fiveHourSample, sevenDay: sevenDaySample,
                              scoped: scopedRows, scopedSamples: scopedSamples, now: now)

        return PacerSnapshotPayload.Limits(
            fiveHour: window(fiveHourSample,
                             identity: fiveHourKey,
                             label: WindowSpec.fixed(.fiveHour).displayName,
                             group: fiveHourGroup,
                             outlook: outlook?.fiveHour,
                             burn: burn(context: context, account: limitAccount,
                                        window: fiveHourKey,
                                        duration: WindowSpec.fixed(.fiveHour).duration,
                                        now: now),
                             live: live[fiveHourKey],
                             now: now),
            sevenDay: window(sevenDaySample,
                             identity: sevenDayKey,
                             label: WindowSpec.fixed(.sevenDay).displayName,
                             group: sevenDayGroup,
                             outlook: outlook?.sevenDay,
                             burn: burn(context: context, account: limitAccount,
                                        window: sevenDayKey,
                                        duration: WindowSpec.fixed(.sevenDay).duration,
                                        now: now),
                             live: live[sevenDayKey],
                             now: now),
            scoped: scopedRows.map { row in
                window(identity: row.identity, label: row.label, group: row.group,
                       usedPercent: row.percent, resetsAt: row.resetsAt,
                       sampledAt: row.sampledAt,
                       isActive: row.isActive, severity: row.severity,
                       outlook: scopedOutlooks[row.identity],
                       burn: BurnReading(
                           readings: scopedBurns[row.identity] ?? [],
                           now: now,
                           duration: WindowSpec.scopedDuration(group: row.group)),
                       live: live[row.identity],
                       now: now)
            })
    }

    /// The live meter for one account's windows (#318), from the readings
    /// this build already holds. Empty with no account: the fits and the
    /// turns are both per account, and "no scope known yet" has neither.
    ///
    /// A scoped cap counts only the spend of the model it names, taken from
    /// its newest row that names one, as the daily fit does.
    private static func liveValues(
        context: ModelContext, account: String?,
        fiveHour: RateLimitSample?, sevenDay: RateLimitSample?,
        scoped: [ScopedWindowRow], scopedSamples: [UsageLimitSample], now: Date
    ) -> [String: LiveMeterValue] {
        guard let account else { return [:] }
        var windows: [LiveMeterSource.Window] = []
        for (sample, key, spec) in [(fiveHour, fiveHourKey, WindowSpec.fixed(.fiveHour)),
                                    (sevenDay, sevenDayKey, WindowSpec.fixed(.sevenDay))] {
            guard let sample else { continue }
            windows.append(.init(key: key, duration: spec.duration,
                                 reading: MeterReading(at: sample.sampledAt, percent: sample.usedPercentage,
                                                       resetsAt: sample.resetsAt)))
        }
        for row in scoped {
            // Newest first, so the first naming is the newest.
            let named = scopedSamples.filter { $0.identity == row.identity }
            windows.append(.init(
                key: row.identity, duration: WindowSpec.scopedDuration(group: row.group),
                reading: MeterReading(at: row.sampledAt, percent: row.percent, resetsAt: row.resetsAt),
                capModelId: named.lazy.compactMap { $0.modelId?.isEmpty == false ? $0.modelId : nil }.first,
                capModelName: named.lazy.compactMap {
                    $0.modelDisplayName?.isEmpty == false ? $0.modelDisplayName : nil
                }.first))
        }
        guard !windows.isEmpty else { return [:] }
        return LiveMeterSource(context: context).values(account: account, windows: windows, now: now)
    }

    /// Measured burn for one fixed window (`RecentBurn`), from its readings
    /// back to `RecentBurn.lookbackLimit`: a half hour on the 5-hour window,
    /// 16.8 hours on the weekly one, whose whole-point readings need that long
    /// to resolve a slow climb (#358). Bounded by time, not rows: the 64
    /// newest rows the snapshot reads for its windows held about 13 minutes
    /// of each on an account polled every 25 s, short of even the half hour,
    /// while a weekly window's last tick is often hours back. Read through
    /// `RecentBurnHistory`, which keeps the older part between builds.
    private static func burn(context: ModelContext, account: String?, window: String,
                             duration: TimeInterval, now: Date) -> BurnReading {
        BurnReading(
            readings: RecentBurnHistory.shared.fixed(context: context, account: account, window: window,
                                                     duration: duration, now: now),
            now: now, duration: duration)
    }

    /// A window's measured burn, its short-term burn (#614) and how long it
    /// has been read without a gap (#427), all from the one set of readings.
    private struct BurnReading {
        let recentBurn: Double?
        let shortBurn: Double?
        let coverage: Int?

        init(readings: [RecentBurn.Reading], now: Date, duration: TimeInterval) {
            recentBurn = RecentBurn.percentPerHour(readings: readings, now: now, duration: duration)
            shortBurn = RecentBurn.shortTermPercentPerHour(readings: readings, now: now, duration: duration)
            coverage = RecentBurn.coverageSeconds(readings: readings, now: now, duration: duration)
                .map { Int($0.rounded()) }
        }
    }

    /// Every scoped window's readings for its burn, by identity, back to the
    /// furthest any of them reaches (`reach`; nil when there is no scoped
    /// window). Same reason as `recentBurn`: the 64 newest scoped rows are a
    /// few minutes of each window.
    private static func scopedBurnHistory(context: ModelContext, account: String?,
                                          reach: TimeInterval?, now: Date) -> [String: [RecentBurn.Reading]] {
        guard let reach else { return [:] }
        return RecentBurnHistory.shared.scoped(context: context, account: account, reach: reach, now: now)
    }

    /// One fixed window's live usage from the freshest sample, or nil when no
    /// sample has landed yet.
    private static func window(
        _ sample: RateLimitSample?,
        identity: String, label: String, group: String,
        outlook: EngineSnapshot.WindowOutlook?,
        burn: BurnReading,
        live: LiveMeterValue?,
        now: Date
    ) -> PacerSnapshotPayload.Limits.Window? {
        guard let sample else { return nil }
        return window(identity: identity, label: label, group: group,
                      usedPercent: sample.usedPercentage, resetsAt: sample.resetsAt,
                      sampledAt: sample.sampledAt,
                      outlook: outlook, burn: burn, live: live, now: now)
    }

    /// Assemble one window's live usage plus the engine's projection — but only
    /// attach the projection when the snapshot belongs to the *same* cycle as
    /// the sample (reset within ±2 min). A projection from a previous cycle
    /// would be nonsense, exactly as the pace-chart widget guards.
    private static func window(
        identity: String, label: String, group: String,
        usedPercent: Double, resetsAt: Date?,
        sampledAt: Date? = nil,
        isActive: Bool? = nil, severity: String? = nil,
        outlook: EngineSnapshot.WindowOutlook?,
        burn readingBurn: BurnReading,
        live: LiveMeterValue? = nil,
        now: Date
    ) -> PacerSnapshotPayload.Limits.Window {
        let resetsInSeconds = resetsAt.map { PacerSnapshotPayload.seconds(from: now, until: $0) }

        var endPct: Double?
        var endLo: Double?
        var endHi: Double?
        var crossingAt: Date?
        var burn: Double?
        if let outlook, let resetsAt,
           abs(outlook.resetsUnix - resetsAt.timeIntervalSince1970) < 120 {
            endPct = outlook.endPct
            endLo = outlook.endLoPct
            endHi = outlook.endHiPct
            burn = outlook.burnPctPerHour
            if let c = outlook.crossingDate, c > now { crossingAt = c }
        }
        return PacerSnapshotPayload.Limits.Window(
            identity: identity,
            label: label,
            group: group,
            usedPercent: usedPercent,
            resetsAt: resetsAt,
            resetsInSeconds: resetsInSeconds,
            projectedEndPercent: endPct,
            projectedEndLowPercent: endLo,
            projectedEndHighPercent: endHi,
            willHitLimit: crossingAt != nil,
            limitEtaAt: crossingAt,
            limitEtaInSeconds: crossingAt.map { PacerSnapshotPayload.seconds(from: now, until: $0) },
            burnPercentPerHour: burn,
            recentBurnPercentPerHour: readingBurn.recentBurn,
            shortBurnPercentPerHour: readingBurn.shortBurn,
            readingCoverageSeconds: readingBurn.coverage,
            isActive: isActive,
            severity: severity,
            sampledAt: sampledAt,
            sampleAgeSeconds: sampledAt.map { PacerSnapshotPayload.seconds(from: $0, until: now) },
            livePercentage: live?.shownPercent,
            liveAsOf: live?.asOf,
            liveAddedPoints: live?.addedPoints,
            liveIsEstimate: live?.isEstimate,
            liveWholePercentage: live?.percent,
            liveBasis: live?.basis.rawValue)
    }

    /// The most recent session for one account, or across every account when
    /// unscoped. Normalised to `SessionRow` so the two tables render through
    /// one code path.
    private static func latestSession(context: ModelContext, account: String?) -> SessionRow? {
        if let account {
            var descriptor = FetchDescriptor<AccountSessionInfo>(
                predicate: #Predicate { $0.accountId == account },
                sortBy: [SortDescriptor(\.lastSeenAt, order: .reverse)])
            descriptor.fetchLimit = 1
            return (try? context.fetch(descriptor))?.first?.sessionRow
        }
        var descriptor = FetchDescriptor<SessionInfo>(
            sortBy: [SortDescriptor(\.lastSeenAt, order: .reverse)])
        descriptor.fetchLimit = 1
        return (try? context.fetch(descriptor))?.first?.sessionRow
    }

    /// Read + decode the engine's outlook export from `ClaudeCodeMeta`. `nil`
    /// when absent or stale (the app may not be running; an old projection is
    /// worse than none) — same contract the widgets use.
    private static func engineSnapshot(context: ModelContext, scope: EngineScope) -> EngineSnapshot? {
        let key = EngineSnapshot.metaKey(for: scope)
        let descriptor = FetchDescriptor<ClaudeCodeMeta>(
            predicate: #Predicate<ClaudeCodeMeta> { $0.key == key })
        guard let json = try? context.fetch(descriptor).first?.value,
              let snapshot = EngineSnapshot.decode(json), snapshot.isFresh else { return nil }
        return snapshot
    }
}
