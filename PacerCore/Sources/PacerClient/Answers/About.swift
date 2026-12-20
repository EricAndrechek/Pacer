import Foundation

/// `/`: who answers.
public struct About: Decodable, Sendable, Equatable {
    public let name: String
    public let version: String
    public let schemaVersion: Int
    /// Which store it keeps.
    public let store: String?
    /// The agents' sources of which everything is in the store. Empty while a history is read
    /// for the first time.
    public let upToDate: [String]?
    /// How many folders were not looked at yet, so that projects in them go by their paths.
    public let foldersLeft: Int?
    /// How it stands with the setting `api.port`.
    public let port: Port?
    /// Whether the system shows alerts, as the daemon last found it: `shown`, `refused`, `not_asked`
    /// or `nowhere`. Nil where they are off.
    public let notices: String?

    public struct Port: Decodable, Sendable, Equatable {
        /// Where it answers now, as `http://127.0.0.1:7223`.
        public let at: String?
        /// Why it does not though it is on, or lets nobody in.
        public let trouble: String?
        public let asksForToken: Bool
    }
}

/// Uses that an agent told in a way the daemon does not know, so that more was used than is
/// shown.
public struct NotUnderstood: Decodable, Sendable, Equatable {
    public let agent: String
    public let lines: Int?
    public let since: Date?
    public let until: Date?
    public let clients: [String]?
    public let numbers: [String]?
    public let nothingSince: Date?
    public let deleted: Bool?
}
