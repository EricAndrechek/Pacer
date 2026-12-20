import Foundation

/// What to ask `/v1/limits/readings`. Of the last 24 hours without `from`, and of the account
/// that is logged in without `account`.
public struct ReadingsQuestion: Hashable, Sendable {
    public var from: When?
    public var to: When?
    public var account: String?
    /// Only of the windows with these identities.
    public var windows: [String]
    /// In seconds. A line needs no reading between two others of one such stretch of time, and
    /// there can be ten thousand of a window in a week.
    public var stretch: Int?

    public init(from: When? = nil, to: When? = nil, account: String? = nil, windows: [String] = [],
                stretch: Int? = nil) {
        self.from = from
        self.to = to
        self.account = account
        self.windows = windows
        self.stretch = stretch
    }

    var parameters: [(String, String?)] {
        [("from", from?.parameter), ("to", to?.parameter), ("account", account),
         ("stretch", stretch.map { String($0) })] + windows.map { ("window", $0) }
    }
}

/// `/v1/limits/readings`: each reading of a limit as it came, the oldest first.
public struct Readings: Decodable, Sendable, Equatable {
    public let generatedAt: Date
    public let account: String?
    public let from: Date?
    public let to: Date?
    public let readings: [Reading]
    public let windows: [Window]

    public struct Reading: Decodable, Sendable, Equatable {
        public let window: String
        public let at: Date
        public let usedPercent: Double
        /// As the server said it, which differs by some seconds from one reading to the next.
        public let resetsAt: Date?
        /// Who told, as `plugin` or `usage-endpoint`.
        public let source: String?
        /// Nobody said of when it is, so it can be older than `at`.
        public let undated: Bool?
    }

    /// What the windows that were read in that time are called.
    public struct Window: Decodable, Sendable, Equatable, Identifiable {
        public let identity: String
        public let label: String
        public let group: String
        public let lengthSeconds: Int?

        public var id: String { identity }
    }
}
