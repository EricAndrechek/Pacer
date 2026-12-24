import Foundation
import PacerClient
import PacerCore
import PacerUI

/// Every token that the daemon asks for limits with, under the account that it answered for: what
/// the Tokens card of Settings draws. In the daemon's words where it has them; 0.9's card had the
/// same columns.
///
/// `/v1/changes` tells nobody of tokens, so the card asks for this every few seconds while it is
/// shown (`polling:`). The names come from a read of their own (`TokenSettings`), on the topics that
/// do tell of them, and are in the question.
public struct TokenList: Equatable, Sendable {
    /// An account as `/v1/accounts` names it.
    public struct Account: Equatable, Sendable {
        public let id: String
        public let name: String
        public let isSignedIn: Bool

        public init(id: String, name: String, isSignedIn: Bool) {
            self.id = id
            self.name = name
            self.isSignedIn = isSignedIn
        }
    }

    /// All that the list depends on, beside what the daemon knows.
    public struct Question: Equatable, Sendable {
        /// In the order of `/v1/accounts`, which is the order of the groups.
        public var accounts: [Account]
        /// One more with each change made here, so that the list is asked for at once after it.
        public var changes: Int

        public init(accounts: [Account], changes: Int) {
            self.accounts = accounts
            self.changes = changes
        }
    }

    public struct Group: Equatable, Sendable, Identifiable {
        /// The account's id; empty for the tokens of which nobody knows yet whose they are.
        public let id: String
        /// In capitals, as 0.9 had it: the name, and that it is the one signed in.
        public let title: String
        public let rows: [Row]
    }

    public let groups: [Group]
    /// Whether one can be added: limits are asked for, and the daemon has the code that asks.
    public let canAdd: Bool
    public let count: Int
    /// Whether at least one token has answered lately: what the count's dot says. Grey with no
    /// tokens, and while limits are not asked for (`canAdd` false), whatever the tokens last said.
    public let isAnswering: Bool
    /// The names of the accounts, for what is said of one that was added.
    private let names: [String: String]

    public init(_ daemon: PacerClient, _ question: Question) async throws {
        self.init(try await daemon.tokens(), accounts: question.accounts)
    }

    public init(_ held: HeldTokens, accounts: [Account]) {
        let byId = Dictionary(accounts.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        var names = byId.mapValues(\.name)
        // The daemon's order within an account is the order they are asked with, so it stays.
        var rows: [String: [Row]] = [:]
        var order: [String] = []
        for token in held.tokens {
            let key = token.account ?? ""
            if rows[key] == nil { order.append(key) }
            rows[key, default: []].append(Row(token, at: held.generatedAt))
        }
        // The accounts as `/v1/accounts` has them, then those it does not know yet, then the
        // tokens that have not answered: those were last in 0.9's too.
        let known = accounts.map(\.id).filter { rows[$0] != nil }
        let unknown = order.filter { !$0.isEmpty && byId[$0] == nil }
        groups = (known + unknown + (rows[""] == nil ? [] : [""])).map { id in
            let account = byId[id]
            let title: String
            if id.isEmpty {
                // Tokens with no account yet are being checked, unless none of them is asked with
                // (their switch is off): that would never end, so it says what it is.
                let rowsHere = rows[id] ?? []
                let none = !rowsHere.isEmpty && rowsHere.allSatisfy { $0.status(at: held.generatedAt).tone == .notAsked }
                title = none ? "NOT ASKED" : "CHECKING…"
            } else {
                // As the daemon calls an account that nobody named.
                let name = account?.name ?? "Account \(id.suffix(4))"
                names[id] = name
                title = account?.isSignedIn == true ? "\(name.uppercased())  ·  SIGNED IN" : name.uppercased()
            }
            return Group(id: id, title: title, rows: rows[id] ?? [])
        }
        self.names = names
        canAdd = held.canAdd
        count = held.tokens.count
        isAnswering = held.canAdd && rows.values.contains { $0.contains { $0.isAnswering(at: held.generatedAt) } }
    }

    public var fingerprints: Set<String> {
        Set(groups.flatMap { $0.rows.map(\.fingerprint) })
    }

    /// As its group calls it. Nil for none, and for one that the daemon does not know yet.
    public func name(of account: String?) -> String? {
        account.flatMap { names[$0] }
    }
}

extension TokenList {
    /// One token.
    public struct Row: Equatable, Sendable, Identifiable {
        /// Where the daemon has it from.
        public enum Source: Equatable, Sendable {
            case claudeCode(inKeychain: Bool)
            case claudeSwap
            case desktop
            /// Added by somebody, here or with `pacer tokens add`.
            case added
            /// A copy that Pacer kept of one of Claude Code's or claude-swap's, which they have no
            /// more: the login that a newer one took the place of gives readings until it ends.
            case kept(wasOf: String)
            /// A copy that the old Mac app (Pacer 0.9) kept without saying where from. Asked with
            /// only while the keychain switch is on.
            case imported
            /// An entry that a newer Pacer wrote with a source this build does not know: kept as it
            /// was, listed, never asked with, and removable.
            case unknown
            /// A word of a newer engine.
            case other(String)
        }

