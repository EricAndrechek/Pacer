import Foundation

/// The read of an account's limit resets (#594): the usage endpoint asked
/// the way Claude Code asks it for them, with two extra query items.
///
/// **Ships off.** Claude Code 2.1.337 requests
/// `/api/oauth/usage?cedar_ember=1&skip_spend=1` and reads a top-level
/// `cedar_ember` object from the answer. Whether the server answers that for
/// Pacer's client is not known: the object carries an `ineligible_reason`
/// whose values include `surface` and `cli_version`. So this is a probe
/// first. One Mac turns it on:
///
///     defaults write com.ericandrechek.pacer oauth.limitResetsProbe -bool YES
///
/// and `delete` turns it off again; the poller reads the switch on every
/// pass, so neither needs a relaunch. On, the poller makes one extra read
/// per account at most every six hours (`OAuthPoller.probeLimitResetsIfDue`)
/// and writes one log line per read:
///
///     [LimitResets] probe: HTTP 200; top-level keys: [...]; cedar_ember keys: [...];
///     grant keys: [...]; eligible=true reason=none; grants=2
///
/// Field names, enum words and counts only: no dates, labels or ids.
///
/// **What it must never do** is change the normal poll. That poll's URL is
/// untouched (`OAuthClient.endpoint`); this read's outcome reaches no lane's
/// cooldown, failure count or 403 streak, and a 401 here does not reject the
/// token. The one thing the two share is the token's budget, which the server
/// counts per token whoever asks: the read takes a lane that is ready, and
/// that lane then waits out its per-token floor like after any request
/// (`OAuthPollScheduler.LaneState.auxiliaryRequestAt`). So an account's
/// normal reading can land one slot later, once per six hours, while this is
/// on.
public enum LimitResetsProbe {

    /// The switch, in the app's own defaults (`PacerPreferences.privateStore`):
    /// nothing else reads it and nothing watches that store.
    public static let defaultsKey = "oauth.limitResetsProbe"

    /// Off unless the key is set to true.
    public static func isEnabled(in defaults: UserDefaults = PacerPreferences.privateStore) -> Bool {
        defaults.bool(forKey: defaultsKey)
    }

    /// The least time between two reads of one account.
    public static let interval: TimeInterval = 6 * 3600

    /// How soon a read that got no HTTP answer at all (offline, a timeout)
    /// is tried again. An answer of any status waits the full `interval`:
    /// a refusal is an answer.
    public static let retryAfterNoAnswer: TimeInterval = 30 * 60

    /// How long one read may take. Short, because the poller's loop makes
    /// it between two polls and waits for it.
    public static let timeout: TimeInterval = 10

    /// The query items, exactly as Claude Code 2.1.337 sends them.
    public static let queryItems = [
        URLQueryItem(name: "cedar_ember", value: "1"),
        URLQueryItem(name: "skip_spend", value: "1"),
    ]

    /// The top-level key of the answer that carries the limit resets.
    public static let blockKey = "cedar_ember"

    /// `OAuthClient.endpoint` with `queryItems`.
    public static let url: URL = {
        var components = URLComponents(url: OAuthClient.endpoint, resolvingAgainstBaseURL: false)
        components?.queryItems = queryItems
        return components?.url ?? OAuthClient.endpoint
    }()

    /// What one read came back with.
    public struct Answer: Sendable, Equatable {
        /// The HTTP status; nil when there was no HTTP answer.
        public let status: Int?
        public let body: Data
        /// `anthropic-organization-id`, when the answer carried it.
        public let organizationId: String?

        public init(status: Int?, body: Data, organizationId: String? = nil) {
            self.status = status
            self.body = body
            self.organizationId = organizationId
        }
    }

    // MARK: - When an account is due

    /// When an account was last read, and through which lane.
    public struct Attempt: Sendable, Equatable {
        public let at: Date
        /// `OAuthPoller.laneId` of the token that made the request, so a
        /// relaunch a minute later still spaces that token's next poll.
        public let laneId: String

        public init(at: Date, laneId: String) {
            self.at = at
            self.laneId = laneId
        }
    }

    /// Never read, or read at least `interval` ago. A stamp from a clock
    /// that has since moved back counts by its distance too, so it cannot
    /// hold an account for longer than one interval.
    public static func isDue(lastAttempt: Date?, now: Date,
                             interval: TimeInterval = LimitResetsProbe.interval) -> Bool {
        guard let lastAttempt else { return true }
        return abs(now.timeIntervalSince(lastAttempt)) >= interval
    }

