import Foundation

/// `/v1/sessions`: what is being worked on, the one used last first.
public struct Sessions: Decodable, Sendable, Equatable {
    public let generatedAt: Date
    public let sessions: [Row]

    public struct Row: Decodable, Sendable, Equatable, Identifiable {
        public let sessionId: String
        /// Whose its last request was, and whose the next one would be.
        public let accountId: String?
        public let currentAccountId: String?
        /// The one it used most.
        public let model: String?
        public let project: String?
        public let projectPath: String?
        /// Where its repository comes from.
        public let repository: String?
        public let lastActiveAt: Date
        /// `active`, `recent` or `idle`.
        public let activity: String?

        public var id: String { sessionId }
    }
}

/// `/v1/session`: one of them.
public struct Session: Decodable, Sendable, Equatable, Identifiable {
    public let sessionId: String
    /// The one it used last, and all it used just before.
    public let model: String?
    public let models: [String]?
    public let accountId: String?
    public let currentAccountId: String?
    public let currentAccountSince: Date?
    public let project: String?
    public let projectPath: String?
    public let lastActiveAt: Date?

    public var id: String { sessionId }
}