        /// What the colour of the status says.
        public enum Tone: Equatable, Sendable {
            case good, trouble, waiting, quiet
            /// Kept, but not asked with now: its switch or limits are off. Drawn as plain text, not a pill.
            case notAsked
        }

        public struct Status: Equatable, Sendable {
            public let text: String
            public let tone: Tone
        }

        /// Why a kept token is not asked with now, as its status says "not asked".
        public static let notAskedHelp = "Kept. Not asked with while its switch or limits are off."

        /// When it is asked with next.
        public enum Next: Equatable, Sendable {
            case now
            case at(Date)
            /// It ended, the server does not accept it, or it is for requests only.
            case never
        }

        public let fingerprint: String
        public let source: Source
        public let plan: String?
        public let endsAt: Date?
        /// The daemon's word for the last answer, as a person reads it: "too often". Nil before
        /// the first.
        public let lastAnswer: String?
        private let tone: Tone
        public let lastAskedAt: Date?
        /// When claude-swap last got an answer with it, where that is later than Pacer's own ask.
        public let switcherAnsweredAt: Date?
        public let next: Next
        public let isRemovable: Bool
        /// Pacer holds a copy.
        public let isKept: Bool
        /// As the source is called, in its row.
        public let name: String
        /// An SF Symbol.
        public let icon: String
        /// Under the name: where it is, and its fingerprint.
        public let detail: String

        public var id: String { fingerprint }

        init(_ token: HeldToken, at look: Date) {
            fingerprint = token.fingerprint
            // Claude Code's and claude-swap's can be taken away only once they have it no more,
            // and then what is left is Pacer's copy.
            let isPacers = token.isKept && token.isRemovable
            switch token.source {
            case "claude-code", "keychain":
                source = isPacers ? .kept(wasOf: "Claude Code") : .claudeCode(inKeychain: token.source == "keychain")
            case "claude-swap": source = isPacers ? .kept(wasOf: "claude-swap") : .claudeSwap
            case "desktop": source = .desktop
            case "added": source = .added
            case "imported": source = .imported
            case "unknown": source = .unknown
            case let word: source = .other(word)
            }
            plan = token.plan
            endsAt = token.endsAt
            lastAnswer = token.lastAnswer.map { $0.replacingOccurrences(of: "-", with: " ") }
            tone = switch token.lastAnswer ?? "" {
            case "answered": .good
            case "refused", "signed-out": .trouble
            case "too-often", "no-network", "not-understood": .waiting
            default: .quiet
            }
            lastAskedAt = token.lastAskedAt
            switcherAnsweredAt = token.switcherAnsweredAt.flatMap { at in
                guard let ours = token.lastAskedAt else { return at }
                return at > ours ? at : nil
            }
            // One that is due is due at each look, which would make each a new answer.
            next = token.nextAskAt.map { $0 <= look ? .now : .at($0) } ?? .never
            isRemovable = token.isRemovable
            isKept = token.isKept
            let (name, icon) = Self.named(source)
            self.name = name
            self.icon = icon
            let place: String? = switch source {
            case .claudeCode(let inKeychain): inKeychain ? "keychain" : "file"
            case .kept(let whose): "was \(whose)'s"
            case .imported: "kept by Pacer 0.9"
            case .unknown: "kept by a newer Pacer"
            case .claudeSwap, .desktop, .added, .other: nil
            }
            detail = [place, fingerprint].compactMap { $0 }.joined(separator: " · ")
        }

