import Foundation
import Observation

/// One account's limit resets as the usage endpoint last reported them
/// (#594): the grants it holds, each with how many resets are left and when
/// they lapse.
///
/// Read by `LimitResetsProbe` (off unless switched on) from the answer's
/// top-level `cedar_ember` object, and parsed the way Claude Code 2.1.337
/// parses it: a block without a boolean `eligible` is no status, a grant
/// without a whole `resets_left` is dropped, and everything else has a
/// default. Kept as the latest value per account outside SwiftData
/// (`LimitResetStatusStore`), so there is no model and no schema change.
public struct LimitResetStatus: Sendable, Equatable, Codable {

    /// What a grant refills. Claude Code's four kinds, in its order.
    public enum Kind: String, Sendable, Codable, CaseIterable {
        /// The 5-hour limit.
        case session
        /// The weekly limits.
        case weekly
        /// What Fable used, back into the weekly limit.
        case fable
        /// Everything.
        case full
    }

    public struct Grant: Sendable, Equatable, Codable {
        public let kind: Kind
        /// Resets left on this grant.
        public let left: Int
        /// Resets it started with.
        public let total: Int
        /// When what is left lapses; nil when the server gave no end.
        public let endsAt: Date?
        /// The server's word that it can be used right now.
        public let usableNow: Bool
        public let paused: Bool

        public init(kind: Kind, left: Int, total: Int, endsAt: Date?, usableNow: Bool, paused: Bool) {
            self.kind = kind
            self.left = left
            self.total = total
            self.endsAt = endsAt
            self.usableNow = usableNow
            self.paused = paused
        }

        /// Held and still good at `now`: something left, not paused, not past
        /// its end.
        public func isHeld(at now: Date) -> Bool {
            left > 0 && !paused && (endsAt.map { $0 > now } ?? true)
        }
    }

    public let grants: [Grant]
    /// No reset can be used before this, when the server says so.
    public let cooldownUntil: Date?
    public let eligible: Bool
    /// The server's reason when not eligible: one of its enum words, or
    /// `other` for anything that is not one.
    public let ineligibleReason: String?
    /// When this was read.
    public let readAt: Date

    public init(grants: [Grant], cooldownUntil: Date?, eligible: Bool,
                ineligibleReason: String?, readAt: Date) {
        self.grants = grants
        self.cooldownUntil = cooldownUntil
        self.eligible = eligible
        self.ineligibleReason = ineligibleReason
        self.readAt = readAt
    }

    /// How long a status is shown without being read again. The read is
    /// every six hours; past a day without one (the switch turned off, the
    /// account's tokens gone, the server no longer answering) the count
    /// would be a guess.
    public static let maxAge: TimeInterval = 24 * 3600

    /// The grants to show at `now`: none unless the account is eligible and
    /// the status is at most `maxAge` old.
    public func heldGrants(at now: Date) -> [Grant] {
        guard eligible, now.timeIntervalSince(readAt) <= Self.maxAge else { return [] }
        return grants.filter { $0.isHeld(at: now) }
    }

    /// Resets left across `heldGrants`: the number on the account's chip.
    /// Zero means no chip.
    public func heldCount(at now: Date) -> Int {
        heldGrants(at: now).reduce(0) { $0 + $1.left }
    }

    /// Whether this was read after the account's newest used reset
    /// (`LimitResetUse`, from its readings; nil: none found). One read
    /// before it still counts the reset that was used, so its count is one
    /// too many until the next read.
    public func wasRead(after usedAt: Date?) -> Bool {
        usedAt.map { readAt >= $0 } ?? true
    }

    /// One line's worth per kind: `heldGrants` of one kind added up, ending
    /// when the first of them does. In `Kind`'s order.
    public struct KindSummary: Sendable, Equatable {
        public let kind: Kind
        public let left: Int
        /// The earliest end among the kind's grants; nil when none has one.
        public let useBy: Date?
    }

