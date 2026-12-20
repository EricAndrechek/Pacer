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