        /// The names and the symbols of 0.9's card.
        private static func named(_ source: Source) -> (String, String) {
            switch source {
            case .claudeCode: ("Claude Code", "terminal")
            case .claudeSwap: ("claude-swap", "arrow.left.arrow.right")
            case .desktop: ("Claude Desktop", "desktopcomputer")
            case .added: ("Manual", "key.fill")
            case .kept: ("Saved by Pacer", "lock.fill")
            case .imported: ("From Pacer 0.9", "clock.arrow.circlepath")
            case .unknown: ("Other", "questionmark.circle")
            case .other(let word): (word, "key")
            }
        }

        /// Its pill, as of `now`: the daemon's word for the last answer. 0.9's words where the daemon
        /// says nothing: "expired", and "pending" before the first answer.
        public func status(at now: Date) -> Status {
            if let endsAt, endsAt <= now { return Status(text: "expired", tone: .trouble) }
            // Kept with no next ask and not ended: its switch or limits are off.
            if isKept, next == .never { return Status(text: "not asked", tone: .notAsked) }
            guard let lastAnswer else { return Status(text: "pending", tone: .quiet) }
            return Status(text: lastAnswer, tone: tone)
        }

        /// How long an answer counts as lately: tokens are asked with every few minutes.
        static let lately: TimeInterval = 15 * 60

        /// Answered, not ended, and asked with within `lately` of `now`.
        /// A token claude-swap got an answer with counts as answering too: Pacer leaves it to that.
        public func isAnswering(at now: Date) -> Bool {
            guard endsAt.map({ $0 > now }) ?? true else { return false }
            let ours = tone == .good ? lastAskedAt : nil
            guard let answered = [ours, switcherAnsweredAt].compactMap({ $0 }).max() else { return false }
            return now.timeIntervalSince(answered) <= Self.lately
        }

        /// Whether the last answer was claude-swap's, and not Pacer's.
        public var isUpdatedBySwitcher: Bool { switcherAnsweredAt != nil }

        /// When it last answered: the later of Pacer's ask and claude-swap's.
        public var updatedAt: Date? { switcherAnsweredAt ?? lastAskedAt }

        /// For the tooltip of UPDATED.
        public static let switcherName = "claude-swap"

        public func expires(at now: Date) -> String {
            guard let endsAt else { return "—" }
            return endsAt <= now ? "expired" : pacerRelative(endsAt, now: now)
        }

        /// When Pacer last asked Anthropic with it.
        public func updated(at now: Date) -> String {
            updatedAt.map { PacerReadAge.string($0, now: now) } ?? "never"
        }

        /// As `pacer tokens` says it.
        public func nextAsk(at now: Date) -> String {
            switch next {
            case .never: "Not asked with again"
            case .at(let at) where at > now: "Asked with next \(pacerRelative(at, now: now))"
            case .now, .at: "Asked with next now"
            }
        }
    }
}

/// What the Tokens card draws besides the tokens: the accounts' names, and the switches. Asked on
/// the topics that tell of them.
public struct TokenSettings: Equatable, Sendable {
    public let accounts: [TokenList.Account]
    public let settings: Settings

    public init(_ daemon: PacerClient) async throws {
        // Before the accounts, as `AccountSettings` does: a name that comes in between is shown.
        settings = try await daemon.settings()
        accounts = try await daemon.accounts().accounts.filter { !$0.unattributed }.map {
            TokenList.Account(id: $0.id, name: $0.label, isSignedIn: $0.isActive)
        }
    }

    /// For a picture.
    public init(accounts: [TokenList.Account], settings: Settings) {
        self.accounts = accounts
        self.settings = settings
    }
}
