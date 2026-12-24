import Foundation

/// `/v1/accounts`.
public struct Accounts: Decodable, Sendable, Equatable {
    public let generatedAt: Date
    /// Nil while somebody is signed in of whom nobody knows who it is.
    public let activeAccountId: String?
    /// Whether sessions of several can run at once: `concurrent`, or else `sequential`.
    public let parallelism: String?
    public let accounts: [Account]

    public struct Account: Decodable, Sendable, Equatable, Identifiable {
        public let id: String
        public let label: String
        public let displayName: String
        public let isActive: Bool
        /// Work of which nobody knows whose it was.
        public let unattributed: Bool
        public let firstSeenAt: Date?
        public let lastSeenAt: Date?
        public let usage: Usage?
        public let limits: Limits?
        public let activeSessions: Int?
        public let recentSessions: Int?
        public let organizationName: String?
        public let subscriptionType: String?
        public let rateLimitTier: String?
        public let plan: String?
        /// Extra usage spent in the account's current month, in US dollars, as the provider last
        /// said it. Nil when it never did, when extra usage is off, and once that was in another
        /// month.
        public let overageUsd: Double?
        /// When that was read.
        public let overageAt: Date?
        /// The programs that used it in the last 30 minutes, the newest first. Nil from an engine
        /// that does not say.
        public let clients: [Client]?
        /// When its freshest login of Claude Code's or claude-swap's ends, which only signing in
        /// again renews. Its sessions go on after it until the last token of that login ends. Nil
        /// where no such login of it is read, while limits are off, and from an older engine.
        public let loginEndsAt: Date?
        /// Where that login is signed in again, with `loginEndsAt`.
        public let renewWith: RenewWith?
        /// Every login of it was refused, or its end passed and no token of it is still good.
        public let signedOut: Bool?
    }

    /// Where a login is signed in again.
    public struct RenewWith: Decodable, Sendable, Equatable {
        /// `claude-swap`, `claude-code`, or a word of a newer engine.
        public let kind: String
        /// claude-swap's number for the account: `cswap login 1`.
        public let slot: Int?
    }

    /// A program that used an account.
    public struct Client: Decodable, Sendable, Equatable {
        /// `claude-code`, `claude-desktop`, or a word of a newer engine.
        public let app: String
        public let lastAt: Date?
    }

    /// All it ever used.
    public struct Usage: Decodable, Sendable, Equatable {
        public let costUSD: Double
        public let input: Int
        public let output: Int
        public let cacheRead: Int
        public let cacheCreation5m: Int
        public let cacheCreation1h: Int
        public let firstDate: String?
        public let lastDate: String?
    }

    public struct Limits: Decodable, Sendable, Equatable {
        public let fiveHourPercent: Double?
        public let fiveHourResetsAt: Date?
        public let sevenDayPercent: Double?
        public let sevenDayResetsAt: Date?
        public let polledAt: Date?
    }
}
