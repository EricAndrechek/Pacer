#if DEBUG
import Foundation
import Synchronization

/// Two one-shot triggers for limit resets (#594), **in Debug builds only**:
/// read one account's limit resets now and list them, and use one.
///
/// The whole file is inside `#if DEBUG`. `make install` builds Debug; a
/// release builds Release, so a released Pacer has neither trigger and no
/// code that can spend a limit reset. Both are off until a defaults key is
/// set in the app's own defaults, and each key is removed as it is read:
///
///     defaults write com.ericandrechek.pacer oauth.limitResetsProbeNow -string 1a2b
///     defaults write com.ericandrechek.pacer oauth.limitResetsRedeem -string 1a2b:0
///
/// **`oauth.limitResetsProbeNow`**: an account's four-character id as Pacer
/// logs it (the first or the last four of its id), or `all`. The account is
/// read through the probe path at its next free lane, whatever
/// `oauth.limitResetsProbe` says and however recently it was read, and the
/// log lists each grant with its index. "Next free lane", not "this
/// instant": the usage endpoint allows a token one request per five
/// minutes, and a request inside that risks a half-hour throttle of the
/// very readings this is for.
///
/// **`oauth.limitResetsRedeem`**: `<account id>:<grant index>`, the index
/// from that listing. It spends a limit reset, which cannot be undone, so:
///
/// - the key is removed before anything else and read back as gone, so a
///   crash or a relaunch from then on finds no trigger;
/// - the account must have been listed by a probe-now in this launch, at
///   most five minutes ago, with that grant `usable_now` and at least one
///   reset left; anything else logs why and sends nothing;
/// - exactly one request is sent, through the token that listed the grant,
///   and no outcome is retried: not a timeout, not a 401, not a 5xx;
/// - one redemption per launch, for the whole process (`LaunchGuard`);
/// - afterwards the account's usage is polled and its limit resets read
///   again, each at the next free lane, so the fall and the new count are
///   recorded.
///
/// The request is the one Claude Code 2.1.337 makes (`redeemRequest`).
/// Pacer sends it under its own User-Agent, as it does every request: if the
/// server only serves the CLI, the answer says so and nothing is spent.
public enum LimitResetTriggers {

    public static let probeNowKey = "oauth.limitResetsProbeNow"
    public static let redeemKey = "oauth.limitResetsRedeem"

    /// How old the listing a redemption relies on may be.
    public static let listingLifetime: TimeInterval = 5 * 60
    /// How long a queued read or poll waits for a free lane before it is
    /// dropped.
    public static let pendingLifetime: TimeInterval = 15 * 60
    /// How often the poller looks for a trigger while its loop sleeps.
    public static let watchInterval: TimeInterval = 10
    /// The same trigger value read again this soon is the store still
    /// handing back what was just removed, not a second request.
    public static let repeatWindow: TimeInterval = 30

    // MARK: - The triggers' values

    public enum ProbeNowRequest: Equatable, Sendable {
        case all
        case account(String)
    }

    /// `all`, or an account id fragment: four to forty letters, digits or
    /// hyphens.
    public static func parseProbeNow(_ raw: String) -> ProbeNowRequest? {
        let value = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if value == "all" { return .all }
        return isAccountFragment(value) ? .account(value) : nil
    }

    public struct RedeemRequest: Equatable, Sendable {
        public let account: String
        public let index: Int
    }

    /// `<account id fragment>:<grant index>`, the index 0 to 99 in digits.
    /// Nothing else: no spaces inside, no sign, no second colon.
    public static func parseRedeem(_ raw: String) -> RedeemRequest? {
        let value = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let parts = value.split(separator: ":", omittingEmptySubsequences: false)
        guard parts.count == 2 else { return nil }
        let account = String(parts[0])
        let digits = String(parts[1])
        guard isAccountFragment(account), !digits.isEmpty, digits.count <= 2,
              digits.allSatisfy({ $0.isASCII && $0.isNumber }), let index = Int(digits)
        else { return nil }
        return RedeemRequest(account: account, index: index)
    }

