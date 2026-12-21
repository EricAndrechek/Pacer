import Foundation

/// `/v1/snapshot`: how things are now.
public struct Snapshot: Decodable, Sendable, Equatable {
    public let generatedAt: Date
    public let account: String?
    public let cost: Cost
    public let tokens: Tokens
    /// The one used last.
    public let session: Session?
    public let dataSource: DataSource
    public let limits: Limits

    public struct Cost: Decodable, Sendable, Equatable {
        public let todayUSD: Double
        /// Today and the six days before it.
        public let weekUSD: Double
        public let monthUSD: Double
        public let allTimeUSD: Double
    }

    public struct Tokens: Decodable, Sendable, Equatable {
        public let todayInput: Int
        public let todayOutput: Int
        public let todayCacheRead: Int
        /// Input and output, without the cache.
        public let todayTotal: Int
    }

    public struct Session: Decodable, Sendable, Equatable {
        public let project: String?
        public let projectPath: String?
        public let costUSD: Double
        public let tokens: Int
        public let lastActiveAt: Date
    }

    public struct DataSource: Decodable, Sendable, Equatable {
        /// Who told the newest reading of a limit, as `plugin`.
        public let source: String?
        public let lastSampleAt: Date?
        public let ageSeconds: Int?
        /// For how long something new has been waiting to be read.
        public let ingestLagSeconds: Int?
        public let allUnderstood: Bool?
        public let notUnderstood: [NotUnderstood]?
        /// Why the provider's server says nothing newer. Nil when nothing is in the way.
        public let trouble: Trouble?
    }

    public struct Trouble: Decodable, Sendable, Equatable {
        /// `off`, `no-login`, `login-ended`, `signed-out`, `refused`, `too-often`, `no-network` or
        /// `not-understood`. There can be new ones.
        public let why: String
        public let nextTryAt: Date?
    }

    public struct Limits: Decodable, Sendable, Equatable {
        public let fiveHour: Window?
        public let sevenDay: Window?
        public let scoped: [Window]?

        /// All there are: the one of a session, the one of the week, then those of one model.
        public var windows: [Window] { [fiveHour, sevenDay].compactMap { $0 } + (scoped ?? []) }
    }

    /// A limit, as it stands.
    public struct Window: Decodable, Sendable, Equatable, Identifiable {
        public let identity: String
        public let label: String
        public let group: String
        public let lengthSeconds: Int?
        /// Whether it is the one of all of them that binds now. Nil where only a session told.
        public let isActive: Bool?
        /// The server's own word for how full it is, as `normal` or `warning`.
        public let severity: String?
        public let usedPercent: Double
        public let resetsAt: Date?
        public let sampledAt: Date
        /// Measured, over the last hours and the last minutes. Nil when there are too few readings.
        public let recentBurnPercentPerHour: Double?
        public let shortBurnPercentPerHour: Double?
        public let readingCoverageSeconds: Int?
        /// This cycle's meter fell to about zero while its reset stayed where it was, and this is
        /// when it was first read back low. Only until the reset; nil otherwise. Of `/v1/limits`.
        public let resetEarlyAt: Date?

        public var id: String { identity }
    }
}