    /// The stamp to keep for a read made at `now`: `now` when it was
    /// answered, else early enough that the account is due again after
    /// `retryAfterNoAnswer`.
    public static func stamp(for answer: Answer, at now: Date) -> Date {
        answer.status == nil ? now.addingTimeInterval(retryAfterNoAnswer - interval) : now
    }

    /// The lane to read through now, or nil: a classified lane of an
    /// account that is due, itself ready (`readyAt`: its per-token floor, its
    /// cooldown and any other client's schedule on the token). Among several,
    /// the one polled longest ago, then the lower index, so the choice does
    /// not depend on anything but the lanes.
    public static func pickLane(
        accountKeys: [String?], readyAt: [Date], lastPolledAt: [Date?],
        attempts: [String: Attempt], now: Date
    ) -> Int? {
        var best: Int?
        for i in accountKeys.indices {
            guard let key = accountKeys[i], i < readyAt.count, i < lastPolledAt.count,
                  readyAt[i] <= now, isDue(lastAttempt: attempts[key]?.at, now: now)
            else { continue }
            guard let current = best else { best = i; continue }
            let candidate = lastPolledAt[i] ?? .distantPast
            let incumbent = lastPolledAt[current] ?? .distantPast
            if candidate < incumbent { best = i }
        }
        return best
    }

    // MARK: - The log line

    /// What a read's answer looks like, as names and counts.
    struct Shape: Equatable {
        var status: Int?
        /// Nil: the body was not a JSON object.
        var topLevelKeys: [String]?
        var block: Block = .absent
        /// The union of every grant's keys.
        var grantKeys: [String] = []
        var eligible: Bool?
        var reason = "none"
        /// Nil: no `grants` array.
        var grantCount: Int?

        enum Block: Equatable {
            case absent, null, notAnObject
            case keys([String])
        }
    }

    /// The most names one list carries into the log.
    static let maxNames = 40

    /// A JSON key as a name: lowercased, anything but an ASCII letter, digit
    /// or `_` replaced, at most 40 characters. A field name passes unchanged;
    /// anything else cannot carry a value out.
    static func safeName(_ key: String) -> String {
        let mapped = key.lowercased().map { character -> Character in
            character.isASCII && (character.isLetter || character.isNumber || character == "_")
                ? character : "_"
        }
        return String(mapped.prefix(40))
    }

    static func safeNames(_ keys: some Sequence<String>) -> [String] {
        let names = Set(keys.map(safeName)).filter { !$0.isEmpty }
        return Array(names.sorted().prefix(maxNames))
    }

    /// An enum word (`surface`, `cli_version`) as itself; anything that is
    /// not one lowercase word of letters and `_` as `other`.
    static func enumWord(_ raw: Any?) -> String {
        guard let word = raw as? String else { return "none" }
        let isWord = !word.isEmpty && word.count <= 24
            && word.allSatisfy { $0.isASCII && ($0.isLowercase || $0 == "_") }
        return isWord ? word : "other"
    }

    /// A JSON `true` or `false` and nothing else: `as? Bool` also takes the
    /// numbers 0 and 1.
    static func jsonBool(_ raw: Any?) -> Bool? {
        guard let number = raw as? NSNumber, CFGetTypeID(number) == CFBooleanGetTypeID() else { return nil }
        return number.boolValue
    }

    static func shape(of answer: Answer) -> Shape {
        var seen = Shape(status: answer.status)
        guard let top = (try? JSONSerialization.jsonObject(with: answer.body)) as? [String: Any] else {
            return seen
        }
        seen.topLevelKeys = safeNames(top.keys)
        guard let raw = top[blockKey] else { return seen }
        if raw is NSNull {
            seen.block = .null
            return seen
        }
        guard let block = raw as? [String: Any] else {
            seen.block = .notAnObject
            return seen
        }
        seen.block = .keys(safeNames(block.keys))
        seen.eligible = jsonBool(block["eligible"])
        seen.reason = enumWord(block["ineligible_reason"])
        if let grants = block["grants"] as? [Any] {
            seen.grantCount = grants.count
            var keys = Set<String>()
            for grant in grants {
                guard let fields = grant as? [String: Any] else { continue }
                keys.formUnion(fields.keys)
            }
            seen.grantKeys = safeNames(keys)
        }
        return seen
    }

