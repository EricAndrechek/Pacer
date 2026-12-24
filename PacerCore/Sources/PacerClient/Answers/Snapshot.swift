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

        // The live estimate between two readings (`core/docs/live-estimate.md`). All of them are
        // nil where there is none, and `usedPercent` stays the reading either way.

        /// The number to show. With `liveIsEstimate`, the estimate cut to a tenth (never rounded
        /// up), at most 100; else the reading, whole.
        public let livePercentage: Double?
        public let liveIsEstimate: Bool?
        /// The whole points it reached: what the gate and the alerts judge.
        public let liveWholePercentage: Double?
        /// When the answer was made.
        public let liveAsOf: Date?
        /// `liveWholePercentage` less the reading, or less 0 after a reset.
        public let liveAddedPoints: Double?
        /// `own`, `young` or `tier`. There can be new ones.
        public let liveBasis: String?
        /// When it stops on its own with nothing new: past it, the reading is what holds.
        public let liveUntil: Date?
        /// How the rates were chosen, as `per-model`. There can be new ones.
        public let liveRule: String?
        /// Where the next reading will likely be, in whole points. Nil until there is a record.
        public let liveLowPercent: Double?
        public let liveHighPercent: Double?

        public var id: String { identity }
    }
}