    static func isAccountFragment(_ value: String) -> Bool {
        value.count >= 4 && value.count <= 40 && value != "all"
            && value.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }
    }

    public enum AccountMatch: Equatable, Sendable {
        case one(String)
        case none
        case several
    }

    /// The one account `fragment` names: the one whose id begins or ends
    /// with it. Two that do is `several`, and nothing is done for either.
    public static func match(_ fragment: String, among accounts: [String]) -> AccountMatch {
        let wanted = fragment.lowercased()
        let hits = Set(accounts.filter {
            let id = $0.lowercased()
            return id.hasPrefix(wanted) || id.hasSuffix(wanted)
        })
        if hits.count == 1, let only = hits.first { return .one(only) }
        return hits.isEmpty ? .none : .several
    }

    /// An account as the triggers' log lines name it: the last four of its id.
    public static func shortId(_ account: String) -> String { String(account.suffix(4)) }

    // MARK: - What a probe-now listed

    /// One grant as the answer listed it. `id` is what a redemption names it
    /// by; it is kept in memory and never logged.
    public struct ListedGrant: Equatable, Sendable {
        public let index: Int
        public let id: String?
        public let type: String
        public let label: String
        public let resetsLeft: Int?
        public let resetsTotal: Int?
        public let endsAt: String?
        public let usableNow: Bool?
        public let paused: Bool?
        public let givesBackWeekly: Bool?
    }

    public struct Listing: Equatable, Sendable {
        public let account: String
        /// When the answer arrived.
        public let at: Date
        /// `OAuthPoller.laneId` of the token that asked.
        public let laneId: String
        public let status: Int?
        /// False when the answer named another account than the lane's.
        public let isThisAccounts: Bool
        /// False: the answer had no `cedar_ember` object.
        public let hasBlock: Bool
        public let topLevelKeys: [String]
        public let eligible: Bool?
        public let ineligibleReason: String
        public let cooldownUntil: String?
        public let grants: [ListedGrant]
    }

    /// Free text from the server, made safe for one log line: printable
    /// ASCII only, no quotes, at most `limit` characters.
    static func logText(_ raw: Any?, limit: Int = 80) -> String {
        guard let text = raw as? String else { return "" }
        var kept = String.UnicodeScalarView()
        for scalar in text.unicodeScalars where scalar.value >= 32 && scalar.value < 127 && scalar.value != 34 {
            if kept.count >= limit { break }
            kept.append(scalar)
        }
        return String(kept)
    }

    private static func whole(_ raw: Any?) -> Int? {
        guard let number = raw as? NSNumber, LimitResetsProbe.jsonBool(raw) == nil else { return nil }
        let value = number.doubleValue
        guard value >= 0, value <= 1_000_000, value == value.rounded() else { return nil }
        return Int(value)
    }

    public static func listing(from answer: LimitResetsProbe.Answer, account: String,
                               laneId: String, at: Date) -> Listing {
        let named = answer.organizationId.map { Account.key(forOrg: $0) == account } ?? true
        let top = (try? JSONSerialization.jsonObject(with: answer.body)) as? [String: Any]
        let block = top?[LimitResetsProbe.blockKey] as? [String: Any]
        var grants: [ListedGrant] = []
        if let raw = block?["grants"] as? [Any] {
            for (index, entry) in raw.enumerated() {
                let fields = entry as? [String: Any] ?? [:]
                let date = logText(fields["ends_at"], limit: 40)
                grants.append(ListedGrant(
                    index: index,
                    id: fields["id"] as? String,
                    type: LimitResetsProbe.enumWord(fields["type"]),
                    label: logText(fields["label"]),
                    resetsLeft: whole(fields["resets_left"]),
                    resetsTotal: whole(fields["resets_total"]),
                    endsAt: date.isEmpty ? nil : date,
                    usableNow: LimitResetsProbe.jsonBool(fields["usable_now"]),
                    paused: LimitResetsProbe.jsonBool(fields["paused"]),
                    givesBackWeekly: LimitResetsProbe.jsonBool(fields["gives_back_weekly"])))
            }
        }
        let cooldown = logText(block?["cooldown_until"], limit: 40)
        return Listing(
            account: account, at: at, laneId: laneId, status: answer.status,
            isThisAccounts: named, hasBlock: block != nil,
            topLevelKeys: LimitResetsProbe.safeNames((top ?? [:]).keys),
            eligible: LimitResetsProbe.jsonBool(block?["eligible"]),
            ineligibleReason: LimitResetsProbe.enumWord(block?["ineligible_reason"]),
            cooldownUntil: cooldown.isEmpty ? nil : cooldown,
            grants: grants)
    }

    private static func word(_ value: Bool?) -> String {
        value.map { $0 ? "true" : "false" } ?? "absent"
    }

    private static func number(_ value: Int?) -> String {
        value.map { String($0) } ?? "?"
    }

    /// The listing as log lines: one for the answer, one per grant. The
    /// account's own facts, for its owner's local log: never the token, the
    /// organization's id, an email or a grant's id.
    public static func logLines(for listing: Listing) -> [String] {
        let who = "probe now: account \(shortId(listing.account))"
        guard let status = listing.status else { return ["\(who) → no HTTP answer"] }
        guard listing.isThisAccounts else {
            return ["\(who) → HTTP \(status); the answer named another account: ignored"]
        }
        guard listing.hasBlock else {
            let keys = listing.topLevelKeys.joined(separator: ", ")
            return ["\(who) → HTTP \(status); no \(LimitResetsProbe.blockKey) object (top-level keys: [\(keys)])"]
        }
        let cooldown = listing.cooldownUntil ?? "none"
        var lines: [String] = [
            "\(who) → HTTP \(status); eligible=\(word(listing.eligible)) "
                + "reason=\(listing.ineligibleReason) cooldown_until=\(cooldown); grants=\(listing.grants.count)",
        ]
        for grant in listing.grants {
            let ends = grant.endsAt ?? "none"
            let counts = "\(number(grant.resetsLeft))/\(number(grant.resetsTotal))"
            let flags = "usable_now=\(word(grant.usableNow)) paused=\(word(grant.paused)) "
                + "gives_back_weekly=\(word(grant.givesBackWeekly))"
            lines.append("\(who) grant \(grant.index): type=\(grant.type) label=\"\(grant.label)\" "
                         + "resets_left=\(counts) ends_at=\(ends) \(flags)")
        }
        return lines
    }

    // MARK: - Whether a redemption may be sent

    public enum RedeemDecision: Equatable, Sendable {
        /// Send it: this grant, through this lane's token.
        case send(grantId: String, type: String, laneId: String)
        /// Send nothing, and say why.
        case refuse(String)
    }

    /// Claude Code's own check on a grant id before it claims one.
    static func isGrantId(_ id: String) -> Bool {
        !id.isEmpty && id.count <= 40
            && id.allSatisfy { $0.isASCII && ($0.isLowercase || $0.isNumber || $0 == "_" || $0 == "-") }
    }

    /// Every guard between a trigger and the request, as one pure decision.
    /// `listing` is the account's last probe-now listing of this launch.
    public static func decide(index: Int, listing: Listing?, now: Date) -> RedeemDecision {
        guard let listing else {
            return .refuse("no probe-now of this account in this launch (set \(probeNowKey) first)")
        }
        let age = now.timeIntervalSince(listing.at)
        guard age >= 0, age <= listingLifetime else {
            return .refuse("its last probe-now was \(Int(age)) s ago, over \(Int(listingLifetime)) (probe again)")
        }
        guard listing.status == 200, listing.isThisAccounts, listing.hasBlock else {
            return .refuse("its last probe-now did not list its limit resets")
        }
        guard listing.eligible == true else {
            return .refuse("the account is not eligible (reason=\(listing.ineligibleReason))")
        }
        guard listing.grants.indices.contains(index) else {
            return .refuse("the probe listed \(listing.grants.count) grant(s); there is no grant \(index)")
        }
        let grant = listing.grants[index]
        guard grant.usableNow == true else { return .refuse("grant \(index) is not usable now") }
        guard let left = grant.resetsLeft, left >= 1 else { return .refuse("grant \(index) has no resets left") }
        guard grant.paused != true else { return .refuse("grant \(index) is paused") }
        guard let id = grant.id, isGrantId(id) else { return .refuse("grant \(index) has no usable id") }
        return .send(grantId: id, type: grant.type, laneId: listing.laneId)
    }

    // MARK: - The request

    /// The `program` Claude Code names in the body.
    static let program = "cedar_ember"
    /// Claude Code's own timeout for the request.
    static let redeemTimeout: TimeInterval = 25

    /// The request that uses a limit reset, as Claude Code 2.1.337 makes it:
    ///
    ///     POST https://api.anthropic.com/api/organizations/<org>/reset_rate_limits
    ///     Authorization: Bearer <OAuth access token>
    ///     anthropic-beta: oauth-2025-04-20
    ///     Content-Type: application/json
    ///     {"program":"cedar_ember","grant_id":"<grant's id>","request_id":"<random UUID>"}
    ///
    /// Pacer's own User-Agent, not the CLI's. Nil when the organization id
    /// or the ids are not what a URL path and that body can carry.
    static func redeemRequest(organizationId: String, grantId: String, requestId: String,
                              credential: OAuthCredential) -> URLRequest? {
        let pathSafe = !organizationId.isEmpty && organizationId.count <= 64
            && organizationId.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }
        let requestSafe = !requestId.isEmpty && requestId.count <= 64
            && requestId.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "_" || $0 == "-") }
        guard pathSafe, requestSafe, isGrantId(grantId),
              let url = URL(string: "https://api.anthropic.com/api/organizations/\(organizationId)/reset_rate_limits"),
              let body = try? JSONSerialization.data(
                  withJSONObject: ["program": program, "grant_id": grantId, "request_id": requestId],
                  options: [.sortedKeys])
        else { return nil }
        var request = OAuthClient.usageRequest(url: url, credential: credential)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = body
        request.timeoutInterval = redeemTimeout
        return request
    }

    /// Whether `request` is a redemption: what a test's transport asks.
    static func isRedeem(_ request: URLRequest) -> Bool {
        request.url?.path.hasSuffix("/reset_rate_limits") ?? false
    }

    /// The one line a redemption writes: the status, the answer's field
    /// names, its enum words and count, and an error body's type and message.
    public static func redeemLine(account: String, type: String, answer: LimitResetsProbe.Answer) -> String {
        let who = "redeem: account \(shortId(account)) grant \(type)"
        guard let status = answer.status else {
            return "\(who) → no HTTP answer; not retried (whether it was used is not known: see the next poll)"
        }
        guard let top = (try? JSONSerialization.jsonObject(with: answer.body)) as? [String: Any] else {
            return "\(who) → HTTP \(status); keys: not a JSON object"
        }
        let keys = LimitResetsProbe.safeNames(top.keys).joined(separator: ", ")
        var line = "\(who) → HTTP \(status); keys [\(keys)]"
        if top["result"] != nil {
            line += "; result=\(LimitResetsProbe.enumWord(top["result"]))"
            line += " reason=\(LimitResetsProbe.enumWord(top["reason"]))"
            line += " resets_left=\(number(whole(top["resets_left"])))"
        }
        // Anthropic's error shape, {"type":"error","error":{"type":…,"message":…}}, or a flat one.
        let error = top["error"] as? [String: Any] ?? (top["message"] != nil ? top : nil)
        if let error {
            let kind = logText(error["type"], limit: 60)
            let message = logText(error["message"], limit: 200)
            line += "; error type=\(kind) message=\"\(message)\""
        }
        return line
    }

    // MARK: - One per launch

    /// At most one redemption a launch, for the whole process: `take` is
    /// true once and false ever after.
    public final class LaunchGuard: Sendable {
        private let taken = Mutex(false)
        public init() {}

        public func take() -> Bool {
            taken.withLock { already -> Bool in
                if already { return false }
                already = true
                return true
            }
        }
    }

    /// The process's guard.
    public static let launchGuard = LaunchGuard()

    // MARK: - What the poller is given

    /// The triggers' ties to the machine. The poller's is the app's; a test
    /// sets its own (`OAuthPoller.setLimitResetTriggersForTesting`).
    public struct Environment: Sendable {
        /// A trigger key's value, nil when unset or blank.
        public var read: @Sendable (String) -> String?
        /// Remove a trigger key; true only when a read back finds it gone.
        public var clear: @Sendable (String) -> Bool
        public var log: @Sendable (String) -> Void
        public var launchGuard: LaunchGuard
        public var newRequestId: @Sendable () -> String

        public init(read: @escaping @Sendable (String) -> String?,
                    clear: @escaping @Sendable (String) -> Bool,
                    log: @escaping @Sendable (String) -> Void,
                    launchGuard: LaunchGuard,
                    newRequestId: @escaping @Sendable () -> String = { UUID().uuidString.lowercased() }) {
            self.read = read
            self.clear = clear
            self.log = log
            self.launchGuard = launchGuard
            self.newRequestId = newRequestId
        }

        /// The app's own defaults (`PacerPreferences.privateStore`, the
        /// domain `defaults write com.ericandrechek.pacer` writes) and log.
        public static let live = Environment(
            read: { LimitResetTriggers.read($0, from: PacerPreferences.privateStore) },
            clear: { LimitResetTriggers.clear($0, in: PacerPreferences.privateStore) },
            log: { Log.write("LimitResets", $0) },
            launchGuard: LimitResetTriggers.launchGuard)
    }

    static func read(_ key: String, from defaults: UserDefaults) -> String? {
        let value = (defaults.string(forKey: key) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return value.isEmpty ? nil : value
    }

    static func clear(_ key: String, in defaults: UserDefaults) -> Bool {
        defaults.removeObject(forKey: key)
        // Through to the preferences daemon before anything is sent: the
        // removal must outlive a crash a moment from now.
        defaults.synchronize()
        return defaults.object(forKey: key) == nil
    }
}
#endif