    /// The one line a read writes. Built from `Shape`, so it can only hold
    /// what that holds: a status, names, two enum words and a count.
    public static func logLine(for answer: Answer) -> String {
        let seen = shape(of: answer)
        guard let status = seen.status else { return "probe: no HTTP answer" }
        func list(_ names: [String]) -> String { "[" + names.joined(separator: ", ") + "]" }
        let top = seen.topLevelKeys.map { list($0) } ?? "not a JSON object"
        let block: String
        switch seen.block {
        case .absent: block = "absent"
        case .null: block = "null"
        case .notAnObject: block = "not an object"
        case .keys(let names): block = list(names)
        }
        let eligible = seen.eligible.map { $0 ? "true" : "false" } ?? "absent"
        let grants = seen.grantCount.map { String($0) } ?? "absent"
        let parts: [String] = [
            "probe: HTTP \(status)",
            "top-level keys: \(top)",
            "\(blockKey) keys: \(block)",
            "grant keys: \(list(seen.grantKeys))",
            "eligible=\(eligible) reason=\(seen.reason)",
            "grants=\(grants)",
        ]
        return parts.joined(separator: "; ")
    }

    // MARK: - What the poller is given

    /// The probe's ties to the machine: the switch, the stamps, the log and
    /// where a status goes. The poller takes one so a test runs it without
    /// the app's defaults.
    public struct Environment: Sendable {
        public var isEnabled: @Sendable () -> Bool
        public var loadAttempts: @Sendable () -> [String: Attempt]
        public var saveAttempts: @Sendable ([String: Attempt]) -> Void
        public var log: @Sendable (String) -> Void
        /// The statuses kept from earlier reads, asked once.
        public var loadStatuses: @Sendable () -> [String: LimitResetStatus]
        /// `account`'s status changed to `status` (nil: it has none now);
        /// `all` is every account's, to keep.
        public var record: @Sendable (_ all: [String: LimitResetStatus], _ account: String,
                                      _ status: LimitResetStatus?) -> Void

        public init(isEnabled: @escaping @Sendable () -> Bool,
                    loadAttempts: @escaping @Sendable () -> [String: Attempt],
                    saveAttempts: @escaping @Sendable ([String: Attempt]) -> Void,
                    log: @escaping @Sendable (String) -> Void,
                    loadStatuses: @escaping @Sendable () -> [String: LimitResetStatus] = { [:] },
                    record: @escaping @Sendable ([String: LimitResetStatus], String, LimitResetStatus?) -> Void
                        = { _, _, _ in }) {
            self.isEnabled = isEnabled
            self.loadAttempts = loadAttempts
            self.saveAttempts = saveAttempts
            self.log = log
            self.loadStatuses = loadStatuses
            self.record = record
        }

        /// The app's: the switch, the stamps and the statuses in its own
        /// defaults, the line in its log, and each status on to
        /// `LimitResetStatusBoard` for views.
        public static let live = Environment(
            isEnabled: { LimitResetsProbe.isEnabled() },
            loadAttempts: { LimitResetsProbe.loadAttempts() },
            saveAttempts: { LimitResetsProbe.saveAttempts($0) },
            log: { Log.write("LimitResets", $0) },
            loadStatuses: { LimitResetStatusStore.load() },
            record: { all, account, status in
                LimitResetStatusStore.save(all)
                Task { @MainActor in LimitResetStatusBoard.shared.record(status, account: account) }
            })
    }

    /// Where the stamps are kept, beside the switch.
    static let attemptsKey = "oauth.limitResetsProbe.attempts"

    /// Stamps older than this are dropped on save: an account that has left
    /// the Mac does not keep a row for good.
    static let attemptRetention: TimeInterval = 30 * 86400

    static func loadAttempts(from defaults: UserDefaults = PacerPreferences.privateStore) -> [String: Attempt] {
        guard let stored = defaults.dictionary(forKey: attemptsKey) else { return [:] }
        var out: [String: Attempt] = [:]
        for (account, value) in stored {
            guard let fields = value as? [String: Any],
                  let at = fields["at"] as? Double,
                  let lane = fields["lane"] as? String
            else { continue }
            out[account] = Attempt(at: Date(timeIntervalSince1970: at), laneId: lane)
        }
        return out
    }

    static func saveAttempts(_ attempts: [String: Attempt],
                             to defaults: UserDefaults = PacerPreferences.privateStore,
                             now: Date = Date()) {
        var stored: [String: [String: Any]] = [:]
        for (account, attempt) in attempts {
            guard abs(now.timeIntervalSince(attempt.at)) < attemptRetention else { continue }
            stored[account] = ["at": attempt.at.timeIntervalSince1970, "lane": attempt.laneId]
        }
        defaults.set(stored, forKey: attemptsKey)
    }
}