    public func heldByKind(at now: Date) -> [KindSummary] {
        let held = heldGrants(at: now)
        var out: [KindSummary] = []
        for kind in Kind.allCases {
            let ofKind = held.filter { $0.kind == kind }
            guard !ofKind.isEmpty else { continue }
            let left = ofKind.reduce(0) { $0 + $1.left }
            out.append(KindSummary(kind: kind, left: left, useBy: ofKind.compactMap(\.endsAt).min()))
        }
        return out
    }
}

// MARK: - Parsing

public extension LimitResetStatus {

    /// What one read says about an account's stored status.
    enum Update: Sendable, Equatable {
        /// The answer carried a status: keep it.
        case status(LimitResetStatus)
        /// The server answered without one: whatever was stored is no
        /// longer what it says.
        case clear
        /// No usable answer (a failure, another account's token): what is
        /// stored stands until it ages out.
        case keep
    }

    /// `answer`, read for `account` at `now`.
    static func update(from answer: LimitResetsProbe.Answer, account: String, at now: Date) -> Update {
        guard let status = answer.status, (200..<300).contains(status) else { return .keep }
        // The token turned out to be another account's: say nothing about
        // this one. No header is no evidence either way, as in the poll.
        if let org = answer.organizationId, Account.key(forOrg: org) != account { return .keep }
        guard let top = (try? JSONSerialization.jsonObject(with: answer.body)) as? [String: Any] else {
            return .keep
        }
        guard let parsed = parse(block: top[LimitResetsProbe.blockKey], readAt: now) else { return .clear }
        return .status(parsed)
    }

    /// The `cedar_ember` object as a status; nil when it is absent, null,
    /// not an object, or has no boolean `eligible`.
    static func parse(block raw: Any?, readAt: Date) -> LimitResetStatus? {
        guard let block = raw as? [String: Any],
              let eligible = LimitResetsProbe.jsonBool(block["eligible"])
        else { return nil }
        var grants: [Grant] = []
        if let rawGrants = block["grants"] as? [Any] {
            for rawGrant in rawGrants {
                if let grant = parse(grant: rawGrant) { grants.append(grant) }
            }
        }
        let reason: String? = block["ineligible_reason"] is String
            ? LimitResetsProbe.enumWord(block["ineligible_reason"]) : nil
        return LimitResetStatus(
            grants: grants,
            cooldownUntil: date(block["cooldown_until"]),
            eligible: eligible,
            ineligibleReason: reason,
            readAt: readAt)
    }

    /// One grant; nil without a whole, non-negative `resets_left`.
    static func parse(grant raw: Any?) -> Grant? {
        guard let fields = raw as? [String: Any],
              let left = wholeNumber(fields["resets_left"])
        else { return nil }
        var clears: [String] = []
        if let names = fields["clears"] as? [Any] {
            for name in names {
                if let name = name as? String { clears.append(name) }
            }
        }
        let type = (fields["type"] as? String).flatMap { word -> Kind? in
            // `fable` is never a `type`: it is what `gives_back_weekly` means.
            word == Kind.fable.rawValue ? nil : Kind(rawValue: word)
        }
        return Grant(
            kind: kind(givesBackWeekly: LimitResetsProbe.jsonBool(fields["gives_back_weekly"]) ?? false,
                       type: type, clears: clears),
            left: left,
            total: wholeNumber(fields["resets_total"]) ?? 0,
            endsAt: date(fields["ends_at"]),
            usableNow: LimitResetsProbe.jsonBool(fields["usable_now"]) ?? false,
            paused: LimitResetsProbe.jsonBool(fields["paused"]) ?? false)
    }

    /// A grant's kind, by Claude Code's rule: what gives Fable's use back is
    /// a Fable reset whatever its type; else its `type`; else what it
    /// clears (only the 5-hour limit, only others, or both).
    static func kind(givesBackWeekly: Bool, type: Kind?, clears: [String]) -> Kind {
        if givesBackWeekly { return .fable }
        if let type { return type }
        let fiveHour = clears.contains(RateLimitWindowName.fiveHour)
        let others = clears.contains { $0 != RateLimitWindowName.fiveHour }
        if fiveHour && !others { return .session }
        if others && !fiveHour { return .weekly }
        return .full
    }

    private static func wholeNumber(_ raw: Any?) -> Int? {
        guard let number = raw as? NSNumber, LimitResetsProbe.jsonBool(raw) == nil else { return nil }
        let value = number.doubleValue
        guard value >= 0, value <= 1_000_000, value == value.rounded() else { return nil }
        return Int(value)
    }

    private static func date(_ raw: Any?) -> Date? {
        guard let text = raw as? String, !text.isEmpty else { return nil }
        return parseOAuthISO8601(text)
    }
}

// MARK: - Where it is kept

/// The latest status per account, in the app's own defaults
/// (`PacerPreferences.privateStore`): a few hundred bytes, read once at
/// launch and written by the poller after a read. No view and no observer
/// watches that store, so a write redraws nothing; views read
/// `LimitResetStatusBoard`.
public enum LimitResetStatusStore {
    static let defaultsKey = "limitResets.statuses"

    public static func load(from defaults: UserDefaults = PacerPreferences.privateStore) -> [String: LimitResetStatus] {
        guard let data = defaults.data(forKey: defaultsKey) else { return [:] }
        return (try? JSONDecoder().decode([String: LimitResetStatus].self, from: data)) ?? [:]
    }

    /// Statuses past `LimitResetStatus.maxAge` are dropped: they show nothing.
    public static func save(_ statuses: [String: LimitResetStatus],
                            to defaults: UserDefaults = PacerPreferences.privateStore,
                            now: Date = Date()) {
        let current = statuses.filter { now.timeIntervalSince($0.value.readAt) <= LimitResetStatus.maxAge }
        guard !current.isEmpty, let data = try? JSONEncoder().encode(current) else {
            defaults.removeObject(forKey: defaultsKey)
            return
        }
        defaults.set(data, forKey: defaultsKey)
    }
}

/// The latest status per account, for views (#594).
///
/// `statuses` is what the poller last recorded and never waits.
/// `dashboardStatuses` is the same as views draw it: copied at once while
/// any display is awake, and once on wake while every display sleeps
/// (`ViewRefreshGate`), like every other signal of something drawn. A view
/// reads `dashboardStatuses` in its own `body`.
@MainActor
@Observable
public final class LimitResetStatusBoard {

    public static let shared = LimitResetStatusBoard(gate: nil)

    public private(set) var statuses: [String: LimitResetStatus] = [:]
    public private(set) var dashboardStatuses: [String: LimitResetStatus] = [:]

    /// The gate `dashboardStatuses` goes through: the app's when nil, a
    /// test's own otherwise.
    @ObservationIgnored private let gate: ViewRefreshGate?

    init(gate: ViewRefreshGate?) { self.gate = gate }

    /// Replace everything: the launch seed, or a render's own states.
    public func replace(with statuses: [String: LimitResetStatus]) {
        guard statuses != self.statuses else { return }
        self.statuses = statuses
        offer()
    }

    /// `account`'s status is now `status`; nil removes it.
    public func record(_ status: LimitResetStatus?, account: String) {
        guard statuses[account] != status else { return }
        statuses[account] = status
        offer()
    }

    private func offer() {
        // The delivery copies whatever is current then, so a night of reads
        // lands as the newest.
        (gate ?? ViewRefreshGate.shared).offer(.limitResets) { [weak self] _ in
            guard let self, self.dashboardStatuses != self.statuses else { return }
            self.dashboardStatuses = self.statuses
        }
    }

    /// What the last run stored, read off the main thread and published.
    @discardableResult
    public func seedInBackground() -> Task<Void, Never> {
        Task.detached(priority: .utility) { [self] in
            let stored = LimitResetStatusStore.load()
            guard !stored.isEmpty else { return }
            await MainActor.run {
                // A read the poller recorded before the seed landed is newer.
                var merged = stored
                for (account, status) in self.statuses { merged[account] = status }
                self.replace(with: merged)
            }
        }
    }
}
